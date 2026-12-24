//! The frame of the window: its three modes, the rail or the bar in which they are chosen, the project chooser, the
//! list that can be put away, and the strip of a call that goes on while another mode is open.

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::{ANSWER, CHOOSER, Screen, call_text, connected, id, is, projects, sum_up, talking, tell_the_model};
use echo::app::{Action, Call, MIN_SIZE, Mode, View};
use echo::i18n::{Language, Strings, fill};
use echo::talk::{self, Earlier, Hint, Talk};
use echo_capture::Recorder;
use echo_core::documents::Project;
use echo_core::live::Text;
use echo_core::model::Folder;
use echo_core::queue::{Event, Source};
use echo_core::settings::{Navigation, Settings};
use echo_core::tools::Tools;
use egui::{Key, Modifiers, Rect, ViewportCommand, WindowLevel};
use egui_kittest::kittest::{NodeT as _, Queryable as _};

const DROP: &str = "Перетащите файлы или нажмите для выбора";
const BOTH: [Navigation; 2] = [Navigation::Left, Navigation::Top];

fn place(screen: &Screen, label: &str) -> Rect {
    screen.harness.get_by_label(label).rect()
}

/// Which mode says that it is the open one, to whoever listens to the screen.
fn open_mode(screen: &Screen) -> Vec<String> {
    let tabs = screen.harness.query_all_by_role(egui::accesskit::Role::Tab);
    let open = tabs.filter(|tab| tab.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True));
    open.map(|tab| tab.accesskit_node().label().unwrap_or_default()).collect()
}

fn key(screen: &mut Screen, key: Key) {
    screen.harness.key_press_modifiers(Modifiers::COMMAND, key);
    screen.settle();
}

/// The fields in which something can be typed.
fn fields(screen: &Screen) -> Vec<Rect> {
    screen.harness.query_all_by_role(egui::accesskit::Role::TextInput).map(|field| field.rect()).collect()
}

/// Whether a field is the search of the open chooser: the one right above its first row, `all`, and nearly as wide.
/// The search of the list may lie under the open chooser, and it is narrower.
fn is_search_of_the_chooser(field: Rect, all: Rect) -> bool {
    let is_above = field.bottom() <= all.top() && field.top() >= all.top() - 60.0;
    is_above && all.x_range().contains(field.center().x) && field.width() > all.width() * 0.75
}

/// The search of the list of recordings: the field that is not the one of the open chooser.
fn search_of_the_list(screen: &Screen) -> Rect {
    let all = screen.harness.query_by_label("Все записи").map(|row| row.rect());
    let fields =
        fields(screen).into_iter().filter(|field| all.is_none_or(|all| !is_search_of_the_chooser(*field, all)));
    fields.min_by(|one, other| one.left().total_cmp(&other.left())).expect("the list has a search")
}

/// Puts the cursor into the search of the open chooser.
fn focus_search_of_the_chooser(screen: &mut Screen) {
    let all = place(screen, "Все записи");
    {
        let mut fields = screen.harness.get_all_by_role(egui::accesskit::Role::TextInput);
        fields.find(|field| is_search_of_the_chooser(field.rect(), all)).expect("the chooser has a search").focus();
    }
    screen.settle();
}

// The modes

#[test]
fn the_three_modes_are_opened_by_a_click_and_each_shows_its_own_screen() {
    for navigation in BOTH {
        let mut screen = Screen::with_navigation(true, common::installed(), navigation);
        assert_eq!((screen.app().view(), open_mode(&screen)), (View::Records, vec!["Записи".to_owned()]));
        assert!(screen.has("Выберите запись"), "nothing is open yet, and the window says what to do");
        assert!(screen.shows("Аудио или видео можно перетащить в любое место окна"));
        assert!(!screen.has("Новая транскрипция") && !screen.has("Записать созвон"), "the old buttons are gone");

        screen.click("Эфир");
        assert_eq!((screen.app().view(), open_mode(&screen)), (View::Live, vec!["Эфир".to_owned()]));
        // The form of a call: the sound of the others, the microphone, the project, the switch for live text, the
        // button that begins, and the reminder to tell the others.
        for part in ["Весь звук компьютера", "Как в системе", "Без проекта", "Живой текст и подсказки"]
        {
            assert!(screen.has(part), "{navigation:?}: the form of a call has {part}");
        }
        assert!(screen.has("Начать запись") && screen.has("Предупредите собеседников, что ведёте запись."));
        assert!(!screen.has("Выберите запись"));

        screen.click("Медиа");
        assert_eq!((screen.app().view(), open_mode(&screen)), (View::Media, vec!["Медиа".to_owned()]));
        assert!(screen.has(DROP) && screen.has("Выбрать файл") && !screen.has("Начать запись"));

        screen.click("Записи");
        assert_eq!(screen.app().view(), View::Records);
        // The list of recordings is there in every mode, and a recording that is clicked opens among the recordings.
        for mode in ["Эфир", "Медиа"] {
            screen.click(mode);
            assert!(screen.has("Голосовая заметка.m4a"), "{navigation:?}: the list stays in {mode}");
            screen.click("Голосовая заметка.m4a");
            assert_eq!((screen.app().view(), open_mode(&screen)), (View::Entry(id(3)), vec!["Записи".to_owned()]));
        }
    }
}

/// An empty library has nothing to choose from, and says so in the place of "choose a recording".
#[test]
fn a_library_without_recordings_says_so_and_says_where_the_first_one_comes_from() {
    let mut screen = Screen::new(true);
    let library = screen.app().library.clone();
    for entry in 1..=7 {
        library.delete(&id(entry)).unwrap();
    }
    screen.act(Action::OpenLibrary);
    assert!(!screen.has("Выберите запись"));
    assert_eq!(screen.harness.query_all_by_label("Пока нет транскрипций").count(), 1, "said once, where the screen is");
    assert!(screen.shows("Аудио или видео можно перетащить в любое место окна"));
    assert_eq!(screen.said_of(CHOOSER), "Все записи, записей пока нет");
}

#[test]
fn the_modes_are_opened_by_their_keys_and_each_keeps_what_was_open_in_it() {
    for navigation in BOTH {
        let mut screen = Screen::with_navigation(true, common::installed(), navigation);
        for (number, view) in [(Key::Num2, View::Live), (Key::Num3, View::Media), (Key::Num1, View::Records)] {
            key(&mut screen, number);
            assert_eq!(screen.app().view(), view, "{navigation:?}: {number:?}");
        }
        // The same key once more changes nothing, and a digit alone is a digit.
        key(&mut screen, Key::Num1);
        screen.press(Key::Num2);
        screen.harness.key_press_modifiers(Modifiers::SHIFT, Key::Num3);
        screen.settle();
        assert_eq!(screen.app().view(), View::Records);

        // A recording stays open in "Записи" while the other modes are looked at.
        screen.click("Созвон по редизайну.m4a");
        key(&mut screen, Key::Num3);
        assert!(screen.has(DROP) && !screen.has("Итоги"));
        key(&mut screen, Key::Num2);
        key(&mut screen, Key::Num1);
        assert_eq!(screen.app().view(), View::Entry(id(1)));
        assert!(screen.has("Итоги"));
        // And so does the file whose progress was being watched in "Медиа".
        let file = screen.app().add_session_for_test("Вебинар.mp4", Source::File("Вебинар.mp4".into()));
        screen.app().on_event(&file, Event::Started);
        screen.act(Action::Show(View::Session(file.clone())));
        key(&mut screen, Key::Num1);
        assert_eq!(screen.app().view(), View::Entry(id(1)));
        key(&mut screen, Key::Num3);
        assert_eq!(screen.app().view(), View::Session(file.clone()));

        // The keys work while the cursor is in a field, and they are not typed into it.
        screen.harness.get_all_by_role(egui::accesskit::Role::TextInput).next().unwrap().focus();
        screen.settle();
        key(&mut screen, Key::Num2);
        assert_eq!(screen.app().view(), View::Live);
        assert_eq!(screen.app().sidebar.search, "");

        // A window above the screens keeps them: nothing changes behind the settings or behind a question.
        screen.click("Настройки");
        key(&mut screen, Key::Num1);
        assert_eq!(screen.app().view(), View::Live, "{navigation:?}: behind the settings");
        screen.act(Action::OpenSettings(None));
        screen.right_click("Голосовая заметка.m4a");
        screen.click("Удалить");
        key(&mut screen, Key::Num3);
        assert_eq!(screen.app().view(), View::Live, "{navigation:?}: behind a question");
        screen.click_last("Отмена");
        key(&mut screen, Key::Num3);
        assert_eq!(screen.app().view(), View::Session(file), "{navigation:?}: and work again once it is gone");
    }
}

/// The keys that were there before the modes: the list, the search in a recording, and a hint during a call.
#[test]
fn the_keys_that_were_there_before_go_on_working_in_the_frame() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    key(&mut screen, Key::Backslash);
    assert!(screen.app().sidebar.collapsed);
    key(&mut screen, Key::Backslash);
    assert!(!screen.app().sidebar.collapsed);

    screen.click("Созвон по редизайну.m4a");
    key(&mut screen, Key::F);
    screen.type_text("перв");
    assert!(screen.has("1 из 4"));
    screen.press(Key::Escape);
    screen.press(Key::Escape);

    // During a call, the key for a hint. The stand-in for Claude Code answers it.
    screen.app().live = Some(talking(754));
    screen.app().talk = Some(Talk::for_test(Text { is_ready: true, ..Text::default() }, Vec::new(), None));
    screen.act(Action::SaveSettings);
    screen.click("Эфир");
    key(&mut screen, Key::Enter);
    screen.wait("the hint", |app| {
        let talk = app.talk.as_mut().unwrap();
        talk.update(Duration::from_secs(760), true, true);
        talk.hints.iter().any(|hint| hint.state == talk::State::Done && hint.answer == ANSWER)
    });
}

// The call that goes on in another mode

/// Nothing here may start a real program.
fn quiet(navigation: Navigation) -> Screen {
    Screen::with_navigation(true, Tools::default(), navigation)
}

/// A call of made-up sound into the folder "Созвоны", begun the way a user begins it.
fn begin_a_call(screen: &mut Screen) {
    screen.app().recorder = Recorder::start_made_up;
    screen.choose("Созвоны");
    screen.begin_call();
}

/// How red the sign of a running call is in a place. The dot fades in and out, so whatever is clearly redder than
/// it is green or blue counts.
fn red(screen: &mut Screen, place: Rect) -> usize {
    screen.picture().dots(place, |[red, green, blue]| red > 90 && red > green.max(blue).saturating_add(45))
}

const STRIP: &str = "Идёт созвон · Созвоны";

#[test]
fn a_call_that_goes_on_is_shown_above_every_other_mode_and_leads_back_to_its_screen() {
    for navigation in BOTH {
        let mut screen = quiet(navigation);
        let tab = place(&screen, "Эфир");
        assert_eq!((red(&mut screen, tab), screen.said_of("Эфир")), (0, String::new()), "no call, no sign of one");
        begin_a_call(&mut screen);
        assert!(!screen.has(STRIP), "{navigation:?}: the screen of the call says all of it itself");
        // The mode of the call shows a red dot and the time, where the modes are chosen.
        let tab = place(&screen, "Эфир");
        assert!(red(&mut screen, tab) > 20, "{navigation:?}: the dot");
        assert!(screen.said_of("Эфир").starts_with("Идёт запись 0"), "{}", screen.said_of("Эфир"));
        assert_eq!(open_mode(&screen), ["Эфир"]);

        for (mode, inside) in [("Записи", "Выберите запись"), ("Медиа", DROP)] {
            screen.click(mode);
            assert!(screen.has(STRIP), "{navigation:?}: {mode}");
            assert!(screen.said_of(STRIP).starts_with('0'), "the time: {}", screen.said_of(STRIP));
            let (strip, below) = (place(&screen, STRIP), place(&screen, inside));
            assert!(strip.bottom() <= below.top(), "{navigation:?}: the strip lies above {mode}");
            let (stop, small) = (place(&screen, "Остановить"), place(&screen, "Пульт поверх остальных окон"));
            assert!(strip.right() < small.left() && small.right() < stop.left(), "{strip:?} {small:?} {stop:?}");
            assert!((stop.center().y - strip.center().y).abs() < 1.0 && stop.right() <= 1300.0 - 16.0);
            assert!(red(&mut screen, strip) > 20, "{navigation:?}: its dot");
            assert!(!screen.has("Подсказать"), "a call without live text has no hints to ask for");
        }
        // Its left part leads to the screen of the call.
        screen.click(STRIP);
        assert_eq!(screen.app().view(), View::Live);
        assert!(!screen.has(STRIP) && screen.has("Остановить"));

        // The control bar, from any mode, as from the screen of the call.
        screen.click("Записи");
        let commands =
            screen.commands_after(|screen| screen.harness.get_by_label("Пульт поверх остальных окон").click());
        let level = commands.iter().rev().find_map(|command| match command {
            ViewportCommand::WindowLevel(level) => Some(*level),
            _ => None,
        });
        assert_eq!(level, Some(WindowLevel::AlwaysOnTop), "{commands:?}");
        assert!(screen.app().bar.is_some());
        screen.act(Action::SetBar(false));
        assert_eq!(screen.app().view(), View::Records, "the big window is back where it was");
        // The made-up call is over, so that nothing goes on recording behind the next one.
        screen.act(Action::StopRecording);
        screen.wait("the files to be closed", |app| app.call.is_none());
    }
}

/// The button of the strip does what the button on the screen of the call does: the call ends at once, without a
/// question, and becomes a recording. Only closing the window asks first, from any mode.
#[test]
fn the_stop_of_the_strip_ends_the_call_like_the_stop_on_its_screen() {
    let ended = |from_the_strip: bool| {
        let mut screen = quiet(Navigation::Left);
        begin_a_call(&mut screen);
        if from_the_strip {
            screen.click("Созвон по редизайну.m4a");
        }
        // Closing the window is the one thing that asks, and it does so here as well.
        let commands = screen.close();
        assert!(commands.contains(&ViewportCommand::CancelClose), "{commands:?}");
        assert!(screen.shows("Идёт запись"));
        screen.click_last("Отмена");
        assert!(matches!(screen.app().call, Some(Call::Running(..))));

        assert_eq!(screen.harness.query_all_by_label("Остановить").count(), 1, "one way to stop on every screen");
        // One click, and no question: the call is not being recorded any more.
        screen.click("Остановить");
        assert!(!matches!(screen.app().call, Some(Call::Running(..))), "the call has ended");
        assert!(!screen.shows("Вы уверены") && !screen.has("Закрыть"));
        assert!(!screen.shows("Идёт созвон") && screen.said_of("Эфир").is_empty(), "and nothing says that it goes on");
        screen.wait("the files to be closed", |app| app.call.is_none());
        let app = screen.app();
        let (view, live, sessions) = (app.view(), app.live.is_some(), app.sessions.len());
        (view, live, sessions, app.sessions[0].name.clone())
    };
    let (view, live, sessions, name) = ended(true);
    assert_eq!((view, live, sessions), (View::Entry(id(1)), false, 1), "nobody is pulled away from a recording");
    assert!(name.starts_with("Созвон "), "{name}");
    // From its own screen the same happens, and whoever was at the call sees what becomes of it.
    let (view, live, sessions, _) = ended(false);
    assert!(matches!(view, View::Session(_)), "{view:?}");
    assert_eq!((live, sessions), (false, 1));
}

/// A call that has text and a model: the strip has a way to ask for a hint, and it shows the answer.
#[test]
fn a_hint_asked_for_from_the_strip_is_shown_on_the_screen_of_the_call() {
    for navigation in BOTH {
        let mut screen = Screen::with_navigation(true, common::installed(), navigation);
        screen.app().live = Some(talking(754));
        screen.app().talk = Some(Talk::for_test(Text { is_ready: true, ..Text::default() }, Vec::new(), None));
        screen.settle();
        assert!(screen.has("Идёт созвон") && !screen.has("Подсказать"), "nobody is connected yet");
        connected(&mut screen);
        screen.act(Action::SaveSettings);
        assert!(screen.app().talk.as_ref().unwrap().is_connected());
        let (hint, small) = (place(&screen, "Подсказать"), place(&screen, "Пульт поверх остальных окон"));
        assert!(place(&screen, "Идёт созвон").right() < hint.left() && hint.right() < small.left());

        screen.click("Подсказать");
        assert_eq!(screen.app().view(), View::Live, "{navigation:?}: the answer is written there");
        screen.wait("the hint", |app| {
            let talk = app.talk.as_mut().unwrap();
            talk.update(Duration::from_secs(760), true, true);
            talk.hints.iter().any(|hint| hint.kind == talk::Kind::Now && hint.state == talk::State::Done)
        });
        assert_eq!(screen.app().talk.as_ref().unwrap().hints.len(), 1, "asked once");
    }
}

/// When a call is stopped from its own screen, the window goes on to what becomes of it, as it always did.
#[test]
fn a_call_that_is_stopped_opens_among_the_recordings() {
    let mut screen = Screen::new(true);
    let library = screen.app().library.clone();
    let dir = echo_core::library::new_recording_dir(&library, "Созвон").unwrap();
    let call = echo_core::Recording {
        created_at: "2026-12-22T10:00:00.000Z".into(),
        segments: call_text(&mut screen).phrases,
        ..echo_core::Recording::new(dir, "Созвон")
    };
    let entry = call.entry();
    library.add(&entry).unwrap();
    // The files of the call are closed, and its sound is on its way into the library.
    screen.app().mode = Mode::Live;
    let session = screen.app().add_session_for_test("Созвон", Source::Call(call));
    screen.act(Action::Show(View::Session(session.clone())));
    assert_eq!(open_mode(&screen), ["Медиа"], "what is in work is shown where the files in work are");
    screen.app().on_event(&session, Event::Started);
    screen.app().on_event(&session, Event::Saved(Box::new(entry.clone())));
    screen.settle();
    assert_eq!((screen.app().view(), open_mode(&screen)), (View::Entry(entry.id.clone()), vec!["Записи".to_owned()]));
    // The mode of the call is free for the next one.
    screen.click("Эфир");
    assert!(screen.has("Начать запись"));
}

// The project chooser

/// The folder "Работа" as a project with two documents that can be read and one that cannot.
fn a_project(screen: &mut Screen, documents: &std::path::Path) {
    for (name, text) in [("Предложение.txt", "Прототип: 12 рабочих дней"), ("Бриф.md", "Заказчик: Марина")]
    {
        std::fs::write(documents.join(name), text).unwrap();
    }
    std::fs::write(documents.join("Скан.pdf"), "not a pdf").unwrap();
    let library = screen.app().library.clone();
    library.set_project(&id(901), "Редизайн карточки товара".into(), vec![documents.to_owned()]).unwrap();
    screen.act(Action::OpenLibrary);
}

/// The recordings on the screen, from the top.
fn rows(screen: &Screen) -> Vec<String> {
    let rows = screen.harness.query_all_by_role(egui::accesskit::Role::ListBoxOption);
    let mut rows: Vec<_> =
        rows.map(|row| (row.rect().top(), row.accesskit_node().label().unwrap_or_default())).collect();
    rows.sort_by(|one, other| one.0.total_cmp(&other.0));
    rows.into_iter().map(|(_, name)| name).collect()
}

#[test]
fn the_project_chooser_limits_the_list_to_a_folder_and_says_what_lies_in_each() {
    for navigation in BOTH {
        let documents = tempfile::tempdir().unwrap();
        let mut screen = Screen::with_navigation(true, common::installed(), navigation);
        a_project(&mut screen, documents.path());
        sum_up(&mut screen, &[1, 5, 6]);
        screen.act(Action::Remember(id(6), false));

        assert_eq!(screen.said_of(CHOOSER), "Все записи, 7 записей");
        assert_eq!(rows(&screen).len(), 7);
        screen.open_chooser();
        assert_eq!(screen.said_of("Все записи"), "7 записей");
        // The documents are counted on a thread of their own. Until then the line does not guess.
        screen.wait_for("the documents", |screen| screen.said_of("Работа").contains("документ"));
        assert_eq!(screen.said_of("Работа"), "2 документа · 2 записи, 1 в памяти", "what a call there is told");
        assert_eq!(screen.said_of("Созвоны"), "2 записи", "a folder that is no project says how much lies in it");
        assert_eq!(screen.said_of("Учёба"), "1 запись");
        let (project, folder) = (place(&screen, "Работа"), place(&screen, "Созвоны"));
        assert!(project.bottom() <= folder.top(), "a folder stands under the project it lies in");

        // A project is its folder with the folders inside it.
        screen.click("Работа");
        assert!(!screen.has("Учёба"), "{navigation:?}: a choice closes the chooser");
        assert_eq!(screen.app().sidebar.folder, Some(id(901)));
        assert_eq!(rows(&screen), ["Созвон по редизайну.m4a", "Планёрка.wav"]);
        assert_eq!(screen.said_of(CHOOSER), "Работа, 2 документа · 2 записи");
        // The search of the list and its filters look into the chosen folder only.
        screen.harness.get_all_by_role(egui::accesskit::Role::TextInput).next().unwrap().focus();
        screen.settle();
        screen.type_text("план");
        assert_eq!(rows(&screen), ["Планёрка.wav"]);
        key(&mut screen, Key::A);
        screen.type_text("заметка");
        assert_eq!(rows(&screen), [""; 0], "the voice note is in the library, but not in this folder");
        screen.click("Очистить поиск");

        screen.choose("Созвоны");
        assert_eq!((rows(&screen).len(), screen.said_of(CHOOSER).as_str()), (2, "Созвоны, 2 записи"));
        screen.choose("Учёба");
        assert_eq!(
            (rows(&screen), screen.said_of(CHOOSER).as_str()),
            (vec!["Лекция. Сетки и ритм.mov".to_owned()], "Учёба, 1 запись")
        );
        screen.choose("Все записи");
        assert_eq!((rows(&screen).len(), screen.app().sidebar.folder.clone()), (7, None));

        // A project without documents says so, one whose recordings are all remembered says so, and so does a
        // folder with nothing in it.
        projects(&mut screen, &[903]);
        screen.act(Action::CreateFolder { parent: None, name: "Пусто".into() });
        screen.open_chooser();
        assert_eq!(screen.said_of("Учёба"), "без документов · 1 запись, все в памяти");
        assert_eq!(screen.said_of("Пусто"), "записей пока нет");
        // The folder that is looked at is the chosen one, and the chooser marks it.
        screen.click("Пусто");
        assert_eq!(rows(&screen), [""; 0]);
        assert!(screen.has("Ничего не найдено"), "the list says that the folder is empty");
    }
}

/// A folder that is deleted somewhere else, or a library that is opened anew: the list is never left empty
/// behind a folder that is gone.
#[test]
fn a_chosen_folder_that_is_gone_gives_the_list_back_to_all_recordings() {
    let mut screen = Screen::new(true);
    screen.choose("Учёба");
    assert_eq!(screen.listed().len(), 1);
    let library = screen.app().library.clone();
    library.delete_folder(&id(903)).unwrap();
    screen.act(Action::OpenLibrary);
    assert_eq!((screen.app().sidebar.folder.clone(), screen.listed().len()), (None, 7));
    assert_eq!(screen.said_of(CHOOSER), "Все записи, 7 записей");
    // A folder that does not exist cannot be chosen at all.
    screen.act(Action::Choose(Some("no such folder".into())));
    assert_eq!((screen.app().sidebar.folder.clone(), screen.listed().len()), (None, 7));
}

#[test]
fn the_project_chooser_has_a_search_of_its_own() {
    for navigation in BOTH {
        let mut screen = Screen::with_navigation(true, common::installed(), navigation);
        screen.open_chooser();
        let shown = |screen: &mut Screen| ["Работа", "Созвоны", "Учёба"].map(|folder| screen.has(folder));
        assert_eq!(shown(&mut screen), [true, true, true]);
        // The cursor is in the search as soon as the chooser is open, and letter case does not matter.
        screen.type_text("СОЗ");
        assert_eq!(shown(&mut screen), [false, true, false], "{navigation:?}");
        assert!(screen.has("Все записи") && screen.has("Новая папка"), "the way back to everything stays");
        assert_eq!(screen.app().sidebar.search, "", "nothing went into the search of the list");
        // A folder inside another one is found on its own, and stands at the edge like any other.
        let alone = place(&screen, "Созвоны");
        key(&mut screen, Key::A);
        screen.type_text("о");
        assert_eq!(shown(&mut screen), [true, true, false], "both have the letter");
        assert_eq!(place(&screen, "Работа").left(), alone.left());

        key(&mut screen, Key::A);
        screen.type_text("клиенты");
        assert_eq!(shown(&mut screen), [false, false, false]);
        assert!(screen.has("Ничего не найдено"));
        // Enter on nothing changes nothing.
        screen.press(Key::Enter);
        assert_eq!(screen.app().sidebar.folder, None);
        assert!(screen.has("Новая папка"), "the chooser is still open");

        // Enter takes the first folder that was found.
        focus_search_of_the_chooser(&mut screen);
        key(&mut screen, Key::A);
        screen.type_text("уч");
        assert_eq!(shown(&mut screen), [false, false, true]);
        screen.press(Key::Enter);
        assert_eq!(screen.app().sidebar.folder, Some(id(903)), "{navigation:?}");
        assert!(!screen.has("Новая папка"), "and the chooser is closed");
        assert_eq!(screen.listed(), ["Лекция. Сетки и ритм.mov"]);

        // Opened again, it begins with every folder.
        screen.open_chooser();
        assert_eq!(shown(&mut screen), [true, true, true]);
        // Escape closes it, and so does a click beside it. Neither changes what is chosen.
        screen.press(Key::Escape);
        assert!(!screen.has("Новая папка"));
        screen.open_chooser();
        let beside = egui::pos2(900.0, 600.0);
        screen.harness.hover_at(beside);
        screen.harness.drag_at(beside);
        screen.harness.drop_at(beside);
        screen.settle();
        assert!(!screen.has("Новая папка"));
        assert_eq!(screen.app().sidebar.folder, Some(id(903)));
    }
}

/// What the section "Папки" of the old sidebar could do is in the chooser: its commands at the foot, and the
/// commands of every folder behind the right button of the mouse. `list.rs` names, nests and deletes with them.
#[test]
fn the_project_chooser_holds_everything_that_can_be_done_with_folders() {
    let mut screen = Screen::new(true);
    const CONNECT: &str = "Подключить папку с документами…";
    screen.open_chooser();
    // Documents are connected to a folder. With all recordings chosen there is none, and the command says so.
    screen.click(CONNECT);
    assert!(screen.app().project_window.is_none() && screen.has(CONNECT), "nothing has happened");
    screen.harness.get_by_label(CONNECT).hover();
    screen.settle();
    assert!(screen.has("Сначала выберите папку"));

    screen.click("Учёба");
    screen.open_chooser();
    screen.click(CONNECT);
    assert!(!screen.has(CONNECT), "the chooser makes room for the window of the project");
    assert_eq!(screen.app().project_window.as_ref().map(|window| window.folder.id.clone()), Some(id(903)));
    assert!(screen.has("Добавить файлы") && screen.has("Добавить папку"), "documents are added there");
    screen.app().project_window.as_mut().unwrap().folder.about = "Курс по сеткам".into();
    screen.click("Готово");
    assert!(screen.app().meta.folder(&id(903)).unwrap().is_project());

    // Every folder has the same commands, and the way to its own window among them.
    screen.folder_commands("Работа");
    for command in ["Переименовать", "Новая подпапка", "Проект и документы...", "Показать в проводнике", "Удалить"]
    {
        assert!(screen.has(command), "{command}");
    }
    assert!(!screen.has("Учёба"), "the commands take the place of the folders");
    screen.click("Проект и документы...");
    assert_eq!(screen.app().project_window.as_ref().map(|window| window.folder.id.clone()), Some(id(901)));
    screen.click("Готово");

    // A folder is made at the foot of the chooser, and can be chosen at once.
    screen.open_chooser();
    screen.click("Новая папка");
    screen.type_text("Клиенты");
    screen.press(Key::Enter);
    assert!(screen.has("Клиенты") && screen.has("Новая папка"), "it is listed, and the chooser is still open");
    assert_eq!(screen.said_of("Клиенты"), "записей пока нет");
    // A recording goes into it from its own menu, as before, and the numbers follow.
    screen.click("Все записи");
    screen.right_click("Голосовая заметка.m4a");
    screen.click("Переместить в папку");
    screen.click("Клиенты");
    screen.open_chooser();
    assert_eq!(screen.said_of("Клиенты"), "1 запись");
    screen.click("Клиенты");
    assert_eq!(screen.listed(), ["Голосовая заметка.m4a"]);
}

/// The form of a call begins with the folder that is looked at, and can still be given another one.
#[test]
fn the_form_of_a_call_begins_with_the_folder_that_is_chosen_in_the_list() {
    let home = tempfile::tempdir().unwrap();
    let used = Settings { ui_language: Some("ru".into()), setup_done: true, ..Settings::default() };
    used.save(&home.path().join("settings.json")).unwrap();
    let mut screen = Screen::start(home.path());
    screen.click("Эфир");
    assert!(screen.has("Без проекта"));
    screen.choose("Учёба");
    assert!(screen.has("Учёба") && !screen.has("Без проекта"), "the form has followed the list");
    // "Все записи" is no folder to record into: the form stays as it is.
    screen.choose("Все записи");
    assert!(screen.has("Учёба") && !screen.has("Без проекта"));
    // Changed in the form itself, the call goes elsewhere, and the list shows what it showed.
    screen.click("Учёба");
    screen.click("Работа");
    assert_eq!(screen.app().settings.call_folder, Some(id(901)));
    assert_eq!(screen.app().sidebar.folder, None);
    drop(screen);
    // The next start finds the form as it was left.
    let mut screen = Screen::start(home.path());
    screen.click("Эфир");
    assert!(screen.has("Работа") && screen.app().settings.call_folder == Some(id(901)));
}

// "Медиа"

#[test]
fn the_files_in_work_are_listed_with_their_progress_and_can_be_cancelled_or_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    // Programs that are "installed" but can never be started, so a job fails at once and nothing real is run.
    let missing = |name: &str| Some(dir.path().join("nowhere").join(name));
    let tools = Tools {
        ffmpeg: missing("ffmpeg"),
        whisper: missing("whisper-cli"),
        model: missing("model.bin"),
        ..Tools::default()
    };
    let mut screen = Screen::with_tools(true, tools);
    screen.click("Медиа");
    assert!(!screen.shows("В работе"), "nothing is in work, and the place for a file has the whole screen");
    let whole = place(&screen, DROP);

    let names = ["Вебинар по аналитике.mp4", "Интервью.m4a", "Лекция.wav"];
    let files = names.map(|name| screen.app().add_session_for_test(name, Source::File(dir.path().join(name))));
    for event in [Event::Started, Event::Fraction { fraction: 0.42, eta: Some(95) }] {
        screen.app().on_event(&files[0], event);
    }
    screen.app().on_event(&files[2], Event::Failed("ffmpeg: Invalid data found when processing input".into()));
    screen.settle();
    assert!(screen.has("В работе (3)") && screen.has("Выбрать файл"));
    let zone = place(&screen, DROP);
    assert!(zone.height() < whole.height() && zone.height() >= 240.0, "the place for a file has made room: {zone:?}");
    // Each file is in the list on the left and here. Here it says how far it is.
    let here = |screen: &Screen, name: &str| {
        let rows = screen.harness.get_all_by_label(name);
        let row = rows.max_by(|one, other| one.rect().left().total_cmp(&other.rect().left())).unwrap();
        (row.rect(), row.accesskit_node().description().unwrap_or_default())
    };
    let said = names.map(|name| here(&screen, name).1);
    assert_eq!(said, ["42% — ~1 мин 35 с осталось", "В очереди", "Ошибка"]);
    let places = names.map(|name| here(&screen, name).0);
    assert!(
        zone.bottom() <= places[0].top()
            && places[0].bottom() <= places[1].top()
            && places[1].bottom() <= places[2].top()
    );
    assert!(places.iter().all(|row| row.left() > zone.left() - 1.0 && row.bottom() <= 750.0), "{places:?}");

    // Only a file that has failed can be tried again. The new try takes its place and is shown.
    assert_eq!(screen.harness.query_all_by_label("Повторить").count(), 1);
    let again = place(&screen, "Повторить");
    assert!(places[2].contains_rect(again), "in the row of the file that failed: {again:?}");
    screen.click("Повторить");
    assert!(screen.app().session(&files[2]).is_none() && screen.app().sessions.len() == 3);
    let retried = screen.app().sessions[2].id.clone();
    assert_eq!(screen.app().view(), View::Session(retried));
    // From one file there is a way back to all of them.
    screen.click("Все файлы");
    assert_eq!(screen.app().view(), View::Media);

    // A file is cancelled from its row, after the question that the list on the left asks as well.
    let mut ways_out =
        screen.harness.get_all_by_label("Отмена").filter(|button| places[0].contains_rect(button.rect()));
    ways_out.next().expect("the row has its own way out").click();
    assert!(ways_out.next().is_none());
    drop(ways_out);
    screen.settle();
    assert!(screen.shows("\"Вебинар по аналитике.mp4\" прекратит обработку"));
    screen.click("Продолжить");
    assert_eq!(screen.app().sessions.len(), 3, "backing out changes nothing");
    assert_eq!(screen.app().view(), View::Media, "and a click on the cross does not open the file");

    // A click on the row itself opens what the window always showed for a file in work.
    screen.click_last("Интервью.m4a");
    assert_eq!(screen.app().view(), View::Session(files[1].clone()));
    assert!(screen.shows("Этот файл будет обработан после завершения") && screen.has("Все файлы"));
}

// Where the navigation is

/// Whether the modes stand side by side, as tabs in a bar, or one above the other, as in a rail.
fn is_at_the_top(screen: &Screen) -> bool {
    let tabs = ["Записи", "Эфир", "Медиа"].map(|mode| place(screen, mode));
    let in_a_row = tabs.windows(2).all(|pair| pair[0].right() <= pair[1].left() && pair[0].top() == pair[1].top());
    let in_a_column = tabs.windows(2).all(|pair| pair[0].bottom() <= pair[1].top() && pair[0].left() == pair[1].left());
    assert!(in_a_row != in_a_column, "{tabs:?}");
    in_a_row
}

fn saved(home: &std::path::Path) -> Settings {
    Settings::load(&home.join("settings.json"))
}

#[test]
fn the_navigation_moves_to_the_top_and_back_and_is_found_there_after_a_restart() {
    let home = tempfile::tempdir().unwrap();
    let used = Settings { ui_language: Some("ru".into()), dark: Some(true), setup_done: true, ..Settings::default() };
    used.save(&home.path().join("settings.json")).unwrap();
    let mut screen = Screen::start(home.path());
    assert!(!is_at_the_top(&screen), "a rail on the left, unless somebody has moved it");
    // On the left: the rail is 68 points wide, and the list next to it begins with the project chooser.
    let (rail, chooser, search) = (place(&screen, "Записи"), place(&screen, CHOOSER), search_of_the_list(&screen));
    assert!(rail.left() >= 0.0 && rail.right() <= 68.0 && chooser.left() >= 68.0, "{rail:?} {chooser:?}");
    assert!(
        chooser.bottom() <= search.top() && chooser.x_range().contains(search.center().x),
        "{chooser:?} {search:?}"
    );
    assert!(place(&screen, "Настройки").right() <= 68.0, "the icons that sat under the list are in the rail");
    screen.click("Созвон по редизайну.m4a");
    let title = place(&screen, "Текст");

    screen.click("Настройки");
    assert!(screen.shows("Навигация"));
    screen.click("Сверху");
    assert_eq!(saved(home.path()).navigation, Navigation::Top, "it is on disk before the window is closed");
    screen.act(Action::OpenSettings(None));
    assert!(is_at_the_top(&screen), "and the window has followed at once");
    // At the top: a bar of 48 points with the modes and the project chooser, and the list begins with its search.
    let (tab, chooser, search) = (place(&screen, "Эфир"), place(&screen, CHOOSER), search_of_the_list(&screen));
    assert!(tab.bottom() <= 48.0 && chooser.bottom() <= 48.0 && tab.right() < chooser.left(), "{tab:?} {chooser:?}");
    assert!(search.top() >= 48.0 && search.top() < 48.0 + 24.0 && search.left() < 68.0, "{search:?}");
    assert!(place(&screen, "Настройки").bottom() <= 48.0 && place(&screen, "Настройки").left() > chooser.right());
    // Everything else is the same: the recording is still open, one bar lower and one rail further left.
    assert_eq!(screen.app().view(), View::Entry(id(1)));
    let moved = place(&screen, "Текст");
    assert_eq!((moved.left(), moved.top()), (title.left() - 68.0, title.top() + 48.0));
    drop(screen);

    let mut screen = Screen::start(home.path());
    assert!(is_at_the_top(&screen) && screen.app().settings.navigation == Navigation::Top, "after a restart too");
    screen.click("Настройки");
    screen.click("Слева");
    assert_eq!(saved(home.path()).navigation, Navigation::Left);
    screen.act(Action::OpenSettings(None));
    assert!(!is_at_the_top(&screen));
    drop(screen);
    assert!(!is_at_the_top(&Screen::start(home.path())));
}

/// Settings that were written before the navigation could be moved, or by hand with a place that does not exist.
#[test]
fn settings_from_before_the_frame_open_with_the_navigation_on_the_left() {
    for written in [
        r#"{"uiLanguage": "ru", "dark": true, "setupDone": true, "liveText": false}"#,
        r#"{"uiLanguage": "ru", "dark": true, "setupDone": true, "liveText": false, "navigation": "bottom"}"#,
    ] {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join("settings.json"), written).unwrap();
        let mut screen = Screen::start(home.path());
        assert_eq!(screen.app().settings.navigation, Navigation::Left, "{written}");
        assert!(!is_at_the_top(&screen) && screen.has(CHOOSER));
        assert!(!screen.app().settings.live_text && screen.names().len() == 7, "and nothing else was lost: {written}");
        // The next change writes the place down, in words that the next version can read.
        screen.act(Action::SetDark(false));
        assert_eq!(saved(home.path()).navigation, Navigation::Left);
        let on_disk = std::fs::read_to_string(home.path().join("settings.json")).unwrap();
        assert!(on_disk.contains("\"navigation\": \"left\""), "{on_disk}");
    }
}

// The list that can be put away

#[test]
fn the_list_is_put_away_and_brought_back_in_both_places_of_the_navigation() {
    for navigation in BOTH {
        let mut screen = Screen::with_navigation(true, common::installed(), navigation);
        let middle = |screen: &Screen| place(screen, "Выберите запись").center().x;
        let (rail, bar) = if navigation == Navigation::Left { (68.0, 0.0) } else { (0.0, 48.0) };
        // The screen begins after the rail, the list and the edge that can be moved.
        assert_eq!(middle(&screen), (rail + 244.0 + 3.0 + 1300.0) / 2.0, "{navigation:?}");
        let toggle = place(&screen, "Скрыть панель");
        if navigation == Navigation::Left {
            assert!(toggle.right() <= rail && toggle.top() > 400.0, "in the rail, above the other icons: {toggle:?}");
            assert!(toggle.bottom() <= place(&screen, "Открыть папку с записями").top());
        } else {
            assert!(toggle.bottom() <= bar && toggle.right() < place(&screen, "Записи").left(), "{toggle:?}");
        }

        screen.click("Скрыть панель");
        assert!(screen.app().sidebar.collapsed && !screen.has("Скрыть панель"));
        assert!(!screen.has("Голосовая заметка.m4a") && fields(&screen).is_empty(), "the list and its search are gone");
        assert_eq!(middle(&screen), (rail + 1300.0) / 2.0, "{navigation:?}: the screen has the room");
        assert_eq!(place(&screen, "Показать панель"), toggle, "the button has not moved");
        // The modes stay, and with the navigation at the top so does the project chooser.
        assert_eq!(screen.has(CHOOSER), navigation == Navigation::Top);
        screen.click("Эфир");
        assert!(screen.has("Начать запись") && screen.app().sidebar.collapsed);
        key(&mut screen, Key::Num1);

        screen.click("Показать панель");
        assert!(!screen.app().sidebar.collapsed && screen.has("Голосовая заметка.m4a") && screen.has(CHOOSER));
        assert_eq!(middle(&screen), (rail + 244.0 + 3.0 + 1300.0) / 2.0);
        // The key does the same, as it always did.
        key(&mut screen, Key::Backslash);
        assert!(screen.app().sidebar.collapsed && !screen.has("Голосовая заметка.m4a"));
        key(&mut screen, Key::Backslash);
        assert!(screen.has("Голосовая заметка.m4a"));
    }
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

fn parts(screen: &Screen, labels: &[&str]) -> Vec<(String, Rect)> {
    labels.iter().map(|label| ((*label).to_owned(), place(screen, label))).collect()
}

/// A call with text, hints and a model, without a recorder: enough for everything that a call puts on the screen.
fn in_a_call(screen: &mut Screen) {
    connected(screen);
    let text = call_text(screen);
    screen.app().live = Some(talking(3_600 + 754));
    screen.app().talk = Some(Talk::for_test(text, Vec::new(), None));
    screen.settle();
}

/// The words of a hint that the call of the smallest window has been given.
const HINT: &str = "Первый вариант ближе к текущему.";
/// The ground on which the hints lie, in the dark theme.
const GROUND: u32 = 0x111111;

/// The call has been given one hint, and its model, the stand-in for Claude Code, has been told what the call
/// knows. With `documents` that is what a project of a few months has: twelve documents that could be read, and
/// the notes of six earlier calls. Without them it is nothing but the call itself.
fn the_model_knows(screen: &mut Screen, documents: Option<&Path>) {
    let hint = Hint::for_test(talk::Kind::Now, 4_300.0, HINT, talk::State::Done);
    let mut talk = Talk::for_test(call_text(screen), vec![hint], None);
    if let Some(documents) = documents {
        for number in 1..=12 {
            std::fs::write(documents.join(format!("Документ {number}.txt")), "Прототип: 12 рабочих дней").unwrap();
        }
        let app = screen.app();
        let folder = Folder { documents: vec![documents.to_owned()], ..app.meta.folder(&id(902)).unwrap().clone() };
        let project = Project::open(&app.library, &folder, |_, _| {}).unwrap();
        let call = |number: usize| Earlier {
            name: format!("Созвон {number}"), summary: "Берём первый вариант".into()
        };
        talk = talk.knowing_for_test(Some(Arc::new(project)), (1..=6).map(call).collect());
    }
    screen.app().talk = Some(talk);
    tell_the_model(screen);
    let (documents, calls) = if documents.is_some() { (12, 6) } else { (0, 0) };
    assert_eq!(screen.app().talk.as_ref().unwrap().known(), Some(talk::Known { documents, calls }));
}

/// The row under the head of the hints in the smallest window: which model writes them, and in `words` what it
/// knows. It stands between the head and the first hint, inside the panel, and nothing of it is cut. Returns
/// whether the words stand next to the model, or under it.
fn the_row_fits(screen: &mut Screen, what: &str, t: &Strings, words: &str) -> bool {
    let model = fill(&t.hints_model, &[("name", "Claude Opus")]);
    let row = |screen: &Screen| (place(screen, &model), place(screen, words));
    // The button at the foot keeps the distance from the edges of the panel that everything in it keeps.
    let ((button, said), panel) = (row(screen), place(screen, &t.hint_now));
    assert!(place(screen, &t.auto_hints_hint).bottom() <= button.top(), "{what}: under the head");
    assert!(button.bottom().max(said.bottom()) <= place(screen, HINT).top(), "{what}: above the hints");
    // Half a point is what the rounding of a position can add.
    assert!((button.left() - panel.left()).abs() < 0.5, "{what}: the model stands where the panel begins");
    // The words can be clicked a little beyond their first and last letter.
    let reach = 4.0;
    assert!(button.right() <= panel.right() + 0.5, "{what}: {button:?} in {panel:?}");
    assert!(said.right() - reach <= panel.right() + 0.5, "{what}: {said:?} in {panel:?}");
    // Next to the model while there is room, and under it otherwise, where both begin at the same edge.
    let is_beside = (said.center().y - button.center().y).abs() < 0.5;
    if is_beside {
        assert!(button.right() < said.left(), "{what}: {button:?} {said:?}");
    } else {
        assert!(button.bottom() <= said.top(), "{what}: {button:?} {said:?}");
        assert!((said.left() + reach - button.left()).abs() < 0.5, "{what}: {button:?} {said:?}");
    }
    // The first hint begins under the row: between them lies nothing but the ground of the panel. The card of a
    // hint has no name that could be asked for, so the picture is looked at.
    let bottom = button.bottom().max(said.bottom());
    let air = Rect::from_min_max(egui::pos2(panel.left(), bottom), egui::pos2(panel.right(), bottom + 8.0));
    let seen = screen.picture();
    assert_eq!(seen.dots(air, is(GROUND)), seen.dots(air, |_| true), "{what}: the hints begin under the row");
    // Nothing is cut: with all the room of a wide window the model and the words are no wider.
    let sizes = |screen: &Screen| [row(screen).0.width(), row(screen).1.width()];
    let narrow = sizes(screen);
    screen.harness.set_size(egui::vec2(1300.0, 750.0));
    screen.settle();
    let wide = sizes(screen);
    assert!(narrow.iter().zip(wide).all(|(narrow, wide)| (narrow - wide).abs() < 0.5), "{what}: {narrow:?} {wide:?}");
    let (button, said) = row(screen);
    assert!(button.right() < said.left() && (said.center().y - button.center().y).abs() < 0.5, "{what}: side by side");
    screen.harness.set_size(MIN_SIZE);
    screen.settle();
    is_beside
}

#[test]
fn in_the_smallest_window_nothing_lies_on_anything_else_in_any_language() {
    // Whether what the model knows stood next to the model, or under it. Both have to be looked at.
    let mut stood_beside = Vec::new();
    for navigation in BOTH {
        for (language, code, _) in Language::ALL {
            let what = format!("{navigation:?} {code}");
            let mut screen = Screen::with_navigation(true, common::installed(), navigation);
            screen.app().language = language;
            let t = language.strings();
            // A folder with a long name, as a project with documents has it, and a call in its second hour.
            let library = screen.app().library.clone();
            library.rename_folder(&id(902), "Редизайн карточки товара для интернет-магазина").unwrap();
            projects(&mut screen, &[902]);
            sum_up(&mut screen, &[1]);
            screen.act(Action::Choose(Some(id(902))));
            in_a_call(&mut screen);
            let documents = tempfile::tempdir().unwrap();
            the_model_knows(&mut screen, Some(documents.path()));
            screen.harness.set_size(MIN_SIZE);
            screen.act(Action::Show(View::Entry(id(1))));

            let modes = [t.mode_records.as_str(), &t.mode_live, &t.mode_media];
            let tools = [t.hide_sidebar.as_str(), &t.open_library, &t.light_mode, &t.settings];
            let strip = format!("{} · Редизайн карточки товара для интернет-магазина", t.call_running);
            let call = [strip.as_str(), &t.hint_now, &t.on_top, &t.stop];
            let recording =
                [t.tab_text.as_str(), &t.tab_summary, &t.tab_questions, &t.project_memory, &t.find_in_recording];
            let list = [&t.choose_project, t.sort_by.as_str(), "Созвон по редизайну.m4a", "Планёрка.wav"];
            let mut all = parts(&screen, &[&modes[..], &tools[..], &call[..], &recording[..], &list[..]].concat());
            all.push(("the search of the list".into(), search_of_the_list(&screen)));
            apart(&format!("{what}, a recording"), &all, MIN_SIZE);
            // The strip is one row, from its words to the button that stops the call.
            let row = parts(&screen, &call);
            assert!(row.windows(2).all(|pair| pair[0].1.right() < pair[1].1.left()), "{what}: {row:?}");
            assert!(row[0].1.width() > 150.0, "{what}: the words of the strip have room: {:?}", row[0].1);
            if navigation == Navigation::Top {
                // In the bar: the modes, then the chooser, then the icons, with air between them.
                let (tabs, chooser) = (place(&screen, &t.mode_media), place(&screen, &t.choose_project));
                assert!(tabs.right() + 16.0 <= chooser.left() + 0.5, "{what}: {tabs:?} {chooser:?}");
                assert!(chooser.width() >= 120.0, "{what}: the chooser can be read: {chooser:?}");
                assert!(chooser.right() + 8.0 <= place(&screen, &t.open_library).left() + 0.5);
            } else {
                // In the rail every mode has the same place, whatever it is called.
                let widths = modes.map(|mode| place(&screen, mode).width());
                assert_eq!(widths, [56.0; 3], "{what}");
            }

            // The screen of the call, and the open chooser above it.
            screen.act(Action::Switch(Mode::Live));
            let number = |text: &str, n: &str| fill(text, &[("n", n)]);
            let (documents, calls) = (number(&t.documents_count, "12"), number(&t.calls_count, "6"));
            let model = fill(&t.hints_model, &[("name", "Claude Opus")]);
            let knows = fill(&t.knows_both, &[("documents", &documents), ("calls", &calls)]);
            let call =
                [t.stop.as_str(), &t.on_top, &t.hint_now, &t.auto_hints_hint, &model, &knows, HINT, &t.copy_hint];
            let all = parts(&screen, &[&modes[..], &tools[..], &call[..], &list[..]].concat());
            apart(&format!("{what}, the call"), &all, MIN_SIZE);
            stood_beside.push(the_row_fits(&mut screen, &what, t, &knows));
            // A call that knows nothing but itself says so in fewer words, and they have room next to the model.
            the_model_knows(&mut screen, None);
            stood_beside.push(the_row_fits(&mut screen, &what, t, &t.knows_only_call));
            // The menu of the models opens under its button, inside the window.
            screen.click(&model);
            let models = parts(&screen, &["Opus", "Sonnet", "Haiku"]);
            apart(&format!("{what}, the models"), &models, MIN_SIZE);
            assert!(models[0].1.top() >= place(&screen, &model).bottom(), "{what}: {models:?}");
            assert!((models[0].1.left() - place(&screen, &model).left()).abs() < 8.0, "{what}: {models:?}");
            screen.press(Key::Escape);
            screen.click(&t.choose_project);
            let folders = [t.all_records.as_str(), "Работа", "Учёба", &t.new_folder, &t.connect_documents];
            let mut open = parts(&screen, &folders);
            let all = open[0].1;
            let search = fields(&screen).into_iter().filter(|field| is_search_of_the_chooser(*field, all));
            open.extend(search.map(|field| ("the search of the chooser".to_owned(), field)));
            assert_eq!(open.len(), folders.len() + 1, "{what}: the chooser has one search");
            apart(&format!("{what}, the open chooser"), &open, MIN_SIZE);
            screen.press(Key::Escape);

            // The form of a call that could not begin: everything down to the way out has to be in the window.
            screen.app().live = None;
            screen.app().talk = None;
            (screen.app().sources.error, screen.app().sources.is_denied) = (Some("denied".into()), true);
            screen.settle();
            let form = parts(&screen, &[&t.start_recording, &t.open_system_settings]);
            apart(&format!("{what}, a call that may not begin"), &form, MIN_SIZE);
            let said = screen
                .harness
                .get_by_label_contains(&t.microphone_denied[..t.microphone_denied.floor_char_boundary(24)])
                .rect();
            assert!(form[0].1.bottom() < said.top() && said.bottom() < form[1].1.top(), "{what}: {said:?}");

            // "Медиа" with files in work.
            (screen.app().sources.error, screen.app().sources.is_denied) = (None, false);
            let file = screen.app().add_session_for_test("Вебинар.mp4", Source::File("Вебинар.mp4".into()));
            screen.app().on_event(&file, Event::Failed("no luck".into()));
            screen.act(Action::Switch(Mode::Media));
            let media = [t.drop_title.as_str(), &t.choose_file, &t.try_again];
            let mut all = parts(&screen, &[&modes[..], &tools[..]].concat());
            all.extend(parts(&screen, &media[1..]));
            apart(&format!("{what}, files"), &all, MIN_SIZE);
            let zone = place(&screen, media[0]);
            assert!(zone.contains_rect(place(&screen, media[1])) && zone.bottom() <= place(&screen, media[2]).top());
        }
    }
    assert!(stood_beside.contains(&true) && stood_beside.contains(&false), "{stood_beside:?}");
}

/// The words of the rail and of the bar are whole in every language, and none of them is set smaller to fit.
#[test]
fn the_names_of_the_modes_fit_in_both_places_in_every_language() {
    for (language, code, _) in Language::ALL {
        let t = language.strings();
        let modes = [t.mode_records.as_str(), &t.mode_live, &t.mode_media];
        // In the bar a tab is as wide as its word, so the row grows with the words. It has to end before the chooser.
        let mut screen = Screen::top(true);
        screen.app().language = language;
        in_a_call(&mut screen);
        screen.harness.set_size(MIN_SIZE);
        screen.settle();
        let tabs = modes.map(|mode| place(&screen, mode));
        let seen = screen.picture();
        for (mode, tab) in modes.iter().zip(tabs) {
            // Twelve points of air on each side of what is written: nothing is cut, and nothing touches the edge.
            let (left, right) = (tab.with_max_x(tab.left() + 10.0), tab.with_min_x(tab.right() - 10.0));
            for edge in [left, right] {
                let written =
                    seen.dots(edge.shrink2(egui::vec2(0.0, 6.0)), |[red, green, blue]| red.min(green).min(blue) > 0x90);
                assert_eq!(written, 0, "{code}: {mode} runs into the edge of its tab");
            }
        }
        assert!(tabs[2].right() + 16.0 <= place(&screen, &t.choose_project).left() + 0.5, "{code}");
        // The time of the call stands in the tab of the call, and the tab is wider by that much.
        assert!(tabs[1].width() > tabs[0].width().max(tabs[2].width()), "{code}: {tabs:?}");
    }
}

// Dropping a file

/// A file that is dropped on the window is taken in every mode, and the window goes to "Медиа" to show its progress.
#[test]
fn a_file_dropped_in_any_mode_is_taken_and_shown_among_the_files_in_work() {
    for mode in Mode::ALL {
        let dir = tempfile::tempdir().unwrap();
        let missing = |name: &str| Some(dir.path().join("nowhere").join(name));
        let tools = Tools {
            ffmpeg: missing("ffmpeg"),
            whisper: missing("whisper-cli"),
            model: missing("model.bin"),
            ..Tools::default()
        };
        let mut screen = Screen::with_tools(true, tools);
        screen.act(Action::Show(View::Entry(id(1))));
        screen.act(Action::Switch(mode));
        let file = dir.path().join("Созвон с подрядчиком.m4a");
        std::fs::write(&file, "not really sound").unwrap();
        screen.drop_files(&[file]);
        let session = screen.app().sessions[0].id.clone();
        assert_eq!(
            (screen.app().view(), open_mode(&screen)),
            (View::Session(session), vec!["Медиа".to_owned()]),
            "{mode:?}"
        );
        assert!(screen.has("Все файлы"), "{mode:?}: with a way to the place for the next file");
        // What was open among the recordings is still open there.
        screen.click("Записи");
        assert_eq!(screen.app().view(), View::Entry(id(1)), "{mode:?}");
    }
}
