//! A call made of tones. A fake model hears speech wherever there is sound, and "recognizes" how long it was.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::ear::{RATE, WINDOW};
use super::*;

struct Loud;

impl Speech for Loud {
    fn judge(&mut self, _: Speaker, samples: &[f32]) -> Result<Vec<f32>> {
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
}

impl Recognizer for Recorded {
    fn recognize(&mut self, samples: &[f32], language: Option<&str>, quick: bool) -> Result<(String, String)> {
        std::thread::sleep(self.takes);
        self.asked.lock().unwrap().push((language.map(str::to_owned), quick));
        Ok(("ru".into(), format!("{:.1} seconds", samples.len() as f64 / f64::from(RATE))))
    }
}

struct Call {
    live: Live,
    rate: u32,
    /// Seconds that have been sent, for "me" and "others".
    time: [f64; 2],
    events: Vec<Event>,
}

impl Call {
    fn new(recognizer: &Recorded) -> Self {
        let recognizer = recognizer.clone();
        let live = Live::with(|| Ok(Box::new(Loud)), move || Ok(Box::new(recognizer)), None, || {});
        Self { live, rate: 48_000, time: [0.0; 2], events: Vec::new() }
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
            self.live.input().send(Sound { speaker, samples, rate: self.rate, start }).unwrap();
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
        for _ in 0..5 {
            call.hear(Speaker::Me, 1.0, |_| 0.8);
            std::thread::sleep(Duration::from_millis(20));
        }
        call.hear(Speaker::Me, 1.0, |_| 0.0);
        assert_eq!(call.phrases(1).len(), 1);
        let quick = recognizer.asked.lock().unwrap().iter().filter(|(_, quick)| *quick).count();
        assert_eq!(quick > 0, watched);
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
    let mut call = Call::new(&Recorded::default());
    for _ in 0..3 {
        call.hear(Speaker::Me, 0.8, |_| 0.0);
        call.hear(Speaker::Me, 0.08, |_| 0.9);
    }
    call.hear(Speaker::Me, 1.0, |_| 0.0);
    assert_eq!(call.phrases(0), []);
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
    let recognizer = Recorded { takes: Duration::from_millis(300), ..Recorded::default() };
    let mut call = Call::new(&recognizer);
    // Without a conversion, so that everything has been heard before the first phrase is written down.
    call.rate = RATE;
    for _ in 0..8 {
        call.hear(Speaker::Others, 0.8, |_| 0.0);
        call.hear(Speaker::Others, 3.0, |_| 0.8);
    }
    call.hear(Speaker::Others, 1.0, |_| 0.0);
    let start = Instant::now();
    while !call.events.contains(&Event::Behind(0)) {
        assert!(start.elapsed() < Duration::from_secs(5));
        call.phrases(0);
    }
    let phrases = call.phrases(2);
    assert!(phrases.len() < 6, "{} phrases one by one", phrases.len());
    assert!(close(phrases.last().unwrap().end_time, 8.0 * 3.8), "everything has been written down");
    assert!(call.events.iter().any(|event| matches!(event, Event::Behind(seconds) if *seconds > 12)));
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
