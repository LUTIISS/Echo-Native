//! The tour of the window, "Знакомство": seven stops over the real window for somebody who has just put the first
//! steps aside. By clicking through the desk, with the pointer and with the keys.

mod common;

use std::path::Path;

use common::{CHOOSER, Screen, id, is};
use echo::app::{Action, Call, Dialog, MIN_SIZE, Mode, View};
use echo::dictation::Phase;
use echo::hotkey;
use echo::i18n::{Language, Strings, fill};
use echo::settings_window::Section;
use echo::tour::{STOPS, Step};
use echo_capture::Recorder;
use echo_core::settings::{DictationGesture, Navigation, Settings};
use echo_core::tools::Tools;
use egui::accesskit::Role;
use egui::{Key, Modifiers, Pos2, Rect, Vec2, pos2, vec2};
use egui_kittest::kittest::{NodeT as _, Queryable as _};

/// What the tour is called, in the settings and for whoever listens to the screen.
const TOUR: &str = "Знакомство с Echo";
const NEXT: &str = "Дальше";
const BACK: &str = "Назад";
const SKIP: &str = "Пропустить";
const START: &str = "Начать";
/// Where the tour is found again, as the window says it once.
const AGAIN: &str = "Знакомство можно пройти снова: Настройки, «О приложении».";

/// What the seven cards say in Russian on a Mac: the heading, and the words under it.
const SAID: [(&str, &str); 7] = [
    ("Проект", "Начните с проекта. Подключите папку с документами, и Echo будет знать, о чём ваши созвоны."),
    (
        "Эфир",
        "Здесь начинается запись созвона. Echo пишет обе стороны, показывает текст и сам подсказывает, что ответить.",
    ),
    ("Пульт и клавиши", "Во время созвона Echo можно свернуть в пульт поверх других окон."),
    (
        "Записи",
        "Каждый созвон ложится сюда: текст, итоги с задачами, ответы на вопросы и разбор того, как прошёл разговор.",
    ),
    ("Медиа", "Любое аудио или видео становится текстом. Перетащите файл в окно."),
    ("Обзор и Чат", "Обзор показывает, что ещё не сделано. В чате можно спросить о проекте, не открывая записи."),
    (
        "Диктовка",
        "Дважды Option в любой программе, скажите фразу, и текст появится там, где курсор. Включается в этом режиме.",
    ),
];
/// The mode that is open behind the veil at each stop, for a tour that began among the recordings.
const OPEN: [Mode; 7] =
    [Mode::Records, Mode::Live, Mode::Live, Mode::Records, Mode::Media, Mode::Overview, Mode::Dictation];
/// What each stop points at: the project chooser, which is no mode, or the places of modes. The control bar is not
/// in this window.
const POINTS: [&[Option<Mode>]; 7] = [
    &[None],
    &[Some(Mode::Live)],
    &[],
    &[Some(Mode::Records)],
    &[Some(Mode::Media)],
    &[Some(Mode::Overview), Some(Mode::Chat)],
    &[Some(Mode::Dictation)],
];

/// A computer on which Echo is opened for the very first time, with the keys and the gestures of a Mac.
fn new_computer(dark: bool) -> Screen {
    let mut screen = Screen::first_start(dark, common::installed());
    screen.app().dictation_screen.mac = true;
    screen.settle();
    screen
}

/// The window of somebody who has worked with Echo before, with the keys and the gestures of a Mac.
fn in_use(dark: bool, navigation: Navigation) -> Screen {
    let mut screen = Screen::with_navigation(dark, common::installed(), navigation);
    screen.app().dictation_screen.mac = true;
    screen.settle();
    screen
}

/// Asks for the tour where it is offered: in the settings, under "О приложении".
fn show_again(screen: &mut Screen) {
    screen.click("Настройки");
    screen.click("О приложении");
    screen.click("Показать");
}

fn at(screen: &mut Screen) -> Option<usize> {
    screen.app().tour.as_ref().map(|tour| tour.at())
}

fn card(screen: &mut Screen) -> Rect {
    screen.app().tour.as_ref().and_then(|tour| tour.card()).expect("the tour is shown")
}

/// What something on the screen is called, or says: painted words are the value of their place, not its name.
fn words_of(node: &egui_kittest::Node<'_>) -> String {
    let node = node.accesskit_node();
    node.label().or_else(|| node.value()).unwrap_or_default()
}

fn opening(screen: &mut Screen) -> Option<Rect> {
    screen.app().tour.as_ref().and_then(|tour| tour.opening())
}

/// Everything that the card says to whoever listens to the screen, from its top, with the place of each part.
fn parts(screen: &Screen) -> Vec<(String, Rect)> {
    let tour = screen.harness.get_by_role_and_label(Role::Dialog, TOUR);
    let mut parts: Vec<(String, Rect)> =
        tour.query_all_by_role(Role::Label).map(|part| (words_of(&part), part.rect())).collect();
    parts.sort_by(|one, other| one.1.top().total_cmp(&other.1.top()));
    parts
}

fn said(screen: &Screen) -> Vec<String> {
    parts(screen).into_iter().map(|(words, _)| words).collect()
}

/// What can be pressed on the card, from the left, with the place of each: the way out is quiet words, the
/// others are buttons.
fn buttons(screen: &Screen) -> Vec<(String, Rect)> {
    let tour = screen.harness.get_by_role_and_label(Role::Dialog, TOUR);
    let mut buttons: Vec<(String, Rect)> = tour
        .query_all_by_role(Role::Link)
        .chain(tour.query_all_by_role(Role::Button))
        .map(|button| (words_of(&button), button.rect()))
        .collect();
    buttons.sort_by(|one, other| one.1.left().total_cmp(&other.1.left()));
    buttons
}

fn names(buttons: &[(String, Rect)]) -> Vec<&str> {
    buttons.iter().map(|(name, _)| name.as_str()).collect()
}

/// Which button of the card has the focus of the keys.
fn focused(screen: &Screen) -> Option<String> {
    let tour = screen.harness.get_by_role_and_label(Role::Dialog, TOUR);
    let all = tour.query_all_by_role(Role::Link).chain(tour.query_all_by_role(Role::Button));
    all.filter(|button| button.is_focused()).map(|button| words_of(&button)).next()
}

/// Where a mode stands in the rail or in the bar. Its name alone would also find the heading of a card.
fn mode_place(screen: &Screen, name: &str) -> Rect {
    screen.harness.get_by_role_and_label(Role::Tab, name).rect()
}

/// The mode that says it is the open one, to whoever listens to the screen.
fn open_mode(screen: &Screen) -> Vec<String> {
    let tabs = screen.harness.query_all_by_role(Role::Tab);
    let open = tabs.filter(|tab| tab.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True));
    open.map(|tab| tab.accesskit_node().label().unwrap_or_default()).collect()
}

/// A click with the pointer at a point of the window, whatever lies there.
fn click_at(screen: &mut Screen, at: Pos2) {
    screen.harness.hover_at(at);
    for pressed in [true, false] {
        let button = egui::PointerButton::Primary;
        screen.harness.event(egui::Event::PointerButton { pos: at, button, pressed, modifiers: Modifiers::NONE });
    }
    screen.settle();
}

/// Whether one place lies in another, give or take the half point that the rounding of a position can add.
fn holds(outer: Rect, inner: Rect) -> bool {
    outer.expand(0.5).contains_rect(inner)
}

/// Whether two places are the same one, or both are none.
fn is_same_place(one: Option<Rect>, other: Option<Rect>) -> bool {
    match (one, other) {
        (Some(one), Some(other)) => (one.min - other.min).length() < 0.05 && (one.max - other.max).length() < 0.05,
        (None, None) => true,
        _ => false,
    }
}

/// The window without the veil, as it is behind the tour right now: the tour is taken away for one picture.
fn behind_the_veil(screen: &mut Screen) -> common::Picture {
    let tour = screen.app().tour.take();
    screen.settle();
    let plain = screen.picture();
    screen.app().tour = tour;
    screen.settle();
    plain
}

// The tour itself

#[test]
fn somebody_new_is_shown_seven_stops_after_the_first_steps_and_goes_on_and_back_with_the_mouse() {
    let mut screen = new_computer(true);
    assert!(screen.shows("Начало работы") && screen.app().tour.is_none(), "the first steps come first");
    // Nothing shows the window around while they are all that it shows.
    screen.act(Action::Tour(Step::Begin));
    assert!(screen.app().tour.is_none() && !screen.app().settings.tour_seen);
    screen.click("Начать работу");
    assert!(screen.app().settings.setup_done && screen.app().settings.tour_seen);

    // On, stop by stop. Each says what its thing is good for and where it stands in the row, and has the mode
    // that it speaks about open behind the veil.
    for (index, (heading, words)) in SAID.into_iter().enumerate() {
        assert_eq!(at(&mut screen), Some(index), "{heading}");
        let place = format!("{} из 7", index + 1);
        assert_eq!(said(&screen)[..3], [place.as_str(), heading, words], "{heading}");
        assert_eq!(screen.app().mode, OPEN[index], "{heading}");
        assert_eq!(open_mode(&screen), [OPEN[index].name(screen.app().t())], "{heading}");
        // The way on is the last button, and the way back is there from the second stop on.
        let expected: &[&str] = match index {
            0 => &[SKIP, NEXT],
            6 => &[BACK, START],
            _ => &[SKIP, BACK, NEXT],
        };
        assert_eq!(names(&buttons(&screen)), expected, "{heading}");
        if index < 6 {
            screen.click(NEXT);
        }
    }
    // And back again, to the first one.
    for index in (0..6).rev() {
        screen.click(BACK);
        assert_eq!(at(&mut screen), Some(index));
        assert_eq!(said(&screen)[1], SAID[index].0);
        assert_eq!(screen.app().mode, OPEN[index]);
    }
    assert!(!names(&buttons(&screen)).contains(&BACK), "there is nothing before the first stop");

    // To the end. The last button begins the work: the veil is gone, and the window is where a call begins.
    for _ in 0..6 {
        screen.click(NEXT);
    }
    assert_eq!(at(&mut screen), Some(6));
    screen.click(START);
    assert!(screen.app().tour.is_none() && screen.harness.query_by_role_and_label(Role::Dialog, TOUR).is_none());
    assert_eq!(screen.app().view(), View::Live);
    assert!(screen.has("Начать запись"), "the form that begins a call");
    // And the window says where the tour is found again.
    assert!(screen.has(AGAIN));
}

#[test]
fn the_tour_is_walked_with_the_keys_alone() {
    let mut screen = new_computer(true);
    screen.click("Начать работу");
    // The focus stands on the way on, so Enter goes on. So does the right arrow, and the left one goes back.
    assert_eq!(focused(&screen).as_deref(), Some(NEXT));
    screen.press(Key::Enter);
    assert_eq!((at(&mut screen), focused(&screen).as_deref()), (Some(1), Some(NEXT)));
    screen.press(Key::ArrowRight);
    assert_eq!((at(&mut screen), focused(&screen).as_deref()), (Some(2), Some(NEXT)));
    screen.press(Key::ArrowLeft);
    assert_eq!((at(&mut screen), focused(&screen).as_deref()), (Some(1), Some(NEXT)), "the arrows leave the focus");
    screen.press(Key::ArrowLeft);
    screen.press(Key::ArrowLeft);
    assert_eq!(at(&mut screen), Some(0), "there is nothing before the first stop");

    // Tab walks through what the card offers, and Enter presses whatever has the focus.
    screen.press(Key::ArrowRight);
    screen.press(Key::ArrowRight);
    screen.harness.key_press_modifiers(Modifiers::SHIFT, Key::Tab);
    screen.settle();
    assert_eq!(focused(&screen).as_deref(), Some(BACK));
    screen.press(Key::Enter);
    assert_eq!((at(&mut screen), focused(&screen).as_deref()), (Some(1), Some(BACK)));
    // At the first stop that button is gone, and the focus is on the way on again.
    screen.press(Key::Enter);
    assert_eq!((at(&mut screen), focused(&screen).as_deref()), (Some(0), Some(NEXT)));

    // All the way to the last stop, where the right arrow has nowhere to go. Ending the tour takes the button.
    for stop in 1..=6 {
        screen.press(Key::ArrowRight);
        assert_eq!(at(&mut screen), Some(stop));
    }
    screen.press(Key::ArrowRight);
    assert_eq!((at(&mut screen), focused(&screen).as_deref()), (Some(6), Some(START)));
    screen.press(Key::Enter);
    assert!(screen.app().tour.is_none() && screen.app().view() == View::Live);
}

#[test]
fn escape_skips_the_tour_and_takes_somebody_new_to_where_work_begins() {
    let mut screen = new_computer(true);
    screen.click("Начать работу");
    screen.press(Key::ArrowRight);
    screen.press(Key::ArrowRight);
    screen.press(Key::ArrowRight);
    assert_eq!((at(&mut screen), screen.app().mode), (Some(3), Mode::Records));
    screen.press(Key::Escape);
    assert!(screen.app().tour.is_none() && screen.harness.query_by_role_and_label(Role::Dialog, TOUR).is_none());
    assert_eq!(screen.app().view(), View::Live);
    assert!(screen.has(AGAIN), "whoever skips it is told where it is found again");
    // The window is the usual one again: it takes clicks and keys.
    screen.click("Медиа");
    assert_eq!(screen.app().view(), View::Media);
    screen.harness.key_press_modifiers(Modifiers::COMMAND, Key::Num1);
    screen.settle();
    assert_eq!(screen.app().view(), View::Records);

    // So does the quiet way out on the card. Somebody who knows Echo is back where they were, and is told nothing.
    let mut screen = in_use(true, Navigation::Left);
    screen.act(Action::Switch(Mode::Overview));
    show_again(&mut screen);
    screen.click(NEXT);
    assert_eq!((at(&mut screen), screen.app().mode), (Some(1), Mode::Live));
    screen.click(SKIP);
    assert!(screen.app().tour.is_none() && screen.app().view() == View::Overview);
    assert!(!screen.has(AGAIN), "they have just found it");
}

// When it is shown

#[test]
fn the_tour_is_shown_once_and_never_by_itself_to_somebody_who_has_worked_with_echo_before() {
    let read = |home: &Path| Settings::load(&home.join("settings.json"));
    // A new computer: after the first steps, once.
    let home = tempfile::tempdir().unwrap();
    Settings { ui_language: Some("ru".into()), ..Settings::default() }
        .save(&home.path().join("settings.json"))
        .unwrap();
    let mut screen = Screen::start(home.path());
    assert!(screen.shows("Начало работы") && !read(home.path()).tour_seen);
    screen.click("Начать работу");
    assert_eq!(at(&mut screen), Some(0));
    assert!(read(home.path()).tour_seen, "it is written down when it begins: a second start does not begin it again");
    drop(screen);
    // The next start begins with the window, although the tour was never brought to its end.
    let mut screen = Screen::start(home.path());
    assert!(screen.app().tour.is_none() && screen.has("Выберите запись"));
    // The first steps brought back and put aside again are not followed by it either.
    screen.click("Настройки");
    screen.click("О приложении");
    screen.click("Открыть");
    assert!(screen.shows("Начало работы"));
    screen.click("Начать работу");
    assert!(screen.app().tour.is_none() && screen.has("Выберите запись"));
    drop(screen);

    // Somebody who has worked with a version from before the tour: its file says nothing about it.
    let home = tempfile::tempdir().unwrap();
    let earlier = r#"{"uiLanguage": "ru", "dark": true, "setupDone": true}"#;
    std::fs::write(home.path().join("settings.json"), earlier).unwrap();
    let mut screen = Screen::start(home.path());
    assert!(screen.app().tour.is_none() && screen.has("Выберите запись"));
    screen.click("Настройки");
    screen.click("О приложении");
    screen.click("Открыть");
    screen.click("Начать работу");
    assert!(screen.app().tour.is_none() && screen.has("Выберите запись"), "nor after the first steps");
    drop(screen);

    // And somebody who had that version but never put its first steps aside is new.
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("settings.json"), r#"{"uiLanguage": "ru", "dark": true}"#).unwrap();
    let mut screen = Screen::start(home.path());
    screen.click("Начать работу");
    assert_eq!(at(&mut screen), Some(0));
}

#[test]
fn a_question_that_is_asked_when_the_first_steps_are_put_aside_is_answered_before_the_tour_begins() {
    let mut screen = new_computer(true);
    // A question comes up in the very moment in which the first steps are put aside.
    screen.app().act(Action::Ask(Dialog::DeleteFolder(id(901))));
    screen.app().act(Action::FinishSetup);
    screen.settle();
    assert!(screen.app().settings.setup_done && screen.shows("Удалить папку"));
    assert!(screen.app().tour.is_none() && !screen.app().settings.tour_seen, "the question comes first");
    // Answered, it makes way for the tour, which has not been forgotten.
    screen.click("Отмена");
    assert_eq!(at(&mut screen), Some(0));
    assert!(screen.app().settings.tour_seen);
    // Brought to its end, it is not due a second time when the next question is answered.
    screen.press(Key::Escape);
    screen.act(Action::Ask(Dialog::DeleteFolder(id(901))));
    screen.click("Отмена");
    assert!(screen.app().tour.is_none());
}

#[test]
fn the_tour_is_there_again_in_the_settings_and_waits_until_a_call_is_over() {
    let mut screen = in_use(true, Navigation::Left);
    screen.click("Настройки");
    screen.click("О приложении");
    assert!(screen.has(TOUR) && screen.has("Показать"));
    screen.save("tour-settings-dark");
    screen.click("Показать");
    // The settings have made room for it, and it begins at its first stop.
    assert!(screen.app().settings_section.is_none());
    assert_eq!((at(&mut screen), said(&screen)[1].as_str()), (Some(0), "Проект"));
    screen.press(Key::Escape);
    assert!(screen.app().tour.is_none() && !screen.has(AGAIN));

    // While a call is recorded the button is there and says why it does nothing: the tour would lie over the call.
    let (_sender, receiver) = std::sync::mpsc::channel();
    screen.app().call = Some(Call::Starting(receiver));
    screen.click("Настройки");
    screen.click("О приложении");
    screen.click("Показать");
    assert!(screen.app().tour.is_none() && screen.app().settings_section == Some(Section::About));
    assert_eq!(screen.said_of("Показать"), "Недоступно, пока идёт созвон");
    screen.harness.get_by_label("Показать").hover();
    screen.settle();
    assert!(screen.has("Недоступно, пока идёт созвон"), "and a pointer that rests on it is told the same");
    // Nor does it begin by any other way while the call is there.
    screen.act(Action::OpenSettings(None));
    screen.act(Action::Tour(Step::Begin));
    assert!(screen.app().tour.is_none());
}

// What it looks like, and where

/// The place of what a stop points at, as whoever listens to the screen finds it by its name in the language of
/// the window. `None` if the stop points at nothing, or at something that has no room in the window.
fn pointed_at(screen: &Screen, t: &Strings, stop: usize, window: Rect) -> Option<Rect> {
    let mut place: Option<Rect> = None;
    for thing in POINTS[stop] {
        let found = match thing {
            Some(mode) => mode_place(screen, mode.name(t)),
            // A chooser that has no room for its sign and its arrows, 66 points, is nothing to point at.
            None => screen
                .harness
                .query_by_label(&t.choose_project)
                .map(|chooser| chooser.rect())
                .filter(|place| place.width() >= 66.0)?,
        };
        place = Some(place.map_or(found, |place| place.union(found)));
    }
    place.filter(|place| window.contains_rect(*place)).map(|place| place.expand(4.0).intersect(window))
}

#[test]
fn every_stop_has_its_opening_around_its_thing_and_its_card_beside_it_inside_the_window() {
    // The usual window, the smallest one that the system lets it have, and one that is smaller still.
    let windows = [vec2(1300.0, 750.0), MIN_SIZE, vec2(720.0, 480.0)];
    for navigation in [Navigation::Left, Navigation::Top] {
        for is_folded in [false, true] {
            let mut screen = in_use(true, navigation);
            screen.app().sidebar.collapsed = is_folded;
            for size in windows {
                screen.harness.set_size(size);
                screen.settle();
                let window = Rect::from_min_size(Pos2::ZERO, size);
                let what = format!("{navigation:?}, list folded: {is_folded}, {size:?}");
                screen.act(Action::Tour(Step::Begin));
                for stop in 0..STOPS.len() {
                    let what = format!("{what}, stop {}", stop + 1);
                    assert_eq!(at(&mut screen), Some(stop), "{what}");
                    let (card, opening) = (card(&mut screen), opening(&mut screen));
                    // The card is inside the window with air around it, and everything it says and offers is on it.
                    assert!(holds(window.shrink(12.0), card), "{what}: {card:?}");
                    let all = [parts(&screen), buttons(&screen)].concat();
                    assert!(all.len() >= 5, "{what}: {all:?}");
                    for (name, place) in &all {
                        assert!(holds(card.shrink(12.0), *place), "{what}: {name} {place:?} on {card:?}");
                    }
                    // The opening is around the thing, with four points of air, and the card is not on it.
                    let thing = pointed_at(&screen, Language::Russian.strings(), stop, window);
                    assert!(is_same_place(opening, thing), "{what}: {opening:?} around {thing:?}");
                    match opening {
                        Some(opening) => {
                            assert!(!card.intersects(opening), "{what}: {card:?} on {opening:?}");
                            // Beside it: twelve points away on one side.
                            let gaps = [
                                card.left() - opening.right(),
                                opening.left() - card.right(),
                                card.top() - opening.bottom(),
                                opening.top() - card.bottom(),
                            ];
                            assert!(gaps.iter().any(|gap| (gap - 12.0).abs() <= 0.5), "{what}: {gaps:?}");
                        }
                        // Nothing to point at: the card stands in the middle.
                        None => assert!((card.center() - window.center()).length() <= 1.0, "{what}: {card:?}"),
                    }
                    // The smallest windows, to be looked at: the highest card, the last mode of the rail, and the
                    // chooser in the bar.
                    let is_small = size.x < 800.0 && !is_folded;
                    let place = if navigation == Navigation::Left { "rail" } else { "tabs" };
                    if is_small
                        && [(Navigation::Left, 2), (Navigation::Left, 6), (Navigation::Top, 0)]
                            .contains(&(navigation, stop))
                    {
                        screen.save_any(&format!("tour-small-{}-{place}-dark", stop + 1));
                    }
                    if stop + 1 < STOPS.len() {
                        screen.press(Key::ArrowRight);
                    }
                }
                screen.press(Key::Escape);
                assert_eq!(screen.app().sidebar.collapsed, is_folded, "{what}: the list is as it was");
            }
        }
    }
}

#[test]
fn every_stop_has_something_to_point_at_wherever_the_modes_are_and_however_small_the_window_is() {
    for navigation in [Navigation::Left, Navigation::Top] {
        for is_folded in [false, true] {
            for size in [vec2(1300.0, 750.0), MIN_SIZE] {
                let mut screen = in_use(true, navigation);
                screen.app().sidebar.collapsed = is_folded;
                screen.harness.set_size(size);
                screen.settle();
                screen.act(Action::Tour(Step::Begin));
                let what = format!("{navigation:?}, list folded: {is_folded}, {size:?}");
                // The chooser stands at the head of the list while the modes are on the left. A list that was
                // folded away is brought back for it at once: the first picture of the tour has the opening.
                let is_brought = navigation == Navigation::Left && is_folded;
                assert_eq!(screen.app().sidebar.collapsed, is_folded && !is_brought, "{what}");
                for stop in 0..STOPS.len() {
                    let has_opening = opening(&mut screen).is_some();
                    // Only the control bar is not in this window.
                    assert_eq!(has_opening, stop != 2, "{what}, stop {}", stop + 1);
                    screen.press(Key::ArrowRight);
                }
            }
        }
    }
    // The list does not slide in under the veil: in pictures a hundredth of a second apart it is whole from the
    // first one on, so the opening never points at a place where the chooser has not arrived yet.
    let mut open = in_use(true, Navigation::Left);
    let unfolded = open.place_of("Выберите запись");
    let mut screen = in_use(true, Navigation::Left);
    screen.app().sidebar.collapsed = true;
    screen.settle();
    assert!(screen.place_of("Выберите запись").x < unfolded.x - 100.0, "folded away, the list leaves its room");
    let now = screen.harness.ctx.input(|input| input.time);
    screen.app().act(Action::Tour(Step::Begin));
    for picture in 1..=3 {
        screen.harness.input_mut().time = Some(now + 0.01 * f64::from(picture));
        screen.step();
    }
    assert_eq!(screen.place_of("Выберите запись"), unfolded);
    assert!(
        opening(&mut screen).is_some_and(|opening| opening.contains_rect(screen.harness.get_by_label(CHOOSER).rect()))
    );

    // In a window that is narrower than the system lets it be, the bar across the top has no room for the chooser.
    // The stop says what it says, without pointing.
    let mut screen = in_use(true, Navigation::Top);
    screen.harness.set_size(vec2(720.0, 480.0));
    screen.settle();
    screen.act(Action::Tour(Step::Begin));
    assert_eq!((opening(&mut screen), said(&screen)[1].as_str()), (None, "Проект"));
    // And in one that is lower than that, the last mode of the rail is cut by the lower edge. Its stop does not
    // point at half a thing either, and its card stands in the middle.
    let mut screen = in_use(true, Navigation::Left);
    screen.harness.set_size(vec2(720.0, 380.0));
    screen.settle();
    screen.act(Action::Tour(Step::Begin));
    for _ in 0..6 {
        screen.press(Key::ArrowRight);
    }
    assert!(mode_place(&screen, "Диктовка").bottom() > 380.0, "the window cuts it");
    assert_eq!((opening(&mut screen), said(&screen)[1].as_str()), (None, "Диктовка"));
    let (card, window) = (card(&mut screen), Rect::from_min_size(Pos2::ZERO, vec2(720.0, 380.0)));
    assert!(holds(window.shrink(12.0), card) && (card.center() - window.center()).length() <= 1.0, "{card:?}");
}

#[test]
fn the_cards_fit_in_every_language() {
    for (language, code, _) in Language::ALL {
        let t = language.strings();
        for navigation in [Navigation::Left, Navigation::Top] {
            let mut screen = in_use(true, navigation);
            screen.app().language = language;
            screen.harness.set_size(MIN_SIZE);
            screen.settle();
            screen.act(Action::Tour(Step::Begin));
            let tour = |screen: &Screen| screen.harness.query_by_role_and_label(Role::Dialog, &t.tour_title).is_some();
            assert!(tour(&screen), "{code}");
            for stop in 0..STOPS.len() {
                let what = format!("{code} {navigation:?}, stop {}", stop + 1);
                let (card, opening) = (card(&mut screen), opening(&mut screen));
                let window = Rect::from_min_size(Pos2::ZERO, MIN_SIZE);
                assert!(holds(window.shrink(12.0), card), "{what}: {card:?}");
                // The opening is around the thing, whatever it is called and however wide that makes it.
                let thing = pointed_at(&screen, t, stop, window);
                assert!(is_same_place(opening, thing), "{what}: {opening:?} around {thing:?}");
                assert!(opening.is_none_or(|opening| !card.intersects(opening)), "{what}");
                let dialog = screen.harness.get_by_role_and_label(Role::Dialog, &t.tour_title);
                let labels = dialog.query_all_by_role(Role::Label);
                let buttons = dialog.query_all_by_role(Role::Link).chain(dialog.query_all_by_role(Role::Button));
                let places: Vec<(String, Rect)> =
                    labels.chain(buttons).map(|part| (words_of(&part), part.rect())).collect();
                for (index, (name, place)) in places.iter().enumerate() {
                    assert!(holds(card.shrink(12.0), *place), "{what}: {name} {place:?} on {card:?}");
                    // Nothing lies on anything else: no button on the words, no word on a button.
                    for (other, taken) in &places[index + 1..] {
                        assert!(!place.shrink(0.5).intersects(taken.shrink(0.5)), "{what}: {name} on {other}");
                    }
                }
                // The place among the stops is said in the words of the language.
                let n = (stop + 1).to_string();
                assert_eq!(places[0].0, fill(&t.tour_place, &[("n", &n), ("all", "7")]), "{what}");
                // The two cards that say the most, to be looked at in every language.
                if navigation == Navigation::Left && [2, 6].contains(&stop) {
                    screen.save_any(&format!("tour-{}-{code}-dark", stop + 1));
                }
                screen.press(Key::ArrowRight);
            }
            screen.press(Key::Enter);
            assert!(!tour(&screen), "{code}");
        }
    }
}

/// How far two colors are apart for the eye, from 1 to 21, as the rules for readable text count it.
fn contrast(one: [u8; 3], other: [u8; 3]) -> f32 {
    let light = |color: [u8; 3]| {
        let part = |value: u8| {
            let value = f32::from(value) / 255.0;
            if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * part(color[0]) + 0.7152 * part(color[1]) + 0.0722 * part(color[2])
    };
    let (one, other) = (light(one), light(other));
    (one.max(other) + 0.05) / (one.min(other) + 0.05)
}

#[test]
fn the_veil_darkens_the_window_around_a_clear_opening_and_the_card_can_be_read_in_both_themes() {
    // The ground of a card, as every card that lies above the screens has it.
    for (dark, theme, ground) in [(true, "dark", 0x2a2a2a_u32), (false, "light", 0xffffff)] {
        for navigation in [Navigation::Left, Navigation::Top] {
            let mut screen = in_use(dark, navigation);
            screen.act(Action::Show(View::Entry(id(1))));
            screen.act(Action::Tour(Step::Begin));
            let place = if navigation == Navigation::Left { "rail" } else { "tabs" };
            for (stop, name) in
                ["project", "live", "bar", "records", "media", "overview-chat", "dictation"].into_iter().enumerate()
            {
                let what = format!("{theme} {place} {name}");
                assert_eq!(at(&mut screen), Some(stop), "{what}");
                // Two pictures are compared, and the overview counts on a thread of its own.
                screen.wait("the numbers", |app| app.mode != Mode::Overview || app.overview.has_counted());
                let seen = screen.picture_named(&format!("tour-{}-{name}-{place}-{theme}", stop + 1));
                let plain = behind_the_veil(&mut screen);
                let (card, opening) = (card(&mut screen), opening(&mut screen));
                // In the opening the window is as it is without the tour, dot for dot. Its corners are round, so
                // the place that is compared keeps away from them.
                if let Some(opening) = opening {
                    assert!(seen.is_same(&plain, opening.shrink(5.0)), "{what}: something is painted in the opening");
                    // And right at its edge on every side: the veil begins where the opening ends.
                    let (across, down) = (opening.shrink2(vec2(14.0, 1.0)), opening.shrink2(vec2(1.0, 14.0)));
                    assert!(seen.is_same(&plain, across) && seen.is_same(&plain, down), "{what}: the veil reaches in");
                    // Its corners are round: their tips are under the veil.
                    let tip = Vec2::splat(2.0);
                    for corner in [opening.min, opening.right_top() - vec2(2.0, 0.0), opening.max - tip] {
                        let tip = Rect::from_min_size(corner, tip);
                        assert!(!seen.is_same(&plain, tip), "{what}: the opening has a square corner at {tip:?}");
                    }
                }
                // Everywhere else it is darker: no dot is lighter than without the veil, and the picture as a
                // whole has changed. Looked at in a corner where neither the card nor the opening is.
                let corner = Rect::from_min_size(pos2(1100.0, 600.0), Vec2::splat(120.0));
                assert!(!card.intersects(corner) && opening.is_none_or(|opening| !opening.intersects(corner)));
                assert!(!seen.is_same(&plain, corner), "{what}: no veil in {corner:?}");
                let (veiled, bare) = (seen.light(corner), plain.light(corner));
                assert!(veiled < bare * 0.6, "{what}: the veil is too thin: {veiled} of {bare}");
                // It is one veil: around the opening it leaves as much light as far away from it. Where two of its
                // pieces lay on each other, it would leave half of that. Looked at in eight places, beside the
                // opening and off its corners, as far as they are in the window and clear of the card's shadow.
                if let Some(opening) = opening {
                    let window = Rect::from_min_size(Pos2::ZERO, vec2(1300.0, 750.0));
                    let (near, far, half) = (10.0, 20.0, 5.0);
                    let middle = opening.center();
                    let across = [(opening.left() - far, opening.left() - near), (middle.x - half, middle.x + half)];
                    let across = [across[0], across[1], (opening.right() + near, opening.right() + far)];
                    let down = [(opening.top() - far, opening.top() - near), (middle.y - half, middle.y + half)];
                    let down = [down[0], down[1], (opening.bottom() + near, opening.bottom() + far)];
                    let mut looked_at = 0;
                    for (column, x) in across.into_iter().enumerate() {
                        for (row, y) in down.into_iter().enumerate() {
                            let place = Rect::from_min_max(pos2(x.0, y.0), pos2(x.1, y.1));
                            let is_shadowed = place.intersects(card.expand2(vec2(8.0, 12.0)));
                            if (column, row) == (1, 1) || !window.contains_rect(place) || is_shadowed {
                                continue;
                            }
                            looked_at += 1;
                            let (here, without) = (seen.light(place), plain.light(place));
                            let expected = without * veiled / bare;
                            // Dark dots are rounded to whole steps of light, which costs a few parts in a hundred.
                            let close = 1.0 + 0.05 * without;
                            assert!((here - expected).abs() < close, "{what}: {here} at {place:?}, not {expected}");
                        }
                    }
                    assert!(looked_at >= 2, "{what}: only {looked_at} places around {opening:?} can be looked at");
                }

                // The card is on the ground of a card, and its words can be read on it: the heading as well as
                // the largest text of the window, the quiet words as well as any quiet words.
                let parts = parts(&screen);
                let (heading, words) = (parts[1].1, parts[2].1);
                let is_ground = is(ground);
                let ground_color = [(ground >> 16) as u8, (ground >> 8) as u8, ground as u8];
                assert!(seen.dots(card.shrink(14.0), &is_ground) > 20_000, "{what}: the ground of the card");
                let read = |place: Rect, least: f32| seen.dots(place, |dot| contrast(dot, ground_color) >= least);
                assert!(read(heading, 12.0) > 40, "{what}: the heading has {}", read(heading, 12.0));
                assert!(read(words, 4.5) > 200, "{what}: the words have {}", read(words, 4.5));
                // The card about the control bar shows it: the red sign of recording and the red button that stops
                // the call are nowhere else on a card.
                let (sign, stop_button) = (seen.dots(card, is(0xef4444)), seen.dots(card, is(0xcc0000)));
                assert_eq!((sign > 100, stop_button > 2_000), (stop == 2, stop == 2), "{what}: {sign} {stop_button}");
                screen.press(Key::ArrowRight);
            }
            screen.press(Key::Escape);
        }
    }
}

#[test]
fn the_opening_is_on_its_way_for_a_fifth_of_a_second_and_nothing_waits_for_it() {
    let mut screen = in_use(true, Navigation::Left);
    screen.act(Action::Tour(Step::Begin));
    screen.press(Key::ArrowRight);
    let painted = |screen: &mut Screen| screen.app().tour.as_ref().and_then(|tour| tour.painted());
    let from = opening(&mut screen).unwrap();
    assert_eq!(painted(&mut screen), Some(from), "at rest the opening is where it belongs");
    // From here on the test says what time it is.
    let now = screen.harness.ctx.input(|input| input.time);
    let at_time = |screen: &mut Screen, seconds: f64| {
        screen.harness.input_mut().time = Some(now + seconds);
        screen.step();
    };
    // On to the control bar, which is not in this window, and at once on to the recordings.
    screen.harness.key_press(Key::ArrowRight);
    at_time(&mut screen, 0.01);
    screen.harness.key_press(Key::ArrowRight);
    at_time(&mut screen, 0.02);
    at_time(&mut screen, 0.03);
    // Two presses have gone two stops on, in pictures a hundredth of a second apart: nothing waited.
    assert_eq!(at(&mut screen), Some(3));
    let to = opening(&mut screen).unwrap();
    assert!(is_same_place(Some(to), Some(mode_place(&screen, "Записи").expand(4.0))), "{to:?}");
    // The card is where it belongs from the first picture on, with everything in it.
    let card_at_once = card(&mut screen);
    assert_eq!(said(&screen)[1], "Записи");
    assert!(holds(card_at_once, buttons(&screen)[2].1));
    // The opening is still near where it was, and half a tenth of a second later somewhere between.
    let begun = painted(&mut screen).unwrap();
    assert!((begun.center() - from.center()).length() < 20.0, "{begun:?} has left {from:?} in no time");
    at_time(&mut screen, 0.13);
    let between = painted(&mut screen).unwrap();
    assert!(between.center().y < from.center().y && between.center().y > to.center().y, "{between:?}");
    // After a fifth of a second it has arrived, and stays.
    at_time(&mut screen, 0.24);
    assert_eq!(painted(&mut screen), Some(to));
    at_time(&mut screen, 0.5);
    assert_eq!((painted(&mut screen), card(&mut screen)), (Some(to), card_at_once));
}

// What the stops say besides their words

#[test]
fn the_stop_about_the_control_bar_names_the_keys_as_this_system_calls_them_and_only_those_that_work() {
    let mut screen = in_use(true, Navigation::Left);
    screen.act(Action::Tour(Step::Begin));
    screen.press(Key::ArrowRight);
    screen.press(Key::ArrowRight);
    let key = |key: hotkey::Key, does: &str| format!("{does}: {}", key.name());
    let all = [
        key(hotkey::Key::Record, "Запись"),
        key(hotkey::Key::Hint, "Подсказка"),
        key(hotkey::Key::Microphone, "Микрофон"),
        key(hotkey::Key::Bar, "Пульт"),
    ];
    assert_eq!(said(&screen)[3], "Клавиши работают из любой программы.");
    assert_eq!(said(&screen)[4..], all);
    assert!(all[0].ends_with(if cfg!(target_os = "macos") { "Ctrl+Option+R" } else { "Ctrl+Alt+R" }), "{all:?}");
    screen.save("tour-bar-keys-dark");

    // A key that another program holds does nothing in Echo, so the card does not promise it.
    screen.app().keys.taken.push(hotkey::Key::Hint);
    screen.settle();
    assert_eq!(said(&screen)[4..], [all[0].clone(), all[2].clone(), all[3].clone()]);
    // With the keys switched off the card says where they are switched on, and names none.
    screen.app().settings.global_keys = false;
    screen.settle();
    assert_eq!(said(&screen)[3..], ["Клавиши для любой программы включаются в настройках: «Клавиши»."]);
    let card = card(&mut screen);
    assert!(parts(&screen).iter().chain(&buttons(&screen)).all(|(_, place)| holds(card.shrink(12.0), *place)));
    screen.save("tour-bar-no-keys-dark");
}

#[test]
fn the_stop_about_dictation_names_the_gesture_that_the_settings_have_chosen() {
    let mut screen = in_use(true, Navigation::Left);
    screen.act(Action::Tour(Step::Begin));
    for _ in 0..6 {
        screen.press(Key::ArrowRight);
    }
    assert_eq!(said(&screen)[2], SAID[6].1);
    // A key that is held is spoken about as a key that is held.
    screen.app().settings.dictation.gesture = Some(DictationGesture::HoldRightOption);
    screen.settle();
    let held = "Удерживайте правый Option в любой программе и говорите: текст появится там, где курсор. \
                Включается в этом режиме.";
    assert_eq!(said(&screen)[2], held);
    // Windows has other keys, and the card names those.
    screen.app().dictation_screen.mac = false;
    screen.settle();
    assert!(said(&screen)[2].starts_with("Дважды Ctrl в любой программе"), "{:?}", said(&screen));
    screen.app().settings.dictation.gesture = Some(DictationGesture::HoldRightControl);
    screen.settle();
    assert!(said(&screen)[2].starts_with("Удерживайте правый Ctrl в любой программе"), "{:?}", said(&screen));
}

#[test]
fn whoever_listens_to_the_screen_is_told_the_stop_and_the_focus_stands_on_the_way_on() {
    let mut screen = new_computer(true);
    screen.click("Начать работу");
    screen.click(NEXT);
    // The tour is a window above the others, with a name, and it says its place, its heading and its words.
    assert_eq!(said(&screen), ["2 из 7", SAID[1].0, SAID[1].1]);
    // The button that has the focus says the whole stop after its own name.
    assert_eq!(focused(&screen).as_deref(), Some(NEXT));
    let tour = screen.harness.get_by_role_and_label(Role::Dialog, TOUR);
    let next = tour.get_by_role_and_label(Role::Button, NEXT);
    let whole = format!("{}. {} 2 из 7", SAID[1].0, SAID[1].1);
    assert_eq!(next.accesskit_node().description().as_deref(), Some(whole.as_str()));
    // The quiet way out says where the tour is found again.
    let skip = tour.get_by_role_and_label(Role::Link, SKIP);
    assert_eq!(skip.accesskit_node().description().as_deref(), Some(AGAIN));
    // A click beside the card takes the focus nowhere else, and does not end the tour.
    let card = card(&mut screen);
    click_at(&mut screen, card.right_bottom() + vec2(60.0, 60.0));
    assert_eq!((at(&mut screen), focused(&screen).as_deref()), (Some(1), Some(NEXT)));
}

// What is behind it

#[test]
fn nothing_behind_the_veil_takes_a_click_or_a_key() {
    let mut screen = in_use(true, Navigation::Left);
    screen.act(Action::Show(View::Entry(id(1))));
    show_again(&mut screen);
    assert_eq!((at(&mut screen), screen.app().view()), (Some(0), View::Entry(id(1))));
    let card = card(&mut screen);
    let opening = opening(&mut screen).unwrap();

    // The pointer: a mode, a recording of the list, the settings, the button that folds the list away, and the
    // chooser itself, which lies in the opening. None of them is under the card.
    let chooser = screen.harness.get_by_label(CHOOSER).rect();
    assert!(opening.contains_rect(chooser));
    let places = [
        mode_place(&screen, "Медиа"),
        screen.harness.get_by_label("Планёрка.wav").rect(),
        screen.harness.get_by_label("Настройки").rect(),
        screen.harness.get_by_label("Скрыть панель").rect(),
        chooser,
    ];
    for place in places {
        assert!(!card.intersects(place), "{place:?} is under the card {card:?}");
        click_at(&mut screen, place.center());
        // Nor a second button, which would open a menu.
        screen.harness.hover_at(place.center());
        for pressed in [true, false] {
            let (pos, button) = (place.center(), egui::PointerButton::Secondary);
            screen.harness.event(egui::Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE });
        }
        screen.settle();
        assert_eq!((at(&mut screen), screen.app().view()), (Some(0), View::Entry(id(1))), "{place:?}");
        assert!(screen.app().settings_section.is_none() && !screen.app().sidebar.collapsed, "{place:?}");
        assert!(!egui::Popup::is_any_open(&screen.harness.ctx), "{place:?}: a menu has opened");
    }
    // Nothing behind the veil says that the pointer is on it either. Looked at beside the pointer, which is
    // drawn into the picture: a row that is lit is lit from edge to edge.
    let (row, pointer) = (places[1], places[1].right_center() - vec2(40.0, 0.0));
    let beside = row.with_max_x(row.left() + 80.0);
    let rest = screen.picture();
    screen.harness.hover_at(pointer);
    screen.settle();
    assert!(screen.picture().is_same(&rest, beside), "the recording is lit under the pointer");

    // The keys: the ones that open a mode, fold the list away and look for words in the recording, and letters.
    for (modifiers, key) in [
        (Modifiers::COMMAND, Key::Num3),
        (Modifiers::COMMAND, Key::Backslash),
        (Modifiers::COMMAND, Key::F),
        (Modifiers::NONE, Key::ArrowDown),
    ] {
        screen.harness.key_press_modifiers(modifiers, key);
        screen.settle();
        assert_eq!((at(&mut screen), screen.app().view()), (Some(0), View::Entry(id(1))), "{key:?}");
        assert!(!screen.app().sidebar.collapsed, "{key:?}");
        assert_eq!(focused(&screen).as_deref(), Some(NEXT), "{key:?}");
    }
    screen.type_text("план");
    assert!(!screen.app().sidebar.search.contains("план") && screen.has("Планёрка.wav"));
    assert_eq!(focused(&screen).as_deref(), Some(NEXT));
    // The arrows belong to the tour, also while a recording that they would wind is open behind it.
    screen.press(Key::ArrowRight);
    screen.press(Key::ArrowRight);
    screen.press(Key::ArrowRight);
    assert_eq!((at(&mut screen), screen.app().view()), (Some(3), View::Entry(id(1))));

    // Without the veil the same row does say so, and the same click opens the recording: the look would have told.
    screen.press(Key::Escape);
    screen.harness.remove_cursor();
    screen.settle();
    let rest = screen.picture();
    screen.harness.hover_at(pointer);
    screen.settle();
    assert!(!screen.picture().is_same(&rest, beside), "a row under the pointer is lit when nothing lies over it");
    click_at(&mut screen, row.center());
    assert_eq!(screen.app().view(), View::Entry(id(6)));
}

#[test]
fn what_was_open_before_the_tour_is_open_again_after_it() {
    for navigation in [Navigation::Left, Navigation::Top] {
        let mut screen = in_use(true, navigation);
        // A recording at its summary, the list folded away, and the overview in front of it.
        screen.act(Action::Show(View::Entry(id(1))));
        screen.click("Итоги");
        screen.act(Action::Switch(Mode::Overview));
        screen.app().sidebar.collapsed = true;
        screen.settle();
        let tab = screen.app().tab;
        show_again(&mut screen);
        // The mode in which it began stays open behind the first stop.
        assert_eq!((at(&mut screen), screen.app().view()), (Some(0), View::Overview), "{navigation:?}");
        // All the way through: the recording is open behind the stop that speaks about the recordings.
        for _ in 0..3 {
            screen.click(NEXT);
        }
        assert_eq!(screen.app().view(), View::Entry(id(1)), "{navigation:?}");
        // A tour that is shown is not begun a second time: it would take this stop for what was open before.
        screen.act(Action::Tour(Step::Begin));
        assert_eq!(at(&mut screen), Some(3), "{navigation:?}");
        for _ in 0..3 {
            screen.click(NEXT);
        }
        screen.click(START);
        assert_eq!(screen.app().view(), View::Overview, "{navigation:?}");
        assert!(screen.app().sidebar.collapsed, "{navigation:?}: the list is folded away again");
        assert!(!screen.has(AGAIN));
        screen.act(Action::Switch(Mode::Records));
        assert_eq!((screen.app().view(), screen.app().tab), (View::Entry(id(1)), tab), "{navigation:?}");
        assert!(screen.has("Итоги"), "{navigation:?}");

        // Skipped in the middle, it leaves the same behind.
        screen.act(Action::Switch(Mode::Chat));
        show_again(&mut screen);
        screen.click(NEXT);
        screen.click(NEXT);
        screen.click(SKIP);
        assert_eq!((screen.app().view(), screen.app().sidebar.collapsed), (View::Chat, true), "{navigation:?}");
    }
}

// What ends it

#[test]
fn a_call_that_begins_ends_the_tour() {
    let mut screen = new_computer(true);
    screen.app().recorder = Recorder::start_made_up;
    screen.app().settings.live_text = false;
    screen.click("Начать работу");
    screen.press(Key::ArrowRight);
    screen.press(Key::ArrowRight);
    screen.press(Key::ArrowRight);
    assert_eq!(at(&mut screen), Some(3));
    // The key for the recording works from any program, and so it does here.
    screen.app().keys.press(hotkey::Key::Record);
    screen.wait("the call", |app| matches!(app.call, Some(Call::Running(..))) && app.bar.is_some());
    assert!(screen.app().tour.is_none(), "the tour does not lie over a call");
    assert!(screen.has("Остановить запись") && screen.size() == vec2(324.0, 48.0), "the call has its bar");
    assert_eq!(screen.app().mode, Mode::Live, "and its screen behind the bar");
    screen.app().keys.press(hotkey::Key::Record);
    screen.wait("the files are closed", |app| app.call.is_none());
    // The window is the usual one again and shows what becomes of the call. Nothing of the tour is left.
    assert!(screen.size() == vec2(1300.0, 750.0) && matches!(screen.app().view(), View::Session(_)));
    assert!(screen.harness.query_by_role_and_label(Role::Dialog, TOUR).is_none());
    screen.click("Записи");
    assert_eq!(screen.app().view(), View::Records);

    // A tour that was asked for among other things gives way in the same manner: the call has its screen, and
    // not the one that was open before the tour.
    let mut screen = in_use(true, Navigation::Left);
    screen.app().recorder = Recorder::start_made_up;
    screen.app().settings.live_text = false;
    screen.act(Action::Switch(Mode::Overview));
    screen.app().sidebar.collapsed = true;
    show_again(&mut screen);
    assert!(!screen.app().sidebar.collapsed, "the list is there for the chooser at its head");
    screen.app().keys.press(hotkey::Key::Record);
    screen.wait("the call", |app| matches!(app.call, Some(Call::Running(..))) && app.bar.is_some());
    assert!(screen.app().tour.is_none() && screen.app().mode == Mode::Live);
    assert!(screen.app().sidebar.collapsed, "the list is folded away again");
    screen.app().keys.press(hotkey::Key::Record);
    screen.wait("the files are closed", |app| app.call.is_none());
    assert!(!screen.has(AGAIN), "nobody is told what they have found themselves");
}

#[test]
fn whatever_needs_an_answer_ends_the_tour_and_a_dropped_file_is_taken() {
    // A question, the settings, and the window of a project. The tour has made way, and what was open before it
    // is open behind them.
    type Opens = fn(&mut Screen);
    type IsThere = fn(&mut Screen) -> bool;
    let questions: [(&str, Opens, IsThere); 3] = [
        (
            "a question",
            |screen| screen.act(Action::Ask(Dialog::DeleteFolder(id(901)))),
            |screen| screen.shows("Удалить папку"),
        ),
        (
            "the settings",
            |screen| screen.act(Action::OpenSettings(Some(Section::General))),
            |screen| screen.app().settings_section == Some(Section::General),
        ),
        (
            "a project",
            |screen| screen.act(Action::OpenProject(id(901))),
            |screen| screen.app().project_window.is_some(),
        ),
    ];
    for (what, open, is_there) in questions {
        let mut screen = in_use(true, Navigation::Left);
        screen.act(Action::Switch(Mode::Media));
        show_again(&mut screen);
        screen.click(NEXT);
        assert_eq!((at(&mut screen), screen.app().mode), (Some(1), Mode::Live), "{what}");
        open(&mut screen);
        assert!(screen.app().tour.is_none(), "{what}");
        assert!(screen.harness.query_by_role_and_label(Role::Dialog, TOUR).is_none(), "{what}");
        assert!(is_there(&mut screen), "{what}");
        assert_eq!(screen.app().view(), View::Media, "{what}");
    }

    // Closing the window while a file is in work asks first, and that question comes before the tour as well.
    let mut screen = in_use(true, Navigation::Left);
    screen.app().add_session_for_test("Лекция.mp4", echo_core::queue::Source::File("Лекция.mp4".into()));
    show_again(&mut screen);
    assert_eq!(at(&mut screen), Some(0));
    screen.close();
    assert!(screen.app().tour.is_none() && screen.shows("Транскрипция в процессе"));

    // A file that is dropped on the window is taken, as the stop about files says. The tour ends for it.
    let folder = tempfile::tempdir().unwrap();
    let film = folder.path().join("Лекция.mp4");
    std::fs::write(&film, "a film").unwrap();
    let mut screen = in_use(true, Navigation::Left);
    show_again(&mut screen);
    for _ in 0..4 {
        screen.click(NEXT);
    }
    assert_eq!((at(&mut screen), said(&screen)[1].as_str()), (Some(4), "Медиа"));
    screen.drop_files(&[film]);
    assert!(screen.app().tour.is_none());
    assert_eq!(screen.app().sessions.len(), 1, "the file is in work");
    assert!(matches!(screen.app().view(), View::Session(_)));
}

/// Gives the window a dictation that can listen: the stand-in plays the speech model, and the sound is made up.
fn can_dictate(screen: &mut Screen, home: &Path) {
    let program = echo_stand_in::place(home, "whisper-live");
    let model = home.join("ggml-model.bin");
    std::fs::write(&model, "a model").unwrap();
    std::fs::write(home.join("whisper-live-says"), "Привет, это диктовка.\n").unwrap();
    let app = screen.app();
    app.tools = Tools { live: Some(program), vad: Some(model.clone()), model: Some(model), ..common::installed() };
    app.settings.dictation.enabled = true;
    screen.act(Action::SaveSettings);
}

#[test]
fn a_dictation_that_is_tried_during_the_tour_is_thrown_away_by_escape_before_the_tour_is() {
    let home = tempfile::tempdir().unwrap();
    let mut screen = in_use(true, Navigation::Left);
    can_dictate(&mut screen, home.path());
    screen.act(Action::Tour(Step::Begin));
    for _ in 0..6 {
        screen.press(Key::ArrowRight);
    }
    // The last stop says how to dictate, and whoever tries it right there is heard: its key works as in any
    // program.
    screen.app().keys.press(hotkey::Key::Dictation);
    screen.wait("the microphone", |app| app.dictation.state().phase == Phase::Listening);
    assert_eq!(at(&mut screen), Some(6));
    // Escape throws the dictation away, and the tour stays.
    screen.press(Key::Escape);
    screen.wait("the microphone is closed", |app| app.dictation.state().phase == Phase::Idle);
    assert_eq!(at(&mut screen), Some(6));
    // The next one is for the tour.
    screen.press(Key::Escape);
    assert!(screen.app().tour.is_none());
}
