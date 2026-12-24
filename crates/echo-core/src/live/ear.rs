//! Listens to both tracks and finds out where phrases begin and end.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use anyhow::Result;

use super::{Heard, Sound, Speech};
use crate::model::Speaker;

/// What the models work with.
pub(crate) const RATE: u32 = 16_000;
/// Speech is judged in steps of this many samples, 32 ms.
pub(crate) const WINDOW: usize = 512;
pub(crate) const SECONDS: f64 = WINDOW as f64 / RATE as f64;

const fn windows(milliseconds: usize) -> usize {
    milliseconds * RATE as usize / 1000 / WINDOW
}

/// A phrase begins at the first probability, and goes on as long as the second is reached.
const BEGINS: f32 = 0.5;
const GOES_ON: f32 = 0.35;
/// Kept from before the first word, which often begins softly.
const LEAD: usize = windows(320);
/// Kept after the last word.
const TAIL: usize = windows(260);
/// A pause this long ends a phrase.
const PAUSE: usize = windows(650);
/// After this long it is worth guessing that the phrase has ended. If the guess is right, its text is ready early.
const GUESS: usize = windows(260);
/// How often an unfinished phrase is written down.
const DRAFT: usize = windows(1500);
/// Anything shorter is a click or a cough.
const SHORTEST: usize = windows(190);
/// Longer phrases are cut at their quietest moment. A quick answer looks at 15 seconds.
const LONGEST: usize = windows(14_000);

/// What there is to write down.
pub(crate) struct Job {
    pub speaker: Speaker,
    pub kind: Kind,
    /// Which phrase of this speaker it is, and how much of it has been spoken. Two jobs with the same numbers have
    /// the same words.
    pub phrase: u64,
    pub spoken: usize,
    /// Seconds from the start of the call, without the lead and the tail.
    pub start: f64,
    pub end: f64,
    pub samples: Vec<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Draft,
    Guess,
    Finished,
    /// The microphone only heard the others through the speakers.
    Echo,
    /// No words: everything that was heard before it has been sent. `phrase` is the number of the mark.
    Mark,
}

pub(crate) struct Ears {
    speech: Box<dyn Speech>,
    jobs: Sender<Job>,
    watched: Arc<AtomicBool>,
    /// Counts the windows with speech, for whoever asks [`super::Live::spoken`].
    spoken: Arc<AtomicU64>,
    me: Track,
    others: Track,
}

impl Ears {
    pub fn new(speech: Box<dyn Speech>, jobs: Sender<Job>, watched: Arc<AtomicBool>, spoken: Arc<AtomicU64>) -> Self {
        Self { speech, jobs, watched, spoken, me: Track::new(Speaker::Me), others: Track::new(Speaker::Others) }
    }

    pub fn listen(mut self, sound: &Receiver<Heard>) -> Result<()> {
        const TICK: Duration = Duration::from_millis(50);
        loop {
            match sound.recv_timeout(TICK) {
                Ok(Heard::Sound(sound)) => self.hear(&sound)?,
                Ok(Heard::End(mark)) => self.end(mark),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    let last = [self.others.finish(), self.me.finish()];
                    last.into_iter().flatten().for_each(|job| self.send(job));
                    return Ok(());
                }
            }
            // The sound of an app stops altogether when the app falls silent, so the clock has to end the phrase.
            for speaker in [Speaker::Others, Speaker::Me] {
                let track = self.track(speaker);
                if track.is_overdue()
                    && let Some(job) = track.finish()
                {
                    self.send(job);
                }
            }
        }
    }

    /// Somebody has said that nothing more comes for now. What is being said ends here, and a mark follows it.
    pub fn end(&mut self, mark: u64) {
        for speaker in [Speaker::Others, Speaker::Me] {
            let track = self.track(speaker);
            let last = track.finish();
            // The next words may come minutes later, and they do not begin with the end of these.
            track.before.clear();
            track.rest.clear();
            if let Some(job) = last {
                self.send(job);
            }
        }
        let at = self.me.heard.max(self.others.heard);
        let mark = Job {
            speaker: Speaker::Me,
            kind: Kind::Mark,
            phrase: mark,
            spoken: 0,
            start: at,
            end: at,
            samples: vec![],
        };
        let _ = self.jobs.send(mark);
    }

    fn track(&mut self, speaker: Speaker) -> &mut Track {
        match speaker {
            Speaker::Me => &mut self.me,
            Speaker::Others => &mut self.others,
        }
    }

    fn hear(&mut self, sound: &Sound) -> Result<()> {
        let watched = self.watched.load(Ordering::Relaxed);
        let (broken_off, fresh) = self.track(sound.speaker).take(sound);
        if let Some(job) = broken_off {
            self.send(job);
        }
        // Digital silence, which is what a muted app sends, needs no model.
        let odds = if fresh.iter().all(|sample| sample.abs() < 0.0001) {
            vec![0.0; fresh.len() / WINDOW]
        } else {
            self.speech.judge(sound.speaker, &fresh)?
        };
        for (window, odds) in fresh.as_chunks::<WINDOW>().0.iter().zip(odds) {
            if odds >= GOES_ON {
                self.spoken.fetch_add(1, Ordering::Relaxed);
            }
            if let Some(job) = self.track(sound.speaker).listen(window, odds, watched) {
                self.send(job);
            }
        }
        Ok(())
    }

    fn send(&self, mut job: Job) {
        if job.speaker == Speaker::Me && self.me.loudness.follows(&self.others.loudness, job.start, job.end) {
            (job.kind, job.samples) = (Kind::Echo, Vec::new());
        }
        // Without a listener the call is over.
        let _ = self.jobs.send(job);
    }
}

/// Everything about one side of the call. Times are in seconds from the start of the call.
struct Track {
    speaker: Speaker,
    resampler: Resampler,
    /// The end of what has arrived.
    heard: f64,
    arrived: Instant,
    /// Not enough for a window yet.
    rest: Vec<f32>,
    /// Where the next window begins.
    clock: f64,
    /// The windows before a phrase, with their probabilities.
    before: VecDeque<(Vec<f32>, f32)>,
    phrase: Option<Phrase>,
    phrases: u64,
    loudness: Loudness,
}

struct Phrase {
    samples: Vec<f32>,
    /// The probability of speech in every window.
    odds: Vec<f32>,
    /// Where the first window begins.
    start: f64,
    /// The first window with speech, and the one after the last.
    first: usize,
    spoken: usize,
    drafted: usize,
    guessed: usize,
}

impl Track {
    fn new(speaker: Speaker) -> Self {
        Self {
            speaker,
            resampler: Resampler::new(RATE),
            heard: 0.0,
            arrived: Instant::now(),
            rest: Vec::new(),
            clock: 0.0,
            before: VecDeque::new(),
            phrase: None,
            phrases: 0,
            loudness: Loudness::default(),
        }
    }

    fn is_overdue(&self) -> bool {
        self.phrase.is_some() && self.arrived.elapsed().as_secs_f64() > PAUSE as f64 * SECONDS
    }

    /// Brings the sound into the form that the models expect, and returns whole windows. A phrase that was broken off
    /// by a long gap comes first.
    fn take(&mut self, sound: &Sound) -> (Option<Job>, Vec<f32>) {
        self.arrived = Instant::now();
        if sound.rate != self.resampler.from {
            self.resampler = Resampler::new(sound.rate);
        }
        let gap = sound.start - self.heard;
        let mut broken_off = None;
        if gap > PAUSE as f64 * SECONDS {
            broken_off = self.finish();
            self.before.clear();
            self.rest.clear();
        } else if gap > 0.02 {
            self.rest.extend(std::iter::repeat_n(0.0, (gap * f64::from(RATE)) as usize));
        }
        self.resampler.run(&sound.samples, &mut self.rest);
        self.heard = sound.start + sound.samples.len() as f64 / f64::from(sound.rate);
        self.clock = self.heard - self.rest.len() as f64 / f64::from(RATE);
        let whole = self.rest.len() / WINDOW * WINDOW;
        (broken_off, self.rest.drain(..whole).collect())
    }

    fn listen(&mut self, window: &[f32], odds: f32, watched: bool) -> Option<Job> {
        self.loudness.push(self.clock, window);
        self.clock += SECONDS;
        let Some(phrase) = &mut self.phrase else {
            self.before.push_back((window.to_vec(), odds));
            if odds >= BEGINS {
                self.begin();
            } else if self.before.len() > LEAD {
                self.before.pop_front();
            }
            return None;
        };
        phrase.samples.extend_from_slice(window);
        phrase.odds.push(odds);
        let length = phrase.odds.len();
        if odds >= GOES_ON {
            phrase.spoken = length;
        }
        let quiet = length - phrase.spoken;
        if quiet >= PAUSE {
            return self.finish();
        }
        // A click is never finished as a phrase, so nobody would take back what was written down for it.
        if quiet == GUESS && phrase.guessed != phrase.spoken && phrase.spoken - phrase.first >= SHORTEST {
            (phrase.guessed, phrase.drafted) = (phrase.spoken, length);
            return self.job(Kind::Guess);
        }
        if length >= LONGEST {
            return self.cut();
        }
        if quiet == 0 && watched && length - phrase.drafted >= DRAFT {
            phrase.drafted = length;
            return self.job(Kind::Draft);
        }
        None
    }

    fn begin(&mut self) {
        let mut phrase = Phrase {
            samples: Vec::with_capacity(LONGEST * WINDOW),
            odds: Vec::with_capacity(LONGEST),
            start: (self.clock - self.before.len() as f64 * SECONDS).max(0.0),
            first: self.before.len() - 1,
            spoken: self.before.len(),
            drafted: 0,
            guessed: 0,
        };
        for (window, odds) in self.before.drain(..) {
            phrase.samples.extend(window);
            phrase.odds.push(odds);
        }
        self.phrases += 1;
        self.phrase = Some(phrase);
    }

    fn finish(&mut self) -> Option<Job> {
        let is_speech = self.phrase.as_ref().is_some_and(|phrase| phrase.spoken - phrase.first >= SHORTEST);
        let job = is_speech.then(|| self.job(Kind::Finished)).flatten();
        self.phrase = None;
        job
    }

    /// Somebody talks without a pause. The phrase ends where it is quietest, and the rest begins the next one.
    fn cut(&mut self) -> Option<Job> {
        let phrase = self.phrase.as_mut()?;
        let length = phrase.odds.len();
        // Not in the first two thirds, or the pieces would become too small.
        let quietest = (length * 2 / 3..length - TAIL).min_by(|a, b| {
            let around = |at: usize| phrase.odds[at - 1..=at + 1].iter().sum::<f32>();
            around(*a).total_cmp(&around(*b))
        })?;
        let rest = Phrase {
            samples: phrase.samples.split_off(quietest * WINDOW),
            odds: phrase.odds.split_off(quietest),
            start: phrase.start + quietest as f64 * SECONDS,
            first: 0,
            // In the middle of a pause the quietest moment comes after the last word.
            spoken: phrase.spoken.saturating_sub(quietest),
            drafted: 0,
            guessed: 0,
        };
        phrase.spoken = phrase.spoken.min(quietest);
        let job = self.job(Kind::Finished);
        self.phrases += 1;
        self.phrase = Some(rest);
        job
    }

    fn job(&self, kind: Kind) -> Option<Job> {
        let phrase = self.phrase.as_ref()?;
        let end = (phrase.spoken + TAIL).min(phrase.odds.len()) * WINDOW;
        Some(Job {
            speaker: self.speaker,
            kind,
            phrase: self.phrases,
            spoken: phrase.spoken,
            start: phrase.start + phrase.first as f64 * SECONDS,
            end: phrase.start + phrase.spoken as f64 * SECONDS,
            samples: phrase.samples[..end].to_vec(),
        })
    }
}

/// How loud a track has been lately, window by window, in decibels.
#[derive(Default)]
struct Loudness {
    levels: VecDeque<f32>,
    /// Where the newest window begins.
    newest: f64,
}

impl Loudness {
    const SILENCE: f32 = -70.0;
    /// Longer than the longest phrase.
    const KEPT: usize = windows(20_000);

    fn push(&mut self, start: f64, window: &[f32]) {
        let missing = ((start - self.newest) / SECONDS).round() as usize;
        for _ in 1..missing.min(Self::KEPT) {
            self.levels.push_back(Self::SILENCE);
        }
        let energy = window.iter().map(|sample| sample * sample).sum::<f32>() / window.len() as f32;
        self.levels.push_back((10.0 * (energy + 1e-7).log10()).max(Self::SILENCE));
        self.newest = start;
        let excess = self.levels.len().saturating_sub(Self::KEPT);
        self.levels.drain(..excess);
    }

    fn at(&self, time: f64) -> f32 {
        let ago = ((self.newest - time) / SECONDS).round();
        if ago < 0.0 {
            return Self::SILENCE;
        }
        let index = self.levels.len().checked_sub(1 + ago as usize);
        index.map_or(Self::SILENCE, |index| self.levels[index])
    }

    /// Whether this track rises and falls together with the other one, a little later. That is what the voice of the
    /// others looks like when it goes from the speakers into the microphone. Two people talking at once do not.
    fn follows(&self, other: &Self, start: f64, end: f64) -> bool {
        /// Too little to tell an echo from a coincidence.
        const FEW: usize = windows(380);
        const ALIKE: f32 = 0.7;
        let mine: Vec<f32> = steps(start, end).map(|time| self.at(time)).collect();
        if mine.len() < FEW {
            return false;
        }
        // Bluetooth speakers are up to a third of a second late, and the tracks themselves may be a little apart.
        (-4..=12).any(|late: i32| {
            let theirs: Vec<f32> = steps(start, end).map(|time| other.at(time - f64::from(late) * SECONDS)).collect();
            likeness(&mine, &theirs) > ALIKE
        })
    }
}

fn steps(start: f64, end: f64) -> impl Iterator<Item = f64> {
    (0..((end - start) / SECONDS) as usize).map(move |step| start + step as f64 * SECONDS)
}

/// Pearson's correlation: 1 for the same shape, 0 for nothing in common.
fn likeness(a: &[f32], b: &[f32]) -> f32 {
    let mean = |values: &[f32]| values.iter().sum::<f32>() / values.len() as f32;
    let (mean_a, mean_b) = (mean(a), mean(b));
    let (mut both, mut only_a, mut only_b) = (0.0, 0.0, 0.0);
    for (a, b) in a.iter().zip(b) {
        let (a, b) = (a - mean_a, b - mean_b);
        both += a * b;
        only_a += a * a;
        only_b += b * b;
    }
    both / (only_a * only_b).sqrt().max(f32::EPSILON)
}

/// Brings sound down to 16 kHz. Everything that such a slow rate cannot carry is filtered out first, or it would come
/// back as noise in the middle of the voice.
struct Resampler {
    from: u32,
    /// Input samples per output sample.
    step: f64,
    /// A smooth window around every output sample, `PHASES` times finer than the input.
    filter: Vec<f32>,
    reach: usize,
    /// Input that the next output samples still need.
    input: Vec<f32>,
    position: f64,
}

const PHASES: usize = 64;

impl Resampler {
    fn new(from: u32) -> Self {
        /// Zero crossings of the filter on each side.
        const CROSSINGS: f64 = 12.0;
        let step = f64::from(from) / f64::from(RATE);
        // Lets through a little less than what the slower of the two rates can carry.
        let cutoff = 0.92 / step.max(1.0);
        let reach = (CROSSINGS / cutoff).ceil() as usize;
        let filter = (0..=reach * PHASES)
            .map(|at| {
                let x = at as f64 / PHASES as f64;
                let angle = std::f64::consts::PI * x * cutoff;
                let sinc = if at == 0 { 1.0 } else { angle.sin() / angle };
                let window = (std::f64::consts::FRAC_PI_2 * x / reach as f64).cos().powi(2);
                (sinc * window * cutoff) as f32
            })
            .collect();
        Self { from, step, filter, reach, input: vec![0.0; reach], position: reach as f64 }
    }

    fn run(&mut self, input: &[f32], output: &mut Vec<f32>) {
        if self.from == RATE {
            output.extend_from_slice(input);
            return;
        }
        self.input.extend_from_slice(input);
        while (self.position as usize) + self.reach < self.input.len() {
            let center = self.position as usize;
            let offset = self.position - center as f64;
            let from = center + 1 - self.reach;
            let sum = self.input[from..center + self.reach].iter().enumerate().map(|(index, sample)| {
                let distance = ((from + index) as f64 - center as f64 - offset).abs();
                sample * self.filter[((distance * PHASES as f64) as usize).min(self.reach * PHASES)]
            });
            output.push(sum.sum());
            self.position += self.step;
        }
        let used = (self.position as usize).saturating_sub(self.reach);
        self.input.drain(..used);
        self.position -= used as f64;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc::{self, Receiver};

    use super::*;
    use crate::live::tests::Loud;

    /// The ears alone, without threads and without a clock: only what goes in decides what comes out.
    struct Listening {
        ears: Ears,
        jobs: Receiver<Job>,
        /// How many samples the model was asked about.
        judged: Arc<AtomicUsize>,
        rate: u32,
        /// How many samples go in at once.
        piece: usize,
        /// Seconds that have been sent, for "me" and "others".
        time: [f64; 2],
    }

    impl Listening {
        fn new(rate: u32, watched: bool) -> Self {
            let speech = Loud::default();
            let judged = speech.judged.clone();
            let (sender, jobs) = mpsc::channel();
            let ears = Ears::new(Box::new(speech), sender, Arc::new(AtomicBool::new(watched)), Arc::default());
            Self { ears, jobs, judged, rate, piece: rate as usize / 25, time: [0.0; 2] }
        }

        /// A tone of 300 Hz for so many seconds. A level of zero is the silence of a muted app.
        fn hear(&mut self, speaker: Speaker, seconds: f64, level: f32) {
            self.hear_shaped(speaker, seconds, |_| level);
        }

        /// The same, as loud as `level` says for every moment of the call.
        fn hear_shaped(&mut self, speaker: Speaker, seconds: f64, level: impl Fn(f64) -> f32) {
            let (from, rate) = (self.time[speaker as usize], f64::from(self.rate));
            let samples: Vec<f32> = (0..(seconds * rate).round() as usize)
                .map(|index| from + index as f64 / rate)
                .map(|time| level(time) * (time * 300.0 * std::f64::consts::TAU).sin() as f32)
                .collect();
            let mut sent = 0;
            for piece in samples.chunks(self.piece) {
                let start = from + sent as f64 / rate;
                self.ears.hear(&Sound { speaker, samples: piece.to_vec(), rate: self.rate, start }).unwrap();
                sent += piece.len();
            }
            self.time[speaker as usize] = from + samples.len() as f64 / rate;
        }

        /// Nothing arrives for a while, not even silence.
        fn skip(&mut self, speaker: Speaker, seconds: f64) {
            self.time[speaker as usize] += seconds;
        }

        fn jobs(&mut self) -> Vec<Job> {
            self.jobs.try_iter().collect()
        }

        fn phrases(&mut self) -> Vec<Job> {
            self.jobs().into_iter().filter(|job| job.kind == Kind::Finished).collect()
        }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 0.07
    }

    fn times(phrases: &[Job]) -> Vec<(f64, f64)> {
        phrases.iter().map(|phrase| (phrase.start, phrase.end)).collect()
    }

    #[test]
    fn a_phrase_is_found_at_the_same_place_whatever_the_device_delivers() {
        for rate in [8_000, 11_025, 16_000, 22_050, 32_000, 44_100, 48_000, 96_000, 192_000] {
            let mut call = Listening::new(rate, false);
            call.hear(Speaker::Others, 1.0, 0.0);
            call.hear(Speaker::Others, 2.0, 0.8);
            call.hear(Speaker::Others, 1.5, 0.0);
            let phrases = call.phrases();
            assert_eq!(phrases.len(), 1, "{rate} Hz");
            let phrase = &phrases[0];
            assert!(close(phrase.start, 1.0) && close(phrase.end, 3.0), "{rate} Hz: {:?}", times(&phrases));
            // The model gets the words with a little before and after them, at its own rate.
            let seconds = phrase.samples.len() as f64 / f64::from(RATE);
            assert!((seconds - (0.32 + 2.0 + 0.26)).abs() < 0.1, "{rate} Hz: {seconds} s for the model");
            let loudest = phrase.samples.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
            assert!((loudest - 0.8).abs() < 0.1, "{rate} Hz: as loud as {loudest}");
        }
    }

    #[test]
    fn the_size_of_the_pieces_does_not_change_what_is_heard() {
        let heard = |piece: usize| {
            let mut call = Listening::new(48_000, false);
            call.piece = piece;
            call.hear(Speaker::Me, 0.5, 0.0);
            // A piece with nothing in it, as a device may send one.
            call.ears.hear(&Sound { speaker: Speaker::Me, samples: Vec::new(), rate: 48_000, start: 0.5 }).unwrap();
            call.hear(Speaker::Me, 1.0, 0.8);
            call.hear(Speaker::Me, 1.0, 0.0);
            let phrases = call.phrases();
            assert_eq!(phrases.len(), 1, "in pieces of {piece}");
            (phrases[0].start, phrases[0].end, phrases[0].samples.len())
        };
        let usual = heard(1920);
        assert!(close(usual.0, 0.5) && close(usual.1, 1.5), "{usual:?}");
        // One sample at a time, odd numbers, a second at once, everything at once.
        for piece in [1, 7, 479, 48_000, usize::MAX] {
            let (start, end, samples) = heard(piece);
            // Within the length of a sample or two of the device.
            assert!((start - usual.0).abs() < 0.0001 && (end - usual.1).abs() < 0.0001, "in pieces of {piece}");
            assert_eq!(samples, usual.2, "in pieces of {piece}");
        }
    }

    /// A muted app sends zeros for hours. They must not keep a model busy.
    #[test]
    fn silence_never_reaches_the_model() {
        let mut call = Listening::new(48_000, true);
        call.hear(Speaker::Others, 30.0, 0.0);
        assert_eq!(call.judged.load(Ordering::Relaxed), 0);
        // The hiss of a microphone is not silence, and somebody has to decide whether it is speech.
        call.hear(Speaker::Others, 1.0, 0.002);
        assert!(call.judged.load(Ordering::Relaxed) > 15_000);
        assert!(call.jobs().is_empty());
    }

    #[test]
    fn a_short_gap_is_a_breath_and_a_long_one_ends_the_phrase() {
        // An app sends nothing at all while it is quiet. Four tenths of a second are missing in the middle of a phrase.
        let mut call = Listening::new(48_000, false);
        call.hear(Speaker::Others, 0.5, 0.0);
        call.hear(Speaker::Others, 1.0, 0.8);
        call.skip(Speaker::Others, 0.4);
        call.hear(Speaker::Others, 1.0, 0.8);
        call.hear(Speaker::Others, 1.0, 0.0);
        let phrases = call.phrases();
        assert_eq!(phrases.len(), 1, "{:?}", times(&phrases));
        assert!(close(phrases[0].start, 0.5) && close(phrases[0].end, 2.9), "{:?}", times(&phrases));
        assert!((phrases[0].samples.len() as f64 / f64::from(RATE) - (0.32 + 2.4 + 0.26)).abs() < 0.1, "with the gap");

        // Two seconds are missing: the phrase has ended, and the next one begins where the sound comes back.
        let mut call = Listening::new(48_000, false);
        call.hear(Speaker::Others, 0.5, 0.0);
        call.hear(Speaker::Others, 1.0, 0.8);
        call.skip(Speaker::Others, 2.0);
        call.hear(Speaker::Others, 1.0, 0.8);
        call.hear(Speaker::Others, 1.0, 0.0);
        let phrases = call.phrases();
        assert_eq!(phrases.len(), 2, "{:?}", times(&phrases));
        assert!(close(phrases[0].start, 0.5) && close(phrases[0].end, 1.5), "{:?}", times(&phrases));
        assert!(close(phrases[1].start, 3.5) && close(phrases[1].end, 4.5), "{:?}", times(&phrases));
        assert!(phrases[0].phrase < phrases[1].phrase);
    }

    #[test]
    fn somebody_who_talks_for_a_minute_without_a_breath_is_written_down_in_pieces() {
        let mut call = Listening::new(RATE, false);
        call.hear(Speaker::Me, 0.5, 0.0);
        call.hear(Speaker::Me, 60.0, 0.8);
        call.hear(Speaker::Me, 1.0, 0.0);
        let phrases = call.phrases();
        assert!(phrases.len() >= 5, "{:?}", times(&phrases));
        assert!(close(phrases[0].start, 0.5) && close(phrases.last().unwrap().end, 60.5), "{:?}", times(&phrases));
        for pair in phrases.windows(2) {
            assert!((pair[1].start - pair[0].end).abs() < 0.001, "not a word is lost between {:?}", times(&phrases));
            assert!(pair[0].phrase < pair[1].phrase, "every piece is a phrase of its own");
        }
        for phrase in &phrases {
            let seconds = phrase.samples.len() as f64 / f64::from(RATE);
            assert!(phrase.end - phrase.start < 14.1 && seconds < 15.0, "one look of the model: {seconds} s");
        }
    }

    #[test]
    fn a_click_is_no_phrase_and_a_short_word_is_one() {
        let mut call = Listening::new(48_000, true);
        for _ in 0..5 {
            call.hear(Speaker::Me, 0.72, 0.0);
            call.hear(Speaker::Me, 0.08, 0.9);
        }
        call.hear(Speaker::Me, 1.0, 0.0);
        let kinds: Vec<Kind> = call.jobs().iter().map(|job| job.kind).collect();
        assert_eq!(kinds, [], "nothing to write down, not even to try");
        // "Да."
        call.hear(Speaker::Me, 0.3, 0.9);
        call.hear(Speaker::Me, 1.0, 0.0);
        let phrases = call.phrases();
        assert_eq!(phrases.len(), 1);
        assert!(close(phrases[0].start, 5.0) && close(phrases[0].end, 5.3), "{:?}", times(&phrases));
    }

    #[test]
    fn words_at_the_very_beginning_of_a_call_are_not_before_it() {
        let mut call = Listening::new(48_000, false);
        call.hear(Speaker::Others, 1.0, 0.8);
        call.hear(Speaker::Others, 1.0, 0.0);
        let phrases = call.phrases();
        assert_eq!(phrases.len(), 1);
        assert!(
            phrases[0].start >= 0.0 && phrases[0].start < 0.04 && close(phrases[0].end, 1.0),
            "{:?}",
            times(&phrases)
        );
    }

    #[test]
    fn a_pause_for_thought_is_guessed_to_be_the_end_but_the_phrase_goes_on() {
        let mut call = Listening::new(48_000, false);
        call.hear(Speaker::Me, 0.5, 0.0);
        call.hear(Speaker::Me, 1.0, 0.8);
        call.hear(Speaker::Me, 0.4, 0.0);
        call.hear(Speaker::Me, 1.0, 0.8);
        call.hear(Speaker::Me, 1.0, 0.0);
        let jobs = call.jobs();
        let kinds: Vec<Kind> = jobs.iter().map(|job| job.kind).collect();
        assert_eq!(kinds, [Kind::Guess, Kind::Guess, Kind::Finished]);
        assert!(jobs.iter().all(|job| job.phrase == jobs[0].phrase), "one phrase all along");
        assert!(close(jobs[0].end, 1.5) && jobs[0].spoken < jobs[1].spoken);
        // The second guess was right, and whoever has its text can tell by these two numbers.
        assert_eq!((jobs[1].phrase, jobs[1].spoken), (jobs[2].phrase, jobs[2].spoken));
        assert_eq!(jobs[1].samples, jobs[2].samples);
        assert!(close(jobs[2].start, 0.5) && close(jobs[2].end, 2.9));
    }

    #[test]
    fn drafts_come_every_second_and_a_half_and_only_for_those_who_look() {
        let kinds = |watched: bool| {
            let mut call = Listening::new(48_000, watched);
            call.hear(Speaker::Others, 0.5, 0.0);
            call.hear(Speaker::Others, 5.0, 0.8);
            call.hear(Speaker::Others, 1.0, 0.0);
            let jobs = call.jobs();
            let lengths: Vec<usize> = jobs.iter().map(|job| job.samples.len()).collect();
            assert!(lengths.is_sorted(), "every look has more of the phrase: {lengths:?}");
            jobs.iter().map(|job| job.kind).collect::<Vec<_>>()
        };
        assert_eq!(kinds(true), [Kind::Draft, Kind::Draft, Kind::Draft, Kind::Guess, Kind::Finished]);
        assert_eq!(kinds(false), [Kind::Guess, Kind::Finished]);
    }

    /// Each says a phrase of a second and a half, and begins a quarter of a second before the other has ended. This is
    /// also how the made-up recorder of `echo-capture` talks, which the tests of the app listen to.
    #[test]
    fn two_people_who_take_turns_and_fall_into_each_others_words_are_both_written_down() {
        let turn = |time: f64, begins: f64| if time >= begins && (time - begins) % 2.5 < 1.5 { 0.5 } else { 0.0 };
        let mut call = Listening::new(RATE, true);
        for _ in 0..500 {
            call.hear_shaped(Speaker::Others, 0.04, |time| turn(time, 0.0));
            call.hear_shaped(Speaker::Me, 0.04, |time| turn(time, 1.25));
        }
        let jobs = call.jobs();
        assert!(!jobs.iter().any(|job| job.kind == Kind::Echo), "nobody is taken for the echo of the other");
        let phrases = |speaker| -> Vec<(f64, f64)> {
            let said = jobs.iter().filter(|job| job.speaker == speaker && job.kind == Kind::Finished);
            said.map(|job| (job.start, job.end)).collect()
        };
        let (theirs, mine) = (phrases(Speaker::Others), phrases(Speaker::Me));
        assert_eq!((theirs.len(), mine.len()), (8, 7), "twenty seconds: {theirs:?} and {mine:?}");
        for (turn, (start, end)) in theirs.iter().enumerate() {
            assert!(close(*start, turn as f64 * 2.5) && close(*end, turn as f64 * 2.5 + 1.5), "{theirs:?}");
        }
        for (turn, (start, end)) in mine.iter().enumerate() {
            assert!(close(*start, turn as f64 * 2.5 + 1.25) && close(*end, turn as f64 * 2.5 + 2.75), "{mine:?}");
        }
    }

    #[test]
    fn loudness_is_compared_by_its_shape() {
        let rising: Vec<f32> = (0..20).map(|step| -40.0 + step as f32).collect();
        let louder: Vec<f32> = rising.iter().map(|level| level * 0.5 + 10.0).collect();
        let falling: Vec<f32> = rising.iter().rev().copied().collect();
        assert!((likeness(&rising, &louder) - 1.0).abs() < 0.001);
        assert!((likeness(&rising, &falling) + 1.0).abs() < 0.001);
        // A steady tone has no shape. That must come out as "nothing in common", not as something that is no number.
        assert_eq!(likeness(&[-9.0; 20], &rising), 0.0);
        assert_eq!(likeness(&[-9.0; 20], &[-9.0; 20]), 0.0);

        let mut loudness = Loudness::default();
        let (quiet, loud) = ([0.0f32; WINDOW], [0.5f32; WINDOW]);
        loudness.push(0.0, &quiet);
        loudness.push(SECONDS, &loud);
        // Nothing arrived for a second: that was silence.
        loudness.push(SECONDS + 1.0, &loud);
        assert_eq!(loudness.at(0.0), Loudness::SILENCE);
        assert!((loudness.at(SECONDS) + 6.0).abs() < 0.1 && (loudness.at(SECONDS + 1.0) + 6.0).abs() < 0.1);
        assert_eq!(loudness.at(SECONDS + 0.5), Loudness::SILENCE);
        // What has not been heard yet, and what was too long ago to be remembered.
        assert_eq!(loudness.at(5.0), Loudness::SILENCE);
        for step in 0..2 * Loudness::KEPT {
            loudness.push(2.0 + step as f64 * SECONDS, &loud);
        }
        assert_eq!(loudness.levels.len(), Loudness::KEPT);
        assert_eq!(loudness.at(SECONDS), Loudness::SILENCE);
    }

    #[test]
    fn a_voice_passes_and_a_whistle_does_not_come_back_as_noise() {
        let loudness = |rate: u32, pitch: f32| {
            let tone: Vec<f32> =
                (0..rate).map(|i| (i as f32 * pitch * std::f32::consts::TAU / rate as f32).sin()).collect();
            let mut resampler = Resampler::new(rate);
            let mut output = Vec::new();
            for batch in tone.chunks(777) {
                resampler.run(batch, &mut output);
            }
            assert!(output.len().abs_diff(RATE as usize) < 40, "{rate} Hz became {} samples", output.len());
            let middle = &output[2000..14_000];
            (middle.iter().map(|sample| sample * sample).sum::<f32>() / middle.len() as f32).sqrt() * 2f32.sqrt()
        };
        // Telephone sound, headsets, old and new sound cards, studio gear.
        for rate in [8_000, 11_025, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 88_200, 96_000, 192_000] {
            assert!((loudness(rate, 1000.0) - 1.0).abs() < 0.02, "{rate}: a voice keeps its strength");
        }
        // 13 kHz would turn into 3 kHz.
        assert!(loudness(48_000, 13_000.0) < 0.01);
        assert!(loudness(192_000, 13_000.0) < 0.01);
    }
}
