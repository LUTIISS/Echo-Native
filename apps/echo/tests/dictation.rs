//! Dictation through the surface that the window uses. Nothing of the system is touched: the keys are made up, the
//! sound is the made-up voice of `echo-capture`, `echo-stand-in` plays the speech model in two processes, and what
//! is typed, copied and shown in the bubble is only written down. The clock belongs to the test.
//!
//! The made-up voice is silent for a second and a quarter, then says a phrase of a second and a half, then pauses
//! for a second, and so on. The stand-in writes down the next line of its script for every phrase. A computer that
//! is busy with other tests lets more of them go by before a test ends its dictation, so no test counts on how many
//! phrases it has heard: only on which ones, in which order, and what becomes of them.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use echo::dictation::bubble::{self, Key, PILL, Picture, STRIP, Sign};
use echo::dictation::{
    Around, Dictation, Gestures, HELD, LONGEST, Options, PATIENCE, Phase, Problem, SHOWN, SHOWN_WORDS, SILENCE, WARM,
};
use echo::i18n::Language;
use echo_capture::{Config, Heard, Listener, Microphone, Recorder};
use echo_core::dictation::Fate;
use echo_core::tools::Tools;
use echo_keys::insert::{Clipboard, LineBreak, Way};
use echo_keys::memory::{Memory, Pressure};
use echo_keys::permission::{Denied, Permission, State as Allowed};
use echo_keys::watch::{self, Modifier, Trigger};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;

/// What the stand-in for the speech model writes down, a line for every phrase.
const SCRIPT: [&str; 12] = [
    "Привет, это диктовка.",
    "А это вторая фраза.",
    "Третья идёт следом.",
    "Четвёртая чуть длиннее.",
    "Пятая почти в середине.",
    "Шестая завершает мысль.",
    "Седьмая просто так.",
    "Восьмая на всякий случай.",
    "Девятая про запас.",
    "Десятая уже лишняя.",
    "Одиннадцатая тоже.",
    "Двенадцатая последняя.",
];
const KEYS: Way = Way::Keys { line_break: LineBreak::ShiftEnter };

/// Which lines of the script a text is made of. Whatever was heard, the text has every phrase once and in order,
/// with one space between them and one at the end, and nothing else.
fn lines_of(text: &str) -> std::ops::Range<usize> {
    for from in 0..SCRIPT.len() {
        for to in from + 1..=SCRIPT.len() {
            if text == SCRIPT[from..to].join(" ") + " " {
                return from..to;
            }
        }
    }
    panic!("{text:?} is not made of phrases of the script, each once, in order and with a space after it");
}

/// Every folder in which a recorder was opened, by any test of this file.
static OPENED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn made_up_microphone(config: Config) -> anyhow::Result<Recorder> {
    OPENED.lock().unwrap_or_else(PoisonError::into_inner).push(config.dir.clone());
    Recorder::start_made_up(config)
}

/// A microphone in a room where nobody says anything: the level meter moves, and what is passed on is silence.
fn silent_microphone(mut config: Config) -> anyhow::Result<Recorder> {
    if let Some(passes_on) = config.listener.take() {
        let silent: Listener = Arc::new(move |heard: Heard| {
            let silence = vec![0.0; heard.samples.len()];
            passes_on(Heard { samples: &silence, ..heard });
        });
        config.listener = Some(silent);
    }
    made_up_microphone(config)
}

/// How the keys that Echo presses behave.
#[derive(Clone, Copy)]
enum Typing {
    Works,
    /// The system has taken the permission away since it was looked at.
    Denied,
    /// The program in front does not take them.
    Broken,
}

/// What a seam and the test both hold on to.
type Shared<T> = Arc<Mutex<T>>;

/// A computer with Echo on it, and a user at its keys.
struct Desk {
    dictation: Dictation,
    _dir: tempfile::TempDir,
    /// Echo's own folder.
    data: PathBuf,
    /// Where the stand-in for the speech model lies, with the files that steer it.
    models: PathBuf,
    tools: Tools,
    /// The keyboard: where gestures come from, once somebody listens.
    keys: Shared<Option<Sender<watch::Event>>>,
    /// The gestures that the system was asked for.
    asked: Shared<Vec<Vec<Trigger>>>,
    hears: Arc<AtomicBool>,
    typed: Shared<Vec<(String, Way)>>,
    copied: Shared<Vec<String>>,
    pictures: Shared<Vec<Picture>>,
    typing: Shared<Typing>,
    may_type: Arc<AtomicBool>,
    can_copy: Arc<AtomicBool>,
    memory: Shared<Option<Memory>>,
    call: bool,
    now: Instant,
}

impl Desk {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        // Names that no code page of Windows can spell.
        let (data, models) = (dir.path().join("Данные 日本語"), dir.path().join("Модели"));
        std::fs::create_dir_all(&models).unwrap();
        Self::in_folders(dir, data, models)
    }

    fn in_folders(dir: tempfile::TempDir, data: PathBuf, models: PathBuf) -> Self {
        let program = echo_stand_in::place(&models, "whisper-live");
        let model = models.join("ggml-модель.bin");
        std::fs::write(&model, "a model").unwrap();
        std::fs::write(models.join("whisper-live-says"), SCRIPT.join("\n") + "\n").unwrap();
        let tools = Tools { live: Some(program), vad: Some(model.clone()), model: Some(model), ..Tools::default() };

        let mut dictation = Dictation::made_up(&data, || {});
        dictation.recorder = made_up_microphone;
        let keys: Shared<Option<Sender<watch::Event>>> = Arc::default();
        let asked: Shared<Vec<Vec<Trigger>>> = Arc::default();
        let hears = Arc::new(AtomicBool::new(true));
        dictation.watcher = Box::new({
            let (keys, asked, hears) = (keys.clone(), asked.clone(), hears.clone());
            move |triggers| {
                asked.lock().unwrap().push(triggers.to_vec());
                if !hears.load(Ordering::Relaxed) {
                    return Err(Denied(Permission::Watching).into());
                }
                let (sender, events) = mpsc::channel();
                *keys.lock().unwrap() = Some(sender);
                Ok(Gestures { events, keeper: None })
            }
        });
        let typed: Shared<Vec<(String, Way)>> = Arc::default();
        let typing = Arc::new(Mutex::new(Typing::Works));
        dictation.inserter = Arc::new({
            let (typed, typing) = (typed.clone(), typing.clone());
            move |text, way| match *typing.lock().unwrap() {
                Typing::Works => {
                    typed.lock().unwrap().push((text.to_owned(), way));
                    Ok(Clipboard::Untouched)
                }
                Typing::Denied => Err(Denied(Permission::Typing).into()),
                Typing::Broken => anyhow::bail!("the program in front takes no keys"),
            }
        });
        let copied: Shared<Vec<String>> = Arc::default();
        let can_copy = Arc::new(AtomicBool::new(true));
        dictation.copier = Arc::new({
            let (copied, can_copy) = (copied.clone(), can_copy.clone());
            move |text| {
                if !can_copy.load(Ordering::Relaxed) {
                    anyhow::bail!("the clipboard is locked");
                }
                copied.lock().unwrap().push(text.to_owned());
                Ok(())
            }
        });
        let may_type = Arc::new(AtomicBool::new(true));
        dictation.permission = Box::new({
            let may_type = may_type.clone();
            move |_| if may_type.load(Ordering::Relaxed) { Allowed::Allowed } else { Allowed::Missing }
        });
        let memory: Shared<Option<Memory>> = Arc::default();
        dictation.memory = Box::new({
            let memory = memory.clone();
            move || *memory.lock().unwrap()
        });
        let pictures: Shared<Vec<Picture>> = Arc::default();
        dictation.bubble = Box::new({
            let pictures = pictures.clone();
            move |picture| pictures.lock().unwrap().push(picture.clone())
        });
        dictation.configure(Options { enabled: true, language: Language::Russian, ..Options::default() });
        Self {
            dictation,
            _dir: dir,
            data,
            models,
            tools,
            keys,
            asked,
            hears,
            typed,
            copied,
            pictures,
            typing,
            may_type,
            can_copy,
            memory,
            call: false,
            now: Instant::now(),
        }
    }

    /// One step of the window.
    fn step(&mut self) {
        self.dictation.work(&Around { now: self.now, call: self.call, tools: &self.tools });
    }

    /// Lets the window work until something has happened, but not forever.
    fn until(&mut self, what: &str, mut happened: impl FnMut(&mut Self) -> bool) {
        let start = Instant::now();
        loop {
            self.step();
            if happened(self) {
                return;
            }
            let (state, shown) = (self.dictation.state(), self.phases());
            assert!(start.elapsed() < Duration::from_secs(30), "{what} did not happen: {state:?}, shown {shown:?}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Lets the window work for a moment in which nothing should happen.
    fn a_moment(&mut self) {
        let start = Instant::now();
        self.until("a moment", |_| start.elapsed() >= Duration::from_millis(300));
    }

    fn phase(&self) -> Phase {
        self.dictation.state().phase
    }

    /// The clock of the test moves on.
    fn later(&mut self, time: Duration) {
        self.now += time;
        self.step();
    }

    fn key(&mut self, trigger: Trigger, phase: watch::Phase, held: Duration) {
        self.until("somebody who listens to the keys", |desk| desk.keys.lock().unwrap().is_some());
        let keys = self.keys.lock().unwrap();
        keys.as_ref().unwrap().send(watch::Event { trigger, phase, held }).unwrap();
    }

    /// The second press of a double tap goes down.
    fn down(&mut self) {
        self.key(Trigger::default(), watch::Phase::Began, Duration::ZERO);
    }

    /// And comes up after so long.
    fn up(&mut self, held: Duration) {
        self.key(Trigger::default(), watch::Phase::Ended, held);
    }

    /// Option twice, quickly.
    fn tap_twice(&mut self) {
        self.down();
        self.up(Duration::from_millis(90));
    }

    /// The user begins to talk, and the model has found half a second of speech in it. Half a second on the clock
    /// would not do: a computer that is busy hands the sound over late, and a dictation that ends with a tenth of
    /// a second of voice has heard nothing.
    fn talk(&mut self) {
        self.until("the microphone", |desk| desk.phase() == Phase::Listening);
        self.until("the voice", |desk| desk.dictation.state().level > 0.5);
        let before = self.dictation.heard();
        self.until("half a second of talk", |desk| desk.dictation.heard() >= before + Duration::from_millis(500));
    }

    /// The user goes on talking for so long on the clock of the test. The clock moves in steps that are shorter
    /// than the silence that ends a dictation, and Echo has heard the voice again before the next one.
    fn talk_on(&mut self, time: Duration) {
        let mut left = time;
        while !left.is_zero() {
            let step = left.min(Duration::from_secs(25));
            self.until("the voice", |desk| desk.phase() == Phase::Listening && desk.dictation.state().quiet == 0);
            self.later(step);
            left -= step;
        }
    }

    /// Nobody says anything any more: the clock runs on until the dictation has ended by itself.
    fn fall_silent(&mut self) {
        self.until("the end in silence", |desk| {
            desk.now += SILENCE;
            desk.phase() != Phase::Listening
        });
    }

    /// A whole dictation with the usual keys: two taps, some words, two taps.
    fn dictate(&mut self) {
        self.tap_twice();
        self.talk();
        self.tap_twice();
    }

    fn typed(&self) -> Vec<(String, Way)> {
        self.typed.lock().unwrap().clone()
    }

    /// So many texts have been typed, and Echo has seen the last of them arrive. Returns the lines of the script
    /// that the last one is made of.
    fn arrive(&mut self, count: usize) -> std::ops::Range<usize> {
        self.until("the text", |desk| desk.typed().len() == count);
        self.until("the tick", |desk| desk.phase() == Phase::Inserted);
        let (text, way) = self.typed().pop().unwrap();
        assert_eq!(way, KEYS, "as keys");
        lines_of(&text)
    }

    fn copied(&self) -> Vec<String> {
        self.copied.lock().unwrap().clone()
    }

    /// The phases that the bubble has shown, each once.
    fn phases(&self) -> Vec<Phase> {
        let mut phases: Vec<Phase> = self.pictures.lock().unwrap().iter().map(|picture| picture.phase).collect();
        phases.dedup();
        phases
    }

    fn last_picture(&self) -> Option<Picture> {
        self.pictures.lock().unwrap().last().cloned()
    }

    /// How often the microphone of this desk was opened.
    fn opened(&self) -> usize {
        OPENED.lock().unwrap_or_else(PoisonError::into_inner).iter().filter(|dir| dir.starts_with(&self.data)).count()
    }

    /// What the recorders have on disk right now.
    fn sound_on_disk(&self) -> Vec<PathBuf> {
        let folders = std::fs::read_dir(self.data.join("dictation")).into_iter().flatten().flatten();
        folders.map(|folder| folder.path()).collect()
    }

    /// The history as text and what became of it, newest first.
    fn history(&self) -> Vec<(String, Fate)> {
        self.dictation.history.items().iter().map(|item| (item.text.clone(), item.fate)).collect()
    }

    /// What the stand-in for the speech model was started with and asked.
    fn model_heard(&self, beginning: &str) -> usize {
        let heard = std::fs::read_to_string(self.models.join("whisper-live-heard")).unwrap_or_default();
        heard.lines().filter(|line| line.starts_with(beginning)).count()
    }

    /// How often the model was asked for a look at half a phrase, which is what a draft is.
    fn drafts(&self) -> usize {
        let heard = std::fs::read_to_string(self.models.join("whisper-live-heard")).unwrap_or_default();
        heard.lines().filter(|line| line.starts_with("text ") && line.split(' ').nth(2) == Some("768")).count()
    }

    fn tell_the_model(&self, file: &str, text: &str) {
        std::fs::write(self.models.join(file), text).unwrap();
    }
}

// From the key to the text

#[test]
fn two_taps_begin_a_dictation_and_two_more_put_what_was_said_where_the_cursor_is() {
    let mut desk = Desk::new();
    desk.step();
    assert_eq!(desk.phases(), [], "nothing is shown before anything happens");
    assert_eq!(desk.opened(), 0, "and no microphone is open before the gesture");
    desk.tap_twice();
    desk.talk();
    // The bubble shows the key that ends it.
    let listening = desk.last_picture().unwrap();
    assert_eq!((listening.phase, &listening.sign), (Phase::Listening, &Sign::Key { key: Key::Option, times: 2 }));
    assert_eq!((listening.language.as_str(), listening.dark, listening.strip), ("ru", true, false));
    assert_eq!(desk.typed(), [], "nothing is typed while the user talks");

    desk.tap_twice();
    let said = desk.arrive(1);
    assert_eq!(said.start, 0, "from the first word on, with a space for the next words to follow");
    assert_eq!(desk.phases(), [Phase::Opening, Phase::Listening, Phase::Writing, Phase::Inserted]);
    assert_eq!(desk.history(), [(desk.typed()[0].0.clone(), Fate::Inserted)]);
    assert_eq!(desk.copied(), [] as [String; 0], "the clipboard is left alone");
    assert_eq!(desk.opened(), 1);

    // The bubble goes away by itself, and the window comes back in time to take it away.
    assert_eq!(desk.dictation.again_in(), Some(SHOWN));
    desk.later(SHOWN - Duration::from_millis(1));
    assert_eq!(desk.phase(), Phase::Inserted);
    desk.later(Duration::from_millis(1));
    assert_eq!((desk.phase(), desk.phases().last()), (Phase::Idle, Some(&Phase::Idle)));
}

#[test]
fn a_second_tap_that_is_held_ends_the_dictation_when_the_key_comes_up() {
    let mut desk = Desk::new();
    desk.down();
    desk.talk();
    assert_eq!(desk.typed(), []);
    desk.up(HELD + Duration::from_millis(1));
    let first = desk.arrive(1);
    assert_eq!(first.start, 0);

    // A press that is no longer than a tap leaves the dictation on, however long the user talks after it.
    desk.down();
    desk.up(HELD);
    desk.talk();
    desk.a_moment();
    assert_eq!((desk.phase(), desk.typed().len()), (Phase::Listening, 1));
    desk.tap_twice();
    assert_eq!(desk.arrive(2).start, first.end, "the next words, and none of them twice");
}

#[test]
fn a_key_that_is_held_listens_for_as_long_as_it_is_down() {
    let mut desk = Desk::new();
    desk.step();
    let globe = Trigger::hold(Modifier::Globe);
    desk.dictation.configure(Options { triggers: vec![globe], ..desk.dictation.options().clone() });
    desk.step();
    assert_eq!(*desk.asked.lock().unwrap(), [vec![Trigger::default()], vec![globe]], "the system is asked for it");

    desk.key(globe, watch::Phase::Began, Duration::from_millis(200));
    desk.talk();
    assert_eq!(desk.last_picture().unwrap().sign, Sign::Key { key: Key::Globe, times: 1 });
    // However short: a hold ends when the key comes up.
    desk.key(globe, watch::Phase::Ended, Duration::from_millis(250));
    assert_eq!(desk.arrive(1).start, 0);
}

#[test]
fn the_key_combination_begins_and_ends_a_dictation_and_without_the_permission_the_text_is_copied() {
    let mut desk = Desk::new();
    // The system lets Echo neither hear the gesture nor type.
    desk.hears.store(false, Ordering::Relaxed);
    desk.may_type.store(false, Ordering::Relaxed);
    desk.dictation.configure(Options { shortcut: Some("Ctrl+Option+D".into()), ..desk.dictation.options().clone() });
    desk.step();
    assert!(!desk.dictation.state().hears_gesture);

    desk.dictation.toggle();
    desk.talk();
    assert_eq!(desk.last_picture().unwrap().sign, Sign::Words("Ctrl+Option+D".into()));
    desk.dictation.toggle();
    desk.until("the words about it", |desk| desk.phase() == Phase::Copied);
    assert_eq!(desk.copied().len(), 1);
    assert_eq!(lines_of(&desk.copied()[0]).start, 0, "the same text that would have been typed");
    assert_eq!(desk.typed(), [], "no key is pressed without the permission");
    assert_eq!(desk.dictation.state().problem, None, "this is how it works without the permission, not a failure");
    assert_eq!(desk.history(), [(desk.copied()[0].clone(), Fate::Copied)], "kept, and marked as copied");
    // The words stay long enough to be read.
    desk.later(SHOWN_WORDS - Duration::from_millis(1));
    assert_eq!(desk.phase(), Phase::Copied);
    desk.later(Duration::from_millis(1));
    assert_eq!(desk.phase(), Phase::Idle);
}

#[test]
fn the_gesture_is_asked_for_again_until_the_system_allows_it() {
    let mut desk = Desk::new();
    desk.hears.store(false, Ordering::Relaxed);
    desk.step();
    desk.step();
    assert_eq!(desk.asked.lock().unwrap().len(), 1, "not in every step");
    assert_eq!(desk.dictation.again_in(), Some(Duration::from_secs(5)), "the window comes back to ask again");
    // The user gives the permission in the settings of the system.
    desk.hears.store(true, Ordering::Relaxed);
    desk.later(Duration::from_secs(4));
    assert!(!desk.dictation.state().hears_gesture);
    desk.later(Duration::from_secs(1));
    assert!(desk.dictation.state().hears_gesture, "without a restart of Echo");
    assert_eq!(desk.dictation.again_in(), None, "and then the window is left alone until a key comes");
    desk.dictate();
    desk.arrive(1);
}

// Throwing away

#[test]
fn another_key_during_the_gesture_throws_away_what_was_heard() {
    let mut desk = Desk::new();
    desk.down();
    desk.talk();
    // Option+E after all: the user is typing.
    desk.key(Trigger::default(), watch::Phase::Cancelled, Duration::from_secs(2));
    desk.until("the end", |desk| desk.phase() == Phase::Idle && desk.sound_on_disk().is_empty());
    desk.a_moment();
    assert_eq!((desk.typed(), desk.copied(), desk.history()), (vec![], vec![], vec![]));
    assert_eq!(desk.phases(), [Phase::Opening, Phase::Listening, Phase::Idle], "the bubble goes without a word");
    assert_eq!(desk.dictation.state().problem, None);

    // The next dictation is not mixed up with the one that was thrown away: its first words went with that one.
    desk.dictate();
    assert!(desk.arrive(1).start >= 1, "{:?}", desk.typed());
}

#[test]
fn escape_throws_away_what_is_being_said_and_what_is_still_being_written_down() {
    let mut desk = Desk::new();
    desk.tap_twice();
    desk.talk();
    desk.dictation.cancel();
    desk.until("the end", |desk| desk.phase() == Phase::Idle && desk.sound_on_disk().is_empty());
    desk.a_moment();
    assert_eq!((desk.typed(), desk.history()), (vec![], vec![]));

    // The model takes its time over the last words, and the user changes their mind meanwhile.
    desk.tell_the_model("whisper-live-takes", "700");
    desk.tap_twice();
    desk.talk();
    desk.tap_twice();
    desk.until("the writing", |desk| desk.phase() == Phase::Writing);
    desk.dictation.cancel();
    desk.step();
    assert_eq!(desk.phase(), Phase::Idle);
    let start = Instant::now();
    desk.until("the model", |_| start.elapsed() >= Duration::from_millis(1500));
    assert_eq!((desk.typed(), desk.copied(), desk.history()), (vec![], vec![], vec![]));
}

// Refusals

#[test]
fn during_a_call_no_dictation_begins_and_one_that_runs_ends_and_the_bubble_says_why() {
    let mut desk = Desk::new();
    desk.call = true;
    desk.tap_twice();
    desk.until("the words", |desk| desk.phase() == Phase::Refused(Problem::Call));
    assert_eq!(desk.opened(), 0, "the microphone belongs to the call");
    assert_eq!(desk.model_heard(""), 0, "and the memory as well: no second speech model is started");
    assert_eq!(desk.dictation.state().problem, Some(Problem::Call));
    desk.later(SHOWN_WORDS);
    assert_eq!(desk.phase(), Phase::Idle);
    assert_eq!(desk.dictation.state().problem, Some(Problem::Call), "a screen can still say why");

    // A call that begins in the middle of a dictation.
    desk.call = false;
    desk.tap_twice();
    desk.talk();
    assert_eq!(desk.dictation.state().problem, None, "a new dictation is a new try");
    desk.call = true;
    desk.until("the words", |desk| desk.phase() == Phase::Refused(Problem::Call));
    desk.until("the microphone to close", |desk| desk.sound_on_disk().is_empty());
    desk.a_moment();
    assert_eq!((desk.typed(), desk.history()), (vec![], vec![]));
    // The speech model of dictation makes room for the one of the call.
    desk.later(SHOWN_WORDS);
    desk.until("the model to go", |desk| desk.dictation.again_in().is_none());
}

#[test]
fn with_too_little_memory_no_dictation_begins_and_with_little_it_does() {
    const GB: u64 = 1 << 30;
    let mut desk = Desk::new();
    // A model of 1.6 GB, as the real one is.
    std::fs::File::create(desk.tools.model.as_ref().unwrap()).unwrap().set_len(1600 << 20).unwrap();
    *desk.memory.lock().unwrap() = Some(Memory { total: 8 * GB, ready: GB / 2, limit: GB, pressure: Pressure::Normal });
    desk.tap_twice();
    desk.until("the words", |desk| desk.phase() == Phase::Refused(Problem::Memory));
    assert_eq!((desk.opened(), desk.model_heard("")), (0, 0), "neither the microphone nor the model is touched");

    // Tight: the computer may be slow for a while, and the dictation goes on.
    *desk.memory.lock().unwrap() =
        Some(Memory { total: 8 * GB, ready: 2 * GB, limit: 4 * GB, pressure: Pressure::Normal });
    desk.dictate();
    desk.arrive(1);

    // Once the model is in memory, nobody asks whether it would still fit.
    *desk.memory.lock().unwrap() = Some(Memory { total: 8 * GB, ready: 0, limit: 0, pressure: Pressure::Critical });
    desk.dictate();
    desk.arrive(2);
}

#[test]
fn without_a_speech_model_no_dictation_begins() {
    let mut desk = Desk::new();
    let whole = desk.tools.clone();
    for missing in [
        Tools { model: None, ..whole.clone() },
        Tools { live: None, ..whole.clone() },
        Tools { vad: None, ..whole.clone() },
    ] {
        desk.tools = missing;
        desk.tap_twice();
        desk.until("the words", |desk| desk.phase() == Phase::Refused(Problem::Model));
        desk.later(SHOWN_WORDS);
        assert_eq!(desk.phase(), Phase::Idle);
    }
    assert_eq!((desk.opened(), desk.model_heard("")), (0, 0));
    // The model has been downloaded meanwhile.
    desk.tools = whole;
    desk.dictate();
    desk.arrive(1);
}

#[test]
fn a_microphone_that_cannot_be_opened_is_said_in_words() {
    let mut desk = Desk::new();
    desk.dictation.recorder = |_| anyhow::bail!("no device");
    desk.tap_twice();
    desk.until("the words", |desk| desk.phase() == Phase::Refused(Problem::Microphone));
    assert_eq!(desk.phases(), [Phase::Opening, Phase::Refused(Problem::Microphone)]);
    desk.until("the folder to go", |desk| desk.sound_on_disk().is_empty());

    // The user lets go before the system has said no.
    desk.later(SHOWN_WORDS);
    desk.dictation.recorder = |_| {
        std::thread::sleep(Duration::from_millis(300));
        anyhow::bail!("no device")
    };
    desk.down();
    desk.until("the opening", |desk| desk.phase() == Phase::Opening);
    desk.up(Duration::from_secs(1));
    desk.until("the words", |desk| desk.phase() == Phase::Refused(Problem::Microphone));
    assert_eq!((desk.typed(), desk.history()), (vec![], vec![]));

    // With a microphone it works again.
    desk.dictation.recorder = made_up_microphone;
    desk.dictate();
    desk.arrive(1);
}

#[test]
fn a_dictation_in_which_nothing_was_said_puts_nothing_in_and_says_so() {
    let mut desk = Desk::new();
    desk.dictation.recorder = silent_microphone;
    desk.tap_twice();
    desk.until("the microphone", |desk| desk.phase() == Phase::Listening);
    desk.a_moment();
    desk.tap_twice();
    desk.until("the words", |desk| desk.phase() == Phase::Refused(Problem::Nothing));
    desk.a_moment();
    assert_eq!((desk.typed(), desk.copied(), desk.history()), (vec![], vec![], vec![]), "no empty text anywhere");
    assert_eq!(desk.phases(), [Phase::Opening, Phase::Listening, Phase::Writing, Phase::Refused(Problem::Nothing)]);
    assert_eq!(desk.model_heard("text auto "), 0, "the model was never asked for a word");
}

#[test]
fn a_text_that_cannot_be_typed_is_left_on_the_clipboard_and_the_bubble_says_so() {
    let mut desk = Desk::new();
    *desk.typing.lock().unwrap() = Typing::Broken;
    desk.dictate();
    desk.until("the words", |desk| desk.phase() == Phase::Refused(Problem::Typing));
    assert_eq!((desk.typed().len(), desk.copied().len()), (0, 1));
    let first = lines_of(&desk.copied()[0]);
    assert_eq!(first.start, 0);
    assert_eq!(desk.history(), [(desk.copied()[0].clone(), Fate::Copied)]);

    // The permission was taken away in the very moment of typing: that is no failure, only another way.
    *desk.typing.lock().unwrap() = Typing::Denied;
    desk.dictate();
    desk.until("the words", |desk| desk.phase() == Phase::Copied);
    assert_eq!(desk.copied().len(), 2);
    let second = lines_of(&desk.copied()[1]);
    assert_eq!(second.start, first.end);

    // Neither keys nor clipboard. The text is still not lost.
    *desk.typing.lock().unwrap() = Typing::Broken;
    desk.can_copy.store(false, Ordering::Relaxed);
    desk.dictate();
    desk.until("the words", |desk| desk.phase() == Phase::Refused(Problem::Clipboard));
    assert_eq!((desk.copied().len(), desk.history().len()), (2, 3));
    let (kept, fate) = desk.history()[0].clone();
    assert_eq!((lines_of(&kept).start, fate), (second.end, Fate::Kept), "in the history, and nowhere else");
}

#[test]
fn a_speech_model_that_gives_up_is_said_in_words_and_the_next_dictation_gets_a_new_one() {
    let mut desk = Desk::new();
    // It loads and then cannot work.
    desk.tell_the_model("whisper-live-text-fails", "stops after 0");
    desk.tap_twice();
    desk.until("the words", |desk| desk.phase() == Phase::Refused(Problem::Recognition));
    desk.until("the microphone to close", |desk| desk.sound_on_disk().is_empty());
    assert_eq!((desk.typed(), desk.history()), (vec![], vec![]));

    desk.tell_the_model("whisper-live-text-fails", "");
    desk.later(SHOWN_WORDS);
    desk.dictate();
    assert_eq!(desk.arrive(1).start, 0);
    assert_eq!(desk.model_heard("text gpu ready"), 2, "the one that gave up is not asked again");
}

/// A model that hangs, or a computer that is far too slow for it.
#[test]
fn a_speech_model_that_never_answers_is_given_up_after_a_minute() {
    let mut desk = Desk::new();
    desk.tell_the_model("whisper-live-text-fails", "mute");
    desk.dictate();
    desk.until("the writing", |desk| desk.phase() == Phase::Writing);
    desk.until("the microphone to close", |desk| desk.sound_on_disk().is_empty());
    desk.a_moment();
    desk.later(PATIENCE);
    assert_eq!(desk.phase(), Phase::Writing, "a slow computer gets its minute");
    desk.later(Duration::from_millis(1));
    assert_eq!(desk.phase(), Phase::Refused(Problem::Recognition));
    assert_eq!((desk.typed(), desk.copied(), desk.history()), (vec![], vec![], vec![]));

    // The next dictation gets a model of its own, and that one answers.
    desk.tell_the_model("whisper-live-text-fails", "");
    desk.later(SHOWN_WORDS);
    desk.dictate();
    assert_eq!(desk.arrive(1).start, 0);
}

// Limits

#[test]
fn a_dictation_ends_by_itself_after_five_minutes_and_its_text_is_put_in() {
    let mut desk = Desk::new();
    desk.tap_twice();
    desk.talk_on(LONGEST - Duration::from_millis(1));
    assert_eq!(desk.phase(), Phase::Listening, "talk without an end is no silence");
    assert_eq!(desk.dictation.state().seconds, 299, "the bubble counts along");
    desk.later(Duration::from_millis(1));
    assert_ne!(desk.phase(), Phase::Listening);
    assert_eq!(desk.arrive(1).start, 0);
    assert_eq!(desk.history().len(), 1);
}

#[test]
fn half_a_minute_of_silence_ends_a_dictation_and_nothing_is_put_in() {
    let mut desk = Desk::new();
    desk.dictation.recorder = silent_microphone;
    desk.tap_twice();
    desk.until("the microphone", |desk| desk.phase() == Phase::Listening);
    desk.later(SILENCE - Duration::from_millis(1));
    assert_eq!((desk.phase(), desk.dictation.state().quiet), (Phase::Listening, 29));
    desk.later(Duration::from_millis(1));
    desk.until("the words", |desk| desk.phase() == Phase::Refused(Problem::Nothing));
    assert_eq!((desk.typed(), desk.history()), (vec![], vec![]));
    desk.later(SHOWN_WORDS);

    // Something was said, and then nothing more. Half a minute later the cursor may be anywhere, so the words go
    // into the history and nowhere else.
    desk.dictation.recorder = made_up_microphone;
    desk.tap_twice();
    desk.talk();
    desk.fall_silent();
    desk.until("the words", |desk| desk.phase() == Phase::Refused(Problem::Silence));
    assert_eq!((desk.typed(), desk.copied()), (vec![], vec![]));
    assert_eq!(desk.history().len(), 1);
    let (kept, fate) = desk.history()[0].clone();
    assert_eq!((lines_of(&kept).start, fate), (0, Fate::Kept));
}

// One after another

#[test]
fn a_new_dictation_begins_while_the_one_before_is_still_written_down_and_the_texts_come_in_order() {
    let mut desk = Desk::new();
    desk.tell_the_model("whisper-live-takes", "500");
    desk.dictation.toggle();
    desk.talk();
    desk.dictation.toggle();
    desk.until("the writing", |desk| desk.phase() == Phase::Writing);
    assert_eq!(desk.typed(), []);
    // The user goes on at once.
    desk.dictation.toggle();
    desk.step();
    assert_eq!(desk.phase(), Phase::Opening, "the bubble shows the dictation that listens");
    desk.until("the first text", |desk| !desk.typed().is_empty());
    assert!(matches!(desk.phase(), Phase::Opening | Phase::Listening), "typed while the next one is heard");
    desk.talk();
    desk.dictation.toggle();
    desk.until("the second text", |desk| desk.typed().len() == 2);
    let (first, second) = (lines_of(&desk.typed()[0].0), lines_of(&desk.typed()[1].0));
    assert_eq!((first.start, second.start), (0, first.end), "each phrase once, in the order in which it was said");
    desk.until("the history", |desk| desk.history().len() == 2);
    let both = [(desk.typed()[1].0.clone(), Fate::Inserted), (desk.typed()[0].0.clone(), Fate::Inserted)];
    assert_eq!(desk.history(), both);
}

/// A slow computer: the model is still busy with the first dictation when the second one has ended, so both wait
/// for it together.
#[test]
fn two_dictations_that_wait_for_a_slow_model_are_still_two_texts() {
    let mut desk = Desk::new();
    desk.tell_the_model("whisper-live-takes", "2500");
    desk.dictation.toggle();
    desk.talk();
    // The first one is the longer of the two.
    let start = Instant::now();
    desk.until("more talk", |_| start.elapsed() >= Duration::from_millis(2500));
    desk.dictation.toggle();
    desk.dictation.toggle();
    desk.talk();
    desk.dictation.toggle();
    desk.until("both texts", |desk| desk.typed().len() == 2);
    let (first, second) = (lines_of(&desk.typed()[0].0), lines_of(&desk.typed()[1].0));
    assert_eq!((first.start, second.start), (0, first.end), "nothing of the second has gone into the first");
    // Nobody reads along while a dictation is said, so the model was never asked for a look at half a phrase,
    // though the first dictation had a whole one in it.
    assert_eq!(desk.drafts(), 0);
}

#[test]
fn nothing_is_typed_while_the_key_of_the_gesture_is_still_down() {
    let mut desk = Desk::new();
    desk.tap_twice();
    desk.talk();
    // The second tap of the end goes down and stays down. Typed now, the text would arrive as commands.
    desk.down();
    desk.until("the writing", |desk| desk.phase() == Phase::Writing);
    desk.a_moment();
    assert_eq!(desk.typed(), []);
    assert_eq!(desk.dictation.again_in(), Some(Duration::from_millis(100)), "the window keeps looking for the key");
    desk.up(Duration::from_millis(800));
    desk.arrive(1);

    // A key whose release was never told does not hold a text back forever.
    desk.tap_twice();
    desk.talk();
    desk.down();
    desk.a_moment();
    assert_eq!(desk.typed().len(), 1);
    desk.later(Duration::from_secs(3));
    desk.arrive(2);
}

// The model and the disk

#[test]
fn the_speech_model_stays_for_a_few_minutes_after_a_dictation_and_is_let_go_then() {
    let mut desk = Desk::new();
    desk.dictate();
    let first = desk.arrive(1);
    desk.later(SHOWN);
    assert_eq!(desk.phase(), Phase::Idle);
    assert_eq!(desk.dictation.again_in(), Some(WARM - SHOWN), "the window comes back to let the model go");
    // A minute later the next dictation finds the model where it was.
    desk.later(Duration::from_secs(60));
    desk.dictate();
    assert_eq!(desk.arrive(2).start, first.end, "it goes on in its script");
    assert_eq!((desk.model_heard("text gpu ready"), desk.model_heard("speech ready")), (1, 1));

    desk.later(SHOWN);
    desk.later(WARM - SHOWN - Duration::from_millis(1));
    assert!(desk.dictation.again_in().is_some());
    desk.later(Duration::from_millis(1));
    assert_eq!(desk.dictation.again_in(), None, "the memory has come back, and the window is left alone");
    desk.dictate();
    assert_eq!(desk.arrive(3).start, 0, "a new model begins its script anew");
    assert_eq!((desk.model_heard("text gpu ready"), desk.model_heard("speech ready")), (2, 2));

    // Another language in the settings is another model, as soon as nothing is on its way.
    assert_eq!(desk.model_heard("text de 0 "), 0);
    desk.dictation.configure(Options { spoken: Some("de".into()), ..desk.dictation.options().clone() });
    desk.later(SHOWN);
    desk.dictate();
    desk.arrive(4);
    assert_eq!(desk.model_heard("text gpu ready"), 3);
    assert!(desk.model_heard("text de 0 ") >= 1, "and it is asked in that language");
}

#[test]
fn the_sound_of_a_dictation_lies_in_echos_own_folder_and_is_gone_when_the_dictation_ends() {
    let dir = tempfile::tempdir().unwrap();
    let (data, models) = (dir.path().join("Данные"), dir.path().join("Модели"));
    // An Echo that died in the middle of a dictation has left its sound behind.
    let left = data.join("dictation").join("4711-3");
    // And this very Echo is in the middle of one: its sound is not a leftover.
    let mine = data.join("dictation").join(format!("{}-900", std::process::id()));
    for folder in [&left, &mine, &models] {
        std::fs::create_dir_all(folder).unwrap();
    }
    std::fs::write(left.join("mic.wav"), "somebody's words").unwrap();
    let mut desk = Desk::in_folders(dir, data, models);
    desk.until("the leftovers to go", |_| !left.exists());
    desk.a_moment();
    assert!(mine.is_dir(), "what this Echo has begun is left alone");
    std::fs::remove_dir(&mine).unwrap();
    assert_eq!(desk.sound_on_disk(), [] as [PathBuf; 0]);

    desk.tap_twice();
    desk.talk();
    let sound = desk.sound_on_disk();
    assert_eq!(sound.len(), 1, "{sound:?}");
    assert!(sound[0].starts_with(&desk.data) && sound[0].join("mic.wav").is_file(), "{sound:?}");
    desk.tap_twice();
    desk.until("the text", |desk| !desk.typed().is_empty());
    assert_eq!(desk.sound_on_disk(), [] as [PathBuf; 0], "gone before the text is typed");
    // The history is the only thing that stays, next to the folder and not in it.
    desk.arrive(1);
    assert!(desk.data.join("dictations.json").is_file());
}

#[test]
fn dictation_that_is_switched_off_hears_no_key_and_opens_no_microphone() {
    // A new engine is off until somebody has told it what the settings say.
    assert!(!Options::default().enabled);
    let mut desk = Desk::new();
    desk.dictation.configure(Options { enabled: false, strip: true, ..desk.dictation.options().clone() });
    desk.step();
    desk.dictation.toggle();
    desk.a_moment();
    assert_eq!((desk.phase(), desk.opened(), desk.phases()), (Phase::Idle, 0, vec![]));
    assert_eq!(desk.asked.lock().unwrap().len(), 0, "the system is not even asked for the keys");
    assert_eq!(desk.dictation.again_in(), None);

    // Switched off in the middle of a dictation: the microphone closes, and nothing is typed.
    desk.dictation.configure(Options { enabled: true, strip: false, ..desk.dictation.options().clone() });
    desk.tap_twice();
    desk.talk();
    desk.dictation.configure(Options { enabled: false, ..desk.dictation.options().clone() });
    desk.until("the end", |desk| desk.phase() == Phase::Idle && desk.sound_on_disk().is_empty());
    desk.a_moment();
    assert_eq!((desk.typed(), desk.history()), (vec![], vec![]));
}

// What a screen and the bubble are told

#[test]
fn a_screen_is_told_what_the_bubble_shows_and_the_window_is_woken_only_while_it_matters() {
    let mut desk = Desk::new();
    desk.step();
    let state = desk.dictation.state();
    assert_eq!((state.phase, state.level, state.seconds, state.quiet, state.problem), (Phase::Idle, 0.0, 0, 0, None));
    assert!(state.hears_gesture);
    assert_eq!(desk.dictation.again_in(), None, "nothing to do until a key comes");

    // In a room where nobody says anything.
    desk.dictation.recorder = silent_microphone;
    desk.tap_twice();
    desk.until("the microphone", |desk| desk.phase() == Phase::Listening);
    assert_eq!(desk.dictation.again_in(), Some(Duration::from_millis(50)), "the wave wants to move");
    desk.later(Duration::from_secs(7));
    let state = desk.dictation.state();
    assert_eq!((state.seconds, state.quiet), (7, 7), "the time, and how long nobody has said a word");
    assert_eq!(desk.last_picture().map(|shown| (shown.phase, shown.seconds)), Some((Phase::Listening, 7)));
    desk.dictation.cancel();
    desk.until("the end", |desk| desk.phase() == Phase::Idle && desk.sound_on_disk().is_empty());
    assert_eq!(desk.dictation.state().level, 0.0);

    // With a voice the level moves, and the bubble is told what the screen is told.
    desk.dictation.recorder = made_up_microphone;
    desk.tap_twice();
    desk.until("the microphone", |desk| desk.phase() == Phase::Listening);
    let mut seen = desk.pictures.lock().unwrap().len();
    desk.until("a voice close to the microphone", |desk| {
        desk.now += Duration::from_millis(10);
        let level = desk.dictation.state().level;
        assert!((0.0..=1.0).contains(&level), "{level}");
        let shown = desk.pictures.lock().unwrap().len();
        if std::mem::replace(&mut seen, shown) != shown {
            let told = desk.last_picture().unwrap().level;
            assert!((told - level).abs() <= 1.0 / 32.0, "the bubble is told {told}, the screen {level}");
        }
        level > 0.8
    });
}

#[test]
fn the_bubble_is_told_the_level_twenty_times_a_second_and_not_with_every_step() {
    let mut desk = Desk::new();
    desk.tap_twice();
    desk.talk();
    let before = desk.pictures.lock().unwrap().len();
    // The voice ends its phrase and the level falls, step by step. The window steps much more often than the
    // bubble has to know.
    let loud = desk.dictation.state().level;
    desk.until("the level to fall", |desk| desk.dictation.state().level < loud - 0.3);
    assert_eq!(desk.pictures.lock().unwrap().len(), before, "the clock of the bubble has not moved");
    for _ in 0..3 {
        desk.later(Duration::from_millis(50));
        std::thread::sleep(Duration::from_millis(60));
    }
    let sent = desk.pictures.lock().unwrap().len() - before;
    assert!(sent <= 3, "{sent} pictures in three ticks");
}

#[test]
fn the_strip_waits_above_the_dock_only_when_the_settings_say_so() {
    let mut desk = Desk::new();
    desk.step();
    assert_eq!(desk.last_picture(), None, "without it no bubble is even started");
    desk.dictation.configure(Options { strip: true, dark: false, ..desk.dictation.options().clone() });
    desk.step();
    let waiting = desk.last_picture().unwrap();
    assert_eq!((waiting.phase, waiting.strip, waiting.dark, waiting.size()), (Phase::Idle, true, false, Some(STRIP)));
    desk.dictate();
    desk.arrive(1);
    assert_eq!(desk.last_picture().unwrap().size(), Some(PILL));
    desk.later(SHOWN);
    assert_eq!(desk.last_picture().unwrap().size(), Some(STRIP), "and it is back after the result");
    // Switched off again, the bubble is told to show nothing.
    desk.dictation.configure(Options { strip: false, ..desk.dictation.options().clone() });
    desk.later(Duration::from_millis(50));
    assert_eq!(desk.last_picture().unwrap().size(), None);
}

// The helper process

/// `echo-stand-in` in the place of Echo: a program that only writes down what a bubble would show. No window
/// appears anywhere.
#[test]
fn the_bubble_starts_with_the_first_picture_is_started_again_when_it_has_died_and_ends_with_echo() {
    fn wait(what: &str, shown: &dyn Fn() -> Vec<String>, mut happened: impl FnMut() -> bool) {
        let start = Instant::now();
        while !happened() {
            assert!(start.elapsed() < Duration::from_secs(20), "{what} did not happen: {:?}", shown());
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Программы 日本語");
    std::fs::create_dir(&folder).unwrap();
    let program = echo_stand_in::place(&folder, "echo");
    let shown = || -> Vec<String> {
        let shown = std::fs::read_to_string(folder.join("echo-bubble-shown")).unwrap_or_default();
        shown.lines().map(str::to_owned).collect()
    };
    // This bubble will crash after its second picture.
    std::fs::write(folder.join("echo-bubble-dies-after"), "2").unwrap();
    let mut helper = bubble::Helper::of(program);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(shown(), [] as [String; 0], "nothing is started while there is nothing to show");

    let first = picture(Phase::Opening, Language::Russian, true);
    let second = Picture { seconds: 1, ..picture(Phase::Listening, Language::Russian, true) };
    let third = Picture { seconds: 2, ..picture(Phase::Listening, Language::Russian, true) };
    helper.show(&first);
    wait("the first picture", &shown, || shown().len() == 2);
    helper.show(&second);
    wait("the second picture", &shown, || shown().len() == 3);
    assert_eq!(shown(), ["started".to_owned(), first.line(), second.line()], "one line for every picture");
    let read: Vec<Picture> = shown().iter().skip(1).filter_map(|line| Picture::read(line)).collect();
    assert_eq!(read, [first, second], "and the bubble reads them as they were meant");

    // The next bubble lives. Echo goes on showing pictures, as it does twenty times a second, and one of them
    // finds out that nobody is there any more.
    std::fs::remove_file(folder.join("echo-bubble-dies-after")).unwrap();
    wait("a new bubble", &shown, || {
        helper.show(&third);
        shown().last() == Some(&third.line())
    });
    assert_eq!(shown().iter().filter(|line| *line == "started").count(), 2, "{:?}", shown());
    assert_eq!(shown()[3], "started", "the new one began after the old one had shown its two: {:?}", shown());

    // Echo ends, or lets go of dictation. The bubble does not outlive it.
    drop(helper);
    wait("the end of the bubble", &shown, || shown().last().map(String::as_str) == Some("closed"));
}

// Pictures

/// The bubble on a piece of desktop.
const DESKTOP: egui::Vec2 = egui::vec2(264.0, 72.0);

fn picture(phase: Phase, language: Language, dark: bool) -> Picture {
    let sign = Sign::Key { key: Key::Option, times: 2 };
    Picture { phase, strip: true, level: 0.75, seconds: 7, sign, language: language.code().to_owned(), dark }
}

/// Draws a picture of the bubble as the helper process would, and returns what a screen reader finds in it.
fn drawn(picture: &Picture, mac: bool) -> (image::RgbaImage, Vec<String>) {
    use egui_kittest::kittest::NodeT as _;
    let theme = if picture.dark { egui::Theme::Dark } else { egui::Theme::Light };
    let shown = picture.clone();
    let mut harness = Harness::builder()
        .with_size(DESKTOP)
        .with_pixels_per_point(2.0)
        .with_theme(theme)
        .with_step_dt(0.25)
        .with_context_setup(bubble::prepare)
        .wgpu()
        .build_ui(move |ui| {
            let desktop = ui.ctx().content_rect();
            ui.painter().rect_filled(desktop, 0.0, egui::Color32::from_gray(if shown.dark { 70 } else { 170 }));
            let size = shown.size().expect("there is something to see");
            bubble::draw(ui, egui::Rect::from_center_size(desktop.center(), size), &shown, mac);
        });
    harness.run_steps(3);
    let said: Vec<String> = harness
        .query_all_by_role(egui::accesskit::Role::Label)
        .filter_map(|node| node.accesskit_node().value())
        .collect();
    (render(&mut harness), said)
}

/// One picture at a time for all the tests of this file, like the desk of the other tests: a build machine draws in
/// software on two slow cores, and pictures that are drawn side by side take longer than the renderer waits.
fn render(harness: &mut Harness<'_>) -> image::RgbaImage {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let mut tries = 0;
    loop {
        match harness.render() {
            Ok(picture) => return picture,
            Err(error) if tries < 2 && error.contains("timed out") => tries += 1,
            Err(error) => panic!("the bubble cannot be drawn: {error}"),
        }
    }
}

/// How many dots of a picture have this colour, as designers write it.
fn dots(picture: &image::RgbaImage, color: u32) -> usize {
    let wanted = [color >> 16, color >> 8 & 0xff, color & 0xff];
    // Graphics cards do not agree on the last bit.
    let is_wanted = |dot: &image::Rgba<u8>| (0..3).all(|part| u32::from(dot[part]).abs_diff(wanted[part]) <= 2);
    picture.pixels().filter(|dot| is_wanted(dot)).count()
}

const PROBLEMS: [Problem; 9] = [
    Problem::Call,
    Problem::Memory,
    Problem::Model,
    Problem::Microphone,
    Problem::Nothing,
    Problem::Silence,
    Problem::Recognition,
    Problem::Typing,
    Problem::Clipboard,
];

/// Every state that has words, with its name for a file.
fn states_with_words() -> Vec<(String, Phase)> {
    let mut states = vec![
        ("writing".to_owned(), Phase::Writing),
        ("inserted".into(), Phase::Inserted),
        ("copied".into(), Phase::Copied),
    ];
    states.extend(PROBLEMS.map(|problem| (format!("refused-{problem:?}").to_lowercase(), Phase::Refused(problem))));
    states
}

#[test]
fn the_bubble_is_drawn_in_every_state_in_both_themes_and_in_four_languages() {
    let folder = std::env::var_os("ECHO_SCREENS").map(PathBuf::from);
    let save = |name: &str, picture: &image::RgbaImage| {
        if let Some(folder) = &folder {
            std::fs::create_dir_all(folder).unwrap();
            picture.save(folder.join(format!("bubble-{name}.png"))).unwrap();
        }
    };
    let languages = Language::ALL.map(|(language, ..)| language);
    for dark in [true, false] {
        let theme = if dark { "dark" } else { "light" };
        // The colours of the theme: the ground of the pill, the tick and the sign of a problem.
        let (ground, tick, warning) =
            if dark { (0x111111, 0x22c55e, 0xf5d90a) } else { (0xffffff, 0x16864a, 0x6b5600) };
        let mut cells: Vec<Vec<image::RgbaImage>> = Vec::new();

        // Without words, so in one language: the strip, the microphone that opens, and the wave with its keys.
        let hold = Sign::Key { key: Key::Globe, times: 1 };
        let combination = Sign::Words("Ctrl+Option+D".into());
        let quiet = Picture { level: 0.0, seconds: 0, ..picture(Phase::Listening, Language::Russian, dark) };
        let long = Picture { seconds: 299, sign: hold, ..picture(Phase::Listening, Language::Russian, dark) };
        let named = Picture { sign: combination, ..picture(Phase::Listening, Language::Russian, dark) };
        let silent = [
            ("waiting", picture(Phase::Idle, Language::Russian, dark), true, "Диктовка готова"),
            ("opening", picture(Phase::Opening, Language::Russian, dark), true, "Микрофон включается"),
            ("listening-quiet", quiet, true, "Идёт диктовка 0:00"),
            ("listening", picture(Phase::Listening, Language::Russian, dark), true, "Идёт диктовка 0:07"),
            ("listening-hold", long, true, "Идёт диктовка 4:59"),
            ("listening-combination", named, true, "Идёт диктовка 0:07"),
            ("listening-windows", picture(Phase::Listening, Language::Russian, dark), false, "Идёт диктовка 0:07"),
        ];
        let mut row = Vec::new();
        for (name, shown, mac, says) in silent {
            let (drawn, said) = drawn(&shown, mac);
            assert_eq!(said, [says], "{name} in the {theme} theme");
            assert!(dots(&drawn, ground) > 150, "{name} in the {theme} theme has its ground");
            assert_eq!(dots(&drawn, tick) + dots(&drawn, warning), 0, "{name}: no sign of a result");
            save(&format!("{name}-{theme}"), &drawn);
            row.push(drawn);
            if row.len() == 4 {
                cells.push(std::mem::take(&mut row));
            }
        }
        cells.push(row);

        for (name, phase) in states_with_words() {
            let mut row = Vec::new();
            for language in languages {
                let (drawn, said) = drawn(&picture(phase, language, dark), true);
                let words = phase.words(language.strings(), true).unwrap();
                assert_eq!(said, [words.as_str()], "{name} in {language:?}");
                let (ticks, warnings) = (dots(&drawn, tick), dots(&drawn, warning));
                match phase {
                    Phase::Writing => assert_eq!((ticks, warnings), (0, 0), "{name}: nothing has gone wrong or right"),
                    Phase::Inserted | Phase::Copied => {
                        assert!(ticks > 20 && warnings == 0, "{name}: {ticks} {warnings}")
                    }
                    _ => assert!(warnings > 20 && ticks == 0, "{name}: {ticks} {warnings}"),
                }
                save(&format!("{name}-{theme}-{}", language.code()), &drawn);
                row.push(drawn);
            }
            cells.push(row);
        }
        // Windows calls the keys for "paste" by another name.
        let (drawn, said) = drawn(&picture(Phase::Copied, Language::Russian, dark), false);
        assert_eq!(said, ["Скопировано. Вставьте Ctrl+V"]);
        save(&format!("copied-windows-{theme}-ru"), &drawn);
        cells.push(vec![drawn]);

        // All of them on one sheet, for whoever wants to look at the whole.
        let (width, height) = (cells[0][0].width(), cells[0][0].height());
        let empty = image::Rgba([0, 0, 0, 255]);
        let mut sheet = image::RgbaImage::from_pixel(width * 4, height * cells.len() as u32, empty);
        for (line, row) in cells.iter().enumerate() {
            for (column, cell) in row.iter().enumerate() {
                image::imageops::replace(
                    &mut sheet,
                    cell,
                    i64::from(width) * column as i64,
                    i64::from(height) * line as i64,
                );
            }
        }
        save(&format!("sheet-{theme}"), &sheet);
    }
}

#[test]
fn every_word_of_the_bubble_fits_into_the_pill_in_every_language() {
    let harness = Harness::builder().with_context_setup(bubble::prepare).build_ui(|_| {});
    for (language, code, _) in Language::ALL {
        for (name, phase) in states_with_words() {
            for mac in [true, false] {
                let words = phase.words(language.strings(), mac).unwrap();
                let font = bubble::words_font();
                let width = harness
                    .ctx
                    .fonts_mut(|fonts| fonts.layout_no_wrap(words.clone(), font, egui::Color32::WHITE))
                    .size()
                    .x;
                assert!(width <= bubble::room_for_words(), "{name} in {code}: {words:?} is {width} points wide");
            }
        }
    }
}

#[test]
fn every_refusal_has_words_of_its_own_in_every_language() {
    for (language, code, _) in Language::ALL {
        let t = language.strings();
        let mut words: Vec<&str> = PROBLEMS.map(|problem| problem.words(t)).to_vec();
        assert!(words.iter().all(|words| !words.is_empty()), "{code}: {words:?}");
        words.sort_unstable();
        words.dedup();
        assert_eq!(words.len(), PROBLEMS.len(), "{code}: two problems say the same");
        // The keys for "paste" are named by the system that they are pressed on.
        let copied = |mac: bool| Phase::Copied.words(t, mac).unwrap();
        assert!(copied(true).contains("Cmd+V") && !copied(true).contains("Ctrl"), "{code}: {}", copied(true));
        assert!(copied(false).contains("Ctrl+V") && !copied(false).contains("Cmd"), "{code}: {}", copied(false));
        for silent in [Phase::Idle, Phase::Opening, Phase::Listening] {
            assert_eq!(silent.words(t, true), None);
        }
    }
}

/// The pill has no room for a combination with a long name, and the time must not be covered by it.
#[test]
fn a_long_name_of_the_key_combination_is_cut_short_and_the_time_stays() {
    let long = Sign::Words("Ctrl+Option+Shift+Command+F12".into());
    let shown = Picture { sign: long, seconds: 3599, ..picture(Phase::Listening, Language::English, true) };
    let (drawn, said) = drawn(&shown, true);
    assert_eq!(said, ["Dictation is on 59:59"]);
    assert!(dots(&drawn, 0x111111) > 150);
    // The wave has given way: fewer of its bars are drawn than next to the usual sign of two keys.
    let (usual, _) = self::drawn(&picture(Phase::Listening, Language::English, true), true);
    let (ink, usual_ink) = (dots(&drawn, 0xf0f0f0), dots(&usual, 0xf0f0f0));
    assert!(ink > 0 && ink * 10 < usual_ink * 8, "{ink} dots of the wave and the microphone, usually {usual_ink}");
    if let Some(folder) = std::env::var_os("ECHO_SCREENS").map(PathBuf::from) {
        std::fs::create_dir_all(&folder).unwrap();
        drawn.save(Path::new(&folder).join("bubble-listening-long-combination-dark.png")).unwrap();
    }
}

#[test]
fn the_microphone_follows_the_settings() {
    let mut desk = Desk::new();
    static ASKED_FOR: Mutex<Vec<(PathBuf, Microphone, bool)>> = Mutex::new(Vec::new());
    desk.dictation.recorder = |config| {
        let asked = (config.dir.clone(), config.microphone.clone(), config.call.is_none());
        ASKED_FOR.lock().unwrap_or_else(PoisonError::into_inner).push(asked);
        Recorder::start_made_up(config)
    };
    let headset = Microphone::Named("Гарнитура".into());
    desk.dictation.configure(Options { microphone: headset.clone(), ..desk.dictation.options().clone() });
    desk.dictate();
    desk.until("the text", |desk| !desk.typed().is_empty());
    let asked = ASKED_FOR.lock().unwrap_or_else(PoisonError::into_inner);
    let mine: Vec<_> = asked.iter().filter(|(dir, ..)| dir.starts_with(&desk.data)).collect();
    assert_eq!(mine.len(), 1);
    assert_eq!((&mine[0].1, mine[0].2), (&headset, true), "the chosen microphone, and never the sound of a call");
}
