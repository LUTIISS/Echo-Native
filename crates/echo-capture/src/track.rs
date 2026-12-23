//! One track on disk: samples from a real-time thread end up in a WAV file at the right place in time.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::recorder::{Heard, Listener, Side};

/// The real-time end of a track. Never locks, allocates or blocks.
pub(crate) struct Sink {
    samples: rtrb::Producer<f32>,
    shared: Arc<Shared>,
}

/// What both ends of a track, and the interface, can see.
#[derive(Default)]
pub(crate) struct Shared {
    /// Samples lost because the disk could not keep up.
    lost: AtomicU64,
    /// The stream reported an error and has to be opened again.
    pub failed: AtomicBool,
    /// Loudness of the last moments, as the bits of an `f32` from 0 to 1.
    level: AtomicU32,
    /// Anything louder than digital silence has arrived.
    pub heard: AtomicBool,
    pub received: AtomicU64,
}

impl Shared {
    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    /// Throws away what has arrived so far.
    pub fn forget(&self, samples: &mut rtrb::Consumer<f32>) {
        if let Ok(chunk) = samples.read_chunk(samples.slots()) {
            chunk.commit_all();
        }
        self.lost.store(0, Ordering::Relaxed);
    }
}

/// Seconds of sound that fit between the real-time thread and the disk.
const BUFFER_SECONDS: usize = 4;

pub(crate) fn channel(shared: Arc<Shared>) -> (Sink, rtrb::Consumer<f32>) {
    let (samples, consumer) = rtrb::RingBuffer::new(48_000 * BUFFER_SECONDS);
    (Sink { samples, shared }, consumer)
}

impl Sink {
    /// Takes interleaved samples and keeps their average as one channel.
    pub fn push(&mut self, interleaved: impl ExactSizeIterator<Item = f32>, channels: usize) {
        let channels = channels.max(1);
        let frames = interleaved.len() / channels;
        let mut lost = frames as u64;
        let mut samples = interleaved;
        if let Ok(chunk) = self.samples.write_chunk_uninit(frames.min(self.samples.slots())) {
            let scale = 1.0 / channels as f32;
            let mono = std::iter::from_fn(|| {
                let first = samples.next()?;
                Some((1..channels).fold(first, |sum, _| sum + samples.next().unwrap_or(0.0)) * scale)
            });
            lost -= chunk.fill_from_iter(mono) as u64;
        }
        if lost > 0 {
            self.shared.lost.fetch_add(lost, Ordering::Relaxed);
        }
    }

    /// For an error callback that runs next to the data callback.
    pub fn failure(&self) -> Failure {
        Failure(self.shared.clone())
    }
}

/// Tells the track that its stream broke.
pub(crate) struct Failure(Arc<Shared>);

impl Failure {
    pub fn report(&self) {
        self.0.failed.store(true, Ordering::Relaxed);
    }
}

/// Keeps a track in step with the clock on the wall.
///
/// Two devices never run at exactly the same speed, streams start late, and some systems send nothing while an app is
/// quiet. Without corrections the two tracks of a long call would drift apart.
struct Timeline {
    rate: u32,
    written: u64,
}

/// What to do with a batch of samples so that it lands where it was heard.
#[derive(Debug, PartialEq)]
struct Placement {
    silence_before: u64,
    skip: u64,
}

impl Timeline {
    /// Data arrives in batches, so small differences are normal and are left alone.
    const TOLERANCE: Duration = Duration::from_millis(120);

    fn frames(&self, time: Duration) -> u64 {
        (time.as_secs_f64() * f64::from(self.rate)).round() as u64
    }

    fn place(&mut self, count: u64, now: Duration) -> Placement {
        let tolerance = self.frames(Self::TOLERANCE);
        let due = self.frames(now);
        let end = self.written + count;
        let placement = if end + tolerance < due {
            Placement { silence_before: due - end, skip: 0 }
        } else if end > due + tolerance {
            Placement { silence_before: 0, skip: (end - due).min(count) }
        } else {
            Placement { silence_before: 0, skip: 0 }
        };
        self.written += placement.silence_before + count - placement.skip;
        placement
    }
}

/// Changes the sample rate by drawing straight lines between samples. Used only when a device is swapped during a
/// call: the file keeps the rate it started with.
struct Resampler {
    step: f64,
    position: f64,
    last: f32,
}

impl Resampler {
    fn new(from: u32, to: u32) -> Self {
        Self { step: f64::from(from) / f64::from(to), position: 0.0, last: 0.0 }
    }

    fn run(&mut self, input: &[f32], output: &mut Vec<f32>) {
        output.clear();
        // `position` counts from the last sample of the previous batch.
        while self.position < input.len() as f64 {
            let index = self.position as usize;
            let before = if index == 0 { self.last } else { input[index - 1] };
            let share = (self.position - index as f64) as f32;
            output.push(before + (input[index] - before) * share);
            self.position += self.step;
        }
        self.position -= input.len() as f64;
        self.last = input.last().copied().unwrap_or(self.last);
    }
}

/// The disk end of a track.
pub(crate) struct TrackWriter {
    file: hound::WavWriter<std::io::BufWriter<std::fs::File>>,
    timeline: Timeline,
    resampler: Option<Resampler>,
    resampled: Vec<f32>,
    shared: Arc<Shared>,
    listener: Option<(Side, Listener)>,
    flushed: Instant,
    pub last_data: Instant,
}

/// Quieter than this is no sound at all: a muted app or a missing permission gives exact zeros.
const AUDIBLE: f32 = 0.0002;

impl TrackWriter {
    pub fn create(path: &Path, rate: u32, shared: Arc<Shared>, listener: Option<(Side, Listener)>) -> Result<Self> {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        Ok(Self {
            file: hound::WavWriter::create(path, spec)?,
            timeline: Timeline { rate, written: 0 },
            resampler: None,
            resampled: Vec::new(),
            shared,
            listener,
            flushed: Instant::now(),
            last_data: Instant::now(),
        })
    }

    /// The stream was opened again, maybe on another device.
    pub fn set_input_rate(&mut self, rate: u32) {
        self.resampler = (rate != self.timeline.rate).then(|| Resampler::new(rate, self.timeline.rate));
    }

    /// Moves everything that has arrived into the file. `now` is the time since the recording started.
    pub fn drain(&mut self, samples: &mut rtrb::Consumer<f32>, now: Duration) -> Result<()> {
        let available = samples.slots();
        if available > 0 {
            let chunk = samples.read_chunk(available)?;
            let batch: Vec<f32> = chunk.into_iter().collect();
            self.last_data = Instant::now();
            self.shared.received.fetch_add(batch.len() as u64, Ordering::Relaxed);
            self.write(&batch, now)?;
        } else {
            self.set_level(0.0);
        }
        // The header is brought up to date as well, so after a crash the file still opens.
        if self.flushed.elapsed() > Duration::from_secs(2) {
            self.file.flush()?;
            self.flushed = Instant::now();
        }
        Ok(())
    }

    fn write(&mut self, batch: &[f32], now: Duration) -> Result<()> {
        let mut resampled = std::mem::take(&mut self.resampled);
        let batch = match &mut self.resampler {
            Some(resampler) => {
                resampler.run(batch, &mut resampled);
                &resampled
            }
            None => batch,
        };
        let peak = batch.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
        self.set_level(peak);
        if peak > AUDIBLE {
            self.shared.heard.store(true, Ordering::Relaxed);
        }
        let written = self.timeline.written;
        let placement = self.timeline.place(batch.len() as u64, now);
        for _ in 0..placement.silence_before {
            self.file.write_sample(0i16)?;
        }
        let batch = &batch[placement.skip as usize..];
        for sample in batch {
            self.file.write_sample((sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16)?;
        }
        if let Some((side, listener)) = &self.listener
            && !batch.is_empty()
        {
            let rate = self.timeline.rate;
            let start = (written + placement.silence_before) as f64 / f64::from(rate);
            listener(Heard { side: *side, samples: batch, rate, start });
        }
        self.resampled = resampled;
        Ok(())
    }

    /// Jumps up at once and falls slowly, like the needle of a meter.
    fn set_level(&self, peak: f32) {
        let level = peak.min(1.0).max(self.shared.level() * 0.75);
        self.shared.level.store(level.to_bits(), Ordering::Relaxed);
    }

    /// Ends the file at `now`, so that all tracks of a call are equally long.
    pub fn finish(mut self, now: Duration) -> Result<()> {
        for _ in self.timeline.written..self.timeline.frames(now) {
            self.file.write_sample(0i16)?;
        }
        let lost = self.shared.lost.load(Ordering::Relaxed);
        if lost > 0 {
            log::warn!("{lost} samples were lost: the disk was too slow");
        }
        self.file.finalize()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn a_late_start_and_a_quiet_app_leave_silence_in_the_right_place() {
        let mut timeline = Timeline { rate: RATE, written: 0 };
        // The first 100 ms of sound arrive half a second after the start.
        assert_eq!(timeline.place(4800, ms(500)), Placement { silence_before: 19_200, skip: 0 });
        assert_eq!(timeline.place(4800, ms(600)), Placement { silence_before: 0, skip: 0 });
        // Nothing for ten seconds, then sound again.
        assert_eq!(timeline.place(4800, ms(10_700)), Placement { silence_before: 480_000, skip: 0 });
        assert_eq!(timeline.written, u64::from(RATE) * 10_700 / 1000);
    }

    #[test]
    fn uneven_batches_do_not_change_the_sound() {
        let mut timeline = Timeline { rate: RATE, written: 0 };
        let mut now = 0;
        for (length, late) in [(100, 0), (20, 60), (180, 10), (50, 90), (50, 40)] {
            now += length;
            let placement = timeline.place(length * 48, ms(now + late));
            assert_eq!(placement, Placement { silence_before: 0, skip: 0 });
        }
    }

    #[test]
    fn a_fast_or_slow_clock_stays_close_for_an_hour() {
        for error in [-0.0003, 0.0003] {
            let mut timeline = Timeline { rate: RATE, written: 0 };
            for step in 1..=36_000u64 {
                timeline.place((4800.0 * (1.0 + error)) as u64, ms(step * 100));
            }
            let drift = timeline.written as f64 / f64::from(RATE) - 3600.0;
            assert!(drift.abs() < 0.13, "drifted by {drift} s");
        }
    }

    #[test]
    fn resampling_keeps_length_and_pitch() {
        let mut resampler = Resampler::new(24_000, 48_000);
        let tone = |i: usize| (i as f32 * 440.0 * std::f32::consts::TAU / 24_000.0).sin();
        let input: Vec<f32> = (0..24_000).map(tone).collect();
        let (mut output, mut part) = (Vec::new(), Vec::new());
        // Batches of odd sizes, as a device would send them.
        for batch in input.chunks(479) {
            resampler.run(batch, &mut part);
            output.extend_from_slice(&part);
        }
        assert!(output.len().abs_diff(48_000) <= 2);
        let crossings = output.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        assert!(crossings.abs_diff(440) <= 1, "{crossings} Hz");
    }

    #[test]
    fn stereo_becomes_mono_and_an_overflow_is_counted() {
        let shared = Arc::new(Shared::default());
        let (mut sink, mut samples) = channel(shared.clone());
        sink.push([1.0, 0.0, 0.5, 0.5].into_iter(), 2);
        assert_eq!(samples.read_chunk(2).unwrap().into_iter().collect::<Vec<_>>(), [0.5, 0.5]);
        let too_much = 48_000 * BUFFER_SECONDS + 10;
        sink.push(vec![0.1; too_much].into_iter(), 1);
        assert_eq!(shared.lost.load(Ordering::Relaxed), 10);
    }
}
