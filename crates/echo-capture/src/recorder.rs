//! Runs both tracks of a call and keeps them alive.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};

use crate::track::{Shared, Sink, TrackWriter, channel};
use crate::{CallSource, Opened, made_up, microphone, system};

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
    /// Its sound is made up, and so is every device it goes on with.
    is_made_up: bool,
}

/// The name of a made-up microphone and the id of a made-up app that cannot be opened, for tests of what happens
/// when a recording is to go on with a device that is gone. Only a recorder from [`Recorder::start_made_up`] knows
/// it.
#[doc(hidden)]
pub const GONE: &str = "a made-up device that is gone";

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
        Self::with(&config, tracks, false)
    }

    /// For tests of whatever uses a recorder. Like [`Recorder::start`] in everything that can be seen from outside:
    /// the same files, the same calls of the listener, the same answers. Only the sound is made up: the two sides
    /// "speak" in turns (see `made_up.rs`), each at a sample rate of its own, and no device, permission or service of
    /// the system is touched.
    #[doc(hidden)]
    pub fn start_made_up(config: Config) -> Result<Self> {
        let mut tracks: Vec<(&str, Opener)> = Vec::new();
        if config.call.is_some() {
            tracks.push(("system.wav", Box::new(|sink| Ok(made_up::open(sink, made_up::CALL)))));
        }
        if config.microphone != Microphone::Off {
            tracks.push(("mic.wav", Box::new(|sink| Ok(made_up::open(sink, made_up::MICROPHONE)))));
        }
        Self::with(&config, tracks, true)
    }

    fn with(config: &Config, tracks: Vec<(&str, Opener)>, is_made_up: bool) -> Result<Self> {
        if tracks.is_empty() {
            bail!("there is nothing to record");
        }
        let mut recorder = Self { started: Instant::now(), microphone: None, call: None, is_made_up };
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

    /// Goes on with another microphone, in the same file. Returns at once: opening a headset takes a second. The
    /// answer comes when the new microphone is heard, or when it cannot be opened. Then the one that was recorded
    /// goes on being recorded: the recording comes first.
    ///
    /// [`Microphone::Default`] asks the system again which one that is, so this is also the way to follow a
    /// default that has changed. A recording keeps the tracks it began with: it cannot leave the microphone out
    /// from here on, and one that began without a microphone does not get one.
    pub fn use_microphone(&self, microphone: Microphone) -> Receiver<Result<()>> {
        let Some(track) = &self.microphone else {
            return refused("this recording has no track for the microphone");
        };
        let open: Opener = match (microphone, self.is_made_up) {
            (Microphone::Off, _) => return refused("a recording cannot leave the microphone out once it has begun"),
            (Microphone::Named(name), true) if name == GONE => Box::new(|_| bail!("this microphone is gone")),
            // The default once more is the made-up microphone that every made-up call begins with. One that is
            // named is another device.
            (Microphone::Default, true) => Box::new(|sink| Ok(made_up::open(sink, made_up::MICROPHONE))),
            (Microphone::Named(_), true) => Box::new(|sink| Ok(made_up::open(sink, made_up::OTHER_MICROPHONE))),
            (Microphone::Default, false) => Box::new(|sink| microphone::open(None, sink)),
            (Microphone::Named(name), false) => Box::new(move |sink| microphone::open(Some(&name), sink)),
        };
        track.go_on(open)
    }

    /// Goes on with the sound of another app, or of the whole computer, as the other side of the call. Like
    /// [`Recorder::use_microphone`]: at once, with the answer later, and the old source goes on if the new one
    /// cannot be opened.
    pub fn use_call(&self, source: CallSource) -> Receiver<Result<()>> {
        let Some(track) = &self.call else {
            return refused("this recording has no track for the sound of the call");
        };
        let open: Opener = match (&source, self.is_made_up) {
            (CallSource::App(id), true) if id == GONE => Box::new(|_| bail!("this app is gone")),
            (_, true) => Box::new(|sink| Ok(made_up::open(sink, made_up::OTHER_CALL))),
            (_, false) => Box::new(move |sink| system::open(&source, sink)),
        };
        track.go_on(open)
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

/// Another device for a track that is being recorded, and where to say whether it could be opened.
struct Change {
    open: Opener,
    answer: Sender<Result<()>>,
}

/// An answer that is there already: the change was not even tried.
fn refused(why: &'static str) -> Receiver<Result<()>> {
    let (answer, answered) = mpsc::channel();
    let _ = answer.send(Err(anyhow::anyhow!(why)));
    answered
}

struct Track {
    shared: Arc<Shared>,
    begin: Sender<Instant>,
    stop: Sender<Duration>,
    change: Sender<Change>,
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
        let (change, changes) = mpsc::channel();
        let (ready, is_ready) = mpsc::channel();
        let path = path.to_owned();
        let thread = std::thread::Builder::new().name("recording".into()).spawn({
            let shared = shared.clone();
            // The stream is opened, used and closed on this one thread: on Windows it is tied to it.
            move || {
                run(&path, open, &shared, listener, &ready, &begun, &stopped, &changes)
                    .inspect_err(|error| log::error!("{} is not recorded any more: {error:#}", path.display()))
            }
        })?;
        match is_ready.recv() {
            Ok(()) => Ok(Self { shared, begin, stop, change, thread: Some(thread) }),
            Err(_) => match Stopping(thread).wait() {
                Err(error) => Err(error),
                Ok(()) => bail!("the recording ended before it began"),
            },
        }
    }

    fn begin(&self, at: Instant) {
        let _ = self.begin.send(at);
    }

    /// Asks the thread of the track to go on with what `open` opens. The answer comes from that thread.
    fn go_on(&self, open: Opener) -> Receiver<Result<()>> {
        let (answer, answered) = mpsc::channel();
        match self.change.send(Change { open, answer }) {
            Ok(()) => answered,
            // The thread has ended: the disk is full, or the file cannot be written.
            Err(_) => refused("this track is not recorded any more"),
        }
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

#[expect(clippy::too_many_arguments, reason = "the one thread of a track, with every way to talk to it")]
fn run(
    path: &Path,
    mut open: Opener,
    shared: &Arc<Shared>,
    listener: Option<(Side, Listener)>,
    ready: &Sender<()>,
    begun: &mpsc::Receiver<Instant>,
    stopped: &mpsc::Receiver<Duration>,
    changes: &mpsc::Receiver<Change>,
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

        // The user has chosen another microphone, or another source for the sound of the call. The stream that
        // runs is kept until the new one is open, so nothing is lost if it cannot be opened.
        if let Ok(change) = changes.try_recv() {
            let (sink, fresh) = channel(shared.clone());
            let answer = match (change.open)(sink) {
                Ok(opened) => {
                    // What the old stream has delivered while the new one was being opened belongs to the file.
                    writer.drain(&mut samples, started.elapsed())?;
                    log::info!("{} goes on with another device at {} Hz", path.display(), opened.rate);
                    writer.set_input_rate(opened.rate);
                    writer.last_data = Instant::now();
                    (samples, current, open) = (fresh, Some(opened), change.open);
                    // Whatever the old stream said about itself while it was closed is of no use any more.
                    shared.failed.store(false, Ordering::Relaxed);
                    Ok(())
                }
                Err(error) => {
                    log::warn!("{} stays with its device, the new one cannot be opened: {error:#}", path.display());
                    Err(error)
                }
            };
            let _ = change.answer.send(answer);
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
    use crate::made_up::Voice;

    /// A tone without an end, like a sound card that always has something to play.
    fn tone(sink: Sink, rate: u32, dies_after: Option<Duration>) -> Opened {
        made_up::open(sink, Voice { rate, pitch: 440.0, waits: 0.0, pauses: false, dies_after })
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

    /// A device that does what the test tells it, while a call is being recorded.
    #[derive(Clone, Default)]
    struct Device {
        /// Sends nothing at all, like a headset that has lost its connection without a word.
        dead: Arc<AtomicBool>,
        /// Sends zeros instead of a tone.
        quiet: Arc<AtomicBool>,
        /// Says that nothing is to be expected, like the sound of an app that plays nothing.
        idle: Arc<AtomicBool>,
        /// Cannot follow its app any more, once.
        lost_its_app: Arc<AtomicBool>,
        /// How often it has been opened.
        opened: Arc<AtomicUsize>,
        /// Batches of zeros that have been handed over.
        quiet_batches: Arc<AtomicUsize>,
    }

    struct Plugged {
        device: Device,
        going: Arc<AtomicBool>,
    }

    impl Stream for Plugged {
        fn refresh(&mut self) -> Result<()> {
            if self.device.lost_its_app.swap(false, Ordering::Relaxed) {
                bail!("the app has quit");
            }
            Ok(())
        }

        fn expects_data(&self) -> bool {
            !self.device.idle.load(Ordering::Relaxed)
        }
    }

    impl Drop for Plugged {
        fn drop(&mut self) {
            self.going.store(false, Ordering::Relaxed);
        }
    }

    impl Device {
        const RATE: u32 = 48_000;

        fn opener(&self) -> Opener {
            let device = self.clone();
            Box::new(move |mut sink| {
                device.opened.fetch_add(1, Ordering::Relaxed);
                let going = Arc::new(AtomicBool::new(true));
                std::thread::spawn({
                    let (device, going) = (device.clone(), going.clone());
                    move || {
                        while going.load(Ordering::Relaxed) {
                            std::thread::sleep(Duration::from_millis(10));
                            if device.dead.load(Ordering::Relaxed) {
                                continue;
                            }
                            let is_quiet = device.quiet.load(Ordering::Relaxed);
                            let level = if is_quiet { 0.0 } else { 0.5 };
                            sink.push((0..480).map(|index| level * (index as f32 * 0.06).sin()), 1);
                            if is_quiet {
                                device.quiet_batches.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                });
                Ok(Opened { stream: Box::new(Plugged { device: device.clone(), going }), rate: Self::RATE })
            })
        }
    }

    /// Waits for something that another thread will do, but not forever.
    fn wait_until(what: &str, limit: Duration, happened: impl Fn() -> bool) {
        let start = Instant::now();
        while !happened() {
            assert!(start.elapsed() < limit, "{what} did not happen in {limit:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn loud(samples: &[i16]) -> bool {
        samples.iter().any(|sample| sample.unsigned_abs() > 10_000)
    }

    #[test]
    fn what_was_heard_before_the_common_start_is_in_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mic.wav");
        let device = Device::default();
        let track = Track::open(&path, device.opener(), None).unwrap();
        // The user reads the system's question about the other track, and something is said meanwhile.
        std::thread::sleep(Duration::from_millis(200));
        device.quiet.store(true, Ordering::Relaxed);
        wait_until("silence", Duration::from_secs(10), || device.quiet_batches.load(Ordering::Relaxed) >= 3);
        assert!(!path.exists(), "nothing is written before both tracks are ready");
        let started = Instant::now();
        track.begin(started);
        wait_until("recording", Duration::from_secs(10), || track.status().received > 4800);
        assert!(!track.status().heard);
        track.stop(started.elapsed()).wait().unwrap();
        let (_, samples) = read(&path);
        assert!(samples.iter().all(|sample| *sample == 0), "the words before the start are gone");
    }

    #[test]
    fn a_track_whose_partner_could_not_start_leaves_no_file_behind() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("system.wav");
        let mut track = Track::open(&path, Device::default().opener(), None).unwrap();
        let thread = track.thread.take().unwrap();
        // The microphone is not allowed: the recorder gives up, and this track is never told to begin.
        drop(track);
        wait_until("the end of the track", Duration::from_secs(10), || thread.is_finished());
        thread.join().unwrap().unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn a_recording_of_a_moment_is_a_whole_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mic.wav");
        let track = Track::open(&path, Device::default().opener(), None).unwrap();
        let started = Instant::now();
        track.begin(started);
        // Start and stop in the same breath.
        track.stop(started.elapsed()).wait().unwrap();
        let (spec, samples) = read(&path);
        assert_eq!((spec.sample_rate, spec.channels, spec.bits_per_sample), (48_000, 1, 16));
        assert!(samples.len() < 48_000 / 4, "{} samples", samples.len());
    }

    #[test]
    fn a_recorder_that_is_dropped_still_finishes_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mic.wav");
        let mut track = Track::open(&path, Device::default().opener(), None).unwrap();
        let started = Instant::now();
        track.begin(started);
        wait_until("sound", Duration::from_secs(10), || track.status().heard);
        std::thread::sleep(Duration::from_millis(300));
        let thread = track.thread.take().unwrap();
        // The window is closed in the middle of a call.
        drop(track);
        wait_until("the end of the track", Duration::from_secs(10), || thread.is_finished());
        thread.join().unwrap().unwrap();
        let length = started.elapsed().as_secs_f64();
        let (_, samples) = read(&path);
        let seconds = samples.len() as f64 / 48_000.0;
        assert!(seconds > 0.3 && seconds < length + 0.13, "{seconds} s of {length} s");
        assert!(loud(&samples));
    }

    #[test]
    fn one_side_that_cannot_be_written_does_not_cost_the_other_side() {
        let dir = tempfile::tempdir().unwrap();
        let listened = Arc::new(AtomicUsize::new(0));
        let listener: Listener = Arc::new({
            let listened = listened.clone();
            move |heard: Heard| {
                listened.fetch_add(heard.samples.len(), Ordering::Relaxed);
            }
        });
        let microphone = dir.path().join("mic.wav");
        let open = |path: &Path, side| Track::open(path, Device::default().opener(), Some((side, listener.clone())));
        let mut recorder = Recorder {
            started: Instant::now(),
            microphone: Some(open(&microphone, Side::Microphone).unwrap()),
            // Its folder has disappeared, as when a disk is pulled out.
            call: Some(open(&dir.path().join("gone").join("system.wav"), Side::Call).unwrap()),
            is_made_up: false,
        };
        recorder.started = Instant::now();
        for track in recorder.microphone.iter().chain(&recorder.call) {
            track.begin(recorder.started);
        }
        wait_until("the bad news", Duration::from_secs(10), || recorder.call().unwrap().lost);
        wait_until("sound", Duration::from_secs(10), || recorder.microphone().unwrap().received > 24_000);
        let microphone_status = recorder.microphone().unwrap();
        assert!(!microphone_status.lost && microphone_status.heard && microphone_status.level > 0.3);
        assert!(recorder.elapsed() >= Duration::from_millis(400));

        recorder.stop().expect_err("the user has to know that a side is missing");
        let (_, samples) = read(&microphone);
        assert!(samples.len() > 24_000 && loud(&samples), "my side is whole");
        assert!(listened.load(Ordering::Relaxed) > 24_000, "and the live text has heard it");
    }

    /// A headset that is switched off often says nothing about it: its samples just stop coming. An app that plays
    /// nothing looks the same on Windows, and there it is normal.
    #[test]
    fn a_device_that_falls_silent_without_a_word_is_opened_again_and_a_quiet_app_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (headset, app) = (Device::default(), Device::default());
        app.idle.store(true, Ordering::Relaxed);
        let (mic, system) = (dir.path().join("mic.wav"), dir.path().join("system.wav"));
        let microphone = Track::open(&mic, headset.opener(), None).unwrap();
        let call = Track::open(&system, app.opener(), None).unwrap();
        let started = Instant::now();
        microphone.begin(started);
        call.begin(started);
        wait_until("sound", Duration::from_secs(10), || microphone.status().heard && call.status().heard);
        std::thread::sleep(Duration::from_millis(300));
        let died = started.elapsed().as_secs_f64();
        headset.dead.store(true, Ordering::Relaxed);
        app.dead.store(true, Ordering::Relaxed);
        // The patience with a stream is three seconds.
        wait_until("a new stream", Duration::from_secs(30), || headset.opened.load(Ordering::Relaxed) >= 2);
        assert!(started.elapsed().as_secs_f64() - died > 2.9, "not at the first hiccup");
        headset.dead.store(false, Ordering::Relaxed);
        let back = started.elapsed().as_secs_f64();
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(app.opened.load(Ordering::Relaxed), 1, "an app that is quiet is not a broken stream");
        assert!(!microphone.status().lost && !call.status().lost);

        let end = started.elapsed();
        let stopping = [microphone.stop(end), call.stop(end)];
        stopping.into_iter().for_each(|track| track.wait().unwrap());
        let seconds = |from: f64, to: f64| (from * 48_000.0) as usize..(to * 48_000.0) as usize;
        for path in [&mic, &system] {
            let (_, samples) = read(path);
            assert!((samples.len() as f64 / 48_000.0 - end.as_secs_f64()).abs() < 0.13, "as long as the call");
            assert!(loud(&samples[seconds(0.1, died - 0.1)]), "sound before the break");
            assert!(!loud(&samples[seconds(died + 0.3, back - 0.3)]), "silence during the break");
        }
        let (_, samples) = read(&mic);
        assert!(loud(&samples[seconds(back + 0.2, end.as_secs_f64())]), "and the headset is heard again");
    }

    #[test]
    fn a_stream_that_cannot_follow_its_app_is_replaced_by_a_new_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("system.wav");
        let browser = Device::default();
        let track = Track::open(&path, browser.opener(), None).unwrap();
        let started = Instant::now();
        track.begin(started);
        wait_until("sound", Duration::from_secs(10), || track.status().heard);
        browser.lost_its_app.store(true, Ordering::Relaxed);
        wait_until("a new stream", Duration::from_secs(20), || browser.opened.load(Ordering::Relaxed) == 2);
        let received = track.status().received;
        wait_until("sound again", Duration::from_secs(10), || track.status().received > received + 4800);
        assert!(!track.status().lost);
        let end = started.elapsed();
        track.stop(end).wait().unwrap();
        let (_, samples) = read(&path);
        assert!((samples.len() as f64 / 48_000.0 - end.as_secs_f64()).abs() < 0.13);
    }

    #[test]
    fn a_driver_that_crashes_is_an_error_and_not_the_end_of_echo() {
        let dir = tempfile::tempdir().unwrap();
        let open: Opener = Box::new(|_| panic!("the driver of this sound card is broken"));
        let error = Track::open(&dir.path().join("mic.wav"), open, None).err().unwrap();
        assert_eq!(error.to_string(), "the recording thread crashed");
        assert!(!dir.path().join("mic.wav").exists());
    }

    #[test]
    fn without_a_microphone_and_without_a_call_there_is_nothing_to_record() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config { dir: dir.path().to_owned(), call: None, microphone: Microphone::Off, listener: None };
        for start in [Recorder::start, Recorder::start_made_up] {
            let error = start(config.clone()).err().unwrap();
            assert_eq!(error.to_string(), "there is nothing to record");
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    /// A tone of this pitch without an end, from a device with this rate.
    fn voice(sink: Sink, rate: u32, pitch: f64) -> Opened {
        made_up::open(sink, Voice { rate, pitch, waits: 0.0, pauses: false, dies_after: None })
    }

    /// How often in a second the sound goes up through zero between two moments of a file: the pitch of a tone.
    fn pitch(samples: &[i16], rate: u32, from: f64, to: f64) -> f64 {
        let part = &samples[(from * f64::from(rate)) as usize..(to * f64::from(rate)) as usize];
        part.windows(2).filter(|pair| pair[0] < 0 && pair[1] >= 0).count() as f64 / (to - from)
    }

    /// The longest stretch without sound between two moments of a file, in seconds.
    fn longest_silence(samples: &[i16], rate: u32, from: f64, to: f64) -> f64 {
        let part = &samples[(from * f64::from(rate)) as usize..(to * f64::from(rate)) as usize];
        let (mut longest, mut run) = (0, 0);
        for sample in part {
            run = if sample.unsigned_abs() < 200 { run + 1 } else { 0 };
            longest = longest.max(run);
        }
        f64::from(longest) / f64::from(rate)
    }

    fn answer_of(change: Receiver<Result<()>>) -> Result<()> {
        change.recv_timeout(Duration::from_secs(10)).expect("the track answers")
    }

    #[test]
    fn a_recording_goes_on_with_another_device_and_its_file_has_no_hole_but_the_moment_of_the_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mic.wav");
        // The microphone of the laptop, at 48 kHz.
        let track = Track::open(&path, Box::new(|sink| Ok(voice(sink, 48_000, 440.0))), None).unwrap();
        let started = Instant::now();
        track.begin(started);
        std::thread::sleep(Duration::from_millis(1200));
        // A headset at 16 kHz. Its tone is an octave higher, so the file shows which of the two is heard.
        let asked = started.elapsed().as_secs_f64();
        answer_of(track.go_on(Box::new(|sink| Ok(voice(sink, 16_000, 880.0))))).unwrap();
        let answered = started.elapsed().as_secs_f64();
        std::thread::sleep(Duration::from_millis(1200));
        assert!(!track.status().lost && track.status().level > 0.4);
        let end = started.elapsed();
        track.stop(end).wait().unwrap();

        let (spec, samples) = read(&path);
        let length = end.as_secs_f64();
        assert_eq!(spec.sample_rate, 48_000, "the file keeps the rate it started with");
        assert!((samples.len() as f64 / 48_000.0 - length).abs() < 0.13);
        let before = pitch(&samples, 48_000, 0.3, asked - 0.2);
        let after = pitch(&samples, 48_000, answered + 0.4, length - 0.3);
        assert!((before - 440.0).abs() < 15.0 && (after - 880.0).abs() < 30.0, "{before} Hz, then {after} Hz");
        // The old device is heard until the new one is open, so the hole is as long as the change itself.
        let hole = longest_silence(&samples, 48_000, 0.2, length - 0.3);
        assert!(hole < 0.3, "{hole} seconds without sound");
    }

    #[test]
    fn a_device_that_cannot_be_opened_leaves_the_recording_with_the_one_it_has_and_the_caller_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("system.wav");
        let track = Track::open(&path, Box::new(|sink| Ok(voice(sink, 48_000, 440.0))), None).unwrap();
        let started = Instant::now();
        track.begin(started);
        std::thread::sleep(Duration::from_millis(700));
        let error = answer_of(track.go_on(Box::new(|_| bail!("the app has quit")))).unwrap_err();
        assert_eq!(error.to_string(), "the app has quit");
        std::thread::sleep(Duration::from_millis(900));
        assert!(!track.status().lost && track.status().level > 0.4, "the recording comes first");
        let end = started.elapsed();
        track.stop(end).wait().unwrap();

        let (_, samples) = read(&path);
        let length = end.as_secs_f64();
        assert!((samples.len() as f64 / 48_000.0 - length).abs() < 0.13);
        let tone = pitch(&samples, 48_000, 0.3, length - 0.3);
        assert!((tone - 440.0).abs() < 15.0, "the same device from the first second to the last: {tone} Hz");
        let hole = longest_silence(&samples, 48_000, 0.2, length - 0.3);
        assert!(hole < 0.2, "{hole} seconds without sound");
        // A track that has ended answers as well, instead of leaving the caller waiting.
        let open: Opener = Box::new(|sink| Ok(voice(sink, 48_000, 440.0)));
        let ended = Track::open(&dir.path().join("mic.wav"), open, None).unwrap();
        ended.begin(Instant::now());
        ended.stop.send(Duration::from_millis(10)).unwrap();
        let patient = Instant::now();
        while !ended.status().lost {
            assert!(patient.elapsed() < Duration::from_secs(10), "the track never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
        let error = answer_of(ended.go_on(Box::new(|sink| Ok(voice(sink, 16_000, 880.0))))).unwrap_err();
        assert_eq!(error.to_string(), "this track is not recorded any more");
    }

    /// What the tests of the window get: the same answers as from real devices, with made-up sound.
    #[test]
    fn a_made_up_recorder_goes_on_with_another_device_or_says_that_it_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let config = |folder: &str, microphone| {
            let dir = dir.path().join(folder);
            std::fs::create_dir(&dir).unwrap();
            Config { dir, call: Some(CallSource::System), microphone, listener: None }
        };
        let recorder = Recorder::start_made_up(config("both", Microphone::Default)).unwrap();
        answer_of(recorder.use_microphone(Microphone::Named("Headset".into()))).unwrap();
        answer_of(recorder.use_call(CallSource::App("meeting".into()))).unwrap();
        let gone = answer_of(recorder.use_microphone(Microphone::Named(GONE.into()))).unwrap_err();
        assert_eq!(gone.to_string(), "this microphone is gone");
        let gone = answer_of(recorder.use_call(CallSource::App(GONE.into()))).unwrap_err();
        assert_eq!(gone.to_string(), "this app is gone");
        // A recording keeps the tracks it began with.
        let left_out = answer_of(recorder.use_microphone(Microphone::Off)).unwrap_err();
        assert_eq!(left_out.to_string(), "a recording cannot leave the microphone out once it has begun");
        // The devices that it has gone on with speak without a pause, so both sides are loud at any moment.
        std::thread::sleep(Duration::from_millis(600));
        let (microphone, call) = (recorder.microphone().unwrap(), recorder.call().unwrap());
        assert!(!microphone.lost && !call.lost && microphone.level > 0.4 && call.level > 0.4);
        // "The default once more" is the made-up microphone that a call begins with.
        answer_of(recorder.use_microphone(Microphone::Default)).unwrap();
        assert!(!recorder.microphone().unwrap().lost);
        recorder.stop().unwrap();
        let (spec, _) = read(&dir.path().join("both").join("mic.wav"));
        assert_eq!(spec.sample_rate, 44_100, "the rate of the device it began with");

        let without = Recorder::start_made_up(config("call only", Microphone::Off)).unwrap();
        let none = answer_of(without.use_microphone(Microphone::Default)).unwrap_err();
        assert_eq!(none.to_string(), "this recording has no track for the microphone");
        without.stop().unwrap();
    }
}
