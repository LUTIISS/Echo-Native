//! Plays any media file: ffmpeg decodes, the sound card keeps the time.
//!
//! Nothing here waits. Waking up the speakers can take seconds, so they are opened on another thread, and the
//! interface asks for news once per frame through [`Player::update`]. Seeking only swaps the decoder, which works for
//! every format ffmpeg knows.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use cpal::traits::{DeviceTrait as _, HostTrait as _, StreamTrait as _};
use echo_core::tools::command;

pub const SPEEDS: [f32; 6] = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0];

pub struct Player {
    ffmpeg: PathBuf,
    path: PathBuf,
    duration: f64,
    speed: f32,
    volume: f32,
    muted: bool,
    playing: bool,
    /// Where the decoder started, in seconds of media.
    origin: f64,
    speakers: Speakers,
    decoder: Option<Decoder>,
}

enum Speakers {
    Closed,
    Opening(Receiver<Result<Output>>),
    Open(Output),
}

struct Output {
    _stream: cpal::Stream,
    rate: u32,
    shared: Arc<Shared>,
}

/// What the sound card's real-time thread and the rest of the player have in common.
#[derive(Default)]
struct Shared {
    /// The real-time thread never waits for this lock. It plays a moment of silence instead.
    source: Mutex<Option<SoundQueue>>,
    playing: AtomicBool,
    /// From 0 to 1, as the bits of an `f32`.
    gain: AtomicU32,
    /// Frames played since the last seek.
    played: AtomicU64,
    /// The last sample of the file has been played.
    finished: AtomicBool,
    /// The device is gone.
    broken: AtomicBool,
}

struct SoundQueue {
    samples: rtrb::Consumer<f32>,
    /// The decoder has nothing more to send.
    ended: Arc<AtomicBool>,
}

impl Player {
    pub fn new(ffmpeg: &Path, path: &Path, duration: f64) -> Self {
        Self {
            ffmpeg: ffmpeg.to_owned(),
            path: path.to_owned(),
            duration,
            speed: 1.0,
            volume: 1.0,
            muted: false,
            playing: false,
            origin: 0.0,
            speakers: Speakers::Closed,
            decoder: None,
        }
    }

    /// A player in the middle of a recording that says it is playing, and waits for its speakers for ever: no device
    /// and no program is opened. For tests of the screen around it.
    #[doc(hidden)]
    pub fn made_up(duration: f64, position: f64) -> Self {
        let (speakers, opening) = mpsc::channel();
        // Nobody ever sends, and nobody hangs up: that is what keeps the player waiting.
        std::mem::forget(speakers);
        let nowhere = Path::new("");
        Self {
            playing: true,
            origin: position,
            speakers: Speakers::Opening(opening),
            ..Self::new(nowhere, nowhere, duration)
        }
    }

    /// Call once per frame. Notices that the speakers are ready, that they are gone, or that the file has ended.
    pub fn update(&mut self) -> Result<()> {
        match &self.speakers {
            Speakers::Closed => {}
            Speakers::Opening(opened) => match opened.try_recv() {
                Err(TryRecvError::Empty) => {}
                Ok(Ok(output)) => {
                    self.speakers = Speakers::Open(output);
                    self.apply_volume();
                    if self.playing {
                        self.start()?;
                    }
                }
                failed => {
                    (self.speakers, self.playing) = (Speakers::Closed, false);
                    return Err(match failed {
                        Ok(Err(error)) => error,
                        _ => anyhow!("the speakers did not open"),
                    });
                }
            },
            Speakers::Open(output) => {
                if output.shared.broken.load(Ordering::Relaxed) {
                    // Headphones were unplugged. Go on from the same place on whatever is there now.
                    let playing = self.playing;
                    self.origin = self.position();
                    (self.speakers, self.decoder) = (Speakers::Closed, None);
                    if playing {
                        self.play()?;
                    }
                } else if output.shared.finished.load(Ordering::Relaxed) {
                    self.playing = false;
                }
            }
        }
        Ok(())
    }

    pub fn duration(&self) -> f64 {
        self.duration
    }

    /// The length may be found out while the sound is already playing.
    pub fn set_duration(&mut self, seconds: f64) {
        self.duration = seconds;
    }

    /// Seconds from the start of the media.
    pub fn position(&self) -> f64 {
        let played = match (&self.speakers, &self.decoder) {
            (Speakers::Open(output), Some(_)) => {
                output.shared.played.load(Ordering::Relaxed) as f64 / f64::from(output.rate) * f64::from(self.speed)
            }
            _ => 0.0,
        };
        (self.origin + played).min(self.duration)
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    pub fn play(&mut self) -> Result<()> {
        // At the end, playing means playing again.
        if self.position() >= self.duration - 0.5 {
            self.origin = 0.0;
            self.decoder = None;
        }
        self.playing = true;
        match &self.speakers {
            Speakers::Closed => {
                let (sender, receiver) = mpsc::channel();
                std::thread::spawn(move || drop(sender.send(Output::open())));
                self.speakers = Speakers::Opening(receiver);
                Ok(())
            }
            Speakers::Opening(_) => Ok(()),
            Speakers::Open(_) if self.decoder.is_none() => self.start(),
            Speakers::Open(output) => {
                output.shared.playing.store(true, Ordering::Relaxed);
                Ok(())
            }
        }
    }

    pub fn pause(&mut self) {
        self.playing = false;
        if let Speakers::Open(output) = &self.speakers {
            output.shared.playing.store(false, Ordering::Relaxed);
        }
    }

    pub fn toggle(&mut self) -> Result<()> {
        if self.playing {
            self.pause();
            Ok(())
        } else {
            self.play()
        }
    }

    pub fn seek(&mut self, seconds: f64) -> Result<()> {
        self.origin = seconds.clamp(0.0, self.duration);
        self.decoder = None;
        if let Speakers::Open(output) = &self.speakers {
            output.shared.replace(None);
        }
        if self.playing && matches!(self.speakers, Speakers::Open(_)) { self.start() } else { Ok(()) }
    }

    /// Starts a decoder at `origin` and connects it to the open speakers.
    fn start(&mut self) -> Result<()> {
        let Speakers::Open(output) = &self.speakers else { return Ok(()) };
        let (decoder, queue) = Decoder::start(&self.ffmpeg, &self.path, self.origin, self.speed, output.rate)?;
        output.shared.replace(Some(queue));
        output.shared.playing.store(true, Ordering::Relaxed);
        self.decoder = Some(decoder);
        Ok(())
    }

    pub fn speed(&self) -> f32 {
        self.speed
    }

    pub fn set_speed(&mut self, speed: f32) -> Result<()> {
        let position = self.position();
        self.speed = speed;
        self.seek(position)
    }

    pub fn volume(&self) -> f32 {
        if self.muted { 0.0 } else { self.volume }
    }

    pub fn is_muted(&self) -> bool {
        self.muted || self.volume == 0.0
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume;
        self.muted = false;
        self.apply_volume();
    }

    pub fn toggle_mute(&mut self) {
        if self.is_muted() {
            self.muted = false;
            if self.volume == 0.0 {
                self.volume = 1.0;
            }
        } else {
            self.muted = true;
        }
        self.apply_volume();
    }

    fn apply_volume(&self) {
        if let Speakers::Open(output) = &self.speakers {
            output.shared.gain.store(self.volume().to_bits(), Ordering::Relaxed);
        }
    }
}

impl Shared {
    /// Swaps the sound and starts counting from zero. The lock makes sure that no old frame is counted as new.
    fn replace(&self, queue: Option<SoundQueue>) {
        let mut source = self.source.lock().unwrap_or_else(PoisonError::into_inner);
        *source = queue;
        self.played.store(0, Ordering::Relaxed);
        self.finished.store(false, Ordering::Relaxed);
    }

    /// Runs on the real-time thread of the sound card.
    fn fill(&self, output: &mut [f32], channels: usize) {
        output.fill(0.0);
        if !self.playing.load(Ordering::Relaxed) {
            return;
        }
        let Ok(mut source) = self.source.try_lock() else { return };
        let Some(queue) = &mut *source else { return };
        // Read before the samples: once it is set, an empty queue really is the end.
        let ended = queue.ended.load(Ordering::Acquire);
        let gain = f32::from_bits(self.gain.load(Ordering::Relaxed));
        let mut frames = 0;
        for frame in output.chunks_mut(channels) {
            let (Ok(left), Ok(right)) = (queue.samples.pop(), queue.samples.pop()) else {
                if ended {
                    self.finished.store(true, Ordering::Relaxed);
                }
                break;
            };
            frames += 1;
            if let [mono] = frame {
                *mono = (left + right) / 2.0 * gain;
            } else {
                // More than two speakers: the front pair is enough for speech.
                frame[0] = left * gain;
                frame[1] = right * gain;
            }
        }
        self.played.fetch_add(frames, Ordering::Relaxed);
    }
}

impl Output {
    fn open() -> Result<Self> {
        let device = cpal::default_host().default_output_device().context("no speakers are connected")?;
        let config = device.default_output_config()?;
        let (rate, channels) = (config.sample_rate(), usize::from(config.channels()));
        let shared = Arc::new(Shared::default());
        let (filled, broken) = (shared.clone(), shared.clone());
        let stream = device.build_output_stream(
            cpal::StreamConfig {
                channels: config.channels(),
                sample_rate: rate,
                buffer_size: cpal::BufferSize::Default,
            },
            move |output: &mut [f32], _: &cpal::OutputCallbackInfo| filled.fill(output, channels),
            move |error| {
                log::warn!("speakers: {error}");
                broken.broken.store(true, Ordering::Relaxed);
            },
            None,
        )?;
        stream.play()?;
        Ok(Self { _stream: stream, rate, shared })
    }
}

/// A running ffmpeg. Dropping it stops the program.
struct Decoder(Child);

impl Drop for Decoder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Decoder {
    fn start(ffmpeg: &Path, path: &Path, from: f64, speed: f32, rate: u32) -> Result<(Self, SoundQueue)> {
        let mut run = command(ffmpeg);
        run.args(["-v", "error", "-nostdin", "-ss", &format!("{from:.3}"), "-i"]).arg(path);
        run.args(["-vn", "-ac", "2", "-ar", &rate.to_string()]);
        if speed != 1.0 {
            // Changes the tempo and keeps the pitch, so voices still sound like people.
            run.args(["-af", &format!("atempo={speed}")]);
        }
        run.args(["-f", "f32le", "pipe:1"]);
        let mut child = run.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let pipe = child.stdout.take().context("ffmpeg has no output")?;
        let decoder = Self(child);
        // Half a second of stereo.
        let (producer, samples) = rtrb::RingBuffer::new(rate as usize);
        let ended = Arc::new(AtomicBool::new(false));
        let end = ended.clone();
        std::thread::Builder::new().name("decoder".into()).spawn(move || pump(pipe, producer, &end))?;
        Ok((decoder, SoundQueue { samples, ended }))
    }
}

/// Moves samples from ffmpeg to the queue until the file ends or nobody listens any more.
fn pump(mut pipe: ChildStdout, mut queue: rtrb::Producer<f32>, ended: &AtomicBool) {
    let mut bytes = [0u8; 16 * 1024];
    let mut filled = 0;
    while let Ok(count @ 1..) = pipe.read(&mut bytes[filled..]) {
        filled += count;
        let (samples, _) = bytes[..filled].as_chunks::<4>();
        for sample in samples {
            while queue.is_full() {
                if queue.is_abandoned() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = queue.push(f32::from_le_bytes(*sample));
        }
        let used = filled / 4 * 4;
        bytes.copy_within(used..filled, 0);
        filled -= used;
    }
    ended.store(true, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    /// Lets time pass the way a window does, frame by frame.
    fn wait(player: &mut Player, seconds: f32) -> f64 {
        let end = Instant::now() + Duration::from_secs_f32(seconds);
        while Instant::now() < end {
            player.update().unwrap();
            std::thread::sleep(Duration::from_millis(5));
        }
        player.position()
    }

    fn quickly(what: &str, action: impl FnOnce()) {
        let start = Instant::now();
        action();
        println!("{what}: {:?}", start.elapsed());
        assert!(start.elapsed() < Duration::from_millis(50), "{what} must not freeze the window");
    }

    /// Needs ffmpeg and speakers, so it runs only when asked for: `cargo test -p echo -- --ignored`.
    /// The file is silent.
    #[test]
    #[ignore = "needs ffmpeg and a sound device"]
    fn time_follows_the_sound_card() {
        let ffmpeg = echo_core::tools::Tools::find().ffmpeg.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("silence.m4a");
        let made = command(&ffmpeg)
            .args(["-v", "error", "-f", "lavfi", "-i", "anullsrc=r=44100:cl=stereo", "-t", "20"])
            .arg(&path)
            .status();
        assert!(made.unwrap().success());
        let mut player = Player::new(&ffmpeg, &path, 20.0);

        quickly("play", || player.play().unwrap());
        let start = Instant::now();
        while player.position() == 0.0 {
            wait(&mut player, 0.01);
            assert!(start.elapsed() < Duration::from_secs(15), "the speakers never opened");
        }
        println!("speakers opened after {:?}", start.elapsed());
        let before = player.position();
        let passed = wait(&mut player, 1.0) - before;
        assert!((0.8..=1.2).contains(&passed), "{passed} s in one second");

        quickly("seek", || player.seek(10.0).unwrap());
        let position = wait(&mut player, 1.0);
        assert!((10.6..=11.1).contains(&position), "{position} s after a seek to 10");

        quickly("pause", || player.pause());
        let paused = player.position();
        assert_eq!(wait(&mut player, 0.3), paused);

        player.play().unwrap();
        quickly("speed", || player.set_speed(2.0).unwrap());
        let passed = wait(&mut player, 1.0) - paused;
        assert!((1.4..=2.2).contains(&passed), "{passed} s of media in one second at double speed");

        player.seek(19.0).unwrap();
        wait(&mut player, 1.5);
        assert!(!player.is_playing(), "stops at the end");
        player.play().unwrap();
        let position = wait(&mut player, 0.5);
        assert!(player.is_playing() && position < 1.5, "starts from the beginning again, not from {position}");
    }
}
