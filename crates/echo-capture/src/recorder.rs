//! Runs both tracks of a call and keeps them alive.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};

use crate::track::{Shared, Sink, TrackWriter, channel};
use crate::{CallSource, Opened, microphone, system};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Microphone {
    /// Follows the system's choice.
    Default,
    Named(String),
    Off,
}

#[derive(Clone)]
pub struct Config {
    /// Gets `mic.wav` and `system.wav`.
    pub dir: PathBuf,
    /// `None` records only the microphone, like a voice memo.
    pub call: Option<CallSource>,
    pub microphone: Microphone,
    /// Hears everything that goes into the files.
    pub listener: Option<Listener>,
}

/// Which side of the call a track is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Microphone,
    Call,
}

/// A piece of a track that has just been written.
pub struct Heard<'a> {
    pub side: Side,
    pub samples: &'a [f32],
    pub rate: u32,
    /// Seconds from the start of the recording to the first sample, exactly as in the file. When an app is quiet,
    /// nothing is heard for a while, and then the time jumps.
    pub start: f64,
}

/// Runs on the thread that writes the track, so it must not take long.
pub type Listener = Arc<dyn Fn(Heard<'_>) + Send + Sync>;

/// A call being recorded. Dropping it stops the recording and keeps the files.
pub struct Recorder {
    started: Instant,
    microphone: Option<Track>,
    call: Option<Track>,
}

/// How a track is doing, for the interface.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TrackStatus {
    /// From 0 to 1.
    pub level: f32,
    /// Something has been heard since the start. On a Mac, a missing permission looks like endless silence.
    pub heard: bool,
    /// Samples that have arrived, silent ones included.
    pub received: u64,
    /// Nothing is written any more, for example because the disk is full.
    pub lost: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Finished {
    pub duration: Duration,
}

impl Recorder {
    /// Starts both tracks, or none: if one cannot be opened, the other is closed again.
    ///
    /// The first time this may take a minute, because macOS waits for the user to answer its questions about
    /// permissions. The recording begins after that, at the same moment for both tracks.
    pub fn start(config: Config) -> Result<Self> {
        let mut tracks: Vec<(&str, Opener)> = Vec::new();
        if let Some(source) = config.call.clone() {
            tracks.push(("system.wav", Box::new(move |sink| system::open(&source, sink))));
        }
        match config.microphone.clone() {
            Microphone::Off => {}
            Microphone::Default => tracks.push(("mic.wav", Box::new(|sink| microphone::open(None, sink)))),
            Microphone::Named(name) => {
                tracks.push(("mic.wav", Box::new(move |sink| microphone::open(Some(&name), sink))));
            }
        }
        if tracks.is_empty() {
            bail!("there is nothing to record");
        }
        let mut recorder = Self { started: Instant::now(), microphone: None, call: None };
        // One after another: two permission dialogs at once would be confusing.
        for (file, open) in tracks {
            let side = if file == "mic.wav" { Side::Microphone } else { Side::Call };
            let listener = config.listener.clone().map(|listener| (side, listener));
            let track = Track::open(&config.dir.join(file), open, listener).with_context(|| match file {
                "mic.wav" => "cannot record the microphone",
                _ => "cannot record the sound of the call",
            })?;
            if file == "mic.wav" {
                recorder.microphone = Some(track);
            } else {
                recorder.call = Some(track);
            }
        }
        recorder.started = Instant::now();
        for track in recorder.microphone.iter().chain(&recorder.call) {
            track.begin(recorder.started);
        }
        Ok(recorder)
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    pub fn microphone(&self) -> Option<TrackStatus> {
        self.microphone.as_ref().map(Track::status)
    }

    pub fn call(&self) -> Option<TrackStatus> {
        self.call.as_ref().map(Track::status)
    }

    /// Ends both tracks at the same moment.
    pub fn stop(mut self) -> Result<Finished> {
        let duration = self.started.elapsed();
        // Both are told to stop before waiting for either, and an error in one does not lose the other.
        let results: Vec<Result<()>> = [self.microphone.take(), self.call.take()]
            .into_iter()
            .flatten()
            .map(|track| track.stop(duration))
            .collect::<Vec<_>>()
            .into_iter()
            .map(Stopping::wait)
            .collect();
        results.into_iter().collect::<Result<()>>()?;
        Ok(Finished { duration })
    }
}

type Opener = Box<dyn Fn(Sink) -> Result<Opened> + Send>;

struct Track {
    shared: Arc<Shared>,
    begin: Sender<Instant>,
    stop: Sender<Duration>,
    thread: Option<JoinHandle<Result<()>>>,
}

struct Stopping(JoinHandle<Result<()>>);

impl Stopping {
    fn wait(self) -> Result<()> {
        self.0.join().unwrap_or_else(|_| bail!("the recording thread crashed"))
    }
}

impl Track {
    /// Opens the stream. Nothing is written before [`Track::begin`].
    fn open(path: &Path, open: Opener, listener: Option<(Side, Listener)>) -> Result<Self> {
        let shared = Arc::new(Shared::default());
        let (begin, begun) = mpsc::channel();
        let (stop, stopped) = mpsc::channel();
        let (ready, is_ready) = mpsc::channel();
        let path = path.to_owned();
        let thread = std::thread::Builder::new().name("recording".into()).spawn({
            let shared = shared.clone();
            // The stream is opened, used and closed on this one thread: on Windows it is tied to it.
            move || {
                run(&path, &open, &shared, listener, &ready, &begun, &stopped)
                    .inspect_err(|error| log::error!("{} is not recorded any more: {error:#}", path.display()))
            }
        })?;
        match is_ready.recv() {
            Ok(()) => Ok(Self { shared, begin, stop, thread: Some(thread) }),
            Err(_) => match Stopping(thread).wait() {
                Err(error) => Err(error),
                Ok(()) => bail!("the recording ended before it began"),
            },
        }
    }

    fn begin(&self, at: Instant) {
        let _ = self.begin.send(at);
    }

    fn status(&self) -> TrackStatus {
        TrackStatus {
            level: self.shared.level(),
            heard: self.shared.heard.load(Ordering::Relaxed),
            received: self.shared.received.load(Ordering::Relaxed),
            // The thread ends when the track is stopped, or when it cannot be written.
            lost: self.thread.as_ref().is_some_and(JoinHandle::is_finished),
        }
    }

    fn stop(mut self, at: Duration) -> Stopping {
        let _ = self.stop.send(at);
        Stopping(self.thread.take().expect("a track is stopped once"))
    }
}

const TICK: Duration = Duration::from_millis(40);
const REFRESH: Duration = Duration::from_millis(500);
/// A stream that should send something but does not for this long is dead.
const STALLED: Duration = Duration::from_secs(3);
/// How long to wait before opening a broken stream again.
const RETRY: Duration = Duration::from_secs(1);

fn run(
    path: &Path,
    open: &Opener,
    shared: &Arc<Shared>,
    listener: Option<(Side, Listener)>,
    ready: &Sender<()>,
    begun: &mpsc::Receiver<Instant>,
    stopped: &mpsc::Receiver<Duration>,
) -> Result<()> {
    let opening = Instant::now();
    let (sink, mut samples) = channel(shared.clone());
    let mut current = Some(open(sink)?);
    let rate = current.as_ref().map_or(48_000, |opened| opened.rate);
    log::info!("{} opened at {rate} Hz after {:?}", path.display(), opening.elapsed());
    let _ = ready.send(());
    // The other track could not be opened, so there is no recording.
    let Ok(started) = begun.recv() else { return Ok(()) };
    // What was heard before the common start belongs to neither track.
    shared.forget(&mut samples);
    let mut writer = TrackWriter::create(path, rate, shared.clone(), listener)?;

    let mut refreshed = Instant::now();
    let mut retried = Instant::now();
    loop {
        // A dropped `Recorder` also ends up here, with a disconnected channel.
        let end = match stopped.recv_timeout(TICK) {
            Ok(end) => Some(end),
            Err(RecvTimeoutError::Disconnected) => Some(started.elapsed()),
            Err(RecvTimeoutError::Timeout) => None,
        };
        writer.drain(&mut samples, started.elapsed())?;
        if let Some(end) = end {
            drop(current);
            return writer.finish(end);
        }

        if let Some(opened) = &mut current
            && refreshed.elapsed() > REFRESH
        {
            refreshed = Instant::now();
            if let Err(error) = opened.stream.refresh() {
                log::info!("the stream cannot follow its source, a new one will: {error:#}");
                shared.failed.store(true, Ordering::Relaxed);
            }
        }
        // Headphones were unplugged, the app quit, the sound system restarted: the call goes on, so open it again.
        let stalled =
            writer.last_data.elapsed() > STALLED && current.as_ref().is_some_and(|opened| opened.stream.expects_data());
        if current.is_some() && (stalled || shared.failed.swap(false, Ordering::Relaxed)) {
            log::warn!("the stream for {} stopped, opening it again", path.display());
            current = None;
            retried = Instant::now().checked_sub(RETRY).unwrap_or_else(Instant::now);
        }
        if current.is_none() && retried.elapsed() >= RETRY {
            retried = Instant::now();
            let (sink, fresh) = channel(shared.clone());
            match open(sink) {
                Ok(opened) => {
                    writer.set_input_rate(opened.rate);
                    writer.last_data = Instant::now();
                    samples = fresh;
                    current = Some(opened);
                }
                Err(error) => log::warn!("cannot open the stream yet: {error:#}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    use super::*;
    use crate::Stream;

    /// Plays a steady tone from a thread of its own, like a sound card.
    struct Tone {
        playing: Arc<AtomicBool>,
    }

    impl Stream for Tone {}

    impl Drop for Tone {
        fn drop(&mut self) {
            self.playing.store(false, Ordering::Relaxed);
        }
    }

    fn tone(mut sink: Sink, rate: u32, dies_after: Option<Duration>) -> Opened {
        let playing = Arc::new(AtomicBool::new(true));
        std::thread::spawn({
            let playing = playing.clone();
            move || {
                let start = Instant::now();
                let mut sent = 0;
                while playing.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(10));
                    if dies_after.is_some_and(|limit| start.elapsed() > limit) {
                        return sink.failure().report();
                    }
                    let due = (start.elapsed().as_secs_f64() * f64::from(rate)) as usize;
                    let batch: Vec<f32> = (sent..due)
                        .map(|i| 0.5 * (i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin())
                        .collect();
                    sent = due;
                    sink.push(batch.into_iter(), 1);
                }
            }
        });
        Opened { stream: Box::new(Tone { playing }), rate }
    }

    fn read(path: &Path) -> (hound::WavSpec, Vec<i16>) {
        let mut reader = hound::WavReader::open(path).unwrap();
        (reader.spec(), reader.samples::<i16>().map(Result::unwrap).collect())
    }

    #[test]
    fn a_track_is_as_long_as_the_recording_and_readable_before_it_ends() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mic.wav");
        let heard = Arc::new(std::sync::Mutex::new((Vec::new(), 0.0)));
        let listener: Listener = Arc::new({
            let heard = heard.clone();
            move |piece: Heard| {
                let mut heard = heard.lock().unwrap();
                let end = heard.1;
                // Silence is not sent, only the time tells of it.
                let silence = ((piece.start - end) * f64::from(piece.rate)).round() as usize;
                heard.0.extend(std::iter::repeat_n(0.0, silence));
                heard.0.extend_from_slice(piece.samples);
                heard.1 = piece.start + piece.samples.len() as f64 / f64::from(piece.rate);
            }
        });
        let open: Opener = Box::new(|sink| Ok(tone(sink, 48_000, None)));
        let track = Track::open(&path, open, Some((Side::Microphone, listener))).unwrap();
        // The user takes a moment to answer a permission dialog for the other track.
        std::thread::sleep(Duration::from_millis(500));
        let started = Instant::now();
        track.begin(started);
        std::thread::sleep(Duration::from_millis(2300));
        assert!(track.status().heard && track.status().level > 0.4);
        // As if the computer lost power now.
        let copy = dir.path().join("after-crash.wav");
        std::fs::copy(&path, &copy).unwrap();
        assert!(read(&copy).1.len() > 48_000);

        let end = started.elapsed();
        track.stop(end).wait().unwrap();
        let (spec, samples) = read(&path);
        assert_eq!((spec.sample_rate, spec.channels), (48_000, 1));
        assert!((samples.len() as f64 / 48_000.0 - end.as_secs_f64()).abs() < 0.13);

        // Whoever listens hears the same sound at the same place as in the file.
        let heard = &heard.lock().unwrap().0;
        assert!(heard.len() > 90_000 && heard.len() <= samples.len());
        let differs = |(heard, written): (&f32, &i16)| (heard * f32::from(i16::MAX) - f32::from(*written)).abs() > 1.5;
        assert!(!heard.iter().zip(&samples).any(differs));
    }

    #[test]
    fn a_device_that_disappears_is_replaced_without_losing_the_call() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mic.wav");
        let opened = Arc::new(AtomicUsize::new(0));
        let open: Opener = Box::new({
            let opened = opened.clone();
            // The headset runs at 24 kHz and dies. The built-in microphone takes over at 48 kHz.
            move |sink| match opened.fetch_add(1, Ordering::Relaxed) {
                0 => Ok(tone(sink, 24_000, Some(Duration::from_millis(600)))),
                1 => bail!("the device is not ready yet"),
                _ => Ok(tone(sink, 48_000, None)),
            }
        });
        let track = Track::open(&path, open, None).unwrap();
        let started = Instant::now();
        track.begin(started);
        std::thread::sleep(Duration::from_millis(2600));
        let end = started.elapsed();
        track.stop(end).wait().unwrap();

        let (spec, samples) = read(&path);
        assert_eq!(spec.sample_rate, 24_000, "the file keeps the rate it started with");
        assert!((samples.len() as f64 / 24_000.0 - end.as_secs_f64()).abs() < 0.13);
        let loud = |from: f64, to: f64| {
            samples[(from * 24_000.0) as usize..(to * 24_000.0) as usize].iter().any(|s| s.unsigned_abs() > 10_000)
        };
        assert!(loud(0.2, 0.5), "sound before the break");
        assert!(!loud(0.8, 1.5), "silence during the break");
        assert!(loud(2.0, 2.5), "sound after the break");
    }

    #[test]
    fn a_track_that_cannot_be_written_is_noticed_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let open: Opener = Box::new(|sink| Ok(tone(sink, 48_000, None)));
        let track = Track::open(&dir.path().join("no such folder/mic.wav"), open, None).unwrap();
        assert!(!track.status().lost);
        let started = Instant::now();
        track.begin(started);
        while !track.status().lost {
            assert!(started.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(track.stop(started.elapsed()).wait().is_err());
    }

    #[test]
    fn a_track_that_cannot_start_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let open: Opener = Box::new(|_| bail!("no microphone"));
        let error = Track::open(&dir.path().join("mic.wav"), open, None).err().unwrap();
        assert!(error.to_string().contains("no microphone"));
    }
}
