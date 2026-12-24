//! A call made of tones. A fake model hears speech wherever there is sound, and "recognizes" how long it was.

use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

use anyhow::bail;

use super::ear::{RATE, WINDOW};
use super::helper::tests::Stage;
use super::*;

/// Hears speech wherever there is sound, and counts the samples it was asked about.
#[derive(Clone, Default)]
pub(super) struct Loud {
    pub judged: Arc<AtomicUsize>,
    /// Gives up after so many samples, like a program that has ended.
    pub fails_after: Option<usize>,
}

impl Speech for Loud {
    fn judge(&mut self, _: Speaker, samples: &[f32]) -> Result<Vec<f32>> {
        let judged = self.judged.fetch_add(samples.len(), Ordering::Relaxed);
        if self.fails_after.is_some_and(|limit| judged >= limit) {
            bail!("the speech model has ended");
        }
        let level = |window: &[f32]| window.iter().map(|sample| sample.abs()).fold(0.0, f32::max);
        Ok(samples.chunks(WINDOW).map(|window| (level(window) * 2.0).min(1.0)).collect())
    }
}

/// The language, and whether it had to be quick.
type Asked = (Option<String>, bool);

/// Remembers what it was asked, and takes its time.
#[derive(Clone, Default)]
struct Recorded {
    asked: Arc<Mutex<Vec<Asked>>>,
    takes: Duration,
    /// Gives up after so many answers.
    fails_after: Option<usize>,
}

impl Recognizer for Recorded {
    fn recognize(&mut self, samples: &[f32], language: Option<&str>, quick: bool) -> Result<(String, String)> {
        std::thread::sleep(self.takes);
        let mut asked = self.asked.lock().unwrap();
        if self.fails_after.is_some_and(|limit| asked.len() >= limit) {
            bail!("the Whisper model has ended");
        }
        asked.push((language.map(str::to_owned), quick));
        Ok(("ru".into(), format!("{:.1} seconds", samples.len() as f64 / f64::from(RATE))))
    }
}

struct Call {
    live: Live,
    /// The ears may have left. The recorder does not know and goes on sending, and so does the test.
    in_vain: bool,
    rate: u32,
    /// Seconds that have been sent, for "me" and "others".
    time: [f64; 2],
    events: Vec<Event>,
}

impl Call {
    fn new(recognizer: &Recorded) -> Self {
        Self::with(Loud::default(), recognizer, 0)
    }

    /// The Whisper model is not ready before the ears have judged `late` samples: a computer that needs its time.
    /// There is no clock in it, so the test does not depend on how busy this computer is.
    fn with(speech: Loud, recognizer: &Recorded, late: usize) -> Self {
        let recognizer = recognizer.clone();
        let judged = speech.judged.clone();
        let open = move || {
            let start = Instant::now();
            while judged.load(Ordering::Relaxed) < late && start.elapsed() < Duration::from_secs(20) {
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(Box::new(recognizer) as Box<dyn Recognizer>)
        };
        Self::of(Live::with(move || Ok(Box::new(speech)), open, None, || {}))
    }

    fn of(live: Live) -> Self {
        Self { live, in_vain: false, rate: 48_000, time: [0.0; 2], events: Vec::new() }
    }

    /// Waits for something to happen, but not forever.
    fn until(&mut self, what: &str, mut happened: impl FnMut(&[Event]) -> bool) {
        let start = Instant::now();
        loop {
            while let Some(event) = self.live.event() {
                self.events.push(event);
            }
            if happened(&self.events) {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "{what} did not happen: {:?}", self.events);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Sends sound in pieces of 40 ms, as the recorder does. `level` is asked for every moment.
    fn hear(&mut self, speaker: Speaker, seconds: f64, level: impl Fn(f64) -> f32) {
        const PIECE: f64 = 0.04;
        for piece in 0..(seconds / PIECE).round() as usize {
            let rate = f64::from(self.rate);
            let samples = (0..(rate * PIECE) as usize)
                .map(|index| {
                    let time = piece as f64 * PIECE + index as f64 / rate;
                    level(time) * (time as f32 * 300.0 * std::f32::consts::TAU).sin()
                })
                .collect();
            let start = self.time[speaker as usize];
            let sent = self.live.input().send(Sound { speaker, samples, rate: self.rate, start });
            assert!(sent.is_ok() || self.in_vain, "nobody listens any more");
            self.time[speaker as usize] += PIECE;
        }
    }

    /// Waits until so many phrases are there, and a moment longer for those that should not come.
    fn phrases(&mut self, count: usize) -> Vec<Segment> {
        let start = Instant::now();
        loop {
            while let Some(event) = self.live.event() {
                self.events.push(event);
            }
            let phrases: Vec<Segment> = self
                .events
                .iter()
                .filter_map(|event| if let Event::Phrase(phrase) = event { Some(phrase.clone()) } else { None })
                .collect();
            if phrases.len() >= count && start.elapsed() > Duration::from_millis(400) {
                return phrases;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "only {} phrases", phrases.len());
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.07
}

#[test]
fn a_phrase_ends_with_a_pause_and_is_written_down_once() {
    let recognizer = Recorded::default();
    let mut call = Call::new(&recognizer);
    call.live.set_watched(false);
    call.hear(Speaker::Others, 1.0, |_| 0.0);
    call.hear(Speaker::Others, 2.0, |_| 0.8);
    call.hear(Speaker::Others, 1.0, |_| 0.0);
    let phrases = call.phrases(1);
    assert_eq!(phrases.len(), 1);
    assert!(close(phrases[0].start_time, 1.0) && close(phrases[0].end_time, 3.0), "{phrases:?}");
    assert_eq!(phrases[0].speaker, Some(Speaker::Others));
    // The guess in the pause was right, so nothing had to be recognized twice.
    assert_eq!(*recognizer.asked.lock().unwrap(), [(None, false)]);
}

#[test]
fn the_last_words_are_not_lost_when_the_call_ends() {
    let mut call = Call::new(&Recorded { takes: Duration::from_millis(100), ..Recorded::default() });
    call.hear(Speaker::Others, 0.5, |_| 0.0);
    call.hear(Speaker::Others, 1.0, |_| 0.8);
    call.hear(Speaker::Others, 1.0, |_| 0.0);
    // The recorder stops in the middle of a word.
    call.hear(Speaker::Me, 2.0, |_| 0.8);
    let mut text = Text::default();
    call.live.finish(&mut text, Duration::from_secs(10));
    assert!(text.is_ready && text.drafts.iter().all(String::is_empty));
    assert_eq!(
        text.phrases.iter().map(|phrase| phrase.speaker.unwrap()).collect::<Vec<_>>(),
        [Speaker::Me, Speaker::Others]
    );
}

#[test]
fn drafts_appear_only_while_somebody_is_looking() {
    for watched in [true, false] {
        let recognizer = Recorded::default();
        let mut call = Call::new(&recognizer);
        call.live.set_watched(watched);
        call.hear(Speaker::Me, 0.4, |_| 0.0);
        call.hear(Speaker::Me, 2.0, |_| 0.8);
        let quick = || recognizer.asked.lock().unwrap().iter().filter(|(_, quick)| *quick).count();
        if watched {
            // The draft of the first second and a half, before the rest of the phrase takes its place.
            call.until("a draft", |events| events.iter().any(|event| matches!(event, Event::Draft(Speaker::Me, _))));
            assert_eq!(quick(), 1);
        }
        call.hear(Speaker::Me, 3.0, |_| 0.8);
        call.hear(Speaker::Me, 1.0, |_| 0.0);
        assert_eq!(call.phrases(1).len(), 1);
        assert_eq!(quick() > 0, watched);
    }
}

#[test]
fn an_app_that_falls_silent_ends_its_phrase() {
    let mut call = Call::new(&Recorded::default());
    call.hear(Speaker::Others, 1.2, |_| 0.8);
    // Nothing else arrives, not even silence.
    let first = call.phrases(1);
    assert!(close(first[0].end_time, 1.2));
    // The next words come a minute later on the clock of the call.
    call.time[Speaker::Others as usize] = 61.0;
    call.hear(Speaker::Others, 1.0, |_| 0.8);
    assert!(close(call.phrases(2)[1].start_time, 61.0));
}

#[test]
fn a_long_speech_is_cut_at_its_quietest_moment() {
    let mut call = Call::new(&Recorded::default());
    call.hear(Speaker::Me, 0.5, |_| 0.0);
    // A breath, too short to be a pause.
    call.hear(Speaker::Me, 20.0, |time| if (11.0..11.15).contains(&time) { 0.2 } else { 0.8 });
    call.hear(Speaker::Me, 1.0, |_| 0.0);
    let phrases = call.phrases(2);
    assert_eq!(phrases.len(), 2, "{phrases:?}");
    assert!((phrases[0].end_time - 11.55).abs() < 0.1, "{phrases:?}");
    assert!(close(phrases[1].start_time, phrases[0].end_time) && close(phrases[1].end_time, 20.5), "nothing is lost");
}

/// The cut and the end of the phrase may come at the same moment.
#[test]
fn a_long_speech_that_has_just_ended_is_not_torn_apart() {
    let mut call = Call::new(&Recorded::default());
    call.hear(Speaker::Others, 0.5, |_| 0.0);
    call.hear(Speaker::Others, 13.2, |_| 0.8);
    call.hear(Speaker::Others, 2.0, |_| 0.0);
    call.hear(Speaker::Others, 1.0, |_| 0.8);
    call.hear(Speaker::Others, 1.0, |_| 0.0);
    let phrases = call.phrases(2);
    let times: Vec<_> = phrases.iter().map(|phrase| (phrase.start_time, phrase.end_time)).collect();
    assert_eq!(times.len(), 2, "{times:?}");
    assert!(close(times[0].0, 0.5) && close(times[0].1, 13.7), "{times:?}");
    assert!(close(times[1].0, 15.7) && close(times[1].1, 16.7), "{times:?}");
}

#[test]
fn nothing_is_written_down_for_nobody() {
    let recognizer = Recorded { takes: Duration::from_millis(100), ..Recorded::default() };
    let mut call = Call::new(&recognizer);
    call.live.set_watched(false);
    call.rate = RATE;
    for turn in 0..30 {
        let speaker = if turn % 2 == 0 { Speaker::Me } else { Speaker::Others };
        call.time = [f64::from(turn) * 2.0; 2];
        call.hear(speaker, 1.0, |_| 0.8);
        call.hear(speaker, 1.0, |_| 0.0);
    }
    call.live.finish(&mut Text::default(), Duration::from_millis(250));
    let asked = || recognizer.asked.lock().unwrap().len();
    std::thread::sleep(Duration::from_millis(300));
    let before = asked();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(asked(), before, "the computer has other things to do now");
    assert!(before < 25);
}

#[test]
fn clicks_are_not_words() {
    let recognizer = Recorded::default();
    let mut call = Call::new(&recognizer);
    for _ in 0..3 {
        call.hear(Speaker::Me, 0.8, |_| 0.0);
        call.hear(Speaker::Me, 0.08, |_| 0.9);
    }
    call.hear(Speaker::Me, 1.0, |_| 0.0);
    assert_eq!(call.phrases(0), []);
    // Somebody types during the call. No text appears for that, and the model stays free for what is said.
    assert_eq!(call.events, [Event::Ready]);
    assert_eq!(*recognizer.asked.lock().unwrap(), []);
}

/// Syllables: loudness that rises and falls in a rhythm of its own.
fn voice(seed: f64) -> impl Fn(f64) -> f32 + Copy {
    move |time| {
        let wave = (time * (17.0 + seed)).sin() * (time * (5.3 - seed * 0.4)).cos() + (time * (9.1 + 2.0 * seed)).sin();
        (0.4 + 0.3 * wave).clamp(0.03, 0.95) as f32
    }
}

#[test]
fn the_others_heard_through_the_speakers_are_not_me() {
    let mut call = Call::new(&Recorded::default());
    let theirs = voice(0.0);
    for _ in 0..20 {
        let time = call.time[0];
        call.hear(Speaker::Others, 0.2, |at| theirs(time + at));
        // Quieter, and a tenth of a second late.
        call.hear(Speaker::Me, 0.2, |at| if time + at < 0.1 { 0.0 } else { 0.5 * theirs(time + at - 0.1) });
    }
    call.hear(Speaker::Others, 1.0, |_| 0.0);
    call.hear(Speaker::Me, 1.0, |_| 0.0);
    let speakers: Vec<_> = call.phrases(1).iter().map(|phrase| phrase.speaker.unwrap()).collect();
    assert!(speakers.iter().all(|speaker| *speaker == Speaker::Others), "{speakers:?}");

    // Now I say something of my own at the same time.
    let mine = voice(3.0);
    let before = call.phrases(0).len();
    for _ in 0..20 {
        let time = call.time[0];
        call.hear(Speaker::Others, 0.2, |at| theirs(time + at));
        call.hear(Speaker::Me, 0.2, |at| mine(time + at));
    }
    call.hear(Speaker::Others, 1.0, |_| 0.0);
    call.hear(Speaker::Me, 1.0, |_| 0.0);
    let phrases = call.phrases(before + 2);
    assert!(phrases[before..].iter().any(|phrase| phrase.speaker == Some(Speaker::Me)), "{phrases:?}");
}

#[test]
fn a_slow_computer_reads_several_phrases_at_once() {
    // The model is in memory when the eighth phrase is being said, so seven have piled up by then.
    let recognizer = Recorded::default();
    let mut call = Call::with(Loud::default(), &recognizer, 7 * 3 * RATE as usize + RATE as usize);
    call.rate = RATE;
    for _ in 0..8 {
        call.hear(Speaker::Others, 0.8, |_| 0.0);
        call.hear(Speaker::Others, 3.0, |_| 0.8);
    }
    call.hear(Speaker::Others, 1.0, |_| 0.0);
    call.until("catching up", |events| events.contains(&Event::Behind(0)));
    let phrases = call.phrases(2);
    assert!(phrases.len() < 6, "{} phrases one by one", phrases.len());
    assert!(close(phrases.last().unwrap().end_time, 8.0 * 3.8), "everything has been written down");
    assert!(call.events.iter().any(|event| matches!(event, Event::Behind(seconds) if *seconds > 12)));
}

#[test]
fn what_is_on_the_screen_follows_the_events() {
    let phrase = |id: &str, start: f64, speaker| Segment {
        id: id.into(),
        start_time: start,
        end_time: start + 1.0,
        text: id.into(),
        speaker,
    };
    let mut text = Text::default();
    text.apply(Event::Ready);
    text.apply(Event::Draft(Speaker::Me, "Прив".into()));
    text.apply(Event::Draft(Speaker::Others, "Добрый".into()));
    assert!(text.is_ready && text.drafts == ["Прив", "Добрый"] && text.phrases.is_empty());

    // A phrase takes the place of the draft of the one who said it, and of nobody else.
    text.apply(Event::Phrase(phrase("c", 5.0, Some(Speaker::Me))));
    assert_eq!(text.drafts, ["", "Добрый"]);
    // Two people talk at once, and the one who began first is written down last.
    text.apply(Event::Phrase(phrase("a", 1.0, Some(Speaker::Others))));
    text.apply(Event::Phrase(phrase("b", 5.0, Some(Speaker::Others))));
    // A file has no speakers. Nothing of the sort comes from a call, but it must not shake the text either.
    text.apply(Event::Phrase(phrase("d", 3.0, None)));
    let order: Vec<&str> = text.phrases.iter().map(|phrase| phrase.id.as_str()).collect();
    assert_eq!(order, ["a", "d", "c", "b"], "by time, and at the same moment in the order of arrival");

    text.apply(Event::Gone("c".into()));
    text.apply(Event::Gone("never there".into()));
    assert_eq!(text.phrases.len(), 3);
    text.apply(Event::Behind(14));
    text.apply(Event::Failed("the model has ended".into()));
    assert_eq!((text.behind, text.problem.as_deref()), (14, Some("the model has ended")));
    assert_eq!(text.phrases.len(), 3, "what has been written down stays");
}

#[test]
fn a_model_that_cannot_be_opened_is_a_problem_of_the_text_and_not_of_the_call() {
    let no_speech = || Live::with(|| bail!("no speech model"), || Ok(Box::new(Recorded::default())), None, || {});
    let no_text = || Live::with(|| Ok(Box::new(Loud::default())), || bail!("no Whisper model"), None, || {});
    for (live, problem) in [(no_speech(), "no speech model"), (no_text(), "no Whisper model")] {
        let mut call = Call::of(live);
        call.until("the bad news", |events| events.contains(&Event::Failed(problem.into())));
        call.in_vain = true;
        call.hear(Speaker::Me, 2.0, |_| 0.8);
        let mut text = Text::default();
        call.events.drain(..).for_each(|event| text.apply(event));
        let start = Instant::now();
        call.live.finish(&mut text, Duration::from_secs(30));
        assert!(start.elapsed() < Duration::from_secs(10), "nobody waits for a text that cannot come");
        assert_eq!(text.problem.as_deref(), Some(problem));
        assert!(text.phrases.is_empty());
    }
}

#[test]
fn a_model_that_ends_in_the_middle_of_a_call_leaves_what_was_written() {
    let recognizer = Recorded { fails_after: Some(1), ..Recorded::default() };
    let mut call = Call::new(&recognizer);
    call.live.set_watched(false);
    for _ in 0..3 {
        call.hear(Speaker::Others, 0.8, |_| 0.0);
        call.hear(Speaker::Others, 1.0, |_| 0.8);
    }
    call.hear(Speaker::Others, 1.0, |_| 0.0);
    call.until("the bad news", |events| events.iter().any(|event| matches!(event, Event::Failed(_))));
    let mut text = Text::default();
    call.events.drain(..).for_each(|event| text.apply(event));
    // More is said, and then the call ends.
    call.hear(Speaker::Me, 1.0, |_| 0.8);
    let start = Instant::now();
    call.live.finish(&mut text, Duration::from_secs(30));
    assert!(start.elapsed() < Duration::from_secs(10));
    assert_eq!(text.phrases.len(), 1, "{text:?}");
    assert_eq!(text.problem.as_deref(), Some("the Whisper model has ended"));

    // The same for the model that finds speech.
    let speech = Loud { fails_after: Some(RATE as usize), ..Loud::default() };
    let mut call = Call::with(speech, &Recorded::default(), 0);
    call.in_vain = true;
    call.hear(Speaker::Others, 3.0, |_| 0.8);
    call.until("the bad news", |events| events.contains(&Event::Failed("the speech model has ended".into())));
    call.hear(Speaker::Others, 1.0, |_| 0.8);
    let start = Instant::now();
    call.live.finish(&mut Text::default(), Duration::from_secs(30));
    assert!(start.elapsed() < Duration::from_secs(10));
}

/// A model that hangs must not keep the user from getting the recording.
#[test]
fn the_end_of_a_call_does_not_wait_for_a_model_that_never_answers() {
    let stuck = Recorded { takes: Duration::from_secs(20), ..Recorded::default() };
    let mut call = Call::new(&stuck);
    call.hear(Speaker::Others, 0.5, |_| 0.0);
    call.hear(Speaker::Others, 1.0, |_| 0.8);
    call.hear(Speaker::Others, 1.0, |_| 0.0);
    let mut text = Text::default();
    let start = Instant::now();
    call.live.finish(&mut text, Duration::from_millis(300));
    let waited = start.elapsed();
    assert!(waited >= Duration::from_millis(300) && waited < Duration::from_secs(5), "{waited:?}");
    assert!(text.phrases.is_empty() && text.problem.is_none());
}

/// What dictation needs: its user says when it is over, and waits for the text.
#[test]
fn the_last_words_are_written_down_at_once_when_the_speaker_says_that_it_is_over() {
    let recognizer = Recorded::default();
    let mut call = Call::new(&recognizer);
    call.live.set_watched(false);
    call.hear(Speaker::Me, 0.5, |_| 0.0);
    // Not a moment of silence after the last word: a pause never ends this phrase.
    call.hear(Speaker::Me, 1.0, |_| 0.8);
    call.live.input().finish_phrase(7);
    call.until("the end of the first dictation", |events| events.contains(&Event::Finished(7)));
    let first: Vec<&Event> = call.events.iter().filter(|event| **event != Event::Ready).collect();
    assert!(
        matches!(first[..], [Event::Phrase(phrase), Event::Finished(7)] if close(phrase.end_time, 1.5)),
        "{first:?}"
    );

    // The models have stayed in memory, and the next words find them there. They come a minute later.
    call.time[Speaker::Me as usize] = 60.0;
    call.hear(Speaker::Me, 1.2, |_| 0.8);
    call.live.input().finish_phrase(8);
    call.until("the end of the second dictation", |events| events.contains(&Event::Finished(8)));
    let phrases = call.phrases(2);
    assert!(close(phrases[1].start_time, 60.0) && close(phrases[1].end_time, 61.2), "{phrases:?}");
    assert_eq!(call.events.iter().filter(|event| **event == Event::Ready).count(), 1, "nothing was opened again");
    assert_eq!(recognizer.asked.lock().unwrap().len(), 2, "each phrase is read once");
}

/// Whether anybody is talking is known at once, however long the text takes: here it never comes.
#[test]
fn speech_is_counted_as_soon_as_it_is_heard_and_silence_and_hiss_are_not() {
    let stuck = Recorded { takes: Duration::from_secs(20), ..Recorded::default() };
    let mut call = Call::new(&stuck);
    assert_eq!(call.live.spoken(), Duration::ZERO);
    call.hear(Speaker::Me, 1.0, |_| 0.0);
    call.hear(Speaker::Me, 1.0, |_| 0.01);
    call.hear(Speaker::Me, 2.0, |_| 0.8);
    let start = Instant::now();
    while call.live.spoken() < Duration::from_millis(1900) {
        assert!(start.elapsed() < Duration::from_secs(10), "only {:?} of speech", call.live.spoken());
        std::thread::sleep(Duration::from_millis(2));
    }
    call.hear(Speaker::Me, 1.0, |_| 0.0);
    call.hear(Speaker::Me, 1.0, |_| 0.01);
    // The ears have heard the end of the hiss when they answer the end.
    call.live.input().finish_phrase(1);
    let start = Instant::now();
    while call.live.spoken() > Duration::from_millis(2100) || start.elapsed() < Duration::from_millis(300) {
        assert!(start.elapsed() < Duration::from_secs(10), "{:?} of speech", call.live.spoken());
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(call.live.spoken() >= Duration::from_millis(1900), "{:?}", call.live.spoken());
}

#[test]
fn an_end_with_nothing_said_before_it_is_answered_all_the_same() {
    let recognizer = Recorded::default();
    let mut call = Call::new(&recognizer);
    call.hear(Speaker::Me, 1.0, |_| 0.0);
    // A click is no word, and what is not a word is not waited for.
    call.hear(Speaker::Me, 0.08, |_| 0.9);
    call.live.input().finish_phrase(1);
    call.until("the answer", |events| events.contains(&Event::Finished(1)));
    assert_eq!(call.phrases(0), []);
    assert_eq!(*recognizer.asked.lock().unwrap(), []);
}

/// A model that is still loading finds two dictations waiting. Phrases that wait are read together, but never
/// across the end of a dictation: the second one would be typed into the place of the first.
#[test]
fn what_is_said_after_an_end_is_never_joined_to_what_was_said_before_it() {
    let recognizer = Recorded::default();
    let mut call = Call::with(Loud::default(), &recognizer, 3 * RATE as usize);
    call.rate = RATE;
    call.hear(Speaker::Me, 0.5, |_| 0.0);
    call.hear(Speaker::Me, 1.0, |_| 0.8);
    call.live.input().finish_phrase(1);
    call.time[Speaker::Me as usize] = 5.0;
    call.hear(Speaker::Me, 1.0, |_| 0.8);
    call.live.input().finish_phrase(2);
    // Only now has the model heard enough to be "loaded": the hiss of a room, which is no silence and no speech.
    call.time[Speaker::Me as usize] = 10.0;
    call.hear(Speaker::Me, 2.0, |_| 0.001);
    call.until("both ends", |events| events.contains(&Event::Finished(2)));
    let order: Vec<String> = call
        .events
        .iter()
        .filter_map(|event| match event {
            Event::Phrase(phrase) => Some(format!("{}", phrase.start_time as u32)),
            Event::Finished(mark) => Some(format!("end {mark}")),
            _ => None,
        })
        .collect();
    assert_eq!(order, ["0", "end 1", "5", "end 2"], "{:?}", call.events);
    assert_eq!(recognizer.asked.lock().unwrap().len(), 2, "two dictations are two looks of the model");
}

fn stand_in(stage: &Stage) -> Tools {
    let model = Some(stage.model.clone());
    Tools { live: Some(stage.program.clone()), vad: model.clone(), model, ..Tools::default() }
}

/// The same as above, but nothing is made up inside Echo: `echo-stand-in` plays whisper-live in two processes.
#[test]
fn a_call_is_written_down_by_programs_at_the_other_end_of_real_pipes() {
    let stage = Stage::new();
    stage.tell("whisper-live-says", "Всем привет, давайте начнём.\nПривет, я готов.\n");
    let woken = Arc::new(AtomicUsize::new(0));
    let wake = {
        let woken = woken.clone();
        move || {
            woken.fetch_add(1, Ordering::Relaxed);
        }
    };
    let options = Options { language: Some("ru".into()), use_gpu: true };
    let live = Live::start(&stand_in(&stage), options, wake).unwrap();
    live.names().expect("Пекарня, Марина.".into());
    let mut call = Call::of(live);
    call.live.set_watched(false);
    call.hear(Speaker::Others, 0.5, |_| 0.0);
    call.hear(Speaker::Others, 1.5, |_| 0.8);
    call.hear(Speaker::Others, 1.0, |_| 0.0);
    call.time[Speaker::Me as usize] = 3.0;
    call.hear(Speaker::Me, 1.2, |_| 0.8);
    call.hear(Speaker::Me, 1.0, |_| 0.0);

    let phrases = call.phrases(2);
    let said: Vec<_> = phrases.iter().map(|phrase| (phrase.speaker.unwrap(), phrase.text.as_str())).collect();
    assert_eq!(said, [(Speaker::Others, "Всем привет, давайте начнём."), (Speaker::Me, "Привет, я готов.")]);
    assert!(close(phrases[0].start_time, 0.5) && close(phrases[0].end_time, 2.0), "{phrases:?}");
    assert!(close(phrases[1].start_time, 3.0) && close(phrases[1].end_time, 4.2), "{phrases:?}");
    assert!(call.events.contains(&Event::Ready));
    assert!(woken.load(Ordering::Relaxed) >= call.events.len(), "the window is woken for everything that happens");

    let heard = stage.heard();
    let model = stage.model.display();
    assert!(heard.contains(&format!("speech ready {model}")) && heard.contains(&format!("text gpu ready {model}")));
    assert!(heard.contains(&"prompt Пекарня, Марина.".to_owned()), "{heard:?}");
    let phrases: Vec<&String> = heard.iter().filter(|line| line.starts_with("text ru 0 ")).collect();
    assert_eq!(phrases.len(), 2, "every phrase is read once, in the language of the user's choice: {heard:?}");
}

#[test]
fn without_a_working_graphics_card_the_text_comes_from_the_processor() {
    let stage = Stage::new();
    stage.tell("whisper-live-text-fails", "no gpu");
    let mut call = Call::of(Live::start(&stand_in(&stage), Options { language: None, use_gpu: true }, || {}).unwrap());
    call.hear(Speaker::Others, 1.0, |_| 0.8);
    call.hear(Speaker::Others, 1.0, |_| 0.0);
    assert_eq!(call.phrases(1)[0].text, "1.3 seconds");
    assert!(!call.events.iter().any(|event| matches!(event, Event::Failed(_))), "{:?}", call.events);
    let heard = stage.heard();
    assert!(heard.contains(&format!("text cpu ready {}", stage.model.display())), "{heard:?}");
    assert!(!heard.iter().any(|line| line.starts_with("text gpu")), "{heard:?}");
}

#[test]
fn what_is_missing_for_the_text_is_told_before_the_call() {
    let stage = Stage::new();
    let start = |tools: &Tools| Live::start(tools, Options::default(), || {}).err().map(|error| error.to_string());
    let mut tools = Tools::default();
    assert_eq!(start(&tools).as_deref(), Some("whisper-live is not installed"));
    tools.live = Some(stage.program.clone());
    assert_eq!(start(&tools).as_deref(), Some("the speech model is missing"));
    tools.vad = Some(stage.model.clone());
    assert_eq!(start(&tools).as_deref(), Some("the Whisper model is not downloaded"));
    tools.model = Some(stage.model.clone());
    assert_eq!(start(&tools), None);
}

#[test]
fn programs_that_cannot_start_or_never_get_ready_do_not_stop_a_call() {
    // Deleted by a virus scanner, for example.
    let stage = Stage::new();
    let gone = Tools { live: Some(stage.folder.join("gone")), ..stand_in(&stage) };
    let mut call = Call::of(Live::start(&gone, Options::default(), || {}).unwrap());
    call.until("the bad news", |events| events.iter().any(|event| matches!(event, Event::Failed(_))));
    let problem =
        call.events.iter().find_map(|event| if let Event::Failed(problem) = event { Some(problem) } else { None });
    assert!(problem.unwrap().contains("cannot start"), "{problem:?}");
    call.in_vain = true;
    call.hear(Speaker::Me, 1.0, |_| 0.8);
    let start = Instant::now();
    call.live.finish(&mut Text::default(), Duration::from_secs(30));
    assert!(start.elapsed() < Duration::from_secs(10));

    // A model that never finishes loading.
    let stage = Stage::new();
    stage.tell("whisper-live-text-fails", "mute");
    let mut call = Call::of(Live::start(&stand_in(&stage), Options::default(), || {}).unwrap());
    call.hear(Speaker::Others, 1.0, |_| 0.8);
    call.hear(Speaker::Others, 1.0, |_| 0.0);
    let mut text = Text::default();
    let start = Instant::now();
    call.live.finish(&mut text, Duration::from_millis(300));
    assert!(start.elapsed() < Duration::from_secs(10));
    assert!(!text.is_ready && text.phrases.is_empty());
}

#[test]
fn a_program_that_ends_in_the_middle_of_a_call_costs_the_text_and_nothing_else() {
    let stage = Stage::new();
    stage.tell("whisper-live-text-fails", "stops after 1");
    let mut call = Call::of(Live::start(&stand_in(&stage), Options::default(), || {}).unwrap());
    call.live.set_watched(false);
    for _ in 0..3 {
        call.hear(Speaker::Others, 0.8, |_| 0.0);
        call.hear(Speaker::Others, 1.0, |_| 0.8);
    }
    call.hear(Speaker::Others, 1.0, |_| 0.0);
    call.until("the bad news", |events| events.iter().any(|event| matches!(event, Event::Failed(_))));
    let mut text = Text::default();
    call.events.drain(..).for_each(|event| text.apply(event));
    assert_eq!(text.phrases.len(), 1, "{text:?}");
    assert!(text.problem.as_deref().is_some_and(|problem| problem.contains("whisper-live")), "{text:?}");
    call.hear(Speaker::Me, 1.0, |_| 0.8);
    let start = Instant::now();
    call.live.finish(&mut text, Duration::from_secs(30));
    assert!(start.elapsed() < Duration::from_secs(10));

    let stage = Stage::new();
    stage.tell("whisper-live-speech-fails", "stops after 20");
    let mut call = Call::of(Live::start(&stand_in(&stage), Options::default(), || {}).unwrap());
    call.in_vain = true;
    call.hear(Speaker::Others, 3.0, |_| 0.8);
    call.until("the bad news", |events| events.contains(&Event::Failed("whisper-live has ended".into())));
    call.hear(Speaker::Others, 1.0, |_| 0.8);
    let start = Instant::now();
    call.live.finish(&mut Text::default(), Duration::from_secs(30));
    assert!(start.elapsed() < Duration::from_secs(10));
}

/// A call as in `tests/call.rs`, but at the speed of life: how long after the last word does the text appear?
#[test]
#[ignore = "needs a Mac with the Milena voice, ffmpeg, whisper-live and a model, and takes half a minute"]
fn text_appears_while_people_talk() {
    use std::process::Command;
    const TALK: [(Speaker, f64, &str); 5] = [
        (Speaker::Others, 1.0, "Всем привет, давайте начнём. Сегодня хочу решить, что мы берём в ближайший релиз."),
        (Speaker::Me, 7.6, "Привет. Я подготовил два варианта, первый ближе к текущему, второй смелее."),
        (Speaker::Others, 13.2, "Мне важно, чтобы это не замедлило загрузку, у нас и так тяжёлая страница."),
        (Speaker::Me, 19.1, "Картинки грузятся по одной, поэтому страница откроется даже быстрее, чем сейчас."),
        (Speaker::Others, 24.9, "Отлично. А сколько времени займёт редизайн карточки?"),
    ];
    let tools = Tools::find();
    let dir = tempfile::tempdir().unwrap();
    let mut tracks = [vec![0.0f32; 48_000 * 31], vec![0.0f32; 48_000 * 31]];
    for (index, (speaker, start, text)) in TALK.iter().enumerate() {
        let (spoken, sound) = (dir.path().join(format!("{index}.aiff")), dir.path().join(format!("{index}.raw")));
        assert!(
            Command::new("say")
                .args(["-v", "Milena", "-r", "190", "-o"])
                .arg(&spoken)
                .arg(text)
                .status()
                .unwrap()
                .success()
        );
        let mut convert = Command::new(tools.ffmpeg.as_ref().unwrap());
        convert.args(["-v", "error", "-i"]).arg(&spoken).args(["-f", "f32le", "-ac", "1", "-ar", "48000"]).arg(&sound);
        assert!(convert.status().unwrap().success());
        let bytes = std::fs::read(&sound).unwrap();
        for (offset, sample) in bytes.as_chunks::<4>().0.iter().map(|bytes| f32::from_le_bytes(*bytes)).enumerate() {
            let at = (start * 48_000.0) as usize + offset;
            tracks[*speaker as usize][at] += sample;
            // No headphones: the microphone hears the others as well, a little later.
            if *speaker == Speaker::Others {
                tracks[Speaker::Me as usize][at + 4800] += 0.18 * sample;
            }
        }
    }

    let live = Live::start(&tools, Options { language: None, use_gpu: true }, || {}).unwrap();
    live.names().expect("Редизайн карточки товара.".into());
    while live.event() != Some(Event::Ready) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let start = Instant::now();
    let mut phrases = Vec::new();
    let mut drafts = 0;
    for piece in 0..31 * 25 + 50 {
        for speaker in [Speaker::Me, Speaker::Others] {
            let samples: Vec<f32> = tracks[speaker as usize].iter().skip(piece * 1920).take(1920).copied().collect();
            live.input().send(Sound { speaker, samples, rate: 48_000, start: piece as f64 * 0.04 }).unwrap();
        }
        let next = start + Duration::from_millis(40 * (piece as u64 + 1));
        while Instant::now() < next {
            match live.event() {
                Some(Event::Phrase(phrase)) => {
                    let late = start.elapsed().as_secs_f64() - phrase.end_time;
                    println!("{:5.1} {:?} (+{late:.2} s) {}", phrase.start_time, phrase.speaker.unwrap(), phrase.text);
                    phrases.push((late, phrase));
                }
                Some(Event::Draft(speaker, text)) => {
                    drafts += 1;
                    println!("      {:4.1} {speaker:?} … {text}", start.elapsed().as_secs_f64());
                }
                Some(event) => println!("      {event:?}"),
                None => std::thread::sleep(Duration::from_millis(2)),
            }
        }
    }
    let mut turns: Vec<Speaker> = phrases.iter().map(|(_, phrase)| phrase.speaker.unwrap()).collect();
    turns.dedup();
    assert_eq!(turns, TALK.map(|(speaker, ..)| speaker), "who spoke when, without an echo");
    assert!(drafts >= 5);
    let slowest = phrases.iter().map(|(late, _)| *late).fold(0.0, f64::max);
    println!("the slowest phrase took {slowest:.2} s");
    assert!(slowest < 2.0);
}
