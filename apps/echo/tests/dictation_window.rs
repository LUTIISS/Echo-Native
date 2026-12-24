//! Dictation in the window: its mode, its section in the settings and its key, by clicking through the desk.
//!
//! Nothing of the system is touched. The keys are made up, the sound is the made-up voice of `echo-capture`,
//! `echo-stand-in` plays the speech model, what Echo would type into the program in front is typed into the
//! window of the test, and what it would ask of the system is answered by the test.

mod common;

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::Screen;
use echo::app::{Action, MIN_SIZE, Mode, View};
use echo::dictation::bubble::Picture;
use echo::dictation::screen::{GESTURES, Looked, gesture_name, offered};
use echo::dictation::{Gestures, Phase, Problem};
use echo::hotkey::Key;
use echo::i18n::Language;
use echo::settings_window::Section;
use echo_capture::{Config, Heard, Listener, Recorder};
use echo_core::dictation::Fate;
use echo_core::settings::{DictationGesture, Navigation, Settings};
use echo_core::tools::Tools;
use echo_keys::insert::{Clipboard, Way};
use echo_keys::memory::{Memory, Pressure, Verdict};
use echo_keys::permission::{Denied, Permission, State as Allowed};
use echo_keys::watch::{self, Modifier, Side, Trigger};
use egui::Rect;
use egui::accesskit::{Role, Toggled};
use egui_kittest::kittest::{NodeT as _, Queryable as _};

/// What the stand-in for the speech model writes down, a line for every phrase.
const SCRIPT: [&str; 6] = [
    "Привет, это диктовка.",
    "А это вторая фраза.",
    "Третья идёт следом.",
    "Четвёртая чуть длиннее.",
    "Пятая почти в середине.",
    "Шестая завершает мысль.",
];

type Shared<T> = Arc<Mutex<T>>;

/// What the test holds of a window whose dictation touches nothing real.
#[derive(Clone)]
struct Seams {
    /// The keyboard: where gestures come from, once somebody listens.
    keys: Shared<Option<Sender<watch::Event>>>,
    /// The gestures that the system was asked for.
    asked_for: Shared<Vec<Vec<Trigger>>>,
    /// What Echo has typed and not yet arrived in the window.
    to_type: Shared<VecDeque<String>>,
    /// How each text was put in: as keys, or through the clipboard.
    ways: Shared<Vec<Way>>,
    copied: Shared<Vec<String>>,
    pictures: Shared<Vec<Picture>>,
    /// What the system says about its permissions and its memory.
    system: Shared<Looked>,
    /// The permissions that the system was asked for, with its own question.
    asked: Shared<Vec<Permission>>,
    /// The permissions whose page of the system's settings was opened.
    opened: Shared<Vec<Permission>>,
    /// The system lets Echo press keys in other programs.
    may_type: Arc<AtomicBool>,
    /// The program in front takes the keys that Echo presses.
    takes_keys: Arc<AtomicBool>,
    can_copy: Arc<AtomicBool>,
}

/// A window with a home of its own on disk, as `ECHO_SANDBOX` gives it: what is saved there is found by the next
/// start. Dictation is as it is on a new computer, which is off.
fn open(home: &Path) -> (Screen, Seams) {
    open_as(home, r#"{"setupDone": true, "uiLanguage": "ru", "dark": true}"#)
}

/// The same with settings of the test's own, unless this home has some already.
fn open_as(home: &Path, settings: &str) -> (Screen, Seams) {
    let file = home.join("settings.json");
    if !file.exists() {
        std::fs::write(&file, settings).unwrap();
    }
    let mut screen = Screen::start(home);
    let seams = connect(&mut screen, home);
    (screen, seams)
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
    Recorder::start_made_up(config)
}

/// Puts made-up keys, a stand-in for the speech model and a made-up system behind the dictation of a window.
fn connect(screen: &mut Screen, home: &Path) -> Seams {
    let models = home.join("Модели 日本語");
    std::fs::create_dir_all(&models).unwrap();
    let program = echo_stand_in::place(&models, "whisper-live");
    let model = models.join("ggml-модель.bin");
    std::fs::write(&model, "a model").unwrap();
    std::fs::write(models.join("whisper-live-says"), SCRIPT.join("\n") + "\n").unwrap();
    let app = screen.app();
    app.tools = Tools { live: Some(program), vad: Some(model.clone()), model: Some(model), ..common::installed() };
    app.recorder = Recorder::start_made_up;

    let allowed = Looked { may_type: true, hears_keys: true, memory: Some(Verdict::Fine) };
    let seams = Seams {
        keys: Arc::default(),
        asked_for: Arc::default(),
        to_type: Arc::default(),
        ways: Arc::default(),
        copied: Arc::default(),
        pictures: Arc::default(),
        system: Arc::new(Mutex::new(allowed)),
        asked: Arc::default(),
        opened: Arc::default(),
        may_type: Arc::new(AtomicBool::new(true)),
        takes_keys: Arc::new(AtomicBool::new(true)),
        can_copy: Arc::new(AtomicBool::new(true)),
    };
    let dictation = &mut app.dictation;
    dictation.watcher = Box::new({
        let (keys, asked_for) = (seams.keys.clone(), seams.asked_for.clone());
        move |triggers| {
            asked_for.lock().unwrap().push(triggers.to_vec());
            let (sender, events) = mpsc::channel();
            *keys.lock().unwrap() = Some(sender);
            Ok(Gestures { events, keeper: None })
        }
    });
    dictation.inserter = Arc::new({
        let (to_type, may_type, takes_keys) = (seams.to_type.clone(), seams.may_type.clone(), seams.takes_keys.clone());
        let ways = seams.ways.clone();
        move |text, way| {
            if !may_type.load(Ordering::Relaxed) {
                return Err(Denied(Permission::Typing).into());
            }
            if !takes_keys.load(Ordering::Relaxed) {
                anyhow::bail!("the program in front takes no keys");
            }
            ways.lock().unwrap().push(way);
            to_type.lock().unwrap().push_back(text.to_owned());
            Ok(Clipboard::Untouched)
        }
    });
    dictation.copier = Arc::new({
        let (copied, can_copy) = (seams.copied.clone(), seams.can_copy.clone());
        move |text| {
            if !can_copy.load(Ordering::Relaxed) {
                anyhow::bail!("the clipboard is locked");
            }
            copied.lock().unwrap().push(text.to_owned());
            Ok(())
        }
    });
    dictation.permission = Box::new({
        let may_type = seams.may_type.clone();
        move |_| if may_type.load(Ordering::Relaxed) { Allowed::Allowed } else { Allowed::Missing }
    });
    dictation.bubble = Box::new({
        let pictures = seams.pictures.clone();
        move |picture| pictures.lock().unwrap().push(picture.clone())
    });
    let looks = &mut app.dictation_screen;
    looks.looks = Arc::new({
        let system = seams.system.clone();
        move |_| *system.lock().unwrap()
    });
    looks.asks = Box::new({
        let asked = seams.asked.clone();
        move |permission| asked.lock().unwrap().push(permission)
    });
    looks.opens = Box::new({
        let opened = seams.opened.clone();
        move |permission| opened.lock().unwrap().push(permission)
    });
    // The same on every computer that runs the tests: a Mac, in the middle of Europe.
    (looks.has_permissions, looks.mac) = (true, true);
    looks.zone = Some(jiff::tz::TimeZone::get("Europe/Moscow").unwrap());
    seams
}

impl Seams {
    fn key(&self, screen: &mut Screen, trigger: Trigger, phase: watch::Phase, held: Duration) {
        screen.wait_for("somebody who listens to the keys", |_| self.keys.lock().unwrap().is_some());
        self.keys.lock().unwrap().as_ref().unwrap().send(watch::Event { trigger, phase, held }).unwrap();
    }

    /// Option twice, quickly, in whatever program is in front.
    fn tap_twice(&self, screen: &mut Screen) {
        self.key(screen, Trigger::default(), watch::Phase::Began, Duration::ZERO);
        self.key(screen, Trigger::default(), watch::Phase::Ended, Duration::from_millis(90));
    }

    /// The user begins to talk, and the model has found half a second of speech in it. Half a second on the clock
    /// would not do: a computer that is busy hands the sound over late.
    fn talk(&self, screen: &mut Screen) {
        screen.wait("the microphone", |app| app.dictation.state().phase == Phase::Listening);
        screen.wait("the voice", |app| app.dictation.state().level > 0.5);
        let before = screen.app().dictation.heard();
        screen.wait("half a second of talk", |app| app.dictation.heard() >= before + Duration::from_millis(500));
    }

    /// What Echo has typed arrives in the window of the test, as it would in the program in front.
    fn arrive(&self, screen: &mut Screen) -> bool {
        let typed: Vec<String> = self.to_type.lock().unwrap().drain(..).collect();
        typed.iter().for_each(|text| screen.type_text(text));
        !typed.is_empty()
    }

    /// A whole dictation with the usual keys, until its text has been typed.
    fn dictate(&self, screen: &mut Screen) {
        self.tap_twice(screen);
        self.talk(screen);
        self.tap_twice(screen);
        screen.wait_for("the text", |screen| self.arrive(screen));
    }

    fn phases(&self) -> Vec<Phase> {
        let mut phases: Vec<Phase> = self.pictures.lock().unwrap().iter().map(|picture| picture.phase).collect();
        phases.dedup();
        phases
    }
}

fn switch_on(screen: &mut Screen) {
    screen.act(Action::Switch(Mode::Dictation));
    screen.click("Включить диктовку");
}

/// The history as the window has it: the texts and what became of them, newest first.
fn history(screen: &mut Screen) -> Vec<(String, Fate)> {
    screen.app().dictation.history.items().iter().map(|item| (item.text.clone(), item.fate)).collect()
}

fn place(screen: &Screen, label: &str) -> Rect {
    screen.harness.get_by_label(label).rect()
}

fn on_disk(home: &Path) -> Settings {
    Settings::load(&home.join("settings.json"))
}

/// The key of a mode, as the window is told it on a Mac and on Windows alike.
fn key(screen: &mut Screen, key: egui::Key) {
    screen.harness.key_press_modifiers(egui::Modifiers::COMMAND, key);
    screen.settle();
}

/// Which mode says that it is the open one, to whoever listens to the screen.
fn open_mode(screen: &Screen) -> Vec<String> {
    let tabs = screen.harness.query_all_by_role(Role::Tab);
    let open = tabs.filter(|tab| tab.accesskit_node().toggled() == Some(Toggled::True));
    open.map(|tab| tab.accesskit_node().label().unwrap_or_default()).collect()
}

// The mode

#[test]
fn dictation_is_the_last_mode_in_the_rail_and_in_the_tabs_and_the_next_number_opens_it() {
    for (navigation, name) in [(Navigation::Left, "left"), (Navigation::Top, "top")] {
        let home = tempfile::tempdir().unwrap();
        let settings = format!(r#"{{"setupDone": true, "uiLanguage": "ru", "dark": true, "navigation": "{name}"}}"#);
        let (mut screen, _) = open_as(home.path(), &settings);
        assert_eq!(screen.app().settings.navigation, navigation);
        let t = Language::Russian.strings();
        // After every other mode: under them in the rail, and to their right in the bar.
        assert_eq!(Mode::ALL.last(), Some(&Mode::Dictation));
        let modes: Vec<Rect> = Mode::ALL.iter().map(|mode| place(&screen, mode.name(t))).collect();
        let follows = |pair: &[Rect]| match navigation {
            Navigation::Left => pair[0].bottom() <= pair[1].top() && pair[0].left() == pair[1].left(),
            Navigation::Top => pair[0].right() <= pair[1].left() && pair[0].top() == pair[1].top(),
        };
        assert!(modes.windows(2).all(follows), "{navigation:?}: {modes:?}");
        if navigation == Navigation::Top {
            let chooser = place(&screen, common::CHOOSER);
            assert!(modes[modes.len() - 1].right() + 16.0 <= chooser.left() + 0.5, "the chooser follows the modes");
        }

        screen.click("Диктовка");
        assert_eq!((screen.app().view(), open_mode(&screen)), (View::Dictation, vec!["Диктовка".to_owned()]));
        // The list of recordings and the project chooser stay, as in every mode.
        assert!(screen.has("Голосовая заметка.m4a") && screen.has(common::CHOOSER), "{navigation:?}");

        // Its key is the next one in the row of the keys of the modes, and a digit alone is a digit.
        key(&mut screen, egui::Key::Num1);
        assert_eq!(screen.app().view(), View::Records);
        screen.press(egui::Key::Num6);
        assert_eq!(screen.app().view(), View::Records);
        key(&mut screen, egui::Key::Num6);
        assert_eq!((screen.app().view(), open_mode(&screen)), (View::Dictation, vec!["Диктовка".to_owned()]));
        // A recording that is clicked in the list opens among the recordings.
        screen.click("Голосовая заметка.m4a");
        assert_eq!((screen.app().view(), open_mode(&screen)), (View::Entry(common::id(3)), vec!["Записи".to_owned()]));
    }
}

// Off, and on

#[test]
fn dictation_is_off_on_a_new_computer_and_nothing_listens_to_any_key_until_it_is_switched_on() {
    let home = tempfile::tempdir().unwrap();
    let (mut screen, seams) = open(home.path());
    assert!(!screen.app().settings.dictation.enabled);
    key(&mut screen, egui::Key::Num6);
    assert_eq!(screen.app().mode, Mode::Dictation);
    assert!(screen.shows("Говорите в любой программе, а Echo печатает сказанное."));
    assert!(screen.shows("Дважды Option в любой программе, скажите фразу, ещё раз дважды Option"));
    assert!(screen.has("Включить диктовку") && !screen.has("История") && !screen.has("Попробуйте здесь"));

    // Neither the gesture nor the key of the whole computer does anything, and nobody has asked the system.
    screen.app().keys.press(Key::Dictation);
    screen.settle();
    let start = Instant::now();
    screen.wait("a moment", |_| start.elapsed() >= Duration::from_millis(300));
    assert_eq!(screen.app().dictation.state().phase, Phase::Idle);
    assert_eq!(seams.asked_for.lock().unwrap().len(), 0, "the system is not asked for the keys");
    assert_eq!(seams.phases(), [], "and no bubble is started");
    assert!(!home.path().join("dictation").exists(), "no microphone was opened");
    assert_eq!(screen.app().dictation_screen.looked, None, "nor was the system asked what it allows");
}

#[test]
fn the_switch_is_in_the_mode_and_in_the_settings_and_both_say_the_same_after_a_restart() {
    let home = tempfile::tempdir().unwrap();
    let (mut screen, seams) = open(home.path());
    switch_on(&mut screen);
    assert!(screen.app().settings.dictation.enabled && on_disk(home.path()).dictation.enabled);
    assert!(screen.has("История") && screen.has("Попробуйте здесь") && !screen.has("Включить диктовку"));
    assert!(screen.shows("Дважды Option") && screen.shows("Ждёт жеста"));
    screen.wait_for("the gesture to be listened to", |_| !seams.asked_for.lock().unwrap().is_empty());
    assert_eq!(*seams.asked_for.lock().unwrap(), [vec![Trigger::default()]]);

    // The same switch in the settings: off there is off here.
    screen.act(Action::OpenSettings(Some(Section::Dictation)));
    assert!(screen.shows("Язык речи и микрофон те же, что у созвонов."));
    screen.click_last("Диктовка в любой программе");
    assert!(!screen.app().settings.dictation.enabled && !on_disk(home.path()).dictation.enabled);
    screen.act(Action::OpenSettings(None));
    assert!(screen.has("Включить диктовку") && !screen.has("История"));
    screen.wait("the engine to be told", |app| !app.dictation.options().enabled);

    // On again by the switch at the head of the mode, and the next start finds it on.
    screen.click("Диктовка в любой программе");
    assert!(on_disk(home.path()).dictation.enabled);
    drop(screen);
    let (mut screen, _) = open(home.path());
    screen.act(Action::Switch(Mode::Dictation));
    assert!(screen.has("История") && !screen.has("Включить диктовку"));
}

// The gesture and the other settings

#[test]
fn the_gesture_that_is_chosen_in_the_settings_is_the_one_that_is_listened_to() {
    let home = tempfile::tempdir().unwrap();
    let (mut screen, seams) = open(home.path());
    switch_on(&mut screen);
    screen.wait_for("the usual gesture", |_| seams.asked_for.lock().unwrap().len() == 1);
    screen.act(Action::OpenSettings(Some(Section::Dictation)));
    // The mode behind the settings names the gesture as well. The list opens under the one in front.
    screen.click_last("Дважды Option");
    let t = Language::Russian.strings();
    let names: Vec<String> = offered(true).iter().map(|gesture| gesture_name(*gesture, t, true)).collect();
    let offered_here = [
        "Дважды Option",
        "Дважды Control",
        "Удерживать правый Option",
        "Удерживать правый Command",
        "Удерживать клавишу с глобусом",
    ];
    assert_eq!(names, offered_here);
    assert!(offered_here[1..].iter().all(|name| screen.has(name)), "all of them are in the list");
    screen.click("Удерживать правый Option");
    let held = Trigger::hold(Modifier::Option).on(Side::Right);
    assert_eq!(on_disk(home.path()).dictation.gesture, Some(DictationGesture::HoldRightOption));
    screen.wait("the engine to be told", |app| app.dictation.options().triggers == [held]);
    screen.wait_for("the system to be asked for it", |_| seams.asked_for.lock().unwrap().last() == Some(&vec![held]));
    screen.act(Action::OpenSettings(None));
    assert!(screen.shows("Удерживать правый Option") && !screen.shows("Дважды Option"));

    // The key that is held listens for as long as it is down.
    seams.key(&mut screen, held, watch::Phase::Began, Duration::from_millis(200));
    seams.talk(&mut screen);
    seams.key(&mut screen, held, watch::Phase::Ended, Duration::from_millis(900));
    screen.wait_for("the text", |screen| seams.arrive(screen));
    assert!(screen.app().dictation_screen.tried.starts_with(SCRIPT[0]));

    // Windows opens a menu for a lonely Alt and Start for its own key: there Control is all that is offered.
    let elsewhere: Vec<String> = offered(false).iter().map(|gesture| gesture_name(*gesture, t, false)).collect();
    assert_eq!(elsewhere, ["Дважды Ctrl", "Удерживать правый Ctrl"]);
    screen.app().dictation_screen.mac = false;
    screen.wait("the usual gesture of that system", |app| {
        app.dictation.options().triggers == [Trigger::double_tap(Modifier::Control)]
    });
}

#[test]
fn the_clipboard_and_the_strip_are_chosen_in_the_settings_and_followed_at_once() {
    let home = tempfile::tempdir().unwrap();
    let (mut screen, seams) = open(home.path());
    switch_on(&mut screen);
    screen.act(Action::OpenSettings(Some(Section::Dictation)));
    assert!(!screen.app().dictation.options().paste && !screen.app().dictation.options().strip);
    // The name of a row and its switch say the same. The switch is the one that is clicked.
    screen.click_last("Вставлять через буфер обмена");
    let saved = on_disk(home.path()).dictation;
    assert!(saved.paste && !saved.strip, "one switch, one setting");
    screen.wait("the engine to be told", |app| app.dictation.options().paste);
    assert!(!screen.app().dictation.options().strip && seams.pictures.lock().unwrap().is_empty());
    // The next text goes through the clipboard, though keys would do for it.
    screen.act(Action::OpenSettings(None));
    seams.dictate(&mut screen);
    assert_eq!(*seams.ways.lock().unwrap(), [Way::Paste]);
    screen.wait("the tick to go", |app| app.dictation.state().phase == Phase::Idle);

    screen.act(Action::OpenSettings(Some(Section::Dictation)));
    screen.click_last("Показывать полоску, пока Echo ждёт");
    let saved = on_disk(home.path()).dictation;
    assert!(saved.paste && saved.strip);
    // The strip is there at once, without a dictation.
    screen.wait_for("the strip", |_| seams.pictures.lock().unwrap().last().is_some_and(|picture| picture.strip));
    assert!(screen.app().dictation.options().strip);
    // The language of speech and the microphone are those of calls.
    screen.app().settings.language = Some("de".into());
    screen.app().settings.microphone = Some("Гарнитура".into());
    screen.wait("the engine to be told", |app| app.dictation.options().spoken.as_deref() == Some("de"));
    let microphone = screen.app().dictation.options().microphone.clone();
    assert_eq!(microphone, echo_capture::Microphone::Named("Гарнитура".into()));
}

// A dictation

#[test]
fn every_state_of_a_dictation_is_on_the_screen_and_the_text_arrives_in_the_field_to_try_it_in() {
    let home = tempfile::tempdir().unwrap();
    let (mut screen, seams) = open(home.path());
    switch_on(&mut screen);
    assert!(screen.shows("Ждёт жеста"));
    // The cursor is in the field: whatever is typed now lands there.
    screen.type_text("Уже здесь: ");
    assert_eq!(screen.app().dictation_screen.tried, "Уже здесь: ");

    // The model takes its time over every phrase, so that the writing can be seen. It is told before it starts.
    std::fs::write(home.path().join("Модели 日本語").join("whisper-live-takes"), "400").unwrap();
    seams.tap_twice(&mut screen);
    screen.wait_for("the listening", |screen| screen.shows("Идёт диктовка 0:0"));
    assert!(!screen.shows("Ждёт жеста"));
    seams.talk(&mut screen);
    seams.tap_twice(&mut screen);
    screen.wait_for("the writing", |screen| screen.shows("Записываю текст…"));
    screen.wait_for("the text", |screen| seams.arrive(screen));
    screen.wait_for("the tick", |screen| screen.shows("Вставлено"));
    let tried = screen.app().dictation_screen.tried.clone();
    assert!(tried.starts_with(&format!("Уже здесь: {}", SCRIPT[0])) && tried.ends_with(' '), "{tried:?}");
    // The bubble went through the same, and the result goes away by itself.
    assert_eq!(seams.phases(), [Phase::Opening, Phase::Listening, Phase::Writing, Phase::Inserted]);
    screen.wait_for("the end", |screen| screen.shows("Ждёт жеста"));
    assert_eq!(history(&mut screen), [(tried["Уже здесь: ".len()..].to_owned(), Fate::Inserted)]);
}

#[test]
fn the_key_combination_begins_and_ends_a_dictation_with_and_without_the_permission() {
    let home = tempfile::tempdir().unwrap();
    let (mut screen, seams) = open(home.path());
    switch_on(&mut screen);
    // With the permission the text is typed.
    screen.app().keys.press(Key::Dictation);
    seams.talk(&mut screen);
    screen.app().keys.press(Key::Dictation);
    screen.wait_for("the text", |screen| seams.arrive(screen));
    assert!(screen.app().dictation_screen.tried.starts_with(SCRIPT[0]));
    assert_eq!(seams.copied.lock().unwrap().len(), 0);

    // Without it the text is on the clipboard, and the screen says what to do with it.
    seams.may_type.store(false, Ordering::Relaxed);
    screen.app().keys.press(Key::Dictation);
    seams.talk(&mut screen);
    // The bubble shows the combination, since that is what ends this dictation.
    assert!(screen.shows("Идёт диктовка 0:0"));
    screen.app().keys.press(Key::Dictation);
    screen.wait_for("the words", |screen| screen.shows("Скопировано. Вставьте Cmd+V"));
    let copied = seams.copied.lock().unwrap().clone();
    assert_eq!(copied.len(), 1);
    assert!(!seams.arrive(&mut screen), "no key was pressed");
    let all = history(&mut screen);
    assert_eq!((all.len(), all[0].clone()), (2, (copied[0].clone(), Fate::Copied)));
    assert_eq!(all[1].1, Fate::Inserted);

    // The key is in the list of the keys of the whole computer, like the others.
    screen.act(Action::OpenSettings(Some(Section::Keys)));
    let name = Key::Dictation.name();
    assert!(name.ends_with("+T") && screen.shows(&format!("Начать и закончить диктовку: {name}")));
    // Switched off there, it does nothing.
    screen.click_last("Клавиши в любой программе");
    assert!(!screen.app().settings.global_keys);
    screen.act(Action::OpenSettings(None));
    screen.wait("the words about the copy to go", |app| app.dictation.state().phase == Phase::Idle);
    let before = seams.phases().len();
    screen.app().keys.press(Key::Dictation);
    screen.settle();
    let start = Instant::now();
    screen.wait("a moment", |_| start.elapsed() >= Duration::from_millis(300));
    assert_eq!((screen.app().dictation.state().phase, seams.phases().len()), (Phase::Idle, before));
}

#[test]
fn escape_throws_away_a_dictation_while_the_window_of_echo_is_in_front() {
    let home = tempfile::tempdir().unwrap();
    let (mut screen, seams) = open(home.path());
    switch_on(&mut screen);
    seams.tap_twice(&mut screen);
    seams.talk(&mut screen);
    screen.press(egui::Key::Escape);
    screen.wait("the end", |app| app.dictation.state().phase == Phase::Idle);
    let start = Instant::now();
    screen.wait("a moment", |_| start.elapsed() >= Duration::from_millis(500));
    assert!(!seams.arrive(&mut screen) && history(&mut screen).is_empty());
    assert!(screen.shows("Ждёт жеста"));
    assert_eq!(screen.app().dictation_screen.tried, "");
    // Without a dictation the key is nobody's business: nothing happens, and nothing breaks.
    screen.press(egui::Key::Escape);
    assert_eq!(screen.app().mode, Mode::Dictation);
}

#[test]
fn a_call_and_a_dictation_never_run_together_and_the_screen_says_why() {
    let home = tempfile::tempdir().unwrap();
    let (mut screen, seams) = open(home.path());
    switch_on(&mut screen);
    // A call begins in the middle of a dictation: the dictation ends, and nothing of it is typed.
    seams.tap_twice(&mut screen);
    seams.talk(&mut screen);
    screen.begin_call();
    screen.wait("the end of the dictation", |app| app.dictation.state().phase == Phase::Refused(Problem::Call));
    screen.act(Action::Switch(Mode::Dictation));
    assert!(screen.shows("Идёт запись созвона"));
    assert!(!seams.arrive(&mut screen) && history(&mut screen).is_empty());

    // The other way round: no dictation begins while the call is recorded.
    screen.wait("the words to go", |app| app.dictation.state().phase == Phase::Idle);
    seams.tap_twice(&mut screen);
    screen.wait_for("the words", |screen| screen.shows("Идёт запись созвона"));
    assert_eq!(screen.app().dictation.state().problem, Some(Problem::Call));
    assert!(
        !home.path().join("dictation").exists()
            || std::fs::read_dir(home.path().join("dictation")).unwrap().count() == 0
    );

    // When the call is over, dictation works again.
    screen.click("Остановить");
    screen.wait("the end of the call", |app| app.call.is_none());
    screen.act(Action::Switch(Mode::Dictation));
    screen.wait("the words to go", |app| app.dictation.state().phase == Phase::Idle);
    seams.dictate(&mut screen);
    assert_eq!(history(&mut screen).len(), 1);
}

/// Half a minute of silence is the one refusal that is not waited for here: the engine has a clock of its own in
/// `dictation.rs`, and the screen has one way for all of them.
#[test]
fn every_refusal_is_on_the_screen_in_the_words_of_the_bubble() {
    const GB: u64 = 1 << 30;
    let home = tempfile::tempdir().unwrap();
    let (mut screen, seams) = open(home.path());
    switch_on(&mut screen);
    let t = Language::Russian.strings();
    let models = home.path().join("Модели 日本語");
    let whole = screen.app().tools.clone();
    let model = whole.model.clone().unwrap();
    let says = |screen: &mut Screen, problem: Problem| {
        screen.wait("the refusal", |app| app.dictation.state().phase == Phase::Refused(problem));
        assert!(screen.shows(problem.words(t)), "{problem:?} is not said");
    };

    // The speech model loads and then cannot work.
    std::fs::write(models.join("whisper-live-text-fails"), "stops after 0").unwrap();
    seams.tap_twice(&mut screen);
    says(&mut screen, Problem::Recognition);
    std::fs::write(models.join("whisper-live-text-fails"), "").unwrap();

    // There is none.
    screen.app().tools = Tools { model: None, ..whole.clone() };
    seams.tap_twice(&mut screen);
    says(&mut screen, Problem::Model);
    screen.app().tools = whole;

    // It is 1.6 GB, and half a gigabyte of memory is left.
    std::fs::File::create(&model).unwrap().set_len(1600 << 20).unwrap();
    screen.app().dictation.memory =
        Box::new(|| Some(Memory { total: 8 * GB, ready: GB / 2, limit: GB, pressure: Pressure::Normal }));
    seams.tap_twice(&mut screen);
    says(&mut screen, Problem::Memory);
    screen.app().dictation.memory = Box::new(|| None);

    // The microphone does not open.
    screen.app().dictation.recorder = |_| anyhow::bail!("no device");
    seams.tap_twice(&mut screen);
    says(&mut screen, Problem::Microphone);

    // Nobody says anything.
    screen.app().dictation.recorder = silent_microphone;
    seams.tap_twice(&mut screen);
    screen.wait("the microphone", |app| app.dictation.state().phase == Phase::Listening);
    seams.tap_twice(&mut screen);
    says(&mut screen, Problem::Nothing);
    screen.app().dictation.recorder = Recorder::start_made_up;
    assert!(history(&mut screen).is_empty(), "none of these has left a text");

    // The program in front takes no keys: the text is on the clipboard, and the history says so.
    seams.takes_keys.store(false, Ordering::Relaxed);
    seams.tap_twice(&mut screen);
    seams.talk(&mut screen);
    seams.tap_twice(&mut screen);
    says(&mut screen, Problem::Typing);
    assert_eq!(seams.copied.lock().unwrap().len(), 1);
    assert!(screen.shows(" · скопировано"));

    // Neither keys nor clipboard: the text is in the history, and nowhere else.
    seams.can_copy.store(false, Ordering::Relaxed);
    seams.tap_twice(&mut screen);
    seams.talk(&mut screen);
    seams.tap_twice(&mut screen);
    says(&mut screen, Problem::Clipboard);
    assert!(screen.shows(" · не вставлено"));
    assert_eq!((seams.copied.lock().unwrap().len(), history(&mut screen).len()), (1, 2));
}

// What is missing

#[test]
fn the_permission_card_says_what_is_missing_and_what_works_meanwhile_and_goes_when_it_is_given() {
    let home = tempfile::tempdir().unwrap();
    let (mut screen, seams) = open(home.path());
    *seams.system.lock().unwrap() = Looked { may_type: false, hears_keys: false, memory: Some(Verdict::Fine) };
    switch_on(&mut screen);
    screen.wait_for("the card", |screen| screen.has("Нужно разрешение системы"));
    let combination = Key::Dictation.name();
    assert!(screen.shows(&format!("Echo не слышит жест в других программах. Пока работает сочетание {combination}")));
    assert!(screen.shows("Echo не может печатать в других программах. Текст попадает в буфер обмена"));
    // Both buttons reach the system, and nothing else does. One question, not two on top of each other: whoever
    // may type is told about the keys as well.
    let told = |seams: &Seams| (seams.asked.lock().unwrap().clone(), seams.opened.lock().unwrap().clone());
    screen.click("Запросить разрешение");
    assert_eq!(told(&seams), (vec![Permission::Typing], vec![]));
    screen.click("Открыть настройки системы");
    assert_eq!(told(&seams), (vec![Permission::Typing], vec![Permission::Typing]));

    // The user gives one of the two: the card stays for the other one.
    *seams.system.lock().unwrap() = Looked { may_type: false, hears_keys: true, memory: Some(Verdict::Fine) };
    screen.wait_for("the gesture to be heard", |screen| !screen.shows("Echo не слышит жест"));
    assert!(screen.has("Нужно разрешение системы") && screen.shows("Echo не может печатать"));
    // The other way round, Echo may type and is still not told about the keys: then that is what is asked for.
    *seams.system.lock().unwrap() = Looked { may_type: true, hears_keys: false, memory: Some(Verdict::Fine) };
    screen.wait_for("the typing to be allowed", |screen| !screen.shows("Echo не может печатать"));
    assert!(screen.has("Нужно разрешение системы") && screen.shows("Echo не слышит жест"));
    screen.click("Запросить разрешение");
    screen.click("Открыть настройки системы");
    let both = vec![Permission::Typing, Permission::Watching];
    assert_eq!(told(&seams), (both.clone(), both));
    // And then both are given: the card goes by itself.
    *seams.system.lock().unwrap() = Looked { may_type: true, hears_keys: true, memory: Some(Verdict::Fine) };
    screen.wait_for("the card to go", |screen| !screen.has("Нужно разрешение системы"));

    // A system that has no such permissions never shows the card, whatever it says.
    *seams.system.lock().unwrap() = Looked { may_type: false, hears_keys: false, memory: Some(Verdict::Fine) };
    screen.app().dictation_screen.has_permissions = false;
    screen.wait("the next look", |app| app.dictation_screen.looked.is_some_and(|looked| !looked.may_type));
    assert!(!screen.has("Нужно разрешение системы"));

    // Nobody is asked while another mode is looked at.
    screen.act(Action::Switch(Mode::Records));
    *seams.system.lock().unwrap() = Looked { may_type: true, hears_keys: true, memory: Some(Verdict::Fine) };
    let start = Instant::now();
    screen.wait("more than a second", |_| start.elapsed() >= Duration::from_millis(1500));
    assert!(screen.app().dictation_screen.looked.is_some_and(|looked| !looked.may_type), "the old answer stands");
}

#[test]
fn a_missing_speech_model_and_too_little_memory_are_said_before_the_first_dictation_fails() {
    let home = tempfile::tempdir().unwrap();
    let (mut screen, seams) = open(home.path());
    // A file is open in "Медиа", as it may be on any day.
    let file = home.path().join("Созвон с подрядчиком.m4a");
    std::fs::write(&file, "not really sound").unwrap();
    screen.act(Action::Switch(Mode::Media));
    screen.drop_files(&[file]);
    assert!(matches!(screen.app().view(), View::Session(_)));
    let tools = screen.app().tools.clone();
    screen.app().tools = Tools { model: None, ..tools.clone() };
    switch_on(&mut screen);
    assert!(screen.shows("Нет модели распознавания: диктовке нечем записывать речь."));
    // With the way to the download: the place for new files, where its button is, and not the file that was open.
    screen.click("Открыть «Медиа»");
    assert_eq!(screen.app().view(), View::Media);
    assert!(screen.shows("Скачать модель распознавания"), "the button that downloads it is on that screen");

    // The model is there, and the memory is not.
    screen.app().tools = tools;
    *seams.system.lock().unwrap() = Looked { may_type: true, hears_keys: true, memory: Some(Verdict::No) };
    screen.act(Action::Switch(Mode::Dictation));
    screen.wait_for("the words about the memory", |screen| screen.shows("Сейчас мало памяти"));
    assert!(!screen.shows("Нет модели распознавания: диктовке"));
    // Tight is no reason to say anything: the dictation goes on.
    *seams.system.lock().unwrap() = Looked { may_type: true, hears_keys: true, memory: Some(Verdict::Tight) };
    screen.wait_for("the words to go", |screen| !screen.shows("Сейчас мало памяти"));

    // After a dictation the model stays in memory for a while, and it is the model that has filled the memory:
    // nothing is said then. Once the model is let go, here because another language is to be heard, it is said again.
    seams.dictate(&mut screen);
    *seams.system.lock().unwrap() = Looked { may_type: true, hears_keys: true, memory: Some(Verdict::No) };
    screen.wait("the next look", |app| {
        app.dictation_screen.looked.is_some_and(|looked| looked.memory == Some(Verdict::No))
    });
    assert!(screen.app().dictation.has_model() && !screen.shows("Сейчас мало памяти"));
    screen.app().settings.language = Some("de".into());
    screen.wait_for("the words about the memory", |screen| screen.shows("Сейчас мало памяти"));
    assert!(!screen.app().dictation.has_model());
}

// The history

#[test]
fn the_history_has_the_newest_text_first_and_each_can_be_copied_removed_and_all_of_them_cleared() {
    let home = tempfile::tempdir().unwrap();
    let (mut screen, seams) = open(home.path());
    switch_on(&mut screen);
    assert!(screen.shows("Здесь будут тексты, которые вы надиктовали"));
    assert!(!screen.has("Очистить"), "there is nothing to clear");
    seams.dictate(&mut screen);
    seams.may_type.store(false, Ordering::Relaxed);
    seams.tap_twice(&mut screen);
    seams.talk(&mut screen);
    seams.tap_twice(&mut screen);
    screen.wait_for("the second one", |screen| history(screen).len() == 2);
    let all = history(&mut screen);
    assert_eq!((all[0].1, all[1].1), (Fate::Copied, Fate::Inserted), "newest first");
    assert!(!screen.shows("Здесь будут тексты"));
    // Each says when it was said and what became of it.
    let about: Vec<String> =
        screen.harness.query_all_by_label_contains(" · ").map(|node| node.accesskit_node().value().unwrap()).collect();
    assert_eq!(about.len(), 2);
    assert!(about[0].ends_with(" · скопировано") && about[1].ends_with(" · вставлено"), "{about:?}");
    let today = jiff::Timestamp::now().to_zoned_datetime(jiff::tz::TimeZone::get("Europe/Moscow").unwrap());
    assert!(about[0].starts_with(&Language::Russian.date(today.date())), "{about:?}");
    let first = place(&screen, about[0].as_str()).top();
    assert!(first < place(&screen, about[1].as_str()).top(), "the newest one stands above");

    // Copied by its button: the whole text, as it was said.
    let copied = screen.copied_after(|screen| screen.harness.get_all_by_label("Копировать").next().unwrap().click());
    assert_eq!(copied.as_deref(), Some(all[0].0.as_str()));
    // Removed by its button, without a question: one text is not much to lose.
    screen.click_first("Удалить");
    assert_eq!(history(&mut screen), [all[1].clone()]);
    assert!(!screen.shows(" · скопировано"));

    // All of them at once, after a question. Backing out keeps them.
    screen.click("Очистить");
    assert!(screen.has("Очистить историю диктовок?"));
    screen.click("Отмена");
    assert!(!screen.has("Очистить историю диктовок?") && history(&mut screen).len() == 1);
    screen.click("Очистить");
    screen.click_last("Очистить");
    assert!(history(&mut screen).is_empty() && screen.shows("Здесь будут тексты"));
    assert!(!home.path().join("dictations.json").exists(), "nothing stays on disk");
}

#[test]
fn the_history_is_still_there_after_a_restart_and_a_long_text_opens_by_a_click() {
    let home = tempfile::tempdir().unwrap();
    let (mut screen, seams) = open(home.path());
    switch_on(&mut screen);
    seams.dictate(&mut screen);
    let said = history(&mut screen);
    // Something long, of an earlier day.
    let long = "Очень длинная диктовка о том, что надо сделать на этой неделе. ".repeat(12);
    screen.app().dictation.history.add_at(&long, Fate::Kept, "2026-12-01T07:30:00.000Z".into()).unwrap();
    drop(screen);

    let (mut screen, _) = open(home.path());
    screen.act(Action::Switch(Mode::Dictation));
    let found = history(&mut screen);
    assert_eq!(found.len(), 2);
    assert_eq!((found[0].clone(), found[1].clone()), ((long.clone(), Fate::Kept), said[0].clone()));
    assert!(screen.shows("01.12.2026, 10:30 · не вставлено"), "in the time of the place where the user is");

    // Cut to a few lines until it is clicked, and cut again by the next click.
    let folded = place(&screen, &long).height();
    screen.click(&long);
    let whole = place(&screen, &long).height();
    assert!(folded < 70.0 && whole > folded + 40.0, "{folded} and {whole}");
    screen.click(&long);
    assert_eq!(place(&screen, &long).height(), folded);
}

// Leaving

#[test]
fn quitting_echo_closes_the_microphone_of_a_dictation_and_ends_its_bubble() {
    let home = tempfile::tempdir().unwrap();
    let (mut screen, seams) = open(home.path());
    switch_on(&mut screen);
    seams.tap_twice(&mut screen);
    seams.talk(&mut screen);
    let sound = home.path().join("dictation");
    assert_eq!(std::fs::read_dir(&sound).unwrap().count(), 1, "the sound of the dictation is on disk while it is said");
    let shown = seams.pictures.lock().unwrap().len();
    // Whatever ends Echo: the window, the Dock, or a computer that is shut down.
    eframe::App::on_exit(screen.app());
    assert_eq!(std::fs::read_dir(&sound).unwrap().count(), 0, "the microphone is closed, and its sound is gone");
    screen.settle();
    assert_eq!(seams.pictures.lock().unwrap().len(), shown, "nobody tells the bubble anything any more");
}

// The smallest window, and the four languages

/// Fails if two of these lie on each other, or if one of them leaves the window.
fn apart(what: &str, parts: &[(String, Rect)], window: egui::Vec2) {
    let window = Rect::from_min_size(egui::Pos2::ZERO, window);
    for (index, (name, rect)) in parts.iter().enumerate() {
        assert!(rect.width() > 0.0 && rect.height() > 0.0, "{what}: {name} has no size: {rect:?}");
        assert!(window.contains_rect(*rect), "{what}: {name} leaves the window: {rect:?}");
        for (other, place) in &parts[index + 1..] {
            // Edges may touch. Half a point is what the rounding of a position can add.
            assert!(
                !rect.shrink(0.5).intersects(place.shrink(0.5)),
                "{what}: {name} {rect:?} lies on {other} {place:?}"
            );
        }
    }
}

#[test]
fn in_the_smallest_window_nothing_of_the_dictation_mode_lies_on_anything_else_in_any_language() {
    for navigation in [Navigation::Left, Navigation::Top] {
        for (language, code, _) in Language::ALL {
            let what = format!("{navigation:?} {code}");
            let home = tempfile::tempdir().unwrap();
            // The dark theme with the navigation on the left, and the light one with it at the top.
            let dark = navigation == Navigation::Left;
            let place_of_navigation = if dark { "left" } else { "top" };
            let settings = format!(
                r#"{{"setupDone": true, "uiLanguage": "{code}", "dark": {dark}, "navigation": "{place_of_navigation}"}}"#
            );
            std::fs::write(home.path().join("settings.json"), settings).unwrap();
            let (mut screen, seams) = open(home.path());
            assert_eq!(screen.app().settings.navigation, navigation);
            let t = language.strings();
            screen.harness.set_size(MIN_SIZE);
            screen.act(Action::Switch(Mode::Dictation));
            let parts = |screen: &Screen, labels: &[&str]| -> Vec<(String, Rect)> {
                labels.iter().map(|label| ((*label).to_owned(), place(screen, label))).collect()
            };

            // Off: the two sentences and the button.
            let off = parts(&screen, &[&t.dictation_about, &t.dictation_turn_on, &t.dictation_enabled]);
            apart(&format!("{what}, off"), &off, MIN_SIZE);
            screen.save_any(&format!("dictation-off-small-{code}-{place_of_navigation}"));

            // On, with everything that can be missing, and something in the history.
            *seams.system.lock().unwrap() = Looked { may_type: false, hears_keys: false, memory: Some(Verdict::Fine) };
            screen.click(&t.dictation_turn_on);
            screen.wait_for("the card", |screen| screen.has(&t.dictation_permission_title));
            let long = "Очень длинная диктовка о том, что надо сделать на этой неделе. ".repeat(12);
            screen.app().dictation.history.add_at(&long, Fate::Kept, "2026-12-01T07:30:00.000Z".into()).unwrap();
            screen
                .app()
                .dictation
                .history
                .add_at("Короткая. ", Fate::Inserted, "2026-12-02T07:30:00.000Z".into())
                .unwrap();
            screen.settle();
            let name = gesture_name(DictationGesture::OptionTwice, t, true);
            let labels = [
                t.dictation_enabled.as_str(),
                &t.dictation_permission_title,
                &t.dictation_no_typing,
                &t.dictation_ask,
                &t.open_system_settings,
                &name,
                &t.dictation_idle,
                &t.dictation_try,
            ];
            apart(&format!("{what}, on"), &parts(&screen, &labels), MIN_SIZE);
            screen.save_any(&format!("dictation-on-small-{code}-{place_of_navigation}"));

            // With the permission the card goes, and the history has come up into the window: two texts, each with
            // its time under it and its two buttons beside it.
            *seams.system.lock().unwrap() = Looked { may_type: true, hears_keys: true, memory: Some(Verdict::Fine) };
            screen.wait_for("the card to go", |screen| !screen.has(&t.dictation_permission_title));
            let all = |screen: &Screen, label: &str| -> Vec<(String, Rect)> {
                let found = screen.harness.query_all_by_label(label);
                found.enumerate().map(|(index, node)| (format!("{label} {index}"), node.rect())).collect()
            };
            let mut rows = parts(&screen, &[&t.dictation_history, &t.dictation_clear, "Короткая. ", &long]);
            rows.extend(all(&screen, &t.copy));
            rows.extend(all(&screen, &t.delete));
            let times = screen.harness.query_all_by_label_contains(" · ");
            rows.extend(times.enumerate().map(|(index, node)| (format!("the time {index}"), node.rect())));
            assert_eq!(rows.len(), 10, "{what}: {rows:?}");
            apart(&format!("{what}, the history"), &rows, MIN_SIZE);
            screen.save_any(&format!("dictation-history-small-{code}-{place_of_navigation}"));

            // The section in the settings: no name of a row is cut, and the list of gestures stands clear of its
            // name.
            screen.act(Action::OpenSettings(Some(Section::Dictation)));
            let labels = [t.dictation_enabled.as_str(), &t.dictation_gesture, &t.dictation_paste, &t.dictation_strip];
            let mut rows: Vec<(String, Rect)> =
                labels.iter().map(|label| ((*label).to_owned(), leftmost(&screen, label))).collect();
            for (label, rect) in &rows {
                let whole = width_of(&screen, label, 15.0);
                assert!((rect.width() - whole).abs() < 1.0, "{what}: {label:?} is cut to {} of {whole}", rect.width());
            }
            let list = screen.harness.get_all_by_label(name.as_str()).last().unwrap().rect();
            assert_eq!(list.width(), GESTURES, "{what}");
            rows.push((name.clone(), list));
            apart(&format!("{what}, the settings"), &rows, MIN_SIZE);
            assert!(screen.has(&t.dictation_like_calls), "{what}");
            // Every gesture has room in that list: ten points before its name, and the arrow of the list after it.
            for mac in [true, false] {
                for gesture in offered(mac) {
                    let name = gesture_name(*gesture, t, mac);
                    let needs = width_of(&screen, &name, 14.0) + 38.0;
                    assert!(needs <= GESTURES, "{what}: {name:?} needs {needs} points");
                }
            }
            // The longest of them, for the eye.
            screen.app().settings.dictation.gesture = Some(DictationGesture::HoldRightCommand);
            screen.settle();
            screen.save_any(&format!("dictation-settings-small-{code}-{place_of_navigation}"));
        }
    }
}

/// The leftmost thing with this name: the name of a row in the settings, and not the control at its end.
fn leftmost(screen: &Screen, label: &str) -> Rect {
    let all = screen.harness.query_all_by_label(label).map(|node| node.rect());
    all.min_by(|one, other| one.left().total_cmp(&other.left())).expect("nothing with this name")
}

/// How wide a text is when nothing of it is cut, in the font that the interface is set in.
fn width_of(screen: &Screen, text: &str, size: f32) -> f32 {
    let font = egui::FontId::new(size, egui::FontFamily::Name("regular".into()));
    screen.harness.ctx.fonts_mut(|fonts| fonts.layout_no_wrap(text.to_owned(), font, egui::Color32::WHITE)).size().x
}

// Pictures

/// The mode and its section of the settings in both themes, to be looked at: `ECHO_SCREENS=<folder>` saves them.
#[test]
fn the_mode_and_its_settings_are_drawn_in_every_state_in_both_themes() {
    for (dark, theme) in [(true, "dark"), (false, "light")] {
        let home = tempfile::tempdir().unwrap();
        let (mut screen, seams) =
            open_as(home.path(), &format!(r#"{{"setupDone": true, "uiLanguage": "ru", "dark": {dark}}}"#));
        // A model that is slow enough for a picture of the writing.
        std::fs::write(home.path().join("Модели 日本語").join("whisper-live-takes"), "1500").unwrap();
        screen.act(Action::Switch(Mode::Dictation));
        screen.save(&format!("dictation-off-{theme}"));
        screen.click("Включить диктовку");
        screen.save(&format!("dictation-empty-{theme}"));

        // What can be missing: the model and the permissions, or the memory.
        let whole = screen.app().tools.clone();
        screen.app().tools = Tools { model: None, ..whole.clone() };
        *seams.system.lock().unwrap() = Looked { may_type: false, hears_keys: false, memory: Some(Verdict::Fine) };
        screen.wait_for("the card", |screen| screen.has("Нужно разрешение системы"));
        screen.save(&format!("dictation-missing-{theme}"));
        screen.app().tools = whole;
        *seams.system.lock().unwrap() = Looked { may_type: true, hears_keys: true, memory: Some(Verdict::No) };
        screen.wait_for("the words about the memory", |screen| screen.shows("Сейчас мало памяти"));
        screen.save(&format!("dictation-memory-{theme}"));
        *seams.system.lock().unwrap() = Looked { may_type: true, hears_keys: true, memory: Some(Verdict::Fine) };
        screen.wait_for("the words to go", |screen| !screen.shows("Сейчас мало памяти"));

        // A dictation, from the gesture to the text in the field.
        seams.tap_twice(&mut screen);
        seams.talk(&mut screen);
        screen.save(&format!("dictation-listening-{theme}"));
        seams.tap_twice(&mut screen);
        screen.wait_for("the writing", |screen| screen.shows("Записываю текст…"));
        screen.save(&format!("dictation-writing-{theme}"));
        screen.wait_for("the text", |screen| seams.arrive(screen));
        screen.wait_for("the tick", |screen| screen.shows("Вставлено"));
        screen.save(&format!("dictation-inserted-{theme}"));

        // Without the permission the text is copied.
        seams.may_type.store(false, Ordering::Relaxed);
        seams.tap_twice(&mut screen);
        seams.talk(&mut screen);
        seams.tap_twice(&mut screen);
        screen.wait_for("the words", |screen| screen.shows("Скопировано. Вставьте Cmd+V"));
        screen.save(&format!("dictation-copied-{theme}"));
        seams.may_type.store(true, Ordering::Relaxed);

        // A refusal, in the words of the bubble.
        screen.app().dictation.recorder = |_| anyhow::bail!("no device");
        seams.tap_twice(&mut screen);
        screen.wait("the refusal", |app| app.dictation.state().phase == Phase::Refused(Problem::Microphone));
        screen.save(&format!("dictation-refused-{theme}"));
        screen.app().dictation.recorder = Recorder::start_made_up;

        // The history with a long text, cut and whole, and the question before all of it is removed.
        let long = "Очень длинная диктовка о том, что надо сделать на этой неделе. ".repeat(12);
        screen.app().dictation.history.add_at(&long, Fate::Kept, "2026-12-01T07:30:00.000Z".into()).unwrap();
        screen.wait("the words to go", |app| app.dictation.state().phase == Phase::Idle);
        screen.save(&format!("dictation-history-{theme}"));
        screen.click(&long);
        screen.save(&format!("dictation-history-whole-{theme}"));
        screen.click(&long);
        screen.click("Очистить");
        screen.save(&format!("dictation-clear-{theme}"));
        screen.click("Отмена");

        // The section of the settings, its list of gestures, and the key among the keys of the whole computer.
        screen.act(Action::OpenSettings(Some(Section::Dictation)));
        screen.save(&format!("dictation-settings-{theme}"));
        screen.click_last("Дважды Option");
        screen.save(&format!("dictation-settings-gestures-{theme}"));
        screen.click("Удерживать клавишу с глобусом");
        screen.save(&format!("dictation-settings-chosen-{theme}"));
        screen.act(Action::OpenSettings(Some(Section::Keys)));
        screen.save(&format!("dictation-settings-keys-{theme}"));
    }
}
