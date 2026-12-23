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
    use crate::recorder::Heard;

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

    #[test]
    fn any_number_of_channels_becomes_one() {
        let shared = Arc::new(Shared::default());
        let (mut sink, mut samples) = channel(shared.clone());
        let heard = |samples: &mut rtrb::Consumer<f32>| -> Vec<f32> {
            samples.read_chunk(samples.slots()).unwrap().into_iter().collect()
        };
        // A sound card for surround sound, and a conference microphone with three capsules.
        sink.push([0.6; 12].into_iter(), 6);
        sink.push([0.3, 0.6, 0.9, -0.3, -0.6, -0.9].into_iter(), 3);
        let mono = heard(&mut samples);
        assert_eq!(mono.len(), 4);
        for (sample, expected) in mono.iter().zip([0.6, 0.6, 0.6, -0.6]) {
            assert!((sample - expected).abs() < 1e-6, "{mono:?}");
        }
        // A device that claims to have no channels at all has one.
        sink.push([0.25, 0.5].into_iter(), 0);
        assert_eq!(heard(&mut samples), [0.25, 0.5]);
        // Half a frame at the end of a batch is no sample, and an empty batch is nothing.
        sink.push([0.5, 0.5, 0.5, 0.5, 0.9].into_iter(), 2);
        sink.push(std::iter::empty(), 2);
        assert_eq!(heard(&mut samples), [0.5, 0.5]);
        assert_eq!(shared.lost.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_full_buffer_loses_the_newest_sound_and_takes_sound_again_once_there_is_room() {
        let shared = Arc::new(Shared::default());
        let (mut sink, mut samples) = channel(shared.clone());
        let room = 48_000 * BUFFER_SECONDS;
        sink.push(vec![0.1; room - 100].into_iter(), 1);
        // Stereo: 300 frames arrive, and there is room for 100.
        sink.push(vec![0.2; 600].into_iter(), 2);
        sink.push(vec![0.3; 50].into_iter(), 1);
        assert_eq!(shared.lost.load(Ordering::Relaxed), 250);
        assert_eq!(samples.slots(), room);
        // The disk is back.
        shared.forget(&mut samples);
        assert_eq!((samples.slots(), shared.lost.load(Ordering::Relaxed)), (0, 0));
        sink.push(vec![0.4; 10].into_iter(), 1);
        assert_eq!(samples.slots(), 10);
    }

    #[test]
    fn devices_that_are_far_off_stay_within_a_blink_at_every_rate() {
        for rate in [8_000, 16_000, 44_100, 48_000, 96_000, 192_000] {
            // Right on time: nothing is added and nothing is thrown away.
            let mut timeline = Timeline { rate, written: 0 };
            for step in 1..=6_000u64 {
                assert_eq!(
                    timeline.place(u64::from(rate) / 100, ms(step * 10)),
                    Placement { silence_before: 0, skip: 0 }
                );
            }
            assert_eq!(timeline.written, u64::from(rate) * 60, "{rate} Hz");

            // A hundred times worse than any real device, in both directions, for ten minutes.
            for error in [-0.03, 0.03] {
                let mut timeline = Timeline { rate, written: 0 };
                for step in 1..=60_000u64 {
                    let batch = (f64::from(rate) / 100.0 * (1.0 + error)) as u64;
                    let placement = timeline.place(batch, ms(step * 10));
                    assert!(placement.skip <= batch);
                    let ahead = timeline.written as f64 / f64::from(rate) - step as f64 / 100.0;
                    assert!(ahead.abs() < 0.14, "{rate} Hz: {ahead} s apart after {step} batches");
                }
            }
        }
    }

    #[test]
    fn a_batch_that_comes_much_too_early_is_dropped_and_no_more() {
        let mut timeline = Timeline { rate: RATE, written: 0 };
        // Half a second of sound a tenth of a second after the start: a stream that was opened twice.
        assert_eq!(timeline.place(24_000, ms(100)), Placement { silence_before: 0, skip: 19_200 });
        assert_eq!(timeline.written, 4800);
        // A tenth of a second too early is within what batches may differ.
        assert_eq!(timeline.place(4800, ms(100)), Placement { silence_before: 0, skip: 0 });
        // More than a whole batch too early: all of it goes, and nothing is counted twice.
        assert_eq!(timeline.place(9600, ms(100)), Placement { silence_before: 0, skip: 9600 });
        assert_eq!(timeline.written, 9600);
        // An empty batch changes nothing, however late it is.
        assert_eq!(timeline.place(0, ms(250)), Placement { silence_before: 0, skip: 0 });
        assert_eq!(timeline.place(0, ms(5000)), Placement { silence_before: 230_400, skip: 0 });
        assert_eq!(timeline.written, 240_000);
    }

    #[test]
    fn a_new_device_with_another_rate_keeps_length_and_pitch() {
        let tone = |rate: u32| -> Vec<f32> {
            (0..rate as usize).map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin()).collect()
        };
        // A headset takes over from the built-in microphone, and the other way round.
        for (from, to) in [(8_000, 48_000), (16_000, 48_000), (44_100, 48_000), (48_000, 44_100), (96_000, 48_000)] {
            let mut resampler = Resampler::new(from, to);
            let (mut output, mut part) = (Vec::new(), Vec::new());
            let input = tone(from);
            // In pieces of odd sizes, with one of a single sample and one of none.
            for (index, batch) in input.chunks(441).enumerate() {
                let (first, rest) = batch.split_at(usize::from(index % 2 == 0));
                for piece in [first, &[], rest] {
                    resampler.run(piece, &mut part);
                    output.extend_from_slice(&part);
                }
            }
            assert!(output.len().abs_diff(to as usize) <= 2, "{from} to {to}: {} samples", output.len());
            let crossings = output.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
            assert!(crossings.abs_diff(440) <= 1, "{from} to {to}: {crossings} Hz");
            assert!(output.iter().all(|sample| sample.abs() <= 1.0), "{from} to {to}: nothing gets louder");
        }
    }

    fn read(path: &Path) -> (hound::WavSpec, Vec<i16>) {
        let mut reader = hound::WavReader::open(path).unwrap();
        (reader.spec(), reader.samples::<i16>().map(Result::unwrap).collect())
    }

    /// A track without a device, a thread or a clock: the test says what arrives and what time it is.
    struct Bench {
        _dir: tempfile::TempDir,
        path: std::path::PathBuf,
        sink: Sink,
        samples: rtrb::Consumer<f32>,
        shared: Arc<Shared>,
        writer: TrackWriter,
    }

    impl Bench {
        fn new(rate: u32, listener: Option<Listener>) -> Self {
            let dir = tempfile::tempdir().unwrap();
            // Russian letters and a space, as in the names that calls get.
            let path = dir.path().join("Созвон 23 декабря.wav");
            let shared = Arc::new(Shared::default());
            let (sink, samples) = channel(shared.clone());
            let listener = listener.map(|listener| (Side::Call, listener));
            let writer = TrackWriter::create(&path, rate, shared.clone(), listener).unwrap();
            Self { _dir: dir, path, sink, samples, shared, writer }
        }

        /// A batch arrives and is written at once.
        fn arrive(&mut self, batch: &[f32], now: Duration) {
            self.sink.push(batch.iter().copied(), 1);
            self.writer.drain(&mut self.samples, now).unwrap();
        }

        fn finish(self, now: Duration) -> (hound::WavSpec, Vec<i16>) {
            self.writer.finish(now).unwrap();
            read(&self.path)
        }
    }

    fn tone(rate: u32, samples: usize) -> Vec<f32> {
        (0..samples).map(|i| 0.5 * (i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin()).collect()
    }

    #[test]
    fn a_call_of_no_length_and_one_in_which_nothing_was_heard_are_whole_files() {
        let (spec, samples) = Bench::new(48_000, None).finish(Duration::ZERO);
        assert_eq!((spec.channels, spec.sample_rate, spec.bits_per_sample, samples.len()), (1, 48_000, 16, 0));

        // A muted app, or a permission that is missing: not a single sample for ten seconds.
        let mut bench = Bench::new(44_100, None);
        for tick in 1..=250 {
            bench.writer.drain(&mut bench.samples, ms(tick * 40)).unwrap();
        }
        let status = (bench.shared.level(), bench.shared.heard.load(Ordering::Relaxed));
        assert_eq!(status, (0.0, false));
        assert_eq!(bench.shared.received.load(Ordering::Relaxed), 0);
        let (spec, samples) = bench.finish(ms(10_000));
        assert_eq!((spec.sample_rate, samples.len()), (44_100, 441_000));
        assert!(samples.iter().all(|sample| *sample == 0));
    }

    #[test]
    fn the_file_has_the_rate_of_its_device_and_the_sound_as_it_came() {
        for rate in [8_000u32, 16_000, 22_050, 44_100, 48_000, 96_000, 192_000] {
            let mut bench = Bench::new(rate, None);
            let sound = tone(rate, rate as usize * 2);
            // Two seconds, in the pieces of ten milliseconds in which a sound card hands them over.
            for (index, batch) in sound.chunks(rate as usize / 100).enumerate() {
                bench.arrive(batch, ms(index as u64 * 10 + 10));
            }
            assert_eq!(bench.shared.received.load(Ordering::Relaxed), u64::from(rate) * 2);
            let (spec, samples) = bench.finish(ms(2000));
            assert_eq!((spec.channels, spec.sample_rate, spec.bits_per_sample), (1, rate, 16), "{rate} Hz");
            let expected: Vec<i16> = sound.iter().map(|sample| (sample * f32::from(i16::MAX)) as i16).collect();
            assert!(samples == expected, "{rate} Hz: every sample is where it was heard");
        }
    }

    #[test]
    fn sound_that_is_too_loud_is_clipped_and_what_is_no_number_is_silence() {
        let mut bench = Bench::new(48_000, None);
        let odd = [2.0, -2.0, 1.0, -1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.5, -0.0];
        bench.arrive(&odd, ms(1));
        assert_eq!(bench.shared.level(), 1.0, "the needle does not leave the scale");
        let (_, samples) = bench.finish(ms(1));
        // Turning over to the other end of the scale would be a loud crack.
        assert_eq!(samples[..odd.len()], [i16::MAX, -i16::MAX, i16::MAX, -i16::MAX, 0, i16::MAX, -i16::MAX, 16_383, 0]);
    }

    #[test]
    fn the_needle_jumps_up_and_falls_slowly_and_only_real_sound_counts_as_heard() {
        let mut bench = Bench::new(48_000, None);
        let heard = |bench: &Bench| bench.shared.heard.load(Ordering::Relaxed);
        // Zeros, and the noise floor of a sound card that plays nothing.
        bench.arrive(&[0.0; 480], ms(10));
        bench.arrive(&[0.0001; 480], ms(20));
        assert!(!heard(&bench), "no permission and a muted app look like this");
        assert_eq!(bench.shared.received.load(Ordering::Relaxed), 960, "but samples do arrive");
        bench.arrive(&[0.001; 480], ms(30));
        assert!(heard(&bench));

        bench.arrive(&[0.8; 480], ms(40));
        assert_eq!(bench.shared.level(), 0.8);
        bench.arrive(&[0.1; 480], ms(50));
        assert!((bench.shared.level() - 0.6).abs() < 1e-6, "a quiet moment after a loud one");
        // Nothing arrives any more.
        let mut last = bench.shared.level();
        for tick in 0..40 {
            bench.writer.drain(&mut bench.samples, ms(60 + tick * 40)).unwrap();
            assert!(bench.shared.level() < last);
            last = bench.shared.level();
        }
        assert!(last < 0.001, "after a second and a half the needle is at rest");
        assert!(heard(&bench), "what was heard once stays heard");
    }

    /// The live text gets its sound from here, and its times have to be the times of the file.
    #[test]
    fn whoever_listens_hears_what_is_in_the_file_at_the_place_where_it_is() {
        type Pieces = Arc<std::sync::Mutex<Vec<(f64, u32, Vec<f32>)>>>;
        let pieces = Pieces::default();
        let listener: Listener = Arc::new({
            let pieces = pieces.clone();
            move |heard: Heard| {
                assert_eq!(heard.side, Side::Call);
                pieces.lock().unwrap().push((heard.start, heard.rate, heard.samples.to_vec()));
            }
        });
        let mut bench = Bench::new(48_000, Some(listener));
        let sound = tone(48_000, 48_000);
        bench.arrive(&sound[..4800], ms(100));
        // The app is quiet for two seconds and sends nothing, not even silence.
        bench.arrive(&sound[4800..9600], ms(2200));
        // Then half a second arrives at once that should have taken half a second: only its end is on time.
        bench.arrive(&sound[9600..33_600], ms(2300));
        // The device is replaced by one with half the rate. The file keeps its own.
        bench.writer.set_input_rate(24_000);
        bench.arrive(&tone(24_000, 2400), ms(2400));
        bench.writer.drain(&mut bench.samples, ms(2440)).unwrap();
        let (_, samples) = bench.finish(ms(3000));
        assert_eq!(samples.len(), 144_000);

        let pieces = pieces.lock().unwrap();
        let starts: Vec<f64> = pieces.iter().map(|(start, ..)| *start).collect();
        assert_eq!(starts, [0.0, 2.1, 2.2, 2.3], "a piece with nothing in it is not sent");
        let mut heard = vec![0i16; samples.len()];
        for (start, rate, piece) in pieces.iter() {
            assert_eq!(*rate, 48_000, "always the rate of the file");
            let at = (start * 48_000.0).round() as usize;
            for (offset, sample) in piece.iter().enumerate() {
                heard[at + offset] = (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16;
            }
        }
        assert!(heard == samples, "the same sound at the same place, and silence everywhere else");
        assert_eq!(pieces.iter().map(|(.., piece)| piece.len()).collect::<Vec<_>>(), [4800, 4800, 4800, 4800]);
    }

    #[test]
    fn after_the_disk_was_too_slow_the_track_is_as_long_as_the_call_again() {
        let mut bench = Bench::new(48_000, None);
        // Five seconds arrive while the disk does not take anything. Four of them fit into the buffer.
        for _ in 0..500 {
            bench.sink.push([0.5; 480].into_iter(), 1);
        }
        assert_eq!(bench.shared.lost.load(Ordering::Relaxed), 48_000);
        bench.writer.drain(&mut bench.samples, ms(5000)).unwrap();
        for tick in 1..=100 {
            bench.arrive(&[0.5; 480], ms(5000 + tick * 10));
        }
        let (_, samples) = bench.finish(ms(6000));
        assert_eq!(samples.len(), 288_000);
        let silent = samples.iter().filter(|sample| **sample == 0).count();
        assert_eq!(silent, 48_000, "a second is missing, and it is silence instead of a jump in time");
    }
}
