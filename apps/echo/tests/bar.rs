//! The control bar of a call: the narrow window that stays above all others while the browser is in front. What
//! its head holds, how it is moved, opened and closed, how high it is, where it stands, and what the system is
//! asked about a shared screen. The calls here have no recorder, and their model is the stand-in for Claude Code.

mod common;

use std::time::Duration;

use common::{ANSWER, Corner, Screen, connected, id, is, talking};
use echo::EchoApp;
use echo::app::{Action, Call, Dialog, MIN_SIZE, Mode, View};
use echo::bar::{Hiding, Units};
use echo::hotkey;
use echo::i18n::Language;
use echo::record::Live;
use echo::settings_window::Section;
use echo::talk::{self, Hint, Kind, Talk};
use echo_ai::chat::Problem;
use echo_capture::{Recorder, TrackStatus};
use echo_core::live::{self, Text};
use echo_core::settings::{BarSettings, Settings};
use echo_core::tools::Tools;
use echo_core::{Segment, Speaker};
use echo_keys::screen::Display;
use egui::accesskit::Role;
use egui::{Key, Modifiers, Pos2, Rect, Vec2, ViewportCommand, WindowLevel, pos2, vec2};
use egui_kittest::kittest::{NodeT as _, Queryable as _};

/// The button of the big window that turns it into the bar.
const BAR: &str = "Пульт поверх остальных окон";
const HANDLE: &str = "Вернуть обычное окно";
const MUTE: &str = "Выключить микрофон для всех программ";
const HINT: &str = "Подсказать";
const OPEN: &str = "Развернуть пульт";
const CLOSE: &str = "Свернуть пульт";
const NEWS: &str = "Развернуть пульт: есть новая подсказка";
const STOP: &str = "Остановить запись";
const HIDE: &str = "Скрывать от показа экрана";
/// What an open bar says before the first hint. They come by themselves, unless that is switched off.
const NO_HINTS: &str = "Слушаю разговор. Подсказка появится сама.";
const SHOWN_ANYWAY: &str = "В этой версии macOS пульт виден";
const LOST: &str = "Одна из дорожек больше не записывается. Возможно, на диске кончилось место.";
/// A closed bar, and how wide an open one is.
const CLOSED: Vec2 = vec2(324.0, 48.0);
/// The two rows of an open bar, with the air above and under them: the microphone and the sound of the call.
const ROWS: f32 = 6.0 + 36.0 + 36.0 + 6.0;
/// Where the big window of these tests is, with the frame of the system around it.
const BIG: Rect = Rect::from_min_max(pos2(100.0, 50.0), pos2(1400.0, 830.0));
/// The corner of the big window in which the bar appears the first time.
const FIRST: Pos2 = pos2(1076.0, 50.0);

fn place(screen: &Screen, label: &str) -> Rect {
    screen.harness.get_by_label(label).rect()
}

/// The fields in which something can be typed.
fn fields(screen: &Screen) -> Vec<Rect> {
    screen.harness.query_all_by_role(Role::TextInput).map(|field| field.rect()).collect()
}

fn is_on(screen: &Screen, switch: &str) -> bool {
    let switch = screen.harness.get_by_role_and_label(Role::Switch, switch);
    switch.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True)
}

fn has_focus(screen: &Screen, label: &str) -> bool {
    screen.harness.get_by_label(label).is_focused()
}

/// A call with its text, without a recorder. Whether somebody can be asked for hints is up to the test.
fn a_call(screen: &mut Screen, seconds: u64) {
    screen.app().mode = Mode::Live;
    screen.app().live = Some(talking(seconds));
    screen.app().talk = Some(Talk::for_test(Text { is_ready: true, ..Text::default() }, Vec::new(), None));
    screen.settle();
}

/// A call with Claude connected, which is the stand-in here: it answers whatever it is asked.
fn a_call_with_hints(screen: &mut Screen) {
    connected(screen);
    a_call(screen, 754);
    screen.act(Action::SaveSettings);
    assert!(screen.app().talk.as_ref().unwrap().is_connected());
}

/// A call that has these hints already, the oldest first. Claude is chosen, and nobody is asked anything.
fn a_call_that_has(screen: &mut Screen, hints: Vec<Hint>) {
    connected(screen);
    a_call(screen, 754);
    screen.app().talk.as_mut().unwrap().hints = hints;
    screen.settle();
}

fn hint(kind: Kind, at: f64, answer: &str) -> Hint {
    Hint::for_test(kind, at, answer, talk::State::Done)
}

fn hear(app: &mut EchoApp, speaker: Speaker, words: &str) {
    let phrase =
        Segment { id: words.into(), start_time: 755.0, end_time: 757.0, text: words.into(), speaker: Some(speaker) };
    app.talk.as_mut().unwrap().hear(live::Event::Phrase(phrase), Duration::from_secs(757), true);
}

/// Takes in what the model has said so far, as the recorder of a real call keeps doing, and says how many hints
/// are finished.
fn answered(app: &mut EchoApp) -> usize {
    let talk = app.talk.as_mut().unwrap();
    talk.update(Duration::from_secs(760), true, true);
    talk.hints.iter().filter(|hint| hint.state == talk::State::Done).count()
}

/// A rectangle on the desk, as the system counts it.
fn rect(x: f64, y: f64, width: f64, height: f64) -> echo_keys::screen::Rect {
    echo_keys::screen::Rect { x, y, width, height }
}

/// A display of 1440 by 900 points that nothing takes a part of, two pixels to a point as these tests draw. Counted
/// the way the window has been told that the system counts.
fn laptop(screen: &mut Screen) -> Display {
    let pixels = if screen.app().units == Units::Pixels { 2.0 } else { 1.0 };
    let all = rect(0.0, 0.0, 1440.0 * pixels, 900.0 * pixels);
    Display { frame: all, work: all, scale: 2.0 }
}

/// The system says where the big window is, and that it has one display.
fn on_a_display(screen: &mut Screen) {
    let display = laptop(screen);
    screen.on_displays(vec![display]);
    screen.set_window(|window| window.outer_rect = Some(BIG));
    screen.settle();
}

/// Where the window was told to go, in the order in which it was told.
fn moves(told: &[ViewportCommand]) -> Vec<Pos2> {
    let position = |command: &ViewportCommand| match command {
        ViewportCommand::OuterPosition(at) => Some(*at),
        _ => None,
    };
    told.iter().filter_map(position).collect()
}

/// The sizes the window was told to have.
fn sizes(told: &[ViewportCommand]) -> Vec<Vec2> {
    let size = |command: &ViewportCommand| match command {
        ViewportCommand::InnerSize(size) => Some(*size),
        _ => None,
    };
    told.iter().filter_map(size).collect()
}

/// Whether the system was asked to keep the window out of a shared screen, or not to. `None` if it was not told.
fn hidden(told: &[ViewportCommand]) -> Option<bool> {
    let asked = |command: &ViewportCommand| match command {
        ViewportCommand::ContentProtected(on) => Some(*on),
        _ => None,
    };
    told.iter().rev().find_map(asked)
}

fn saved(home: &std::path::Path) -> Settings {
    Settings::load(&home.join("settings.json"))
}

/// A computer on which Echo has been used, with its settings on disk: what is left there is found after a restart.
fn used(home: &std::path::Path) -> Screen {
    let settings =
        Settings { ui_language: Some("ru".into()), dark: Some(true), setup_done: true, ..Settings::default() };
    settings.save(&home.join("settings.json")).unwrap();
    Screen::start(home)
}

// The head

#[test]
fn the_head_of_the_bar_holds_the_time_of_a_long_call_and_its_buttons_with_nothing_lying_on_anything_else() {
    for (dark, ground, edge, ink) in [(true, 0x111111, 0x3a3a3a, 0xf0f0f0), (false, 0xf2f2f2, 0xd0d0d0, 0x0a0a0a)] {
        let mut screen = Screen::new(dark);
        connected(&mut screen);
        // In its second hour, the time is as wide as it gets.
        a_call(&mut screen, 3_600 + 12 * 60 + 34);
        screen.click(BAR);
        assert_eq!(screen.size(), CLOSED, "a closed bar is its head and nothing else");

        let (time, handle) = (place(&screen, "Идёт запись, 1:12:34"), place(&screen, HANDLE));
        let buttons = [MUTE, HINT, OPEN, STOP].map(|button| place(&screen, button));
        // Four buttons of 32 points with 8 between them, 8 from the right edge, in the middle of the head.
        for (button, right) in buttons.iter().zip([196.0, 236.0, 276.0, 316.0]) {
            assert_eq!((button.size(), button.right(), button.center().y), (Vec2::splat(32.0), right, 24.0));
        }
        // The time begins 14 points from the edge, after the dot, and is whole.
        assert!((time.left() - 30.0).abs() < 0.5 && (time.center().y - 24.0).abs() < 1.0, "{time:?}");
        assert!((60.0..70.0).contains(&time.width()), "seven signs of 15 points: {time:?}");
        // Everything up to the first button is the handle, and none of the buttons lies on it.
        assert!(handle.contains_rect(time) && handle.left() == 0.0 && handle.height() == 48.0, "{handle:?}");
        assert!(handle.right() <= buttons[0].left() && handle.right() >= buttons[0].left() - 8.0, "{handle:?}");

        let seen = screen.picture();
        // The dot of the recording, 8 points wide, before the time.
        let dot = Rect::from_center_size(pos2(18.0, 24.0), Vec2::splat(8.0));
        let red = |[red, green, blue]: [u8; 3]| red > 90 && red > green.max(blue).saturating_add(45);
        assert!(seen.dots(dot, red) > 120, "the dot: {}", seen.dots(dot, red));
        // One small wave after the time, and air between it and the first button.
        let wave = Rect::from_min_size(pos2(time.right() + 12.0, 16.0), vec2(40.0, 16.0));
        assert!(seen.dots(wave, is(ink)) > 100, "the wave: {}", seen.dots(wave, is(ink)));
        let air = Rect::from_min_max(pos2(wave.right(), 8.0), pos2(buttons[0].left() - 1.0, 40.0));
        assert!(air.width() >= 8.0, "{air:?}");
        assert_eq!(seen.dots(air, is(ground)), seen.dots(air, |_| true), "nothing between the wave and the button");
        // A line of one point around all of it.
        let window = Rect::from_min_size(Pos2::ZERO, CLOSED);
        let sides = [
            window.with_max_y(1.0),
            window.with_min_y(47.0),
            window.with_max_x(1.0).shrink2(vec2(0.0, 1.0)),
            window.with_min_x(323.0).shrink2(vec2(0.0, 1.0)),
        ];
        for side in sides {
            assert_eq!(seen.dots(side, is(edge)), seen.dots(side, |_| true), "the edge at {side:?}");
        }
        // The square of the button that stops: white, 10 points, on red.
        let square = Rect::from_center_size(buttons[3].center(), Vec2::splat(7.0));
        assert_eq!(seen.dots(square, is(0xffffff)), seen.dots(square, |_| true));
        assert!(seen.dots(buttons[3].shrink(3.0), is(0xcc0000)) > 2_000, "and the red around it");
    }
}

/// The head has room for one wave. A glance at it has to show that somebody is heard, whoever is talking.
#[test]
fn the_wave_in_the_head_of_the_bar_follows_whichever_side_of_the_call_is_louder() {
    let mut screen = Screen::new(true);
    a_call(&mut screen, 754);
    screen.click(BAR);
    let wave = Rect::from_min_size(pos2(place(&screen, "Идёт запись, 12:34").right() + 12.0, 16.0), vec2(40.0, 16.0));
    // How much of the place of the wave is as bright as its bars are when they stand for sound.
    let ink = |screen: &mut Screen| screen.picture().dots(wave, is(0xf0f0f0));
    let sound = |call: f32, microphone: f32| {
        let mut live = talking(754);
        live.history = [call, microphone].map(|level| std::iter::repeat_n(level, 64).collect());
        live
    };
    for (who, call, microphone) in [("the others", 0.5, 0.0), ("the user", 0.0, 0.5), ("both", 0.2, 0.5)] {
        screen.app().live = Some(sound(call, microphone));
        screen.settle();
        // Ten bars of two points, each nearly as high as the wave.
        assert!(ink(&mut screen) > 900, "{who}: {}", ink(&mut screen));
    }
    // Nobody says anything: ten flat marks, and they are pale.
    screen.app().live = Some(sound(0.0, 0.0));
    screen.settle();
    assert_eq!(ink(&mut screen), 0);
    // And neither side is quieter than it is: a whisper on one side is a low wave.
    screen.app().live = Some(sound(0.004, 0.0));
    screen.settle();
    assert!((40..400).contains(&ink(&mut screen)), "{}", ink(&mut screen));
}

/// The names for the ear, and what a pointer that rests on a button is told.
#[test]
fn every_part_of_the_head_has_a_name_and_says_what_it_does() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    a_call(&mut screen, 754);
    screen.click(BAR);
    let key = if cfg!(target_os = "macos") { "Ctrl+Option+H" } else { "Ctrl+Alt+H" };
    assert_eq!(screen.said_of(HINT), format!("Подсказать ({key})"), "the key that asks from any program");
    let key = hotkey::Key::Microphone.name();
    assert_eq!(screen.said_of(MUTE), format!("{MUTE} ({key})"), "and the one for the microphone");
    assert_eq!(screen.said_of(OPEN), OPEN);
    assert_eq!(screen.said_of(STOP), STOP, "not just \"stop\": an answer that is being written has one of its own");
    assert_eq!(screen.said_of(HANDLE), "Перетащите пульт. Нажатие вернёт окно.");
    assert!(screen.has("Идёт запись, 12:34"), "the time is painted, and said");
    for button in [HANDLE, MUTE, HINT, OPEN, STOP] {
        assert_eq!(screen.harness.get_by_label(button).accesskit_node().role(), Role::Button, "{button}");
    }
    // A pointer that rests on the time rests on the handle: it is told what the handle does.
    let time = place(&screen, "Идёт запись, 12:34").center();
    screen.harness.hover_at(time);
    screen.harness.run_steps(8);
    assert!(screen.shows("Перетащите пульт"), "the hover text of the handle");
    // When another program has taken a key for the whole system, the button does not promise it.
    screen.app().keys.taken = vec![hotkey::Key::Hint];
    screen.settle();
    assert_eq!(screen.said_of(HINT), HINT);
    assert_eq!(screen.said_of(MUTE), format!("{MUTE} ({key})"), "the other keys are not its business");
    // Nor when the user has switched the keys off.
    screen.app().keys.taken.clear();
    screen.app().settings.global_keys = false;
    screen.settle();
    assert_eq!((screen.said_of(HINT).as_str(), screen.said_of(MUTE).as_str()), (HINT, MUTE));
}

/// Presses the button of the mouse at `from` and moves the pointer away in a few steps, a quarter of a second
/// each, without letting go. Returns what the window was told on the way.
fn drag(screen: &mut Screen, from: Pos2, by: Vec2, steps: u8) -> Vec<ViewportCommand> {
    let mut told = Vec::new();
    screen.harness.hover_at(from);
    screen.harness.drag_at(from);
    screen.step();
    told.extend(screen.commands());
    for step in 1..=steps {
        screen.harness.hover_at(from + by * (f32::from(step) / f32::from(steps)));
        screen.step();
        told.extend(screen.commands());
    }
    told
}

#[test]
fn a_drag_on_the_handle_moves_the_bar_and_a_click_brings_the_big_window_back() {
    let mut screen = Screen::new(true);
    a_call(&mut screen, 754);
    on_a_display(&mut screen);
    screen.click(BAR);
    let handle = screen.place_of(HANDLE);

    // The system is asked once to move the window along with the pointer, and does the rest itself.
    let told = drag(&mut screen, handle, vec2(40.0, 12.0), 4);
    assert_eq!(told, [ViewportCommand::StartDrag], "{told:?}");
    screen.harness.drop_at(handle + vec2(40.0, 12.0));
    screen.settle();
    assert!(screen.app().bar.is_some() && screen.size() == CLOSED, "a drag is no click");
    // The same on the time itself, which lies on the handle.
    let time = place(&screen, "Идёт запись, 12:34").center();
    assert_eq!(drag(&mut screen, time, vec2(-20.0, 0.0), 2), [ViewportCommand::StartDrag]);
    screen.harness.drop_at(time);
    screen.settle();
    // So does a press that is held without a move: nobody holds a click for a second.
    assert_eq!(drag(&mut screen, handle, Vec2::ZERO, 4), [ViewportCommand::StartDrag]);
    screen.harness.drop_at(handle);
    screen.settle();
    assert!(screen.app().bar.is_some());
    // A hand that trembles a little has not begun to drag.
    assert!(drag(&mut screen, handle, vec2(2.0, 1.0), 1).is_empty());
    screen.harness.drop_at(handle + vec2(2.0, 1.0));
    screen.settle();
    assert!(screen.app().bar.is_none(), "it was a click, and the big window is back");

    // A click, and the same on the time.
    for target in [HANDLE, "Идёт запись, 12:34"] {
        screen.click(BAR);
        assert!(screen.app().bar.is_some() && screen.size() == CLOSED);
        let told = screen.commands_after(|screen| screen.harness.get_by_label(target).click());
        assert!(screen.app().bar.is_none() && screen.size() == vec2(1300.0, 750.0), "{target}");
        assert!(told.contains(&ViewportCommand::Decorations(true)) && !told.contains(&ViewportCommand::StartDrag));
        assert!(screen.has(BAR) && !screen.has(HANDLE), "the screen of the call, as before");
    }
}

#[test]
fn the_keys_reach_every_part_of_the_bar() {
    let mut screen = Screen::new(true);
    a_call_with_hints(&mut screen);
    screen.click(BAR);
    // Tab goes through the head from the left: the handle first.
    for part in [HANDLE, MUTE, HINT, OPEN, STOP] {
        screen.press(Key::Tab);
        assert!(has_focus(&screen, part), "Tab has come to {part}");
    }
    // Enter on the button that opens. It stays the same button under its new name, with the focus on it.
    screen.harness.get_by_label(OPEN).focus();
    screen.settle();
    screen.press(Key::Enter);
    assert!(screen.has(CLOSE) && has_focus(&screen, CLOSE) && screen.size().y > 48.0);
    // Escape closes the bar.
    screen.press(Key::Escape);
    assert!(screen.has(OPEN) && screen.size() == CLOSED);

    // Unless something else is closed by it first: a field that is typed in.
    screen.click(OPEN);
    screen.harness.get_by_role(Role::TextInput).focus();
    screen.settle();
    screen.type_text("Что они");
    screen.press(Key::Escape);
    assert!(screen.has(CLOSE), "the first Escape leaves the field");
    assert_eq!(screen.app().talk.as_ref().unwrap().question, "Что они", "and what was typed stays");
    screen.press(Key::Escape);
    assert!(screen.has(OPEN), "the second one closes the bar");
    // Or a menu. The bar has none yet, so one is opened here in its name.
    screen.click(OPEN);
    egui::Popup::open_id(&screen.harness.ctx, egui::Id::unique("a menu of the bar"));
    screen.press(Key::Escape);
    assert!(screen.has(CLOSE), "Escape belongs to the menu");
    screen.press(Key::Escape);
    assert!(screen.has(OPEN));

    // Cmd+Enter asks for a hint, as on the screen of the call, and the bar opens for the answer.
    screen.harness.key_press_modifiers(Modifiers::COMMAND, Key::Enter);
    screen.settle();
    assert!(screen.has(CLOSE));
    screen.wait("the answer", |app| answered(app) == 1);
    assert!(screen.has("Что сказать сейчас") && screen.shows("Всё решили"));

    // Enter on the handle is a click on it.
    screen.harness.get_by_label(HANDLE).focus();
    screen.settle();
    screen.press(Key::Enter);
    assert!(screen.app().bar.is_none() && screen.size() == vec2(1300.0, 750.0));
}

// Asking, and hints that come by themselves

/// The dot in the corner of the button that opens the bar: as bright as the letters, on a ring of the ground.
fn sign(screen: &mut Screen, button: &str) -> bool {
    let button = place(screen, button);
    let dot = Rect::from_center_size(button.right_top() + vec2(-3.0, 3.0), Vec2::splat(5.0));
    let seen = screen.picture();
    seen.dots(dot, is(0xf0f0f0)) == seen.dots(dot, |_| true)
}

#[test]
fn a_hint_that_comes_by_itself_opens_a_bar_that_nobody_has_closed_and_lights_a_sign_in_one_that_was() {
    let home = tempfile::tempdir().unwrap();
    let mut screen = used(home.path());
    a_call_with_hints(&mut screen);
    screen.click(BAR);
    assert!(screen.has(OPEN) && screen.size() == CLOSED, "a bar begins closed");
    // Nobody has a hand free for a button in the middle of a call: the hint is there to be read.
    hear(screen.app(), Speaker::Others, "А сколько это будет стоить?");
    screen.wait("the answer", |app| answered(app) == 1);
    assert!(screen.has(CLOSE) && screen.has("А сколько это будет стоить?") && screen.shows("Всё решили"));
    assert!(!screen.has(NEWS) && !sign(&mut screen, CLOSE), "a sign would only repeat it");

    // Whoever closes the bar wants it closed. From now on a sign is all, also in the next call and after a restart.
    screen.click(CLOSE);
    hear(screen.app(), Speaker::Others, "И когда вы сможете начать?");
    screen.wait("the answer", |app| answered(app) == 2);
    assert!(screen.has(NEWS) && screen.size() == CLOSED);
    drop(screen);
    let mut screen = Screen::start(home.path());
    a_call_with_hints(&mut screen);
    screen.click(BAR);
    hear(screen.app(), Speaker::Others, "А сколько это будет стоить?");
    screen.wait("the answer", |app| answered(app) == 1);
    assert!(screen.has(NEWS) && screen.size() == CLOSED);

    // Opened by hand, it is one that opens for a hint again.
    screen.click(NEWS);
    assert!(!screen.app().settings.bar.stays_closed && screen.app().settings.bar.expanded);

    // A bar that was put away before the screen is shared stays away: a hint is no reason to show it to everybody.
    screen.app().settings.bar.expanded = false;
    let told = screen.commands_after(|screen| screen.app().act(Action::ToggleBar));
    assert!(told.iter().any(|command| matches!(command, ViewportCommand::Visible(false))), "{told:?}");
    hear(screen.app(), Speaker::Others, "И когда вы сможете начать?");
    screen.wait("the answer", |app| answered(app) == 2);
    assert!(screen.app().bar.as_ref().is_some_and(|bar| bar.is_put_away), "the hint has come, and the bar has not");
    screen.act(Action::ToggleBar);
    assert!(screen.has(CLOSE) && screen.has("И когда вы сможете начать?"), "back on the screen, the hint is there");
}

#[test]
fn asking_for_a_hint_opens_the_bar_and_in_one_closed_by_hand_a_hint_that_comes_by_itself_only_lights_a_sign() {
    let mut screen = Screen::new(true);
    a_call_with_hints(&mut screen);
    screen.click(BAR);
    assert!(screen.has(OPEN) && screen.size() == CLOSED);

    // The button of the bar asks, and the bar opens for the answer.
    screen.click(HINT);
    assert!(screen.has(CLOSE), "the bar is open");
    screen.wait("the answer", |app| answered(app) == 1);
    assert!(screen.has("Что сказать сейчас") && screen.shows("Всё решили"), "what was asked, and the answer");
    assert!(screen.size().y > 150.0, "{:?}", screen.size());

    // Closed again. The others ask something, and the answer comes by itself.
    screen.click(CLOSE);
    assert!(!sign(&mut screen, OPEN), "no sign yet");
    hear(screen.app(), Speaker::Others, "А сколько это будет стоить?");
    screen.wait("the answer", |app| answered(app) == 2);
    assert!(screen.has(NEWS) && !screen.has(OPEN) && !screen.has(CLOSE), "closed, and it says that there is news");
    assert_eq!(screen.size(), CLOSED, "nobody was interrupted by a window that grows");
    assert!(sign(&mut screen, NEWS), "the sign in the corner of the button");
    assert_eq!(screen.said_of(NEWS), NEWS, "and a pointer that rests on it is told");
    // Whoever opens the bar sees the hint, and the sign has done its duty.
    screen.click(NEWS);
    assert!(screen.has(CLOSE) && screen.has("А сколько это будет стоить?"));
    assert!(!sign(&mut screen, CLOSE));
    screen.click(CLOSE);
    assert!(screen.has(OPEN) && !screen.has(NEWS), "the sign is gone");
    assert!(!sign(&mut screen, OPEN));

    // A hint that comes while the bar is open is read there, and leaves no sign behind.
    screen.click(OPEN);
    hear(screen.app(), Speaker::Others, "И когда вы сможете начать?");
    screen.wait("the answer", |app| answered(app) == 3);
    screen.click(CLOSE);
    assert!(screen.has(OPEN) && !screen.has(NEWS));

    // The key of the whole system is pressed while the browser is in front: the bar opens for the answer.
    screen.set_window(|window| window.focused = Some(false));
    let told = screen.commands_after(|screen| screen.app().act(Action::HelpFromElsewhere));
    assert!(screen.has(CLOSE) && sizes(&told).len() == 1, "open, and as high as the hints need: {told:?}");
    assert!(!told.iter().any(|command| matches!(command, ViewportCommand::Decorations(_))), "it is the bar already");
    screen.wait("the answer", |app| answered(app) == 4);
    // What the user has typed opens nothing that is open, and is answered like everything else.
    screen.harness.get_by_role(Role::TextInput).focus();
    screen.settle();
    screen.type_text("Что они сказали о сроках?");
    screen.press(Key::Enter);
    screen.wait("the answer", |app| answered(app) == 5);
    assert!(screen.has("Что они сказали о сроках?") && screen.has(CLOSE));
    assert!(screen.app().talk.as_ref().unwrap().question.is_empty(), "the field is free for the next question");
    assert_eq!(screen.app().talk.as_ref().unwrap().hints.last().unwrap().answer, ANSWER);
}

/// The key for hints is pressed while the browser is in front and Echo is still its big window. The answer has to
/// be seen there, and the big window would cover the call.
#[test]
fn a_hint_asked_for_from_another_program_comes_in_the_bar_and_the_bar_is_open() {
    let mut screen = Screen::new(true);
    a_call_with_hints(&mut screen);
    on_a_display(&mut screen);
    screen.set_window(|window| window.focused = Some(false));
    screen.app().act(Action::HelpFromElsewhere);
    screen.step();
    let told = screen.commands();
    assert!(told.contains(&ViewportCommand::Minimized(false)), "{told:?}");
    assert!(told.contains(&ViewportCommand::WindowLevel(WindowLevel::AlwaysOnTop)), "{told:?}");
    // In that picture the window is still as big as it was, and shows what it showed: the bar is drawn once the
    // system has made the window the bar, and only then is it told how high the bar is.
    assert!(screen.app().bar.is_some() && screen.has(BAR) && !screen.has(HANDLE));
    assert_eq!((sizes(&told), moves(&told)), (vec![CLOSED], vec![FIRST]), "{told:?}");
    let told = screen.told_after(|_| {});
    assert!(screen.has(CLOSE) && !screen.has(BAR), "the bar, and open");
    let height = screen.size().y;
    assert_eq!((sizes(&told), moves(&told)), (vec![vec2(324.0, height)], vec![FIRST]), "{told:?}");
    screen.wait("the answer", |app| answered(app) == 1);
    assert!(screen.shows("Всё решили") && screen.size().y > height && screen.corner() == FIRST);

    // With Echo in front nothing has to move: the answer is on the screen of the call.
    let mut screen = Screen::new(true);
    a_call_with_hints(&mut screen);
    let told = screen.commands_after(|screen| screen.app().act(Action::HelpFromElsewhere));
    assert!(told.is_empty() && screen.app().bar.is_none(), "{told:?}");
    assert!(!screen.app().settings.bar.expanded, "and the next bar is not opened by it");
    screen.wait("the answer", |app| answered(app) == 1);
}

// How high the bar is

/// A long answer, as a model writes it when it is asked about a contract.
const LONG: &str = "Сроки зависят от того, когда придут тексты и фотографии.\n\n\
                    - Макеты и список вопросов для теста будут к четвергу\n\
                    - Прототип занимает двенадцать рабочих дней после согласования\n\
                    - Вёрстку можно начать раньше, если заказчик пришлёт фотографии до пятницы\n\n\
                    Можно спросить, кто у них принимает решение по текстам.";

#[test]
fn the_bar_is_as_high_as_what_it_shows_and_its_hints_scroll_beyond_the_limit() {
    let mut screen = Screen::new(true);
    a_call_that_has(&mut screen, Vec::new());
    screen.click(BAR);
    assert_eq!(screen.size(), CLOSED);
    // Whatever stands lowest ends where the window ends, with half of its row of 40 points under its middle.
    let fits = |screen: &Screen| (place(screen, HIDE).center().y + 20.0 - screen.size().y).abs() < 0.5;

    // Opened without a hint: the word about how to ask, the field, and the switch.
    let told = screen.told_after(|screen| screen.harness.get_by_label(OPEN).click());
    let empty = screen.size();
    assert_eq!(sizes(&told), [empty], "the window is told once, when the height has changed: {told:?}");
    assert!(empty.x == 324.0 && (150.0 + ROWS..260.0 + ROWS).contains(&empty.y) && fits(&screen), "{empty:?}");
    assert!(screen.shows(NO_HINTS) && fields(&screen).len() == 1);
    assert!(screen.told_after(|_| {}).is_empty(), "and nothing more while nothing changes");

    // One hint.
    let now = |at: f64, answer: &str| hint(Kind::Now, at, answer);
    let told = screen.told_after(|screen| {
        screen.app().talk.as_mut().unwrap().hints = vec![now(700.0, "Первый вариант ближе к текущему.")];
    });
    let one = screen.size();
    assert_eq!(sizes(&told), [one], "{told:?}");
    assert!(one.y > empty.y && fits(&screen) && !screen.shows(NO_HINTS), "{one:?}");
    // An answer of several lines needs more room, and gets it.
    let told = screen.told_after(|screen| {
        screen.app().talk.as_mut().unwrap().hints = vec![now(700.0, LONG.lines().next().unwrap())];
    });
    let longer = screen.size();
    assert_eq!(sizes(&told), [longer]);
    assert_eq!(longer.y, one.y + 20.0, "one line of 20 points more: {longer:?}");
    assert!(fits(&screen));

    // More than fits: the bar stops at 520 points, and the hints are scrolled in what that leaves them.
    let many: Vec<Hint> = (0..6).map(|number| now(600.0 + 20.0 * f64::from(number), LONG)).collect();
    let told = screen.told_after(|screen| screen.app().talk.as_mut().unwrap().hints = many);
    // The head, the hints, the field with the air around it, the two rows and the row of the switch, with a line
    // before each. With 300 points for the hints that would be 528.
    let hints = 520.0 - (48.0 + 1.0) - (1.0 + 10.0 + 32.0 + 10.0) - (1.0 + ROWS) - (1.0 + 40.0);
    assert_eq!(hints, 292.0);
    let full = vec2(324.0, 520.0);
    assert_eq!((sizes(&told), screen.size()), (vec![full], full), "{told:?}");
    assert!(fits(&screen), "the switch is still in the window: {:?}", place(&screen, HIDE));
    let window = |screen: &Screen| Rect::from_min_size(Pos2::ZERO, screen.size());
    let field = fields(&screen)[0];
    assert!(window(&screen).contains_rect(field) && field.height() == 32.0, "and so is the field: {field:?}");
    let list = Rect::from_min_max(pos2(0.0, 49.0), pos2(324.0, field.top() - 11.0));
    assert_eq!(list.height(), hints);
    // The newest one is at the top, where the eyes are. The oldest is further down than the list reaches.
    let (newest, oldest) = (place(&screen, "11:40"), place(&screen, "10:00"));
    assert!(list.contains_rect(newest) && newest.top() < 70.0, "{newest:?}");
    assert!(oldest.top() > list.bottom(), "{oldest:?}");
    // The wheel of the mouse brings it up.
    screen.harness.hover_at(list.center());
    screen.harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, -4_000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    });
    screen.settle();
    let (newest, oldest) = (place(&screen, "11:40"), place(&screen, "10:00"));
    assert!(oldest.bottom() < list.bottom() && newest.bottom() < list.top(), "{newest:?} {oldest:?}");
    assert_eq!(screen.size(), full, "the window stays as it is while its hints are scrolled");

    // With a warning above the hints and a note under the switch there is more than the highest bar holds. It
    // stops at 520 points, everything else keeps its place, and the hints give way.
    let heard = TrackStatus { heard: true, level: 0.2, ..TrackStatus::default() };
    let told = screen.told_after(|screen| {
        screen.app().hiding = Hiding::NotFromWholeScreen;
        screen.app().live = Some(Live { microphone: Some(TrackStatus { lost: true, ..heard }), ..talking(760) });
    });
    // The bar was as high as it gets already, so the window is told nothing about its size.
    assert_eq!((sizes(&told), screen.size()), (Vec::new(), vec2(324.0, 520.0)), "{told:?}");
    let (warning, field, note) =
        (place(&screen, LOST), fields(&screen)[0], screen.harness.get_by_label_contains(SHOWN_ANYWAY).rect());
    for part in [warning, field, place(&screen, HIDE), note] {
        assert!(window(&screen).contains_rect(part), "{part:?}");
    }
    assert!((note.bottom() + 12.0 - 520.0).abs() < 0.5, "the note ends the bar: {note:?}");
    let list = field.top() - 11.0 - (warning.bottom() + 12.0 + 1.0);
    assert!((64.0..300.0).contains(&list), "what is left for the hints: {list}");

    // Closed, the bar is its head again.
    let told = screen.told_after(|screen| screen.harness.get_by_label(CLOSE).click());
    assert_eq!((sizes(&told), screen.size()), (vec![CLOSED], CLOSED), "{told:?}");
}

/// The hints of the bar are rows, not cards: what was asked in a quiet line with its time, the answer under it,
/// and the same buttons as on the screen of the call.
#[test]
fn a_hint_in_the_bar_shows_what_was_asked_when_and_the_answer_with_its_buttons() {
    let mut screen = Screen::new(true);
    let asked = Kind::Heard("А это не замедлит загрузку страницы?".into());
    let writing = Hint::for_test(Kind::Now, 748.0, "Первая картинка грузится сразу", talk::State::Writing);
    a_call_that_has(&mut screen, vec![hint(asked, 706.0, "Нет: картинки грузятся по одной."), writing]);
    screen.click(BAR);
    screen.click(OPEN);
    let window = Rect::from_min_size(Pos2::ZERO, screen.size());
    let (newest, older) =
        (place(&screen, "Что сказать сейчас"), place(&screen, "А это не замедлит загрузку страницы?"));
    let (written, answer) =
        (place(&screen, "Первая картинка грузится сразу"), place(&screen, "Нет: картинки грузятся по одной."));
    for part in [newest, older, written, answer, place(&screen, "12:28"), place(&screen, "11:46")] {
        assert!(window.shrink2(vec2(13.0, 0.0)).contains_rect(part), "14 points from the edges: {part:?}");
    }
    // From the top: the newest question, its answer, then the older one.
    assert!(newest.bottom() <= written.top() && written.bottom() < older.top() && older.bottom() <= answer.top());
    assert!((written.top() - newest.bottom() - 6.0).abs() < 0.5, "{newest:?} {written:?}");
    assert_eq!((newest.height(), written.height()), (18.0, 20.0), "lines of 18 and of 20 points");
    // The time stands at the right end of the line of its question.
    let time = place(&screen, "12:28");
    assert!(time.left() > newest.right() - 1.0 && time.top() < newest.bottom() && time.right() <= 310.5, "{time:?}");
    // An answer that is being written can be stopped, a finished one copied.
    assert!(screen.has("Остановить") && screen.has("Скопировать"));
    let copied = screen.copied_after(|screen| screen.harness.get_by_label("Скопировать").click());
    assert_eq!(copied.as_deref(), Some("Нет: картинки грузятся по одной."));
    screen.click("Остановить");
    assert!(screen.app().call.is_none() && screen.app().live.is_some(), "the answer was stopped, not the call");
    assert_eq!(screen.harness.query_all_by_label("Скопировать").count(), 2, "what was written so far stays");
    // What the screen of the call has above its hints is not here: the bar is for the hints themselves.
    for absent in ["Подсказки", "Автоматически", "Модель: Claude Opus", "Раньше"] {
        assert!(!screen.shows(absent), "{absent}");
    }
    assert_eq!(screen.harness.query_all_by_label(HINT).count(), 1, "one button asks: the one in the head");
}

// A side of the call that is lost

#[test]
fn a_side_of_the_call_that_is_lost_opens_the_bar_and_says_so() {
    let mut screen = Screen::new(true);
    a_call(&mut screen, 754);
    screen.click(BAR);
    assert!(screen.has(OPEN) && screen.size() == CLOSED && !screen.shows("не записывается"));
    let sound = Rect::from_min_size(pos2(place(&screen, "Идёт запись, 12:34").right() + 12.0, 16.0), vec2(40.0, 16.0));
    assert!(screen.picture().dots(sound, is(0xf0f0f0)) > 100, "the sound of the call");

    // The microphone is not written down any more.
    let heard = TrackStatus { heard: true, level: 0.2, ..TrackStatus::default() };
    let lost = TrackStatus { lost: true, ..heard };
    screen.app().live = Some(Live { call: Some(heard), microphone: Some(lost), ..talking(760) });
    screen.settle();
    assert!(screen.has(CLOSE), "the bar has opened by itself");
    assert!(screen.has(LOST), "and says why, in words");
    let window = Rect::from_min_size(Pos2::ZERO, screen.size());
    let warning = place(&screen, LOST);
    assert!(window.shrink2(vec2(13.0, 0.0)).contains_rect(warning) && warning.top() >= 49.0, "{warning:?}");
    assert!(warning.bottom() < place(&screen, HIDE).top(), "above everything else under the head");
    // In the head a warning sign stands where the sound of the call was: that sound would say that all is well.
    let red = |[red, green, blue]: [u8; 3]| red > 150 && green.max(blue) < 110;
    let seen = screen.picture();
    assert!(seen.dots(sound, red) > 60 && seen.dots(sound, is(0xf0f0f0)) == 0, "{}", seen.dots(sound, red));

    // Closed by the user, it stays closed, and the head goes on saying it to whoever asks.
    screen.click(CLOSE);
    screen.settle();
    assert!(screen.has(OPEN) && screen.size() == CLOSED, "it opens once, not again and again");
    assert!(screen.has(LOST), "the sign has the words");
    assert_eq!(screen.said_of(LOST), LOST, "for a pointer that rests on it");
    let sign = place(&screen, LOST);
    assert!(sound.contains(sign.center()) && sign.right() < place(&screen, OPEN).left(), "in the head: {sign:?}");
    // The words are too long for one line of the bar. They go on in the next, and none is cut at its edge.
    screen.harness.get_by_label(LOST).hover();
    screen.harness.run_steps(8);
    let words = screen.harness.get_all_by_label(LOST).last().unwrap().rect();
    let window = Rect::from_min_size(Pos2::ZERO, CLOSED);
    assert!(words.height() > 20.0 && window.contains_rect(words), "{words:?}");
    screen.harness.remove_cursor();
    screen.settle();

    // A bar that appears while a side is already lost says so at once.
    screen.act(Action::SetBar(false));
    screen.act(Action::ExpandBar(false));
    screen.act(Action::SetBar(true));
    assert!(screen.has(CLOSE) && screen.has(LOST));
    // A side that is only silent so far is the business of the big window, where the way to the settings is.
    let silent = TrackStatus::default();
    screen.app().live = Some(Live { call: Some(silent), microphone: Some(heard), ..talking(760) });
    screen.settle();
    assert!(!screen.shows("не записывается") && !screen.shows("Звука созвона пока нет"));
    assert!(seen_sound(&mut screen, sound), "and the sound is back in the head");
}

fn seen_sound(screen: &mut Screen, sound: Rect) -> bool {
    screen.picture().dots(sound, is(0xf0f0f0)) > 100
}

// What the window is told

#[test]
fn the_window_is_told_everything_when_it_becomes_the_bar_and_gets_all_of_it_back() {
    let mut screen = Screen::new(true);
    a_call(&mut screen, 754);
    on_a_display(&mut screen);

    let told = screen.commands_after(|screen| screen.harness.get_by_label(BAR).click());
    assert_eq!(
        told,
        [
            // No frame of the system, and no edges to pull at.
            ViewportCommand::Decorations(false),
            ViewportCommand::Resizable(false),
            // As small as a closed bar, in the corner of the big window the first time.
            ViewportCommand::MinInnerSize(CLOSED),
            ViewportCommand::InnerSize(CLOSED),
            ViewportCommand::OuterPosition(FIRST),
            ViewportCommand::WindowLevel(WindowLevel::AlwaysOnTop),
            // And kept out of a shared screen, as far as the system does that.
            ViewportCommand::ContentProtected(true),
        ]
    );
    assert!(screen.app().bar.is_some() && screen.size() == CLOSED && screen.corner() == FIRST);
    // Asked twice, it stays as it is, and does not forget where the big window was.
    let told = screen.commands_after(|screen| screen.app().act(Action::SetBar(true)));
    assert!(told.is_empty(), "{told:?}");

    let told = screen.commands_after(|screen| screen.harness.get_by_label(HANDLE).click());
    assert_eq!(
        told,
        [
            ViewportCommand::WindowLevel(WindowLevel::Normal),
            ViewportCommand::Decorations(true),
            ViewportCommand::Resizable(true),
            ViewportCommand::InnerSize(vec2(1300.0, 750.0)),
            ViewportCommand::MinInnerSize(MIN_SIZE),
            ViewportCommand::OuterPosition(BIG.min),
            ViewportCommand::ContentProtected(false),
        ]
    );
    assert!(screen.app().bar.is_none() && screen.size() == vec2(1300.0, 750.0) && screen.corner() == BIG.min);
    let told = screen.commands_after(|screen| screen.app().act(Action::SetBar(false)));
    assert!(told.is_empty(), "{told:?}");

    // The settings and the window of a project do not fit into the bar, so they bring the big window back.
    for opens in [Action::OpenSettings(Some(Section::General)), Action::OpenProject(id(901))] {
        screen.act(Action::SetBar(true));
        assert!(screen.app().bar.is_some());
        screen.act(opens);
        assert!(screen.app().bar.is_none() && screen.size() == vec2(1300.0, 750.0));
        screen.act(Action::OpenSettings(None));
        screen.app().project_window = None;
    }
    // Nor does a question. It is asked in the big window, where it can be read and answered.
    screen.act(Action::SetBar(true));
    screen.act(Action::Ask(Dialog::DeleteEntries(vec![id(1)])));
    assert!(screen.app().bar.is_none() && screen.size() == vec2(1300.0, 750.0));
    assert!(screen.has("Удалить транскрипцию?"));
    screen.click_last("Отмена");
    // A bar without a call would have nothing to show.
    screen.act(Action::SetBar(true));
    screen.app().live = None;
    let told = screen.commands_after(|_| {});
    assert!(screen.app().bar.is_none() && told.contains(&ViewportCommand::Decorations(true)), "{told:?}");
    let told = screen.commands_after(|screen| screen.app().act(Action::SetBar(true)));
    assert!(told.is_empty() && screen.app().bar.is_none(), "and none begins without one: {told:?}");
}

#[test]
fn a_window_that_fills_the_screen_leaves_it_before_it_becomes_the_bar() {
    let mut screen = Screen::new(true);
    a_call(&mut screen, 754);

    screen.set_window(|window| window.maximized = Some(true));
    let told = screen.commands_after(|screen| screen.app().act(Action::SetBar(true)));
    assert_eq!(told.first(), Some(&ViewportCommand::Maximized(false)), "before anything else: {told:?}");
    let told = screen.commands_after(|screen| screen.app().act(Action::SetBar(false)));
    // The size it had before it filled the screen is not known, so it is the one Echo opens with.
    assert!(told.contains(&ViewportCommand::InnerSize(echo::app::SIZE)), "{told:?}");
    let last = told.iter().rev().find(|command| !matches!(command, ViewportCommand::ContentProtected(_)));
    assert_eq!(last, Some(&ViewportCommand::Maximized(true)), "after everything else: {told:?}");
    screen.set_window(|window| window.maximized = Some(false));

    // macOS takes a moment to leave the full screen, and forgets everything else it is told in that time.
    screen.set_window(|window| window.fullscreen = Some(true));
    let told = screen.commands_after(|screen| screen.app().act(Action::SetBar(true)));
    assert_eq!(told, [ViewportCommand::Fullscreen(false)]);
    assert!(screen.app().bar.is_none(), "not yet");
    screen.settle();
    assert!(screen.app().bar.is_none(), "still on the full screen");
    // The call needs a recorder for that: the bar is not wanted any more once the call is over.
    let (_sender, receiver) = std::sync::mpsc::channel();
    screen.app().call = Some(Call::Starting(receiver));
    let told = screen.commands_after(|screen| screen.set_window(|window| window.fullscreen = Some(false)));
    assert!(told.contains(&ViewportCommand::Decorations(false)), "{told:?}");
    assert!(told.contains(&ViewportCommand::WindowLevel(WindowLevel::AlwaysOnTop)), "{told:?}");
    assert!(screen.app().bar.is_some() && screen.size() == CLOSED);
}

/// A message at the foot of the window is there for six seconds. The bar has no room for it, and it must not be
/// over before anybody could read it.
#[test]
fn a_message_that_comes_while_the_window_is_the_bar_waits_for_the_big_window() {
    let mut screen = Screen::new(true);
    a_call(&mut screen, 754);
    screen.click(BAR);
    let ctx = screen.harness.ctx.clone();
    screen.app().notify(&ctx, "Не удалось сохранить запись");
    // Longer than a message stays on the screen.
    for _ in 0..40 {
        screen.step();
    }
    assert!(!screen.shows("Не удалось сохранить запись") && screen.size() == CLOSED);
    screen.click(HANDLE);
    assert!(screen.shows("Не удалось сохранить запись"), "it is said now, and its six seconds begin");
    for _ in 0..40 {
        screen.step();
    }
    assert!(!screen.shows("Не удалось сохранить запись"));
}

// A shared screen

#[test]
fn the_system_is_asked_to_keep_the_bar_out_of_a_shared_screen_and_the_window_of_echo_only_if_wanted() {
    let home = tempfile::tempdir().unwrap();
    let mut screen = used(home.path());
    let chosen = |app: &mut EchoApp| (app.settings.bar.hidden, app.settings.hide_window);
    assert_eq!(chosen(screen.app()), (None, false), "as Echo comes: nobody has said anything yet");
    a_call(&mut screen, 754);
    // On a system that does as it is asked the bar is hidden without anybody saying so. The big window is not.
    let told = screen.commands_after(|screen| screen.harness.get_by_label(BAR).click());
    assert_eq!(hidden(&told), Some(true), "{told:?}");
    let told = screen.commands_after(|screen| screen.app().act(Action::SetBar(false)));
    assert_eq!(hidden(&told), Some(false), "{told:?}");

    // The switch of the bar says what Echo asks for, and the window is told at once.
    screen.click(BAR);
    screen.click(OPEN);
    assert!(is_on(&screen, HIDE));
    let told = screen.commands_after(|screen| screen.harness.get_by_label(HIDE).click());
    assert_eq!(told, [ViewportCommand::ContentProtected(false)]);
    assert!(!is_on(&screen, HIDE));
    assert_eq!(saved(home.path()).bar.hidden, Some(false), "what the user has said is on disk");
    // Now neither is hidden, so nothing has to be said when one becomes the other.
    let told = screen.commands_after(|screen| screen.app().act(Action::SetBar(false)));
    assert_eq!(hidden(&told), None, "{told:?}");
    let told = screen.commands_after(|screen| screen.app().act(Action::SetBar(true)));
    assert_eq!(hidden(&told), None, "{told:?}");
    let told = screen.commands_after(|screen| screen.harness.get_by_label(HIDE).click());
    assert_eq!(told, [ViewportCommand::ContentProtected(true)]);
    assert_eq!(saved(home.path()).bar.hidden, Some(true));
    screen.act(Action::SetBar(false));

    // The settings have both switches, and a word about neither where the system does as it is asked.
    screen.click("Настройки");
    assert!(screen.has("Показ экрана") && !screen.shows("В этой версии macOS"));
    assert!(is_on(&screen, "Скрывать пульт созвона") && !is_on(&screen, "Скрывать окно Echo"));
    let switch = |screen: &Screen, name: &str| screen.harness.get_by_role_and_label(Role::Switch, name).click();
    let told = screen.commands_after(|screen| switch(screen, "Скрывать окно Echo"));
    assert_eq!(told, [ViewportCommand::ContentProtected(true)], "the big window is what is open");
    assert!(is_on(&screen, "Скрывать окно Echo") && saved(home.path()).hide_window);
    // The switch for the bar changes nothing about the window that is open now.
    let told = screen.commands_after(|screen| switch(screen, "Скрывать пульт созвона"));
    assert!(told.is_empty(), "{told:?}");
    assert_eq!(saved(home.path()).bar.hidden, Some(false));
    screen.act(Action::OpenSettings(None));
    // The window is hidden and the bar is not: said when one becomes the other.
    let told = screen.commands_after(|screen| screen.app().act(Action::SetBar(true)));
    assert_eq!(hidden(&told), Some(false), "{told:?}");
    assert!(!is_on(&screen, HIDE), "and the bar shows the same switch");
    drop(screen);

    // After a restart the window is told before anybody touches anything: switching it off again is news to it.
    let mut screen = Screen::start(home.path());
    assert_eq!(chosen(screen.app()), (Some(false), true));
    screen.click("Настройки");
    assert!(is_on(&screen, "Скрывать окно Echo") && !is_on(&screen, "Скрывать пульт созвона"));
    let told = screen.commands_after(|screen| switch(screen, "Скрывать окно Echo"));
    assert_eq!(told, [ViewportCommand::ContentProtected(false)]);
    // A window that was never hidden is told nothing at the start: what is switched on now is news as well.
    let told = screen.commands_after(|screen| switch(screen, "Скрывать окно Echo"));
    assert_eq!(told, [ViewportCommand::ContentProtected(true)]);
}

/// From macOS 15 on a share of the whole screen shows a window whatever it has asked for. Asking buys nothing
/// there, so Echo does not ask until the user switches it on, and then the user knows what was just switched.
#[test]
fn a_system_that_shows_the_bar_anyway_is_asked_for_nothing_until_the_user_says_so() {
    let home = tempfile::tempdir().unwrap();
    // The settings have come along from a computer where the window of Echo was hidden.
    let carried = Settings {
        ui_language: Some("ru".into()),
        dark: Some(true),
        setup_done: true,
        hide_window: true,
        ..Settings::default()
    };
    carried.save(&home.path().join("settings.json")).unwrap();
    let mut screen = Screen::start_on(home.path(), Hiding::NotFromWholeScreen);
    assert_eq!(screen.app().settings.bar.hidden, None, "nobody has said anything about the bar");
    a_call(&mut screen, 754);
    // Nothing is asked for the bar, and nothing was asked for the window when Echo started.
    let told = screen.commands_after(|screen| screen.harness.get_by_label(BAR).click());
    assert_eq!(hidden(&told), None, "{told:?}");
    screen.click(OPEN);
    assert!(!is_on(&screen, HIDE) && screen.shows(SHOWN_ANYWAY), "the switch is off, and the note says why");

    // The user asks for it. That is kept as it was said.
    let told = screen.commands_after(|screen| screen.harness.get_by_label(HIDE).click());
    assert_eq!(told, [ViewportCommand::ContentProtected(true)]);
    assert!(is_on(&screen, HIDE) && screen.shows(SHOWN_ANYWAY));
    assert_eq!(saved(home.path()).bar.hidden, Some(true));
    let told = screen.commands_after(|screen| screen.app().act(Action::SetBar(false)));
    assert_eq!(hidden(&told), Some(false), "the big window is not hidden here, whatever the settings say: {told:?}");

    // The settings have the switch for the bar and the note. The window of Echo has no switch where it would do
    // nothing.
    screen.click("Настройки");
    assert!(is_on(&screen, "Скрывать пульт созвона") && screen.shows(SHOWN_ANYWAY));
    assert!(!screen.has("Скрывать окно Echo"), "no switch, and no name of one");
    let switch = |screen: &Screen, name: &str| screen.harness.get_by_role_and_label(Role::Switch, name).click();
    let told = screen.commands_after(|screen| switch(screen, "Скрывать пульт созвона"));
    assert!(told.is_empty(), "{told:?}");
    assert_eq!(saved(home.path()).bar.hidden, Some(false), "switched off again, and kept as that");
    assert!(saved(home.path()).hide_window, "what was said about the window on the other computer is not thrown away");
    drop(screen);

    // The same settings on a system that does as it is asked: the bar stays as the user has left it, and the window
    // is hidden from the first picture on, so that switching it off is news.
    let mut screen = Screen::start(home.path());
    a_call(&mut screen, 754);
    let told = screen.commands_after(|screen| screen.harness.get_by_label(BAR).click());
    assert_eq!(hidden(&told), Some(false), "the window was hidden, the bar is not: {told:?}");
    screen.act(Action::SetBar(false));
    screen.click("Настройки");
    assert!(!is_on(&screen, "Скрывать пульт созвона") && is_on(&screen, "Скрывать окно Echo"));
}

#[test]
fn where_the_system_shows_the_bar_anyway_a_note_says_so_and_elsewhere_there_is_none() {
    let mut screen = Screen::new(true);
    a_call(&mut screen, 754);
    screen.click(BAR);
    screen.click(OPEN);
    // A system that does as it is asked: Windows, and a Mac up to macOS 14.
    assert!(screen.has(HIDE) && !screen.shows(SHOWN_ANYWAY));
    let plain = screen.size();

    // From macOS 15 on a share of the whole screen shows the bar whatever is asked.
    screen.app().hiding = Hiding::NotFromWholeScreen;
    screen.settle();
    let note = "В этой версии macOS пульт виден, когда вы показываете весь экран. В показ отдельного окна или вкладки \
                он не попадает.";
    assert!(screen.has(note), "what the others see, and what they do not");
    let (said, switch) = (place(&screen, note), place(&screen, HIDE));
    let window = Rect::from_min_size(Pos2::ZERO, screen.size());
    assert!(said.top() >= switch.bottom() - 7.0 && window.shrink2(vec2(13.0, 0.0)).contains_rect(said), "{said:?}");
    assert!(
        (screen.size().y - (said.bottom() + 12.0)).abs() < 0.5,
        "the bar has grown by the note: {:?}",
        screen.size()
    );
    assert!(screen.size().y > plain.y + 30.0);
    // It is the truth about the system, whatever the switch says.
    assert!(!is_on(&screen, HIDE), "nobody has said anything, so nothing is asked here");
    screen.click(HIDE);
    assert!(is_on(&screen, HIDE) && screen.has(note));
    // The switch never claims more than that Echo asks.
    for claim in ["никто не видит", "Не попадает в показ экрана", "невидим"] {
        assert!(!screen.shows(claim), "{claim}");
    }

    // The settings say the same under their switch for the bar.
    screen.act(Action::OpenSettings(Some(Section::General)));
    let (said, last) =
        (place(&screen, note), screen.harness.get_by_role_and_label(Role::Switch, "Скрывать пульт созвона"));
    assert!(said.top() > last.rect().bottom() && said.bottom() < 60.0 + 560.0, "under the switch, in the window");
    screen.app().hiding = Hiding::Kept;
    screen.settle();
    assert!(!screen.shows("В этой версии macOS"));
}

// Where the bar stands

#[test]
fn the_next_bar_is_where_the_last_one_was_left_and_as_it_was_left_also_after_a_restart() {
    let home = tempfile::tempdir().unwrap();
    let mut screen = used(home.path());
    a_call(&mut screen, 754);
    on_a_display(&mut screen);
    // The first time: the corner of the big window, closed.
    let told = screen.commands_after(|screen| screen.app().act(Action::SetBar(true)));
    assert_eq!(moves(&told), [FIRST]);
    assert!(screen.has(OPEN) && screen.corner() == FIRST);

    // The user drags it to another place, opens it, and has it shown to the others.
    screen.set_window(|window| window.outer_rect = Some(Rect::from_min_size(pos2(640.0, 300.0), CLOSED)));
    screen.click(OPEN);
    assert!(saved(home.path()).bar.expanded, "on disk at once: a call may end with the computer");
    screen.click(HIDE);
    assert_eq!(saved(home.path()).bar.hidden, Some(false), "and so is this");
    screen.click(HANDLE);
    let left = BarSettings { place: Some([640.0, 300.0]), expanded: true, stays_closed: false, hidden: Some(false) };
    assert_eq!(saved(home.path()).bar, left, "and where it stood, as soon as it is left");
    assert_eq!(screen.corner(), BIG.min, "the big window is where it was");

    // The next bar of the same call.
    let told = screen.told_after(|screen| screen.app().act(Action::SetBar(true)));
    assert_eq!(moves(&told).first(), Some(&pos2(640.0, 300.0)), "{told:?}");
    assert_eq!(hidden(&told), None, "nobody asked for it to be hidden");
    assert!(screen.has(CLOSE) && screen.size().y > 48.0 && screen.corner() == pos2(640.0, 300.0));
    // It is stopped with the bar open somewhere else.
    screen.set_window(|window| window.outer_rect = Some(Rect::from_min_size(pos2(20.0, 400.0), vec2(324.0, 89.0))));
    screen.settle();
    screen.app().live = None;
    screen.settle();
    assert!(screen.app().bar.is_none());
    assert_eq!(saved(home.path()).bar.place, Some([20.0, 400.0]));
    drop(screen);

    // Another day, another call.
    let mut screen = Screen::start(home.path());
    let left = BarSettings { place: Some([20.0, 400.0]), expanded: true, stays_closed: false, hidden: Some(false) };
    assert_eq!(screen.app().settings.bar, left);
    a_call(&mut screen, 30);
    on_a_display(&mut screen);
    let told = screen.told_after(|screen| screen.harness.get_by_label(BAR).click());
    assert_eq!(moves(&told).first(), Some(&pos2(20.0, 400.0)), "{told:?}");
    assert_eq!(hidden(&told), None);
    assert!(screen.has(CLOSE) && !is_on(&screen, HIDE) && screen.corner() == pos2(20.0, 400.0));
    // Closed and hidden again, and Echo is quit with the bar on the screen.
    screen.click(CLOSE);
    assert!(!saved(home.path()).bar.expanded);
    screen.click(OPEN);
    screen.click(HIDE);
    screen.click(CLOSE);
    screen.set_window(|window| window.outer_rect = Some(Rect::from_min_size(pos2(900.0, 10.0), CLOSED)));
    screen.settle();
    eframe::App::on_exit(screen.app());
    drop(screen);
    let left = BarSettings { place: Some([900.0, 10.0]), expanded: false, stays_closed: true, hidden: Some(true) };
    assert_eq!(saved(home.path()).bar, left);
}

/// Windows counts its screens in pixels, and how many of them a point of egui is depends on the display of the
/// window. A place that was kept in points would be another place as soon as the window is on a display with
/// another scale: the bar would come up beside its place, and the big window would not find its own.
#[test]
fn a_place_is_kept_the_way_the_system_counts_its_screens() {
    for (units, second, apart, kept, back, next) in [
        // Pixels. The second display begins where the 2880 pixels of the first one end, and has one and a half
        // pixels for a point. The bar is left at 3000 by 600 pixels, which are 2000 by 400 of its points. The big
        // window is at 200 by 100 pixels, which that display counts as fewer points. From the display of the big
        // window the place of the bar is half as many points as pixels.
        (
            Units::Pixels,
            rect(2880.0, 0.0, 2560.0, 1440.0),
            pos2(2000.0, 400.0),
            [3000.0, 600.0],
            pos2(200.0, 100.0) / 1.5,
            pos2(1500.0, 300.0),
        ),
        // A Mac counts in points on every display: the numbers are the same wherever the window is.
        (
            Units::Points,
            rect(1440.0, 0.0, 1707.0, 960.0),
            pos2(1600.0, 400.0),
            [1600.0, 400.0],
            pos2(100.0, 50.0),
            pos2(1600.0, 400.0),
        ),
    ] {
        let home = tempfile::tempdir().unwrap();
        let mut screen = used(home.path());
        screen.app().units = units;
        a_call(&mut screen, 754);
        // The big window is on a display with two pixels for a point, which is how these tests draw. Next to it
        // stands one with one and a half.
        let first = laptop(&mut screen);
        screen.on_displays(vec![first, Display { frame: second, work: second, scale: 1.5 }]);
        screen.set_window(|window| window.outer_rect = Some(BIG));
        screen.act(Action::SetBar(true));
        assert_eq!(screen.corner(), FIRST, "{units:?}");
        // The user moves the bar over to the second display.
        screen.set_window(|window| {
            (window.outer_rect, window.native_pixels_per_point) = (Some(Rect::from_min_size(apart, CLOSED)), Some(1.5));
        });
        screen.settle();
        // Left there, it is on disk as the system counts it, and the big window is told its own place in the points
        // of the display it is still on.
        let told = screen.commands_after(|screen| screen.app().act(Action::SetBar(false)));
        assert_eq!(saved(home.path()).bar.place, Some(kept), "{units:?}");
        assert_eq!(moves(&told), [back], "{units:?}: {told:?}");
        // The system has put the big window back, and the next bar is told the same place from there.
        screen.set_window(|window| (window.outer_rect, window.native_pixels_per_point) = (Some(BIG), Some(2.0)));
        screen.settle();
        let told = screen.commands_after(|screen| screen.app().act(Action::SetBar(true)));
        assert_eq!(moves(&told), [next], "{units:?}: {told:?}");
        assert_eq!(saved(home.path()).bar.place, Some(kept), "{units:?}: the place is on a display, and is kept");
    }
}

/// A second display was unplugged between two calls, or the settings have come from another desk. The system says
/// where its displays are, on a Mac and on Windows.
#[test]
fn a_place_on_a_display_that_is_gone_is_given_up_for_the_corner_of_the_big_window() {
    // Whichever way the system counts its screens. These tests draw two pixels for a point.
    for (units, scale) in [(Units::Points, 1.0_f32), (Units::Pixels, 2.0)] {
        let home = tempfile::tempdir().unwrap();
        let mut screen = used(home.path());
        screen.app().units = units;
        a_call(&mut screen, 754);
        on_a_display(&mut screen);
        // Left on a display to the right of this one, which is not there any more.
        let gone = [2000.0 * scale, 200.0 * scale];
        screen.app().settings.bar.place = Some(gone);
        screen.act(Action::SaveSettings);
        // The bar goes to the corner of the big window at once: it is never put where nobody can see it.
        let told = screen.told_after(|screen| screen.app().act(Action::SetBar(true)));
        assert_eq!(moves(&told), [FIRST], "{units:?}: {told:?}");
        assert_eq!(screen.corner(), FIRST);
        assert_eq!((screen.app().settings.bar.place, saved(home.path()).bar.place), (None, None), "and forgotten");
        // What is remembered from here on is the place it has now.
        screen.act(Action::SetBar(false));
        let corner = [FIRST.x * scale, FIRST.y * scale];
        assert_eq!(saved(home.path()).bar.place, Some(corner), "{units:?}");

        // With the display plugged in again a place on it is a place like any other.
        let (first, wide) = (laptop(&mut screen), f64::from(1440.0 * scale));
        let second = rect(wide, 0.0, wide, f64::from(900.0 * scale));
        screen.on_displays(vec![first, Display { frame: second, work: second, scale: 2.0 }]);
        screen.app().settings.bar.place = Some(gone);
        screen.act(Action::SaveSettings);
        let told = screen.told_after(|screen| screen.app().act(Action::SetBar(true)));
        assert_eq!(moves(&told), [pos2(2000.0, 200.0)], "{units:?}: {told:?}");
        screen.act(Action::SetBar(false));
        assert_eq!(saved(home.path()).bar.place, Some(gone), "{units:?}");
    }

    // A system that cannot be asked about its displays tells nothing about the place, so the place is trusted.
    let mut screen = Screen::new(true);
    a_call(&mut screen, 754);
    screen.set_window(|window| (window.outer_rect, window.monitor_size) = (Some(BIG), Some(vec2(1440.0, 900.0))));
    screen.app().settings.bar.place = Some([3000.0, 200.0]);
    let told = screen.told_after(|screen| screen.app().act(Action::SetBar(true)));
    assert_eq!(moves(&told), [pos2(3000.0, 200.0)], "{told:?}");
    assert_eq!(screen.app().settings.bar.place, Some([3000.0, 200.0]));
}

#[test]
fn an_open_bar_stays_above_the_dock_of_its_display_and_goes_back_when_it_is_closed() {
    // What a Mac does with a window that is told another size is not known: both ways have to end the same. And
    // the place is kept as the system counts it, in points or in pixels, of which these tests draw two for a point.
    for (keeps, units, scale) in [
        (Corner::UpperLeft, Units::Points, 1.0_f32),
        (Corner::LowerLeft, Units::Points, 1.0),
        (Corner::UpperLeft, Units::Pixels, 2.0),
    ] {
        let home = tempfile::tempdir().unwrap();
        let mut screen = used(home.path());
        (screen.keeps, screen.app().units) = (keeps, units);
        a_call_that_has(&mut screen, vec![hint(Kind::Now, 700.0, LONG)]);
        // A display of 1440 by 900 points with a menu bar of 25 and a Dock of 70: the free room ends at 830.
        let pixels = f64::from(scale);
        let laptop = Display {
            frame: rect(0.0, 0.0, 1440.0 * pixels, 900.0 * pixels),
            work: rect(0.0, 25.0 * pixels, 1440.0 * pixels, 805.0 * pixels),
            scale: 2.0,
        };
        screen.on_displays(vec![laptop]);
        screen.set_window(|window| window.outer_rect = Some(BIG));
        // Left 70 points above the Dock.
        let low = pos2(1000.0, 760.0);
        screen.app().settings.bar.place = Some([low.x * scale, low.y * scale]);
        screen.act(Action::SetBar(true));
        assert_eq!((screen.corner(), screen.size()), (low, CLOSED), "{keeps:?}");

        // Opened, it stands as much higher as its body needs, and ends where the Dock begins.
        let told = screen.told_after(|screen| screen.harness.get_by_label(OPEN).click());
        let height = screen.size().y;
        assert!(height > 300.0, "{height}");
        let up = pos2(1000.0, 830.0 - height);
        assert_eq!(told, [ViewportCommand::InnerSize(vec2(324.0, height)), ViewportCommand::OuterPosition(up)]);
        assert_eq!(screen.corner(), up, "{keeps:?} {units:?}: its lower edge is the upper edge of the Dock");
        // A press on the handle that pulls nothing takes nothing away: the bar still knows where it belongs.
        let handle = screen.place_of(HANDLE);
        assert_eq!(drag(&mut screen, handle, Vec2::ZERO, 4), [ViewportCommand::StartDrag], "held for a second");
        screen.harness.drop_at(handle);
        screen.settle();
        assert_eq!(screen.corner(), up);
        // Closed, it is back where the user has left it.
        let told = screen.told_after(|screen| screen.harness.get_by_label(CLOSE).click());
        assert_eq!(told, [ViewportCommand::InnerSize(CLOSED), ViewportCommand::OuterPosition(low)], "{keeps:?}");
        assert_eq!(screen.corner(), low);
        // And that is the place the next bar gets, also when this one is left while it stands higher.
        screen.click(OPEN);
        assert_eq!(screen.corner(), up);
        screen.act(Action::SetBar(false));
        assert_eq!(saved(home.path()).bar.place, Some([low.x * scale, low.y * scale]), "{keeps:?} {units:?}");

        // Moved by the user while it stands higher, the bar is where the user has put it: closing leaves the
        // head there.
        screen.act(Action::SetBar(true));
        assert_eq!(screen.corner(), up, "open at once, and as high as before");
        let handle = screen.place_of(HANDLE);
        assert_eq!(drag(&mut screen, handle, vec2(-30.0, 0.0), 2), [ViewportCommand::StartDrag]);
        screen.set_window(|window| {
            window.outer_rect = Some(Rect::from_min_size(pos2(200.0, 100.0), vec2(324.0, height)))
        });
        screen.harness.drop_at(handle);
        screen.settle();
        let told = screen.told_after(|screen| screen.harness.get_by_label(CLOSE).click());
        assert_eq!(moves(&told), [pos2(200.0, 100.0)], "{keeps:?}: {told:?}");
        assert_eq!(screen.corner(), pos2(200.0, 100.0), "{keeps:?}");

        // With room under it nothing moves: the head stays under the pointer that has opened it, whichever
        // corner the system keeps.
        let told = screen.told_after(|screen| screen.harness.get_by_label(OPEN).click());
        let stays = ViewportCommand::OuterPosition(pos2(200.0, 100.0));
        assert_eq!(told, [ViewportCommand::InnerSize(vec2(324.0, height)), stays]);
        assert_eq!(screen.corner(), pos2(200.0, 100.0), "{keeps:?}");
        screen.click(CLOSE);
        assert_eq!(screen.corner(), pos2(200.0, 100.0), "{keeps:?}");

        // A closed bar that was left where the Dock is now, or under the menu bar, stands clear of both. That is
        // where it belongs from then on.
        for (left, stands) in [(pos2(600.0, 800.0), pos2(600.0, 782.0)), (pos2(600.0, 5.0), pos2(600.0, 25.0))] {
            screen.act(Action::SetBar(false));
            screen.app().settings.bar.place = Some([left.x * scale, left.y * scale]);
            let told = screen.told_after(|screen| screen.app().act(Action::SetBar(true)));
            assert_eq!(moves(&told), [stands], "{keeps:?} {units:?}: {told:?}");
            screen.act(Action::SetBar(false));
            assert_eq!(screen.app().settings.bar.place, Some([stands.x * scale, stands.y * scale]), "{units:?}");
            screen.act(Action::SetBar(true));
        }
    }
}

/// The bar was left on a wide display that is not there today, or the display has been set to larger letters, or a
/// Dock has come to the side. What is left of the place shows a part of the bar, and maybe not the part with the
/// stop.
#[test]
fn a_bar_that_was_left_half_out_of_sight_comes_up_whole_as_near_to_its_place_as_it_can() {
    for (units, scale) in [(Units::Points, 1.0_f32), (Units::Pixels, 2.0)] {
        let home = tempfile::tempdir().unwrap();
        let mut screen = used(home.path());
        screen.app().units = units;
        a_call(&mut screen, 754);
        // A display of 1440 by 900 points with a Dock of 60 at its left side and a menu bar of 25.
        let pixels = f64::from(scale);
        let laptop = Display {
            frame: rect(0.0, 0.0, 1440.0 * pixels, 900.0 * pixels),
            work: rect(60.0 * pixels, 25.0 * pixels, 1380.0 * pixels, 875.0 * pixels),
            scale: 2.0,
        };
        screen.on_displays(vec![laptop]);
        screen.set_window(|window| window.outer_rect = Some(BIG));
        for (left, stands) in [
            // Over the right edge, with the stop out of sight: back by what hangs over.
            (pos2(1300.0, 200.0), pos2(1116.0, 200.0)),
            // Under the Dock at the side and under the menu bar.
            (pos2(10.0, 10.0), pos2(60.0, 25.0)),
            // Over the lower edge.
            (pos2(700.0, 880.0), pos2(700.0, 852.0)),
            // A sliver of it in the corner of the display is enough to know where it was.
            (pos2(1430.0, 895.0), pos2(1116.0, 852.0)),
            // Wholly in sight, it is where it was left.
            (pos2(500.0, 300.0), pos2(500.0, 300.0)),
        ] {
            screen.app().settings.bar.place = Some([left.x * scale, left.y * scale]);
            screen.act(Action::SaveSettings);
            let told = screen.told_after(|screen| screen.app().act(Action::SetBar(true)));
            assert_eq!(moves(&told), [stands], "{units:?}, left at {left:?}: {told:?}");
            assert_eq!(screen.corner(), stands);
            // Its place is not given up: that is for a bar of which nothing can be seen.
            assert!(screen.app().settings.bar.place.is_some(), "{units:?}, left at {left:?}");
            // And where it stands now is where the next one comes up.
            screen.act(Action::SetBar(false));
            assert_eq!(saved(home.path()).bar.place, Some([stands.x * scale, stands.y * scale]), "{units:?}");
        }

        // The first bar of all stands in the corner of the big window. A big window that hangs over the edge of the
        // display would take the bar with it.
        screen.app().settings.bar.place = None;
        let over = Rect::from_min_size(pos2(400.0, 300.0), BIG.size());
        screen.set_window(|window| window.outer_rect = Some(over));
        let told = screen.told_after(|screen| screen.app().act(Action::SetBar(true)));
        assert_eq!(moves(&told), [pos2(1116.0, 300.0)], "{units:?}: {told:?}");
    }
}

/// A long answer makes the bar grow line by line, for seconds. Whoever moves the bar out of the way meanwhile has
/// to find it where it was put: every new line tells the window where it stands.
#[test]
fn a_bar_that_is_moved_while_its_answer_is_being_written_stays_where_the_user_puts_it() {
    let home = tempfile::tempdir().unwrap();
    let mut screen = used(home.path());
    let begun = Hint::for_test(Kind::Now, 700.0, "Сроки зависят от текстов.", talk::State::Writing);
    a_call_that_has(&mut screen, vec![begun]);
    on_a_display(&mut screen);
    screen.app().settings.bar = BarSettings { place: Some([640.0, 300.0]), expanded: true, ..BarSettings::default() };
    screen.act(Action::SetBar(true));
    assert_eq!(screen.corner(), pos2(640.0, 300.0));
    let writes = |screen: &mut Screen| {
        let answer = &mut screen.app().talk.as_mut().unwrap().hints[0].answer;
        answer.push_str("\n\nИ от фотографий тоже.");
    };
    let moved_to = |screen: &mut Screen, at: Pos2| {
        let size = screen.size();
        screen.set_window(|window| window.outer_rect = Some(Rect::from_min_size(at, size)));
    };

    // The user takes the handle and pulls. From here on the system moves the window along with the pointer.
    let handle = screen.place_of(HANDLE);
    assert_eq!(drag(&mut screen, handle, vec2(-30.0, 0.0), 2), [ViewportCommand::StartDrag]);
    for at in [pos2(600.0, 280.0), pos2(500.0, 400.0)] {
        moved_to(&mut screen, at);
        writes(&mut screen);
        screen.step();
        let told = screen.commands();
        assert_eq!(sizes(&told).len(), 1, "the bar has grown by what was written: {told:?}");
        assert_eq!(moves(&told), [at], "and is told the place it is at, not one it has left: {told:?}");
    }
    // Pulled down to where the next line does not fit above the lower edge, the bar moves up by what is missing.
    moved_to(&mut screen, pos2(420.0, 620.0));
    writes(&mut screen);
    screen.step();
    let told = screen.commands();
    assert_eq!(moves(&told), [pos2(420.0, 900.0 - sizes(&told)[0].y)], "{told:?}");
    // The user pulls on, and the system puts the window where the pointer is. There the bar is let go, in the
    // picture that brings one more line: up again, from where it was let go.
    let dropped = pos2(400.0, 600.0);
    moved_to(&mut screen, dropped);
    let up = egui::Event::PointerButton {
        pos: handle,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    };
    screen.harness.event(up);
    writes(&mut screen);
    screen.step();
    let told = screen.commands();
    let height = sizes(&told)[0].y;
    assert!(dropped.y + height > 900.0, "{height}");
    assert_eq!(moves(&told), [pos2(400.0, 900.0 - height)], "{told:?}");

    // Out of the hand of the user, the bar is where Echo has told it to be, also on a system that takes its time
    // to move a window: for a moment such a system names the place before.
    screen.lag = 1;
    for _ in 0..2 {
        writes(&mut screen);
        screen.step();
    }
    screen.settle();
    assert_eq!(screen.corner(), pos2(400.0, 900.0 - screen.size().y));
    assert!(screen.size().y > height + 40.0, "two more lines: {:?}", screen.size());
    // Closed, it is back where the user has let it go, and that is its place for the next call.
    screen.click(CLOSE);
    assert_eq!(screen.corner(), dropped);
    screen.act(Action::SetBar(false));
    assert_eq!(saved(home.path()).bar.place, Some([dropped.x, dropped.y]));
}

/// The room that is left free is known for every display, not only for the main one.
#[test]
fn an_open_bar_stays_above_the_taskbar_of_a_second_display_too() {
    let mut screen = Screen::new(true);
    a_call_that_has(&mut screen, vec![hint(Kind::Now, 700.0, LONG)]);
    // To the right of the laptop, 100 points higher, a display of 1920 by 1080 with a taskbar of 40 at its foot.
    let second =
        Display { frame: rect(1440.0, -100.0, 1920.0, 1080.0), work: rect(1440.0, -100.0, 1920.0, 1040.0), scale: 1.0 };
    let first = laptop(&mut screen);
    screen.on_displays(vec![first, second]);
    screen.set_window(|window| window.outer_rect = Some(BIG));
    screen.app().settings.bar.place = Some([2000.0, 880.0]);
    screen.act(Action::SetBar(true));
    assert_eq!(screen.corner(), pos2(2000.0, 880.0), "closed, it has room above the taskbar, which begins at 940");
    screen.click(OPEN);
    assert_eq!(screen.corner(), pos2(2000.0, 940.0 - screen.size().y));
    screen.click(CLOSE);
    assert_eq!(screen.corner(), pos2(2000.0, 880.0));
}

/// The display with an open bar on it is unplugged in the middle of a call, and the system puts the window on the
/// one that is left. Where the head belonged is not there any more.
#[test]
fn a_bar_whose_display_is_unplugged_while_it_is_open_stays_where_the_system_puts_it() {
    let home = tempfile::tempdir().unwrap();
    let mut screen = used(home.path());
    a_call_that_has(&mut screen, vec![hint(Kind::Now, 700.0, LONG)]);
    let (first, wide) = (laptop(&mut screen), rect(1440.0, 0.0, 1920.0, 1080.0));
    screen.on_displays(vec![first, Display { frame: wide, work: wide, scale: 1.0 }]);
    screen.set_window(|window| window.outer_rect = Some(BIG));
    // Left near the lower edge of the second display, open: it stands as much higher as its hints need.
    screen.app().settings.bar = BarSettings { place: Some([2000.0, 1000.0]), expanded: true, ..BarSettings::default() };
    screen.act(Action::SetBar(true));
    let size = screen.size();
    assert_eq!(screen.corner(), pos2(2000.0, 1080.0 - size.y));

    // The display goes, and the system moves the window over to the laptop.
    screen.on_displays(vec![first]);
    let put = pos2(500.0, 620.0);
    screen.set_window(|window| window.outer_rect = Some(Rect::from_min_size(put, size)));
    screen.settle();
    // As far below as the bar had been moved up there is no display. Closed, the bar stays where it stands.
    let told = screen.told_after(|screen| screen.harness.get_by_label(CLOSE).click());
    assert_eq!(told, [ViewportCommand::InnerSize(CLOSED), ViewportCommand::OuterPosition(put)]);
    assert_eq!(screen.corner(), put);
    // That is its place from then on.
    screen.click(OPEN);
    assert_eq!(screen.corner(), pos2(500.0, 900.0 - screen.size().y), "above the lower edge of the laptop");
    screen.click(CLOSE);
    assert_eq!(screen.corner(), put);
    screen.act(Action::SetBar(false));
    assert_eq!(saved(home.path()).bar.place, Some([put.x, put.y]));
}

/// Somebody takes the laptop off the desk in the middle of a call. The usual window was on the big display, and
/// when the call ends that place is on no display any more.
#[test]
fn a_usual_window_whose_display_is_gone_comes_back_where_the_bar_stands() {
    // Where the usual window was before the call, and where it is expected afterwards.
    for (was, back) in [
        // Wholly on the second display: it comes back on the laptop, as near to the bar as the whole window fits.
        (pos2(1700.0, 100.0), pos2(140.0, 150.0)),
        // Across both displays: what is left of it on the laptop is where the user had it. Exactly as it was.
        (pos2(1000.0, 100.0), pos2(1000.0, 100.0)),
    ] {
        let home = tempfile::tempdir().unwrap();
        let mut screen = used(home.path());
        a_call(&mut screen, 754);
        let (first, wide) = (laptop(&mut screen), rect(1440.0, 0.0, 1920.0, 1080.0));
        screen.on_displays(vec![first, Display { frame: wide, work: wide, scale: 1.0 }]);
        let big = Rect::from_min_size(was, BIG.size());
        screen.set_window(|window| window.outer_rect = Some(big));
        screen.settle();
        let before = screen.size();
        // The first bar stands in the corner of the usual window.
        let told = screen.told_after(|screen| screen.app().act(Action::SetBar(true)));
        assert_eq!(moves(&told), [pos2(big.right() - 324.0, was.y)], "{told:?}");

        // The second display goes, and the system moves the bar over to the laptop.
        screen.on_displays(vec![first]);
        let put = pos2(900.0, 200.0);
        screen.set_window(|window| window.outer_rect = Some(Rect::from_min_size(put, CLOSED)));
        screen.settle();
        let told = screen.told_after(|screen| screen.harness.get_by_label(HANDLE).click());
        assert_eq!(sizes(&told), [before], "as big as it was: {told:?}");
        assert_eq!(moves(&told), [back], "it was at {was:?}: {told:?}");
        assert_eq!(
            saved(home.path()).bar.place,
            Some([put.x, put.y]),
            "the next bar is where the system has put this one"
        );
    }
}

/// Echo can be made larger with the keys, like a page in a browser. Its points are then larger than those of the
/// system, and a bar of 324 of them takes more of the display.
#[test]
fn a_bar_in_a_window_that_is_zoomed_is_placed_by_the_size_it_really_has() {
    let home = tempfile::tempdir().unwrap();
    let mut screen = used(home.path());
    a_call_that_has(&mut screen, vec![hint(Kind::Now, 700.0, LONG)]);
    screen.harness.ctx.set_zoom_factor(1.25);
    // A display of 1440 by 900 points of the system with a Dock of 70. A point of Echo is a point and a quarter.
    let laptop = Display { frame: rect(0.0, 0.0, 1440.0, 900.0), work: rect(0.0, 0.0, 1440.0, 830.0), scale: 2.0 };
    screen.on_displays(vec![laptop]);
    let big = Rect::from_min_size(pos2(80.0, 40.0), vec2(1040.0, 624.0));
    screen.set_window(|window| window.outer_rect = Some(big));
    screen.settle();
    // Left 130 points of the system above the Dock: the window is told in points of Echo.
    screen.app().settings.bar.place = Some([1000.0, 700.0]);
    let told = screen.told_after(|screen| screen.app().act(Action::SetBar(true)));
    assert_eq!(moves(&told), [pos2(800.0, 560.0)], "{told:?}");
    // Opened, it ends where the Dock begins: 830 points of the system are 664 of Echo.
    screen.click(OPEN);
    let height = screen.size().y;
    assert!(height > 300.0, "{height}");
    assert!((screen.corner() - pos2(800.0, 664.0 - height)).length() < 0.01, "{:?}", screen.corner());
    screen.click(CLOSE);
    assert_eq!(screen.corner(), pos2(800.0, 560.0));
    screen.act(Action::SetBar(false));
    assert_eq!(screen.app().settings.bar.place, Some([1000.0, 700.0]), "kept as the system counts");

    // A closed bar is 405 points of the system wide here. Left where 324 would fit and 405 do not, it comes in.
    screen.app().settings.bar.place = Some([1100.0, 100.0]);
    let told = screen.told_after(|screen| screen.app().act(Action::SetBar(true)));
    assert_eq!(moves(&told), [pos2(828.0, 80.0)], "{told:?}");
}

/// A system that cannot be asked about its displays: egui still names the size of the one that the window is on,
/// and on the main display that is enough to keep the bar above the lower edge.
#[test]
fn without_the_displays_of_the_system_the_bar_still_moves_up_from_the_lower_edge_of_the_main_one() {
    // Whichever way the system counts its screens. These tests draw two pixels for a point.
    for (units, scale) in [(Units::Points, 1.0_f32), (Units::Pixels, 2.0)] {
        let mut screen = Screen::new(true);
        screen.app().units = units;
        a_call_that_has(&mut screen, vec![hint(Kind::Now, 700.0, LONG)]);
        screen.set_window(|window| (window.outer_rect, window.monitor_size) = (Some(BIG), Some(vec2(1440.0, 900.0))));
        screen.app().settings.bar.place = Some([1000.0 * scale, 840.0 * scale]);
        screen.act(Action::SetBar(true));
        assert_eq!(screen.corner(), pos2(1000.0, 840.0), "{units:?}");
        screen.click(OPEN);
        assert_eq!(screen.corner(), pos2(1000.0, 900.0 - screen.size().y), "{units:?}");
        screen.click(CLOSE);
        assert_eq!(screen.corner(), pos2(1000.0, 840.0), "{units:?}");
        // Elsewhere nothing is known about the edges, so the bar is left where it is.
        screen.set_window(|window| window.outer_rect = Some(Rect::from_min_size(pos2(2000.0, 840.0), CLOSED)));
        screen.settle();
        screen.click(OPEN);
        assert_eq!(screen.corner(), pos2(2000.0, 840.0), "{units:?}");
    }
}

/// Nothing in the sources of the window library says that a system takes its time to move a window. Should one
/// do so, it names the old place for a moment, and the bar must not take that for the place it belongs to.
#[test]
fn a_system_that_is_slow_to_move_a_window_does_not_send_the_bar_back_to_where_the_big_window_was() {
    for lag in [1, 2] {
        let mut screen = Screen::new(true);
        screen.lag = lag;
        a_call_that_has(&mut screen, vec![hint(Kind::Now, 700.0, LONG)]);
        on_a_display(&mut screen);
        let left = pos2(640.0, 300.0);
        screen.app().settings.bar =
            BarSettings { place: Some([left.x, left.y]), expanded: true, ..BarSettings::default() };
        // An open bar: it is put where it was left, and a picture later it is made as high as its hints.
        let told = screen.told_after(|screen| screen.app().act(Action::SetBar(true)));
        assert_eq!(moves(&told), [left, left], "{lag}: {told:?}");
        assert!(screen.corner() == left && screen.size().y > 300.0, "{lag}: {:?}", screen.corner());
        // For a moment the bar is drawn into a window that is still as wide as the big one. It is as wide as a
        // bar nevertheless, so it knows at once how high it has to be, and the window is told once.
        assert_eq!(sizes(&told), [CLOSED, screen.size()], "{lag}: {told:?}");
        // A move by the user is followed as before, once the system has had its moment.
        let size = screen.size();
        screen.set_window(|window| window.outer_rect = Some(Rect::from_min_size(pos2(200.0, 100.0), size)));
        screen.settle();
        let told = screen.told_after(|screen| screen.harness.get_by_label(CLOSE).click());
        assert_eq!(moves(&told), [pos2(200.0, 100.0)], "{lag}: {told:?}");
        assert_eq!(screen.corner(), pos2(200.0, 100.0), "{lag}");
    }
}

// A call that nobody helps with, and one whose helper cannot answer

#[test]
fn a_call_that_nobody_helps_with_has_no_button_for_hints_and_no_hints_in_the_bar() {
    // No language model is connected.
    let mut screen = Screen::new(true);
    a_call(&mut screen, 754);
    screen.click(BAR);
    assert!(!screen.has(HINT) && screen.has(MUTE) && screen.has(OPEN) && screen.has(STOP), "three buttons");
    // The microphone stands where the hint would, and the handle has the room that a fourth button would take.
    assert_eq!(place(&screen, MUTE).right(), 236.0);
    assert!((place(&screen, HANDLE).right() - (place(&screen, MUTE).left() - 4.0)).abs() < 0.5);
    screen.click(OPEN);
    assert!(fields(&screen).is_empty() && !screen.shows(NO_HINTS) && !screen.shows("Подключите нейросеть"));
    assert!(!screen.has("Подключить"), "the bar does not advertise: the screen of the call does");
    // Under the head there are the two rows and the switch, and nothing else: the head, a line, the rows, a line,
    // and a row of 40 points.
    let plain = vec2(324.0, 48.0 + 1.0 + ROWS + 1.0 + 40.0);
    assert!(screen.has(HIDE) && screen.size() == plain, "{:?}", screen.size());
    // The keys ask nobody, and open nothing.
    screen.click(CLOSE);
    screen.harness.key_press_modifiers(Modifiers::COMMAND, Key::Enter);
    screen.settle();
    assert!(screen.has(OPEN) && screen.app().talk.as_ref().unwrap().hints.is_empty());

    // A call whose text is not written down has nobody to ask either, whatever is connected.
    let mut screen = Screen::new(true);
    connected(&mut screen);
    screen.app().live = Some(talking(754));
    screen.settle();
    assert!(screen.app().talk.is_none());
    screen.click(BAR);
    assert!(!screen.has(HINT) && screen.has(OPEN) && screen.has(STOP));
    screen.click(OPEN);
    assert!(fields(&screen).is_empty() && screen.size() == vec2(324.0, 89.0 + 1.0 + ROWS));
    screen.act(Action::Help(Kind::Now));
    assert!(screen.has(CLOSE) && screen.size() == vec2(324.0, 89.0 + 1.0 + ROWS));
}

#[test]
fn a_helper_that_cannot_answer_says_why_in_the_bar_and_leads_to_the_settings() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    a_call(&mut screen, 754);
    // Nobody is signed in to the program of the subscription any more.
    screen.app().talk.as_mut().unwrap().problem = Some(Problem::SignedOut);
    screen.click(BAR);
    assert!(!screen.has(HINT), "there is nobody to ask");
    screen.click(OPEN);
    let why = screen.app().t().ai_signed_out.replace("{program}", "Claude Code");
    assert!(screen.has(&why), "why, in words that can be heard: {why}");
    assert!(fields(&screen).is_empty() && !screen.shows(NO_HINTS), "and no field for a question nobody would answer");
    let window = Rect::from_min_size(Pos2::ZERO, screen.size());
    let (said, button) = (place(&screen, &why), place(&screen, "Подключить"));
    assert!(window.shrink2(vec2(13.0, 0.0)).contains_rect(said) && window.contains_rect(button));
    assert!(said.bottom() < button.top() && button.bottom() < place(&screen, HIDE).top());
    // The key asks nobody, but whoever presses it sees why nothing comes.
    screen.click(CLOSE);
    screen.harness.key_press_modifiers(Modifiers::COMMAND, Key::Enter);
    screen.settle();
    assert!(screen.has(CLOSE) && screen.has(&why));
    // The way out is in the settings, and they need the big window.
    screen.click("Подключить");
    assert!(screen.app().bar.is_none() && screen.app().settings_section == Some(Section::Ai));
    assert_eq!(screen.size(), vec2(1300.0, 750.0));
}

// The end of the call

#[test]
fn the_stop_of_the_bar_ends_the_call_and_gives_the_big_window_back() {
    let mut screen = Screen::with_tools(true, Tools::default());
    // A call of made-up sound, begun the way a user begins it.
    screen.app().recorder = Recorder::start_made_up;
    screen.begin_call();
    screen.act(Action::Show(View::Records));
    on_a_display(&mut screen);
    screen.click(BAR);
    assert!(screen.app().bar.is_some() && screen.size() == CLOSED);
    assert_eq!(screen.harness.query_all_by_label(STOP).count(), 1, "one way to stop");

    // One click, and no question: the call is not being recorded any more.
    let told = screen.commands_after(|screen| screen.harness.get_by_label(STOP).click());
    assert!(matches!(screen.app().call, Some(Call::Stopping(_)) | None), "the files are being closed");
    assert!(screen.app().bar.is_none() && screen.app().live.is_none());
    assert!(told.contains(&ViewportCommand::Decorations(true)), "{told:?}");
    assert!(told.contains(&ViewportCommand::WindowLevel(WindowLevel::Normal)), "{told:?}");
    assert!(told.contains(&ViewportCommand::OuterPosition(BIG.min)), "{told:?}");
    assert_eq!(screen.size(), vec2(1300.0, 750.0));
    screen.wait("the files to be closed", |app| app.call.is_none());
    assert_eq!(screen.app().sessions.len(), 1, "and the call goes on to become text");
    assert_eq!(screen.app().view(), View::Records, "nobody is pulled away from what was open");
}

/// The part of the settings about a shared screen. On a system that keeps a window out when it is asked to: a
/// heading, a row for the bar and a row for the window of Echo, each with its switch at the right end. On one that
/// shows them anyway: the row for the bar, and the note. In every language no name runs into its switch.
#[test]
fn the_settings_have_the_switches_that_do_something_on_this_system_in_every_language() {
    for (language, code, _) in Language::ALL {
        for hiding in [Hiding::Kept, Hiding::NotFromWholeScreen] {
            let what = format!("{code}, {hiding:?}");
            let mut screen = Screen::new(true);
            (screen.app().language, screen.app().hiding) = (language, hiding);
            let t = language.strings();
            screen.act(Action::OpenSettings(Some(Section::General)));
            // The window of the settings: 720 by 560 points, 60 from the top, in the middle.
            let settings = Rect::from_min_size(pos2(290.0, 60.0), vec2(720.0, 560.0));
            let name = |text: &str| screen.harness.get_by_role_and_label(Role::Label, text).rect();
            let switch = |text: &str| screen.harness.get_by_role_and_label(Role::Switch, text).rect();
            let is_on = |text: &str| {
                let switch = screen.harness.get_by_role_and_label(Role::Switch, text);
                switch.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True)
            };
            let (heading, navigation) = (name(&t.screen_sharing), name(&t.navigation));
            assert!(navigation.bottom() < heading.top(), "{what}: under the first card");
            let rows: Vec<(Rect, Rect)> = match hiding {
                Hiding::Kept => [&t.hide_bar, &t.hide_window].map(|row| (name(row), switch(row))).to_vec(),
                Hiding::NotFromWholeScreen => vec![(name(&t.hide_bar), switch(&t.hide_bar))],
            };
            let mut above = heading;
            for (name, switch) in &rows {
                assert!(settings.shrink(15.0).contains_rect(*name) && settings.shrink(15.0).contains_rect(*switch));
                assert!(above.bottom() < name.top(), "{what}: one under the other");
                assert!(name.right() + 8.0 <= switch.left(), "{what}: {name:?} and {switch:?}");
                assert!((name.center().y - switch.center().y).abs() < 1.0, "{what}: one row");
                assert!((switch.right() - rows[0].1.right()).abs() < 0.5, "{what}: the switches end at one line");
                above = *name;
            }
            match hiding {
                // A new computer of this kind: the bar is hidden, the window is not, and nothing has to be explained.
                Hiding::Kept => {
                    assert!(is_on(&t.hide_bar) && !is_on(&t.hide_window), "{what}");
                    assert!(screen.harness.query_by_label(&t.bar_shown_anyway).is_none(), "{what}");
                }
                // A new computer of that kind: nothing is asked of it, the window has no switch, and the note says
                // what the others see.
                Hiding::NotFromWholeScreen => {
                    assert!(!is_on(&t.hide_bar), "{what}");
                    assert!(screen.harness.query_by_label(&t.hide_window).is_none(), "{what}");
                    let note = name(&t.bar_shown_anyway);
                    assert!(settings.shrink(15.0).contains_rect(note) && rows[0].1.bottom() < note.top(), "{what}");
                }
            }
        }
    }
}

// Four languages

/// The words of the bar are few, and each has to fit: the switch on one line, and what is said before the first
/// hint on two.
#[test]
fn the_words_of_the_bar_fit_in_every_language() {
    for (language, code, _) in Language::ALL {
        let mut screen = Screen::new(true);
        screen.app().language = language;
        screen.app().hiding = Hiding::NotFromWholeScreen;
        let t = language.strings();
        a_call_that_has(&mut screen, Vec::new());
        screen.click(&t.on_top);
        screen.click(&t.bar_expand);
        let window = Rect::from_min_size(Pos2::ZERO, screen.size());
        let inner = window.shrink2(vec2(13.0, 0.0));
        // The switch and its words: one row, and the words end before the switch begins.
        let switch = place(&screen, &t.hide_from_sharing);
        let seen = screen.picture();
        let words =
            Rect::from_min_max(pos2(38.0, switch.center().y - 9.0), pos2(switch.left(), switch.center().y + 9.0));
        let ink = |[red, green, blue]: [u8; 3]| red > 0x60 && green > 0x60 && blue > 0x60;
        assert!(seen.dots(words, ink) > 200, "{code}: the words of the switch");
        let last =
            Rect::from_min_max(pos2(switch.left() - 4.0, words.top()), pos2(switch.left() + 4.0, words.bottom()));
        assert_eq!(seen.dots(last, ink), 0, "{code}: they do not reach the switch, and are not cut by it");
        // Before the first hint: it comes by itself, and that takes two quiet lines at most.
        let listening = place(&screen, &t.bar_listening);
        assert!(inner.contains_rect(listening) && listening.height() <= 36.0, "{code}: {listening:?}");
        // Switched off, the words say how to ask. Nothing that is said is cut at the sides, and the bar has grown for
        // all of it.
        screen.app().settings.ai.auto_hints = false;
        screen.settle();
        let window = Rect::from_min_size(Pos2::ZERO, screen.size());
        let inner = window.shrink2(vec2(13.0, 0.0));
        let key = if cfg!(target_os = "macos") { "Ctrl+Option+H" } else { "Ctrl+Alt+H" };
        let said = [t.bar_empty_key.replace("{key}", key), t.bar_shown_anyway.clone()];
        for text in &said {
            let place = place(&screen, text);
            assert!(inner.contains_rect(place), "{code}: {text} at {place:?} in {window:?}");
        }
        assert!(place(&screen, &said[0]).height() <= 36.0, "{code}: two quiet lines before the first hint");
        assert!((window.bottom() - place(&screen, &said[1]).bottom() - 12.0).abs() < 0.5, "{code}");
        // Without the key of the whole system, the words name the button instead. Two lines as well.
        screen.app().keys.taken = vec![hotkey::Key::Hint];
        screen.settle();
        let without = place(&screen, &t.bar_empty);
        screen.app().keys.taken.clear();
        assert!(inner.contains_rect(without) && without.height() <= 36.0, "{code}: {without:?}");
        // The names of the buttons are for the ear and for a pointer that rests on them.
        for name in [&t.not_on_top, &t.hint_now, &t.bar_collapse, &t.stop_call] {
            assert!(screen.has(name), "{code}: {name}");
        }
        // What the pointer is told lies on the bar while it is there, so it is whole and takes one line: a closed
        // bar is no higher than two.
        screen.click(&t.bar_collapse);
        let key = format!("{} ({key})", t.hint_now);
        for (part, told) in [(&t.not_on_top, &t.bar_handle), (&t.hint_now, &key), (&t.stop_call, &t.stop_call)] {
            screen.harness.get_by_label(part).hover();
            screen.harness.run_steps(8);
            let words = screen.harness.get_all_by_label(told).last().expect("the words for the pointer").rect();
            let window = Rect::from_min_size(Pos2::ZERO, CLOSED);
            assert!(window.contains_rect(words) && words.height() < 20.0, "{code}: {told} at {words:?}");
            screen.harness.remove_cursor();
            screen.settle();
        }
    }
}
