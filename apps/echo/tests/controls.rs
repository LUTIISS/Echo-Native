//! What a running call lets the user do beyond Echo, and from any other program: the microphone of the whole system,
//! the microphone and the source that the call is recorded from, and the keys that work while another program is in
//! front. The sound settings here are made up, and so are the devices of every recorder: no test reaches a real
//! microphone, and none takes a key away from another program.

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Screen, Sound, connected, input, installed, talking};
use echo::app::{Action, Call, MIN_SIZE, Mode};
use echo::hotkey::Key;
use echo::i18n::Language;
use echo::microphone::MuteControl;
use echo::record::Live;
use echo::settings_window::Section;
use echo::talk::{Hint, Kind, State, Talk};
use echo_capture::{App, GONE, Recorder, TrackStatus};
use echo_core::live::Text;
use echo_core::settings::Settings;
use egui::accesskit::Role;
use egui::{Rect, Vec2, ViewportCommand, pos2, vec2};
use egui_kittest::kittest::{NodeT as _, Queryable as _};

const BAR: &str = "Пульт поверх остальных окон";
const HANDLE: &str = "Вернуть обычное окно";
const MUTE: &str = "Выключить микрофон для всех программ";
const UNMUTE: &str = "Включить микрофон";
const OPEN: &str = "Развернуть пульт";
const CLOSE: &str = "Свернуть пульт";
const STOP: &str = "Остановить запись";
const HIDE: &str = "Скрывать от показа экрана";
/// The two buttons of a call that open a list, by what they are called while nothing else is chosen.
const MICROPHONE: &str = "Микрофон: MacBook Pro Microphone";
const SOURCE: &str = "Звук созвона: Весь звук компьютера";
const FOR_ALL: &str = "Меняется для всех программ. Программа созвона перейдёт на этот микрофон, если в ней выбран \
                       системный.";
const AGAIN: &str = "Система переключилась на другой микрофон. Echo выключил и его.";
const BY_VOLUME: &str = "У этого микрофона нет выключателя, поэтому его громкость убавлена до нуля. Программа созвона \
                         может прибавить её сама.";
const NO_SWITCH: &str = "У этого микрофона нет выключателя, система не может его отключить";
const LEFT_OFF: &str = "Микрофон остался выключенным";
const KEEP_OFF: &str = "Оставить выключенным";
const SWITCH_ON: &str = "Включить";

fn place(screen: &Screen, label: &str) -> Rect {
    screen.harness.get_by_label(label).rect()
}

/// A call with its text, without a recorder: enough for everything that does not go through one.
fn a_call(screen: &mut Screen) {
    screen.app().mode = Mode::Live;
    screen.app().live = Some(talking(754));
    screen.app().talk = Some(Talk::for_test(Text { is_ready: true, ..Text::default() }, Vec::new(), None));
    screen.settle();
}

/// The same with Claude connected, which is the stand-in here.
fn a_call_with_hints(screen: &mut Screen) {
    connected(screen);
    a_call(screen);
    screen.act(Action::SaveSettings);
    assert!(screen.app().talk.as_ref().unwrap().is_connected());
}

/// A call that a made-up recorder records, with the screen of a call that has its text.
fn a_recorded_call(screen: &mut Screen) -> std::path::PathBuf {
    screen.app().recorder = Recorder::start_made_up;
    // The text of the call needs a program that these tests do not start.
    screen.app().settings.live_text = false;
    screen.begin_call();
    screen.app().talk = Some(Talk::for_test(Text { is_ready: true, ..Text::default() }, Vec::new(), None));
    screen.settle();
    match &screen.app().call {
        Some(Call::Running(recording, _)) => recording.dir.clone(),
        _ => unreachable!("the call runs"),
    }
}

/// Lets the call go on for this long, by its own clock.
fn record_for(screen: &mut Screen, time: Duration) {
    let until = screen.app().live.as_ref().unwrap().elapsed + time;
    screen.wait("the call goes on", |app| app.live.as_ref().is_some_and(|live| live.elapsed >= until));
}

/// Stops the call and waits until its files are closed.
fn stop(screen: &mut Screen) {
    screen.act(Action::StopRecording);
    screen.wait("the files are closed", |app| app.call.is_none());
}

/// The pitch of the tone that a made-up device plays in the last part of a file: how far apart the moments are at
/// which the sound goes up through zero, most of the time. A busy computer leaves holes in what a made-up device
/// delivers, and a hole is one odd distance among many even ones. The very end is left out, where a file may end
/// in silence.
fn pitch_at_the_end(file: &Path) -> f64 {
    let bytes = std::fs::read(file).unwrap();
    let rate = u32::from_le_bytes(bytes[24..28].try_into().unwrap()) as usize;
    let samples: Vec<i16> = bytes[44..].as_chunks::<2>().0.iter().map(|pair| i16::from_le_bytes(*pair)).collect();
    let part = &samples[samples.len() - rate * 7 / 10..samples.len() - rate / 5];
    let rises: Vec<usize> = (1..part.len()).filter(|at| part[at - 1] < 0 && part[*at] >= 0).collect();
    let mut apart: Vec<usize> = rises.windows(2).map(|pair| pair[1] - pair[0]).collect();
    apart.sort_unstable();
    apart.get(apart.len() / 2).map_or(0.0, |middle| rate as f64 / *middle as f64)
}

fn saved(home: &Path) -> Settings {
    Settings::load(&home.join("settings.json"))
}

/// A computer on which Echo has been used, with its settings on disk and these sound settings.
fn used_with(home: &Path, sound: Arc<Sound>) -> Screen {
    let settings =
        Settings { ui_language: Some("ru".into()), dark: Some(true), setup_done: true, ..Settings::default() };
    settings.save(&home.join("settings.json")).unwrap();
    Screen::start_with(home, sound)
}

fn is_disabled(screen: &Screen, label: &str) -> bool {
    screen.harness.get_by_label(label).accesskit_node().is_disabled()
}

/// How much of a place is as red as a warning.
fn red(screen: &mut Screen, place: Rect) -> usize {
    let is_red = |[red, green, blue]: [u8; 3]| red > 110 && red > green.max(blue).saturating_add(50);
    screen.picture().dots(place, is_red)
}

// The microphone of the whole system

#[test]
fn the_button_in_the_bar_and_on_the_call_screen_switches_the_microphone_off_for_every_program_and_on_again() {
    let mut screen = Screen::new(true);
    a_call(&mut screen);
    // On the screen of the call, before the button of the bar.
    assert!(place(&screen, MUTE).right() < place(&screen, BAR).left());
    assert_eq!(place(&screen, MUTE).size(), Vec2::splat(32.0));
    let key = Key::Microphone.name();
    assert_eq!(screen.said_of(MUTE), format!("{MUTE} ({key})"), "a pointer that rests on it learns the key");
    let tile = place(&screen, MUTE);
    assert_eq!(red(&mut screen, tile), 0, "a microphone that is on is no warning");
    screen.click(MUTE);
    assert!(screen.sound.is_off() && !screen.has(MUTE), "nobody hears it, in no program");
    assert_eq!(screen.said_of(UNMUTE), format!("{UNMUTE} ({key})"));
    assert_eq!(place(&screen, UNMUTE), tile, "the same button in the same place");
    // Crossed, on the tone of a warning: off beyond doubt.
    assert!(red(&mut screen, tile) > 300, "{}", red(&mut screen, tile));

    // The bar shows the same, before the button for a hint.
    screen.click(BAR);
    assert_eq!(place(&screen, UNMUTE).right(), 236.0, "where the hint stands when somebody can be asked");
    let tile = place(&screen, UNMUTE);
    assert!(red(&mut screen, tile) > 300);
    screen.click(UNMUTE);
    assert!(!screen.sound.is_off() && screen.has(MUTE));
    assert_eq!(red(&mut screen, tile), 0);
    assert_eq!(screen.sound.state().changes, ["off", "on"], "one question to the system for each click");
    // In a light window the tone is the same.
    let mut screen = Screen::new(false);
    a_call(&mut screen);
    screen.click(MUTE);
    let tile = place(&screen, UNMUTE);
    assert!(red(&mut screen, tile) > 300, "{}", red(&mut screen, tile));
}

#[test]
fn the_window_never_waits_for_the_sound_system() {
    let mut screen = Screen::new(true);
    a_call(&mut screen);
    screen.click(BAR);
    // The sound service hangs: whoever asks it waits.
    screen.sound.change(|state| state.is_held = true);
    let (window, asked) = (std::thread::current().id(), screen.sound.state().asked_from.len());
    let begun = Instant::now();
    screen.harness.get_by_label(MUTE).click();
    for _ in 0..40 {
        screen.step();
    }
    // Ten seconds of the interface clock have passed in no time, with a picture for each quarter of them.
    assert!(begun.elapsed() < Duration::from_secs(2), "{:?} for forty pictures", begun.elapsed());
    // What was last known is what the button shows, and everything else goes on working.
    assert!(screen.has(MUTE) && !screen.has(UNMUTE));
    screen.harness.get_by_label(OPEN).click();
    for _ in 0..8 {
        screen.step();
    }
    assert!(screen.has(CLOSE) && screen.size().y > 100.0, "the bar has opened meanwhile");
    // The question about the switch is on its way, on a thread of its own. It may take that thread a moment to get
    // as far as the service.
    let begun = Instant::now();
    while screen.sound.state().asked_from.len() == asked {
        assert!(begun.elapsed() < Duration::from_secs(20), "nobody has asked the sound system");
        std::thread::sleep(Duration::from_millis(1));
    }
    let state = screen.sound.state();
    assert!(!state.asked_from.contains(&window), "nothing is asked from the thread that draws the window");
    // The questions do not pile up behind the one that hangs.
    let waiting = state.asked_from.len() - asked;
    assert!(waiting <= 3, "{waiting} questions wait for the service");
    assert!(state.changes.is_empty() && !screen.sound.is_off());

    // The service is well again, and the answer comes with it.
    screen.sound.change(|state| state.is_held = false);
    screen.wait("the microphone is off", |app| app.microphone.is_off());
    assert!(screen.has(UNMUTE) && screen.sound.is_off());
    assert!(!screen.sound.state().asked_from.contains(&window));
}

#[test]
fn the_wish_to_be_silent_outlives_a_change_of_the_default_microphone_and_echo_says_so_once() {
    let mut screen = Screen::new(true);
    a_call(&mut screen);
    screen.click(BAR);
    screen.click(OPEN);
    screen.click(MUTE);
    assert!(screen.sound.is_off() && !screen.shows(AGAIN));
    assert!(!screen.shows("громкость убавлена"), "a microphone with a switch is simply off");
    // A headset connects in the middle of the call. The system gives it to every program, and it is on.
    screen.sound.connect("headset", "Гарнитура");
    assert!(!screen.sound.is_off());
    screen.wait("silence again", |app| app.microphone.is_off() && app.microphone.was_brought_back);
    assert!(screen.sound.is_off(), "the headset is switched off as well");
    assert_eq!(screen.sound.state().changes, ["off", "off"]);
    assert!(screen.has(UNMUTE) && screen.has(AGAIN), "and the open bar says what has happened");
    let window = Rect::from_min_size(pos2(0.0, 0.0), screen.size()).shrink2(vec2(13.0, 0.0));
    assert!(window.contains_rect(place(&screen, AGAIN)), "{:?}", place(&screen, AGAIN));
    // It happens again: silence again, and nothing new to say.
    screen.sound.connect("webcam", "Камера");
    screen.wait("silence a third time", |app| app.microphone.is_off() && app.sources.frozen);
    screen.wait("the third microphone is off", |_| true);
    assert!(screen.sound.is_off());
    assert_eq!(screen.harness.query_all_by_label(AGAIN).count(), 1, "said once");
    // The screen of the call says the same.
    screen.click(HANDLE);
    assert!(screen.has(AGAIN) && screen.has(UNMUTE));

    // Switched on by the user, it stays on whatever the system does next, and there is nothing left to say.
    screen.click(UNMUTE);
    assert!(!screen.sound.is_off() && !screen.shows(AGAIN));
    let changes = screen.sound.state().changes.len();
    screen.sound.connect("speakerphone", "Спикерфон");
    screen.wait("the system has been asked again", |app| {
        app.microphone.default_input().is_some_and(|input| input.id == "speakerphone")
    });
    assert!(!screen.sound.is_off() && screen.has(MUTE) && !screen.shows(AGAIN));
    assert_eq!(screen.sound.state().changes.len(), changes, "nothing was changed for a user who wants to be heard");

    // A system that takes a moment to do what it was told has not brought anything back: it is asked once more,
    // and there is nothing to say about it.
    let mut screen = Screen::new(true);
    a_call(&mut screen);
    screen.click(BAR);
    screen.click(OPEN);
    screen.sound.change(|state| state.late = 2);
    screen.harness.get_by_label(MUTE).click();
    screen.wait("silence at last", |app| app.microphone.is_off());
    assert!(screen.sound.is_off() && !screen.shows(AGAIN) && !screen.app().microphone.was_brought_back);
    assert_eq!(screen.sound.state().changes, ["off", "off"]);
}

#[test]
fn the_end_of_a_call_switches_on_only_what_echo_has_switched_off() {
    // Switched off with the button of Echo, the microphone is on again when the call is over.
    let mut screen = Screen::new(true);
    a_call(&mut screen);
    screen.click(MUTE);
    assert!(screen.sound.is_off());
    screen.app().live = None;
    screen.wait("the microphone is on", |app| !app.microphone.is_off());
    assert!(!screen.sound.is_off());
    assert_eq!(screen.sound.state().changes, ["off", "on"]);
    assert!(screen.sound.state().noted.is_empty(), "and nothing is left to remember after Echo");

    // One that somebody else has switched off is none of Echo's business: it shows, and it stays.
    let mut screen = Screen::new(true);
    screen.sound.change(|state| state.off = vec!["built-in".into()]);
    a_call(&mut screen);
    screen.wait("the system has said so", |app| app.microphone.is_off());
    assert!(screen.has(UNMUTE) && !screen.has(MUTE));
    screen.app().live = None;
    screen.settle();
    assert!(screen.sound.is_off() && screen.sound.state().changes.is_empty(), "{:?}", screen.sound.state());
    assert!(!screen.has(LEFT_OFF), "and Echo does not ask about it afterwards either");
    // Unless the user asks for it during a call: the button is there for that.
    a_call(&mut screen);
    screen.wait("the system has said so", |app| app.microphone.is_off());
    screen.click(UNMUTE);
    assert!(!screen.sound.is_off());
    assert_eq!(screen.sound.state().changes, ["on"]);

    // A call that ends while the system has not answered yet still gets its microphone back.
    let mut screen = Screen::new(true);
    a_call(&mut screen);
    screen.sound.change(|state| state.is_held = true);
    screen.harness.get_by_label(MUTE).click();
    screen.step();
    screen.app().live = None;
    screen.step();
    screen.sound.change(|state| state.is_held = false);
    screen.wait("both answers", |app| !app.microphone.is_asking() && !app.microphone.is_off());
    assert!(!screen.sound.is_off(), "{:?}", screen.sound.state().changes);
}

#[test]
fn a_microphone_that_was_left_off_is_offered_to_be_switched_on_when_echo_starts() {
    let left_off = || {
        let sound = Arc::new(Sound::default());
        sound.change(|state| {
            state.inputs =
                vec![echo::microphone::Input { is_default: true, ..input("built-in", "MacBook Pro Microphone") }];
            // Echo ended in the middle of a call, with the microphone switched off: the note says so.
            (state.off, state.noted) = (vec!["built-in".into()], vec!["built-in".into()]);
        });
        sound
    };
    // The question, and "yes".
    let home = tempfile::tempdir().unwrap();
    let mut screen = used_with(home.path(), left_off());
    screen.wait_for("the question", |screen| screen.has(LEFT_OFF));
    assert!(screen.shows("Сейчас его не слышит ни одна программа"));
    screen.click(SWITCH_ON);
    assert!(!screen.sound.is_off() && !screen.has(LEFT_OFF));
    assert_eq!(screen.sound.state().changes, ["on"]);
    screen.settle();
    assert!(!screen.has(LEFT_OFF), "asked once");

    // "No": it stays off, nobody asks again, and the end of the next call leaves it alone as well.
    let home = tempfile::tempdir().unwrap();
    let mut screen = used_with(home.path(), left_off());
    screen.wait_for("the question", |screen| screen.has(LEFT_OFF));
    screen.click(KEEP_OFF);
    screen.settle();
    assert!(screen.sound.is_off() && !screen.has(LEFT_OFF) && screen.sound.state().changes.is_empty());
    a_call(&mut screen);
    screen.app().live = None;
    screen.settle();
    assert!(screen.sound.is_off() && screen.sound.state().changes.is_empty());

    // Somebody switches it on in the settings of the system while the question is there: nothing is left to ask.
    let home = tempfile::tempdir().unwrap();
    let mut screen = used_with(home.path(), left_off());
    screen.wait_for("the question", |screen| screen.has(LEFT_OFF));
    screen.sound.change(|state| state.off.clear());
    screen.wait_for("the question is gone", |screen| !screen.has(LEFT_OFF));

    // A computer on which nothing was left off is asked nothing, and neither is one whose microphone somebody
    // else has switched off.
    let home = tempfile::tempdir().unwrap();
    let sound = left_off();
    sound.change(|state| state.noted.clear());
    let mut screen = used_with(home.path(), sound);
    screen.settle();
    screen.wait("the system has answered", |app| !app.microphone.is_asking());
    assert!(!screen.has(LEFT_OFF) && screen.sound.is_off());
}

#[test]
fn a_microphone_that_cannot_be_switched_has_a_button_that_says_why_and_one_with_a_volume_says_what_that_is_worth() {
    // Neither a switch nor a volume.
    let mut screen = Screen::new(true);
    screen.sound.change(|state| state.inputs[0].mute = MuteControl::Missing);
    a_call(&mut screen);
    screen.wait("the system has said what it can do", |app| app.microphone.known.is_some());
    let button = format!("{MUTE}. {NO_SWITCH}");
    assert!(screen.has(&button) && is_disabled(&screen, &button), "there, and it takes no click");
    assert_eq!(screen.said_of(&button), button, "a pointer that rests on it is told why");
    screen.harness.get_by_label(&button).click();
    screen.settle();
    assert!(screen.sound.state().changes.is_empty() && !screen.sound.is_off());
    assert!(!screen.shows("Не удалось"), "nothing was tried, so nothing has failed");
    // The key does not get further than the button.
    screen.app().keys.press(Key::Microphone);
    screen.settle();
    assert!(!screen.sound.is_off(), "{:?}", screen.sound.state().changes);
    assert!(screen.shows("Не удалось выключить микрофон"), "and the call says that it could not");

    // No microphone at all.
    let mut screen = Screen::new(true);
    screen.sound.change(|state| state.inputs.clear());
    a_call(&mut screen);
    screen.wait("the system has said what it has", |app| app.microphone.known.is_some());
    let button = format!("{MUTE}. Микрофон не подключён");
    assert!(is_disabled(&screen, &button));

    // Only a volume: it works, and for as long as it is off the open bar says what that silence is worth.
    let mut screen = Screen::new(true);
    screen.sound.change(|state| state.inputs[0].mute = MuteControl::Volume);
    a_call(&mut screen);
    screen.click(BAR);
    screen.click(OPEN);
    assert!(!screen.shows(BY_VOLUME));
    let plain = screen.size().y;
    screen.click(MUTE);
    assert!(screen.sound.is_off() && screen.has(BY_VOLUME));
    let (note, window) = (place(&screen, BY_VOLUME), Rect::from_min_size(pos2(0.0, 0.0), screen.size()));
    assert!(window.shrink2(vec2(13.0, 0.0)).contains_rect(note), "{note:?}");
    assert!(screen.size().y > plain + 40.0 && note.bottom() < place(&screen, HIDE).top(), "the bar has grown by it");
    screen.click(UNMUTE);
    assert!(!screen.shows(BY_VOLUME) && screen.size().y == plain);
}

#[test]
fn a_failure_is_said_in_words_in_the_bar_and_on_the_screen_of_the_call() {
    let failed = "Не удалось выключить микрофон: the sound service is not well";
    let mut screen = Screen::new(true);
    a_call(&mut screen);
    screen.sound.change(|state| state.fails = Some("the sound service is not well".into()));
    screen.click(MUTE);
    // On the screen of the call, under its header and above the text.
    assert!(screen.has(failed) && screen.has(MUTE) && !screen.sound.is_off(), "the button shows what is");
    let (said, header) = (place(&screen, failed), place(&screen, MUTE));
    assert!(said.top() > header.bottom() && said.left() >= 70.0, "{said:?}");
    // A wish that failed is not carried out later, behind the back of a user who has gone on talking.
    screen.sound.change(|state| state.fails = None);
    screen.settle();
    screen.settle();
    assert!(!screen.sound.is_off() && screen.sound.state().changes.is_empty(), "{:?}", screen.sound.state().changes);
    screen.sound.change(|state| state.fails = Some("the sound service is not well".into()));
    // In the open bar, under the two rows.
    screen.click(BAR);
    screen.click(OPEN);
    let said = place(&screen, failed);
    let window = Rect::from_min_size(pos2(0.0, 0.0), screen.size());
    assert!(window.shrink2(vec2(13.0, 0.0)).contains_rect(said) && said.top() > place(&screen, SOURCE).bottom());
    // The same for switching on, and for another microphone.
    screen.sound.change(|state| (state.fails, state.off) = (None, vec!["built-in".into()]));
    screen.wait("the system has said that it is off", |app| app.microphone.is_off());
    screen.sound.change(|state| state.fails = Some("no".into()));
    screen.click(UNMUTE);
    assert!(screen.has("Не удалось включить микрофон: no") && !screen.shows(failed), "one failure at a time");
    screen.app().act(Action::UseMicrophone("built-in".into()));
    screen.settle();
    assert!(screen.has("Не удалось выбрать микрофон: no"));

    // It works again, and there is nothing left to say.
    screen.sound.change(|state| state.fails = None);
    screen.click(UNMUTE);
    assert!(!screen.sound.is_off() && !screen.shows("Не удалось"));
}

// The two choices of a running call

#[test]
fn the_open_bar_names_the_microphone_and_the_sound_of_the_call_and_lists_what_else_there_is() {
    let mut screen = Screen::new(true);
    screen.sound.change(|state| state.inputs.push(input("headset", "Гарнитура")));
    a_call_with_hints(&mut screen);
    screen.click(BAR);
    screen.click(OPEN);
    screen.wait("the system has named its microphones", |app| app.microphone.known.is_some());
    // Two rows of 36 points under the hints: a word on the left, a button with what is chosen on the right.
    let (microphone, source) = (place(&screen, MICROPHONE), place(&screen, SOURCE));
    assert_eq!((microphone.height(), source.height()), (28.0, 28.0));
    assert_eq!((microphone.right(), source.right()), (310.0, 310.0), "14 points from the edge, like the head");
    assert_eq!(source.center().y - microphone.center().y, 36.0);
    let field = |screen: &Screen| screen.harness.query_all_by_role(Role::TextInput).map(|field| field.rect()).next();
    assert!(microphone.top() > field(&screen).unwrap().bottom(), "under the field for a question");
    assert!(source.bottom() < place(&screen, HIDE).top());
    let closed = screen.size().y;

    // The list of the microphones stands where the hints stood: the one that every program gets is marked.
    screen.click(MICROPHONE);
    assert!(screen.has("MacBook Pro Microphone") && screen.has("Гарнитура") && screen.has(FOR_ALL));
    assert!(field(&screen).is_none(), "the hints have made room");
    let chosen = |screen: &Screen, entry: &str| screen.harness.get_by_label(entry).accesskit_node().is_selected();
    assert_eq!((chosen(&screen, "MacBook Pro Microphone"), chosen(&screen, "Гарнитура")), (Some(true), None));
    let window = Rect::from_min_size(pos2(0.0, 0.0), screen.size());
    for part in ["MacBook Pro Microphone", "Гарнитура", FOR_ALL, MICROPHONE, SOURCE, HIDE] {
        assert!(window.contains_rect(place(&screen, part)), "{part} at {:?} in {window:?}", place(&screen, part));
    }
    assert!(place(&screen, FOR_ALL).bottom() < place(&screen, MICROPHONE).top(), "the list ends above the rows");
    // A click on the one that is chosen already closes the list, and asks the system for nothing.
    screen.click("MacBook Pro Microphone");
    assert!(!screen.has(FOR_ALL) && screen.sound.state().changes.is_empty());
    screen.click(MICROPHONE);
    // Choosing another one makes it the microphone of every program, and the list goes.
    screen.click("Гарнитура");
    assert_eq!(screen.sound.state().changes, ["use headset"]);
    assert!(screen.has("Микрофон: Гарнитура") && !screen.has(FOR_ALL) && field(&screen).is_some());
    assert_eq!(screen.size().y, closed, "and the bar is as high as before");

    // The sound of the call: what the form of a call offers, with a word about what plays right now.
    screen.click(SOURCE);
    for entry in ["Весь звук компьютера", "Google Chrome", "zoom.us", "Telegram"] {
        assert!(screen.has(entry), "{entry}");
    }
    assert_eq!(chosen(&screen, "Весь звук компьютера"), Some(true));
    assert_eq!(screen.said_of("Google Chrome"), "звучит");
    screen.click("zoom.us");
    assert_eq!(screen.app().settings.call_app.as_deref(), Some("/Applications/zoom.us.app"));
    assert!(screen.has("Звук созвона: zoom.us") && !screen.has("Telegram"));

    // The button closes its list again, the other button opens the other list, and Escape closes a list before
    // it closes the bar.
    screen.click("Микрофон: Гарнитура");
    assert!(screen.has(FOR_ALL));
    screen.click("Микрофон: Гарнитура");
    assert!(!screen.has(FOR_ALL));
    screen.click("Микрофон: Гарнитура");
    screen.click("Звук созвона: zoom.us");
    assert!(screen.has("Telegram") && !screen.has(FOR_ALL), "one list at a time");
    screen.press(egui::Key::Escape);
    assert!(!screen.has("Telegram") && screen.has(CLOSE), "the list is closed, the bar is not");
    screen.press(egui::Key::Escape);
    assert!(screen.has(OPEN) && screen.size().y == 48.0);
    // A bar that is opened again begins without a list.
    screen.click(OPEN);
    screen.click("Звук созвона: zoom.us");
    screen.click(CLOSE);
    screen.click(OPEN);
    assert!(!screen.has("Telegram") && field(&screen).is_some());

    // More microphones than the bar has room for, with a warning above the list: the bar stops at 520 points, the
    // entries are scrolled, and the rows and the switch under them are still in the window.
    screen.sound.change(|state| {
        let more = (3..=12).map(|number| input(&format!("usb-{number}"), &format!("Микрофон {number}")));
        state.inputs.extend(more);
    });
    screen.wait("the system has named them", |app| {
        app.microphone.known.as_ref().is_some_and(|known| known.inputs.len() == 12)
    });
    let heard = TrackStatus { heard: true, level: 0.2, ..TrackStatus::default() };
    screen.app().live = Some(Live { microphone: Some(TrackStatus { lost: true, ..heard }), ..talking(760) });
    screen.app().hiding = echo::bar::Hiding::NotFromWholeScreen;
    screen.settle();
    screen.click("Микрофон: Гарнитура");
    // Whole entries only, so the bar may end a few points short of its limit.
    assert!((492.0..=520.0).contains(&screen.size().y), "{:?}", screen.size());
    let window = Rect::from_min_size(pos2(0.0, 0.0), screen.size());
    for part in ["Микрофон: Гарнитура", "Звук созвона: zoom.us", HIDE, FOR_ALL, "MacBook Pro Microphone"]
    {
        assert!(window.contains_rect(place(&screen, part)), "{part} at {:?}", place(&screen, part));
    }
    let (last, note) = (place(&screen, "Микрофон 12"), place(&screen, FOR_ALL));
    assert!(last.top() > note.top(), "the last entry is further down than the list reaches: {last:?}");
    assert!(
        (place(&screen, HIDE).center().y + 20.0) < 520.0 && note.bottom() < place(&screen, "Микрофон: Гарнитура").top()
    );
}

#[test]
fn the_header_of_a_call_has_the_same_two_choices_as_menus() {
    let mut screen = Screen::new(true);
    screen.sound.change(|state| state.inputs.push(input("headset", "Гарнитура")));
    a_call(&mut screen);
    screen.wait("the system has named its microphones", |app| app.microphone.known.is_some());
    // From the left: the sound of the call, the microphone, its switch, the bar, the stop.
    let parts = [SOURCE, MICROPHONE, MUTE, BAR, "Остановить"].map(|part| place(&screen, part));
    for pair in parts.windows(2) {
        assert!(pair[0].right() + 7.0 < pair[1].left(), "{pair:?}");
    }
    for part in parts {
        assert!((part.center().y - parts[4].center().y).abs() < 1.0, "one row: {part:?}");
    }
    screen.click(MICROPHONE);
    assert!(screen.has("Гарнитура") && screen.has(FOR_ALL));
    screen.click("Гарнитура");
    assert_eq!(screen.sound.state().changes, ["use headset"]);
    assert!(screen.has("Микрофон: Гарнитура") && !screen.has(FOR_ALL), "the menu has closed");
    screen.click(SOURCE);
    assert_eq!(screen.said_of("Google Chrome"), "звучит");
    screen.click("Telegram");
    assert_eq!(screen.app().settings.call_app.as_deref(), Some("/Applications/Telegram.app"));
    assert!(screen.has("Звук созвона: Telegram"));

    // In the smallest window nothing lies on anything else. The two choices are their signs alone there, under
    // the same names for the ear, and both sides of the call still have their waves.
    let mut screen = Screen::new(true);
    a_call(&mut screen);
    // With room for both, each says what is chosen. With less, the sound of the call does, and the microphone is
    // its sign: the button that switches it stands right next to it.
    screen.harness.set_size(vec2(1500.0, 800.0));
    screen.settle();
    let wide = [SOURCE, MICROPHONE].map(|part| place(&screen, part).width());
    assert!(wide[0] > 150.0 && wide[1] > 150.0, "{wide:?}");
    screen.harness.set_size(vec2(1300.0, 750.0));
    screen.settle();
    let usual = [SOURCE, MICROPHONE].map(|part| place(&screen, part).width());
    assert!(usual[0] == wide[0] && usual[1] < 70.0, "{usual:?}");
    screen.harness.set_size(MIN_SIZE);
    screen.settle();
    let parts = [SOURCE, MICROPHONE, MUTE, BAR, "Остановить"].map(|part| place(&screen, part));
    for pair in parts.windows(2) {
        assert!(pair[0].right() + 7.0 < pair[1].left(), "{pair:?}");
    }
    assert!(parts[0].width() < 70.0 && parts[1].width() < 70.0, "{parts:?}");
    assert_eq!(screen.said_of(SOURCE), SOURCE, "a pointer that rests on the sign is told the rest");
    // The list and the rail take 316 points on the left, and the time 174. Then come the waves, 60 points or more
    // each, or they would not be drawn at all.
    let waves = Rect::from_min_max(pos2(316.0 + 174.0, 28.0), pos2(parts[0].left() - 20.0, 50.0));
    assert!(waves.width() > 2.0 * 60.0, "{waves:?}");
    let ink = |[red, green, blue]: [u8; 3]| red > 0xc0 && green > 0xc0 && blue > 0xc0;
    let (left, right) = waves.split_left_right_at_fraction(0.5);
    let seen = screen.picture();
    assert!(
        seen.dots(left, ink) > 30 && seen.dots(right, ink) > 30,
        "{} {}",
        seen.dots(left, ink),
        seen.dots(right, ink)
    );
    // The menus work as they do in a wide window.
    screen.click(SOURCE);
    screen.click("zoom.us");
    assert!(screen.has("Звук созвона: zoom.us"));
}

#[test]
fn choosing_another_microphone_makes_it_the_one_of_every_program_and_the_recording_follows() {
    let home = tempfile::tempdir().unwrap();
    let sound = Arc::new(Sound::default());
    sound.change(|state| {
        let built_in = echo::microphone::Input { is_default: true, ..input("built-in", "MacBook Pro Microphone") };
        state.inputs = vec![built_in, input("headset", "Гарнитура")];
    });
    let mut screen = used_with(home.path(), sound);
    // The form of the call names a microphone.
    screen.app().settings.microphone = Some("MacBook Pro Microphone".into());
    let folder = a_recorded_call(&mut screen);
    record_for(&mut screen, Duration::from_millis(800));
    screen.click(MICROPHONE);
    screen.click("Гарнитура");
    screen.wait("the recording has followed", |app| !app.is_following(false) && !app.microphone.is_asking());
    assert_eq!(screen.sound.state().changes, ["use headset"]);
    assert!(screen.has("Микрофон: Гарнитура") && !screen.shows("Запись не перешла"));
    // Every program has been given the headset, and Echo is one of them: its form follows the system from here on.
    assert_eq!((screen.app().settings.microphone.clone(), saved(home.path()).microphone), (None, None));
    record_for(&mut screen, Duration::from_millis(1300));
    stop(&mut screen);
    // The made-up microphone of a call hums at 220 Hz between its pauses. The one a recording goes on with never
    // pauses, and hums at 330.
    let pitch = pitch_at_the_end(&folder.join("mic.wav"));
    assert!((pitch - 330.0).abs() < 25.0, "the end of the file is the new microphone: {pitch} Hz");

    // A call that does not record the microphone has nothing to follow with: the choice is for the others.
    let home = tempfile::tempdir().unwrap();
    let sound = Arc::new(Sound::default());
    sound.change(|state| {
        let built_in = echo::microphone::Input { is_default: true, ..input("built-in", "MacBook Pro Microphone") };
        state.inputs = vec![built_in, input("headset", "Гарнитура")];
    });
    let mut screen = used_with(home.path(), sound);
    screen.app().settings.microphone = Some(String::new());
    let folder = a_recorded_call(&mut screen);
    screen.click(MICROPHONE);
    screen.click("Гарнитура");
    assert_eq!(screen.sound.state().changes, ["use headset"]);
    assert!(!screen.shows("Запись не перешла") && screen.app().settings.microphone.as_deref() == Some(""));
    stop(&mut screen);
    assert!(!folder.join("mic.wav").exists());
}

#[test]
fn the_sound_of_the_call_goes_on_from_another_source_and_one_that_cannot_be_opened_changes_nothing() {
    let home = tempfile::tempdir().unwrap();
    let mut screen = used_with(home.path(), Arc::new(Sound::default()));
    // An app that has quit since the list was made.
    let gone = App { id: GONE.into(), name: "Встречи".into(), is_playing: false };
    screen.app().sources.apps.push(gone);
    let folder = a_recorded_call(&mut screen);
    record_for(&mut screen, Duration::from_millis(600));
    screen.click(SOURCE);
    screen.click("zoom.us");
    screen.wait("the recording goes on from the app", |app| !app.is_following(true));
    // The form remembers it, as it remembers what is chosen there.
    let zoom = Some("/Applications/zoom.us.app");
    assert_eq!(screen.app().settings.call_app.as_deref(), zoom);
    assert_eq!(saved(home.path()).call_app.as_deref(), zoom);
    assert!(screen.has("Звук созвона: zoom.us") && !screen.shows("не переключился"));

    // The app that is gone cannot be opened. The recording comes first: it goes on from where it was.
    screen.click("Звук созвона: zoom.us");
    screen.click("Встречи");
    screen.wait("the recorder has answered", |app| !app.is_following(true));
    let failed = "Звук созвона не переключился: this app is gone. Запись идёт с прежнего источника.";
    assert!(screen.has(failed) && screen.has("Звук созвона: zoom.us"));
    assert_eq!((screen.app().settings.call_app.as_deref(), saved(home.path()).call_app.as_deref()), (zoom, zoom));
    // The bar says the same under its rows.
    screen.click(BAR);
    screen.click(OPEN);
    let window = Rect::from_min_size(pos2(0.0, 0.0), screen.size());
    assert!(window.shrink2(vec2(13.0, 0.0)).contains_rect(place(&screen, failed)));
    // Another choice is another try, and what went wrong before is not said any more.
    screen.click("Звук созвона: zoom.us");
    screen.click("Telegram");
    screen.wait("the recorder has answered", |app| !app.is_following(true));
    assert!(!screen.shows("не переключился") && screen.has("Звук созвона: Telegram"));
    record_for(&mut screen, Duration::from_millis(1300));
    let live = screen.app().live.clone().unwrap();
    assert!(live.call.is_some_and(|track| !track.lost) && live.microphone.is_some_and(|track| !track.lost));
    stop(&mut screen);
    // The made-up sound of a call is a tone of 440 Hz with pauses. What a recording goes on with is 660 without.
    let pitch = pitch_at_the_end(&folder.join("system.wav"));
    assert!((pitch - 660.0).abs() < 40.0, "the end of the file is the new source: {pitch} Hz");
}

// The keys that work in any program

#[test]
fn the_key_for_the_recording_begins_a_call_that_shows_the_bar_and_stops_it() {
    let mut screen = Screen::new(true);
    screen.app().recorder = Recorder::start_made_up;
    screen.app().settings.live_text = false;
    // The user is in another program, and Echo shows its list of recordings somewhere behind it.
    assert!(screen.app().call.is_none() && screen.app().mode != Mode::Live);
    screen.app().keys.press(Key::Record);
    let mut told = Vec::new();
    let begun = Instant::now();
    while screen.app().bar.is_none() {
        assert!(begun.elapsed() < Duration::from_secs(20), "the call never showed its bar");
        screen.step();
        told.extend(screen.commands());
    }
    screen.settle();
    // The bar, and not the big window: without its frame, above the other windows, as small as a closed bar.
    assert!(matches!(screen.app().call, Some(Call::Running(..))));
    assert!(told.contains(&ViewportCommand::Decorations(false)), "{told:?}");
    assert!(told.contains(&ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop)), "{told:?}");
    assert!(!told.contains(&ViewportCommand::Focus), "nobody is pulled out of the program they are in");
    assert!(screen.has(STOP) && screen.size() == vec2(324.0, 48.0));

    // The same key stops it, and the window is the usual one again.
    screen.app().keys.press(Key::Record);
    screen.wait("the files are closed", |app| app.call.is_none());
    assert!(screen.app().bar.is_none() && screen.size() == vec2(1300.0, 750.0));
    // A press while the call is beginning or ending is one press too many, and does nothing.
    screen.app().keys.press(Key::Record);
    screen.app().keys.press(Key::Record);
    screen.wait("the second call runs", |app| matches!(app.call, Some(Call::Running(..))) && app.bar.is_some());
    stop(&mut screen);
}

#[test]
fn a_recording_that_cannot_begin_brings_the_big_window_to_the_front_where_it_says_why() {
    // The first steps are not done: they are all that the window shows, and they say what is missing.
    let mut screen = Screen::first_start(true, installed());
    screen.app().recorder = Recorder::start_made_up;
    let told = screen.commands_after(|screen| screen.app().keys.press(Key::Record));
    assert!(told.contains(&ViewportCommand::Focus) && told.contains(&ViewportCommand::Minimized(false)), "{told:?}");
    assert!(screen.app().call.is_none() && screen.app().bar.is_none(), "and nothing is recorded");

    // No sound to record: the form says why, under its button.
    let mut screen = Screen::new(true);
    screen.app().recorder = |_| Err(anyhow::anyhow!("no sound can be recorded"));
    screen.app().keys.press(Key::Record);
    let mut told = Vec::new();
    let begun = Instant::now();
    while screen.app().sources.error.is_none() {
        assert!(begun.elapsed() < Duration::from_secs(20), "the start never failed");
        screen.step();
        told.extend(screen.commands());
    }
    screen.settle();
    assert!(told.contains(&ViewportCommand::Focus), "{told:?}");
    assert!(screen.app().bar.is_none() && screen.app().call.is_none());
    assert!(screen.shows("Запись не началась. no sound can be recorded"), "the form of a call, with the reason");
    assert!(screen.has("Начать запись"));
    // Begun with the button of the form, the same failure pulls nothing to the front: the user is there already.
    screen.app().sources.error = None;
    screen.harness.get_by_label("Начать запись").click();
    let mut told = Vec::new();
    let begun = Instant::now();
    while screen.app().sources.error.is_none() {
        assert!(begun.elapsed() < Duration::from_secs(20), "the start never failed");
        screen.step();
        told.extend(screen.commands());
    }
    told.extend(screen.told_after(|_| ()));
    assert!(!told.contains(&ViewportCommand::Focus), "{told:?}");
}

#[test]
fn the_key_for_the_microphone_works_during_a_call_and_only_then() {
    let mut screen = Screen::new(true);
    // No call: nothing to keep silent.
    screen.app().keys.press(Key::Microphone);
    screen.settle();
    assert!(screen.sound.state().changes.is_empty() && !screen.sound.is_off());
    a_call(&mut screen);
    screen.app().keys.press(Key::Microphone);
    screen.settle();
    assert!(screen.sound.is_off() && screen.has(UNMUTE));
    screen.app().keys.press(Key::Microphone);
    screen.settle();
    assert!(!screen.sound.is_off() && screen.has(MUTE));
    assert_eq!(screen.sound.state().changes, ["off", "on"]);

    // Two presses before the system has answered the first one are "off" and "on" again, not "off" twice.
    screen.sound.change(|state| state.is_held = true);
    for _ in 0..2 {
        screen.app().keys.press(Key::Microphone);
        screen.step();
    }
    screen.sound.change(|state| state.is_held = false);
    screen.wait("both wishes are answered", |app| !app.microphone.is_asking() && !app.microphone.is_off());
    assert!(!screen.sound.is_off());
    assert_eq!(screen.sound.state().changes, ["off", "on", "off", "on"]);
}

#[test]
fn the_key_for_the_bar_takes_it_off_the_screen_and_puts_it_back() {
    let mut screen = Screen::new(true);
    // No call, no bar.
    let told = screen.commands_after(|screen| screen.app().keys.press(Key::Bar));
    assert!(told.is_empty() && screen.app().bar.is_none(), "{told:?}");
    a_call(&mut screen);
    screen.click(BAR);
    // Off the screen altogether: not a smaller window, and not one behind the others.
    let told = screen.commands_after(|screen| screen.app().keys.press(Key::Bar));
    assert_eq!(told, [ViewportCommand::Visible(false)]);
    assert!(screen.app().bar.as_ref().is_some_and(|bar| bar.is_put_away), "the call goes on behind it");
    // And back, as it was.
    let told = screen.commands_after(|screen| screen.app().keys.press(Key::Bar));
    assert_eq!(told, [ViewportCommand::Visible(true)]);
    assert!(screen.app().bar.as_ref().is_some_and(|bar| !bar.is_put_away));

    // With the usual window in front, the key brings the bar.
    screen.click(HANDLE);
    assert!(screen.app().bar.is_none());
    let told = screen.commands_after(|screen| screen.app().keys.press(Key::Bar));
    assert!(told.contains(&ViewportCommand::Decorations(false)) && !told.contains(&ViewportCommand::Visible(false)));
    assert!(screen.app().bar.is_some() && screen.size() == vec2(324.0, 48.0));

    // A call that ends while its bar is away gives the usual window back where it can be seen.
    screen.app().keys.press(Key::Bar);
    screen.settle();
    let told = screen.told_after(|screen| screen.app().live = None);
    assert!(told.contains(&ViewportCommand::Visible(true)) && told.contains(&ViewportCommand::Decorations(true)));
    assert!(screen.app().bar.is_none());
    // So does a click on... nothing: a bar that is away takes no clicks. The stop of the recording does it too.
    a_call(&mut screen);
    screen.click(BAR);
    screen.app().keys.press(Key::Bar);
    screen.settle();
    let told = screen.told_after(|screen| screen.app().act(Action::SetBar(false)));
    assert!(told.contains(&ViewportCommand::Visible(true)), "{told:?}");
}

#[test]
fn a_hint_that_is_asked_for_and_a_side_that_is_lost_bring_a_bar_back_that_was_put_away() {
    let mut screen = Screen::new(true);
    a_call_with_hints(&mut screen);
    screen.click(BAR);
    screen.app().keys.press(Key::Bar);
    screen.settle();
    assert!(screen.app().bar.as_ref().unwrap().is_put_away);
    // A hint that comes by itself is no reason: whoever put the bar away has a screen to show.
    let by_itself = Hint::for_test(Kind::Heard("А сроки?".into()), 700.0, "Двенадцать дней.", State::Done);
    let told = screen.told_after(|screen| screen.app().talk.as_mut().unwrap().hints.push(by_itself));
    assert!(!told.contains(&ViewportCommand::Visible(true)), "{told:?}");
    // The key for a hint: back, open, with the answer under the head.
    let told = screen.told_after(|screen| screen.app().keys.press(Key::Hint));
    assert!(told.contains(&ViewportCommand::Visible(true)), "{told:?}");
    assert!(!screen.app().bar.as_ref().unwrap().is_put_away && screen.has(CLOSE) && screen.size().y > 100.0);
    assert_eq!(screen.app().talk.as_ref().unwrap().hints.len(), 2, "and somebody was asked");

    // A side of the call that is not recorded any more.
    screen.click(CLOSE);
    screen.app().keys.press(Key::Bar);
    screen.settle();
    let heard = TrackStatus { heard: true, level: 0.2, ..TrackStatus::default() };
    let lost = Live { microphone: Some(TrackStatus { lost: true, ..heard }), ..talking(760) };
    let told = screen.told_after(|screen| screen.app().live = Some(lost));
    assert!(told.contains(&ViewportCommand::Visible(true)), "{told:?}");
    assert!(!screen.app().bar.as_ref().unwrap().is_put_away && screen.has(CLOSE), "open, with the warning in words");
    assert!(screen.shows("Одна из дорожек больше не записывается"));
}

#[test]
fn the_key_for_a_hint_asks_only_in_a_call_that_somebody_helps_with() {
    // No call. Another program is in front, as it is when such a key is pressed.
    let mut screen = Screen::new(true);
    connected(&mut screen);
    screen.set_window(|window| window.focused = Some(false));
    let told = screen.commands_after(|screen| screen.app().keys.press(Key::Hint));
    assert!(told.is_empty() && screen.app().talk.is_none(), "{told:?}");
    // A call that nobody helps with: nobody is asked, and no bar comes up to show an answer.
    let mut screen = Screen::new(true);
    a_call(&mut screen);
    screen.set_window(|window| window.focused = Some(false));
    let told = screen.commands_after(|screen| screen.app().keys.press(Key::Hint));
    assert!(told.is_empty() && screen.app().talk.as_ref().unwrap().hints.is_empty(), "{told:?}");
    assert!(screen.app().bar.is_none());
    // A call with a helper: asked at once.
    let mut screen = Screen::new(true);
    a_call_with_hints(&mut screen);
    screen.app().keys.press(Key::Hint);
    screen.settle();
    assert_eq!(screen.app().talk.as_ref().unwrap().hints.len(), 1);
}

#[test]
fn a_key_that_another_program_holds_does_nothing_and_the_settings_say_so_in_words() {
    let home = tempfile::tempdir().unwrap();
    let mut screen = used_with(home.path(), Arc::new(Sound::default()));
    screen.sound.connect("built-in", "MacBook Pro Microphone");
    assert!(screen.app().settings.global_keys, "the keys work until somebody switches them off");
    screen.app().keys.taken = vec![Key::Bar];
    a_call(&mut screen);
    screen.click(BAR);
    let told = screen.commands_after(|screen| screen.app().keys.press(Key::Bar));
    assert!(told.is_empty() && !screen.app().bar.as_ref().unwrap().is_put_away, "{told:?}");
    // The others work.
    screen.app().keys.press(Key::Microphone);
    screen.settle();
    assert!(screen.sound.is_off());
    screen.app().keys.press(Key::Microphone);
    screen.settle();
    screen.click(HANDLE);

    // The settings have a section for the keys: one switch, the four keys with what each of them does, and the
    // one that another program holds in words.
    screen.act(Action::OpenSettings(Some(Section::Keys)));
    assert!(screen.has("Клавиши в любой программе"));
    let keys = [
        (Key::Hint, "Подсказка во время созвона"),
        (Key::Record, "Начать или остановить запись"),
        (Key::Microphone, "Выключить или включить микрофон для всех"),
        (Key::Bar, "Убрать пульт с экрана или вернуть его"),
    ];
    for (key, does) in keys {
        assert!(screen.has(&format!("{does}: {}", key.name())), "{does}");
    }
    let taken = format!("{} занята другой программой и в Echo не работает.", Key::Bar.name());
    assert!(screen.has(&taken));
    assert_eq!(screen.harness.query_all_by_label_contains("занята другой программой").count(), 1, "only that one");

    // Switched off, none of them does anything, the choice is on disk, and no button promises a key.
    let switch = "Клавиши в любой программе";
    screen.harness.get_by_role_and_label(Role::Switch, switch).click();
    screen.settle();
    assert!(!screen.app().settings.global_keys && !saved(home.path()).global_keys);
    assert!(!screen.shows("занята другой программой"), "a key that is not asked for is not held by anybody");
    screen.act(Action::OpenSettings(None));
    screen.app().keys.press(Key::Microphone);
    screen.app().keys.press(Key::Record);
    screen.settle();
    assert!(!screen.sound.is_off() && screen.app().live.is_some(), "the call goes on, and is heard");
    assert_eq!(screen.said_of(MUTE), MUTE);
    // After a restart they are still off, and on again when the user says so.
    drop(screen);
    let mut screen = Screen::start(home.path());
    a_call(&mut screen);
    screen.app().keys.press(Key::Microphone);
    screen.settle();
    assert!(!screen.sound.is_off());
    screen.act(Action::OpenSettings(Some(Section::Keys)));
    screen.harness.get_by_role_and_label(Role::Switch, switch).click();
    screen.settle();
    screen.act(Action::OpenSettings(None));
    assert!(saved(home.path()).global_keys);
    screen.app().keys.press(Key::Microphone);
    screen.settle();
    assert!(screen.sound.is_off());
}

// Four languages

#[test]
fn the_keys_of_the_settings_are_named_in_every_language_without_a_word_cut_short() {
    for (language, code, _) in Language::ALL {
        let mut screen = Screen::new(true);
        screen.app().language = language;
        screen.app().keys.taken = vec![Key::Record, Key::Bar];
        let t = language.strings();
        screen.act(Action::OpenSettings(Some(Section::Keys)));
        // The window of the settings: 720 by 560 points, 60 from the top, in the middle.
        let settings = Rect::from_min_size(pos2(290.0, 60.0), vec2(720.0, 560.0)).shrink(15.0);
        let switch = screen.harness.get_by_role_and_label(Role::Switch, &t.keys_anywhere).rect();
        let name = screen.harness.get_by_role_and_label(Role::Label, &t.keys_anywhere).rect();
        assert!(settings.contains_rect(switch) && name.right() + 8.0 <= switch.left(), "{code}: {name:?}");
        // A name that does not fit ends in an ellipsis at the limit of 276 points. This one is whole.
        assert!(name.width() < 270.0, "{code}: {name:?}");
        let seen = screen.picture();
        let ink = |[red, green, blue]: [u8; 3]| red > 0x60 && green > 0x60 && blue > 0x60;
        let mut above = switch.bottom();
        let does = [&t.key_hint, &t.key_record, &t.key_microphone, &t.key_bar, &t.key_dictation];
        for (key, does) in Key::ALL.into_iter().zip(does) {
            let row = place(&screen, &format!("{does}{}{}", if code == "fr" { " : " } else { ": " }, key.name()));
            assert!(settings.contains_rect(row) && row.top() >= above && row.height() == 44.0, "{code}: {row:?}");
            above = row.bottom();
            // What the key does ends before the key begins: nothing is painted in the gap between them.
            let key_width = 8.0 * key.name().len() as f32 + 4.0;
            let gap = Rect::from_min_max(
                pos2(row.right() - key_width - 14.0, row.top() + 8.0),
                pos2(row.right() - key_width - 4.0, row.bottom() - 8.0),
            );
            assert_eq!(seen.dots(gap, ink), 0, "{code}: {does} runs into {}", key.name());
            let words =
                Rect::from_min_max(pos2(row.left(), row.top() + 8.0), pos2(row.left() + 60.0, row.bottom() - 8.0));
            assert!(seen.dots(words, ink) > 40, "{code}: {does} is written");
        }
        for key in [Key::Record, Key::Bar] {
            let note = place(&screen, &t.key_taken.replace("{key}", &key.name()));
            assert!(settings.contains_rect(note) && note.top() >= above && note.height() < 20.0, "{code}: {note:?}");
            above = note.bottom();
        }
    }
}

#[test]
fn the_words_about_the_microphone_and_the_sound_of_a_call_fit_into_the_bar_in_every_language() {
    for (language, code, _) in Language::ALL {
        let mut screen = Screen::new(true);
        screen.app().language = language;
        let t = language.strings();
        screen.sound.change(|state| state.inputs[0].mute = MuteControl::Volume);
        a_call(&mut screen);
        screen.click(&t.on_top);
        screen.click(&t.bar_expand);
        screen.wait("the system has named its microphone", |app| app.microphone.known.is_some());
        let value = if code == "fr" { " : " } else { ": " };
        let microphone = format!("{}{value}MacBook Pro Microphone", t.microphone);
        let source = format!("{}{value}{}", t.call_sound, t.whole_system);
        let inner = |screen: &Screen| Rect::from_min_size(pos2(0.0, 0.0), screen.size()).shrink2(vec2(13.0, 0.0));
        // The word of a row and its button share the row without touching.
        let seen = screen.picture();
        let ink = |[red, green, blue]: [u8; 3]| red > 0x60 && green > 0x60 && blue > 0x60;
        for button in [&microphone, &source] {
            let button = place(&screen, button);
            assert!(inner(&screen).contains_rect(button) && button.left() > 100.0, "{code}: {button:?}");
            let word = Rect::from_min_max(pos2(14.0, button.top()), pos2(button.left() - 2.0, button.bottom()));
            assert!(seen.dots(word, ink) > 80, "{code}: the word of the row");
            let gap = Rect::from_min_max(
                pos2(button.left() - 10.0, button.top()),
                pos2(button.left() - 2.0, button.bottom()),
            );
            assert_eq!(seen.dots(gap, ink), 0, "{code}: the word runs into its button");
        }
        // Everything that the call can have to say at once, and the note of the list.
        screen.sound.change(|state| state.fails = Some("the sound service does not answer".into()));
        screen.app().act(Action::UseMicrophone("built-in".into()));
        screen.settle();
        screen.sound.change(|state| state.fails = None);
        screen.click(&t.mute_all);
        screen.app().microphone.was_brought_back = true;
        screen.settle();
        let failed = t.mute_failed.replace("{error}", "x");
        assert!(!screen.shows(&failed[..failed.len() - 1]), "{code}: what failed before is not said after a success");
        for said in [&t.muted_again, &t.muted_by_volume] {
            let said = place(&screen, said);
            assert!(inner(&screen).contains_rect(said), "{code}: {said:?} in {:?}", screen.size());
        }
        screen.click(&microphone);
        let note = place(&screen, &t.microphone_for_all);
        assert!(inner(&screen).contains_rect(note) && note.bottom() < place(&screen, &microphone).top(), "{code}");
        assert!(screen.size().y <= 520.0);
        // The names of the button for the microphone, for the ear and for a pointer that rests on it.
        let key = format!("{} ({})", t.unmute_microphone, Key::Microphone.name());
        assert_eq!(screen.said_of(&t.unmute_microphone), key, "{code}");
        // The question after a start, with its two buttons.
        screen.act(Action::SetBar(false));
        screen.app().live = None;
        screen.settle();
        screen.app().microphone.was_left_off = true;
        screen.settle();
        // The question is 300 points wide, in the middle of the window.
        let question = Rect::from_center_size(pos2(650.0, 375.0), vec2(300.0, 400.0));
        for part in [&t.microphone_left_off, &t.microphone_left_off_text, &t.leave_muted, &t.unmute_now] {
            let part = place(&screen, part);
            assert!(question.contains_rect(part), "{code}: {part:?}");
        }
        let (keep, on) = (place(&screen, &t.leave_muted), place(&screen, &t.unmute_now));
        assert!(keep.right() + 6.0 <= on.left(), "{code}: {keep:?} and {on:?}");
    }
}
