//! The row under the head of the hints of a call: which model writes them, what that model knows besides the call,
//! and where its list of models comes from. The calls here have no recorder, and their model is the stand-in for
//! Claude Code.

mod common;

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::{Screen, call_text, connected, id, knowing, sum_up, talking, tell_the_model};
use echo::EchoApp;
use echo::ai::{self, Purpose, State};
use echo::app::{Action, Mode};
use echo::talk::{self, Kind, Known, Talk};
use echo_ai::chat::{Connection, Model, Problem};
use echo_core::live::Text;
use echo_core::settings::Settings;
use egui::Key;
use egui::accesskit::Role;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

/// Takes in what the model has said so far. In a real call the recorder keeps this going.
fn hints(app: &mut EchoApp) -> Vec<(Kind, talk::State, String)> {
    let talk = app.talk.as_mut().unwrap();
    talk.update(Duration::from_secs(760), true, true);
    talk.hints.iter().map(|hint| (hint.kind.clone(), hint.state.clone(), hint.answer.clone())).collect()
}

/// The folder "Работа" as a project with two documents that can be read and one that cannot. Three of its
/// recordings have been summed up: two lie in "Созвоны" inside it, and the interview joins them in the project.
fn a_project(screen: &mut Screen, documents: &Path) {
    for (name, text) in [("Предложение.txt", "Прототип: 12 рабочих дней"), ("Бриф.md", "Заказчик: Марина")]
    {
        std::fs::write(documents.join(name), text).unwrap();
    }
    std::fs::write(documents.join("Скан.pdf"), "not a pdf").unwrap();
    let library = screen.app().library.clone();
    library.set_project(&id(901), "Редизайн карточки товара".into(), vec![documents.to_owned()]).unwrap();
    library.move_to_folder(&id(2), Some(&id(901))).unwrap();
    sum_up(screen, &[1, 2, 6]);
}

/// A call with its hints on the screen, without a recorder. Nobody has been connected to it yet.
fn a_call(screen: &mut Screen, text: Text) {
    screen.app().mode = Mode::Live;
    screen.app().live = Some(talking(754));
    screen.app().talk = Some(Talk::for_test(text, Vec::new(), None));
    screen.settle();
}

/// A call that goes into this folder, with Claude connected: the stand-in for Claude Code has been told what is
/// known there, as at the beginning of a call.
fn a_call_into(screen: &mut Screen, folder: Option<u32>) {
    connected(screen);
    screen.app().settings.call_folder = folder.map(id);
    a_call(screen, Text { is_ready: true, ..Text::default() });
    if let Some(folder) = folder {
        let talk = screen.app().talk.take().unwrap();
        screen.app().talk = Some(knowing(screen, talk, &id(folder)));
    }
    tell_the_model(screen);
}

fn known(screen: &mut Screen) -> Option<Known> {
    screen.app().talk.as_ref().unwrap().known()
}

/// The model that the running call is connected to, by the name its service uses.
fn model_of_the_call(screen: &mut Screen) -> Option<String> {
    screen.app().talk.as_ref().unwrap().connection().unwrap().model.clone()
}

/// What something on the screen is, for whoever listens to it: a button, a link, or words that only say something.
fn role(screen: &Screen, label: &str) -> Role {
    screen.harness.get_by_label(label).accesskit_node().role()
}

/// How much of the band right under the letters of some words is painted, from 0 to 1. A line under the words
/// takes a third of that band, and the tails of a few letters next to nothing. The line is only painted, so it has
/// no name that a test could ask for.
fn painted_under(screen: &mut Screen, words: &str) -> f32 {
    let place = screen.harness.get_by_label(words).rect();
    let y = place.center().y;
    let band =
        egui::Rect::from_min_max(egui::pos2(place.left() + 4.0, y + 6.0), egui::pos2(place.right() - 4.0, y + 9.0));
    let seen = screen.picture();
    // The ground of the hints is nearly black in the dark theme, and whatever is painted on it is lighter.
    seen.dots(band, |[red, ..]| red > 0x40) as f32 / seen.dots(band, |_| true) as f32
}

/// Which sign the pointer shows while it rests on something.
fn pointer_on(screen: &mut Screen, label: &str) -> egui::CursorIcon {
    screen.harness.get_by_label(label).hover();
    screen.settle();
    screen.harness.output().platform_output.cursor_icon
}

/// Asks the model of the call something by typing it, and returns its answer.
fn answer_to(screen: &mut Screen, question: &str) -> String {
    screen.act(Action::Help(Kind::Aside(question.into())));
    screen.wait("the answer", |app| hints(app).last().is_some_and(|(_, state, _)| *state == talk::State::Done));
    hints(screen.app()).last().unwrap().2.clone()
}

#[test]
fn the_hints_say_which_model_writes_them_and_what_it_knows() {
    let documents = tempfile::tempdir().unwrap();
    let mut screen = Screen::new(true);
    a_project(&mut screen, documents.path());
    // Until the model has been told, the row names it and says no more: nothing there is a guess.
    connected(&mut screen);
    a_call(&mut screen, Text { is_ready: true, ..Text::default() });
    assert_eq!(known(&mut screen), None);
    assert!(screen.has("Модель: Claude Opus") && !screen.shows("знает"));

    // A call into "Созвоны", a folder of the project "Работа".
    a_call_into(&mut screen, Some(902));
    assert_eq!(known(&mut screen), Some(Known { documents: 2, calls: 3 }), "what the model was really told");
    assert!(screen.has("Модель: Claude Opus"), "who writes the hints, as a screen reader says it");
    assert!(screen.has("знает 2 документа и 3 созвона"), "and the numbers of this call");
    // The control bar is for the hints themselves: it has no room for the row, and shows none of it.
    screen.act(Action::SetBar(true));
    screen.act(Action::ExpandBar(true));
    assert!(screen.app().bar.is_some() && screen.has("Свернуть пульт"));
    assert!(!screen.has("Модель: Claude Opus") && !screen.shows("знает"));
    screen.act(Action::SetBar(false));
    assert!(screen.has("Модель: Claude Opus") && screen.has("знает 2 документа и 3 созвона"), "and it is back");

    // A recording that is taken out of the memory is not told to the next call, and the row says so.
    screen.act(Action::Remember(id(6), false));
    a_call_into(&mut screen, Some(902));
    assert_eq!(known(&mut screen), Some(Known { documents: 2, calls: 2 }));
    assert!(screen.has("знает 2 документа и 2 созвона") && !screen.shows("3 созвона"));

    // "Учёба" is no project, so it has no documents. Nothing in it has been summed up yet.
    a_call_into(&mut screen, Some(903));
    assert_eq!(known(&mut screen), Some(Known::default()));
    assert!(screen.has("знает только этот разговор"));
    // Its lecture is summed up: the next call there knows one earlier call, and still no documents.
    sum_up(&mut screen, &[5]);
    a_call_into(&mut screen, Some(903));
    assert_eq!(known(&mut screen), Some(Known { documents: 0, calls: 1 }));
    assert!(screen.has("знает 1 созвон") && !screen.shows("документ"));
    // The folder becomes a project with documents, and the lecture leaves its memory: only documents are known.
    let library = screen.app().library.clone();
    library.set_project(&id(903), "Курс по сеткам".into(), vec![documents.path().to_owned()]).unwrap();
    library.set_in_project_memory(&id(5), false).unwrap();
    screen.act(Action::OpenLibrary);
    a_call_into(&mut screen, Some(903));
    assert_eq!(known(&mut screen), Some(Known { documents: 2, calls: 0 }));
    // Nothing about earlier calls. "Звук созвона" in the header is another matter.
    assert!(screen.has("знает 2 документа") && !screen.shows("созвонов") && !screen.shows(" и 1 созвон"));

    // A call that goes into no folder knows nothing but itself.
    a_call_into(&mut screen, None);
    assert_eq!(known(&mut screen), Some(Known::default()));
    assert!(screen.has("Модель: Claude Opus") && screen.has("знает только этот разговор"));
}

/// The row is about the model that writes the hints. Where nobody writes any, the panel says what to do about
/// that, and names no model.
#[test]
fn hints_that_nobody_can_write_name_no_model() {
    let mut screen = Screen::new(true);
    a_call(&mut screen, Text { is_ready: true, ..Text::default() });
    assert!(screen.has("Подключить"), "no service is connected, and the panel offers to connect one");
    assert!(!screen.shows("Модель:") && !screen.shows("знает"));

    // Connected, but nobody is signed in to the program of the subscription.
    connected(&mut screen);
    let signed_out = Some(Problem::SignedOut);
    screen.app().talk = Some(Talk::for_test(Text { is_ready: true, ..Text::default() }, Vec::new(), signed_out));
    screen.settle();
    assert!(screen.has("Подключить") && !screen.shows("Модель:") && !screen.shows("знает"));

    // With a model that answers, the row is back.
    a_call_into(&mut screen, None);
    assert!(screen.has("Модель: Claude Opus") && !screen.has("Подключить"));
}

#[test]
fn another_model_chosen_in_the_hints_writes_the_next_hint_and_stays_chosen_after_a_restart() {
    let home = tempfile::tempdir().unwrap();
    let used = Settings { ui_language: Some("ru".into()), dark: Some(true), setup_done: true, ..Settings::default() };
    used.save(&home.path().join("settings.json")).unwrap();
    let saved = || Settings::load(&home.path().join("settings.json"));
    let mut screen = Screen::start(home.path());
    connected(&mut screen);
    let text = call_text(&mut screen);
    a_call(&mut screen, text);
    tell_the_model(&mut screen);
    // Nothing was chosen yet: the call began with the model that the service begins with.
    assert_eq!(model_of_the_call(&mut screen), None);
    assert!(answer_to(&mut screen, "stand-in, which arguments").contains("--model\nopus"));

    // The model that writes the hints already can be chosen once more, and nothing happens: an answer that is
    // being written goes on. The stand-in begins this one and never ends it.
    screen.act(Action::Help(Kind::Aside("Tell me a long story".into())));
    screen.wait("the first words", |app| hints(app).last().is_some_and(|(.., answer)| answer == "Once"));
    screen.click("Модель: Claude Opus");
    let offered = ["Opus", "Sonnet", "Haiku"];
    let marked =
        |screen: &Screen| offered.map(|model| screen.harness.get_by_label(model).accesskit_node().is_selected());
    assert_eq!(marked(&screen), [Some(true), None, None], "the menu lists the models, and marks the one in use");
    screen.click("Opus");
    assert_eq!(hints(screen.app()).last().unwrap().1, talk::State::Writing, "the call was not connected anew");
    assert_eq!(model_of_the_call(&mut screen), None);
    assert!(saved().ai.models.is_empty(), "and nothing was written down");
    screen.act(Action::StopHint);

    screen.click("Модель: Claude Opus");
    screen.click("Sonnet");
    assert!(!screen.has("Haiku"), "a choice closes the menu");
    assert!(screen.has("Модель: Claude Sonnet") && !screen.has("Модель: Claude Opus"), "the row names the new one");
    // It is the model for hints of this service, on disk before the window is closed.
    assert_eq!(screen.app().settings.ai.models["claude"].hints.as_deref(), Some("sonnet"));
    assert_eq!(saved().ai.models["claude"].hints.as_deref(), Some("sonnet"));
    assert_eq!(saved().ai.models["claude"].summary, None, "the model for summaries was not touched");

    // The running call has gone over to it: another program was started, and it knows what was said before.
    assert_eq!(model_of_the_call(&mut screen).as_deref(), Some("sonnet"));
    screen.wait("what the new model is told", |app| app.talk.as_ref().unwrap().known().is_some());
    assert!(screen.has("знает только этот разговор"));
    let told = answer_to(&mut screen, "stand-in, say it back");
    assert!(told.contains("Давай начнём с первого"), "it was told what was said before the change:\n{told}");
    assert!(answer_to(&mut screen, "stand-in, which arguments").contains("--model\nsonnet"));
    drop(screen);

    // The next start of Echo finds the choice, and the next call begins with it.
    let mut screen = Screen::start(home.path());
    assert_eq!(ai::connection(&screen.app().settings, Purpose::Hints).unwrap().model.as_deref(), Some("sonnet"));
    connected(&mut screen);
    a_call(&mut screen, Text { is_ready: true, ..Text::default() });
    tell_the_model(&mut screen);
    assert_eq!(model_of_the_call(&mut screen).as_deref(), Some("sonnet"));
    assert!(screen.has("Модель: Claude Sonnet"));
    screen.click("Модель: Claude Sonnet");
    assert_eq!(marked(&screen), [None, Some(true), None]);
}

/// What the model knows comes from the project of the call, and the words lead to where that can be looked at
/// and changed: the window of the project.
#[test]
fn what_the_model_knows_leads_to_the_window_of_the_project_of_the_call() {
    let documents = tempfile::tempdir().unwrap();
    let mut screen = Screen::new(true);
    a_project(&mut screen, documents.path());
    a_call_into(&mut screen, Some(902));
    let words = "знает 2 документа и 3 созвона";
    assert_eq!(role(&screen, words), Role::Link);
    assert_eq!(screen.said_of(words), "Документы и память проекта", "where it leads, for the pointer and the ear");
    // To the eye it is a link as well: a line under the words, a hand for the pointer, and where it leads.
    let line = painted_under(&mut screen, words);
    assert!(line > 0.25, "a line runs under the words: {line}");
    assert_eq!(pointer_on(&mut screen, words), egui::CursorIcon::PointingHand);
    assert!(screen.shows("Документы и память проекта"), "the pointer rests on the words, and is told");
    screen.click(words);
    // The call goes into "Созвоны", and the documents and the memory belong to the project around it.
    let opened = |screen: &mut Screen| screen.app().project_window.as_ref().map(|window| window.folder.id.clone());
    assert_eq!(opened(&mut screen), Some(id(901)));
    assert!(screen.has("Добавить файлы") && screen.has("Добавить папку"), "the documents are there");
    screen.click("Готово");
    assert!(opened(&mut screen).is_none() && screen.has(words), "and the call is where it was");

    // The keys reach it as well.
    screen.harness.get_by_label(words).focus();
    screen.settle();
    screen.press(Key::Enter);
    assert_eq!(opened(&mut screen), Some(id(901)));
    screen.click("Готово");

    // The window of a project has no room in the control bar, so the big window comes back for it.
    screen.act(Action::SetBar(true));
    assert!(screen.app().bar.is_some() && !screen.has(words));
    screen.act(Action::OpenProject(id(901)));
    assert!(screen.app().bar.is_none());
    assert_eq!(opened(&mut screen), Some(id(901)));
    screen.click("Готово");

    // A folder that is no project keeps a memory of its own, and its window is where it becomes a project.
    sum_up(&mut screen, &[5]);
    a_call_into(&mut screen, Some(903));
    assert_eq!(role(&screen, "знает 1 созвон"), Role::Link);
    screen.click("знает 1 созвон");
    assert_eq!(opened(&mut screen), Some(id(903)));
    screen.click("Готово");

    // A call that goes into no folder has no project to show: the words only say what they say.
    a_call_into(&mut screen, None);
    let words = "знает только этот разговор";
    assert_eq!(role(&screen, words), Role::Label);
    assert_eq!(screen.said_of(words), "", "they promise nothing");
    let line = painted_under(&mut screen, words);
    assert!(line < 0.1, "no line under words that lead nowhere: {line}");
    assert_eq!(pointer_on(&mut screen, words), egui::CursorIcon::Default);
    screen.click(words);
    assert!(opened(&mut screen).is_none() && screen.app().settings_section.is_none(), "and a click does nothing");
}

#[test]
fn a_connection_with_a_single_model_names_it_and_offers_no_menu() {
    let mut screen = Screen::new(true);
    a_call_into(&mut screen, None);
    assert_eq!(role(&screen, "Модель: Claude Opus"), Role::Button, "three models: there is something to choose");

    let model = |id: &str, name: &str| Model { id: id.into(), name: name.into() };
    screen.app().ai.state = State::Ready(vec![model("opus", "Opus")]);
    screen.settle();
    assert_eq!(role(&screen, "Модель: Claude Opus"), Role::Label, "one model: its name, and no button");
    screen.click("Модель: Claude Opus");
    assert!(!screen.has("Opus"), "no menu opens");
    assert!(screen.has("знает только этот разговор"), "what it knows is said all the same");
    // A list that came back empty leaves nothing to choose either.
    screen.app().ai.state = State::Ready(Vec::new());
    screen.settle();
    assert_eq!(role(&screen, "Модель: Claude opus"), Role::Label);

    // With a second model the name is a button again.
    screen.app().ai.state = State::Ready(vec![model("opus", "Opus"), model("haiku", "Haiku")]);
    screen.settle();
    screen.click("Модель: Claude Opus");
    assert!(screen.has("Opus") && screen.has("Haiku"));
    screen.click("Haiku");
    assert_eq!(model_of_the_call(&mut screen).as_deref(), Some("haiku"));
}

/// A service that keeps everybody waiting for its list of models until the test lets it answer. Only one test
/// uses it.
static HELD: AtomicBool = AtomicBool::new(true);
static ASKED: AtomicUsize = AtomicUsize::new(0);
/// Not for ever: a window that waited for the list on its own thread would hang the test, when it should fail it.
const HELD_AT_MOST: Duration = Duration::from_secs(60);

fn slow_service(connection: &Connection) -> anyhow::Result<Vec<Model>> {
    ASKED.fetch_add(1, Ordering::SeqCst);
    let start = Instant::now();
    while HELD.load(Ordering::Acquire) && start.elapsed() < HELD_AT_MOST {
        std::thread::sleep(Duration::from_millis(1));
    }
    // The stand-in for Claude Code says that somebody is signed in, and Echo knows the models of a subscription.
    echo_ai::chat::models(connection)
}

/// Nobody has opened the settings since Echo was started, so the list of models was never asked for. The hints
/// of the first call ask for it: it has the names of the models for people, and it is what the menu offers.
#[test]
fn a_list_of_models_that_is_not_known_yet_is_asked_for_in_the_background_and_then_shown() {
    let mut screen = Screen::new(true);
    screen.app().ai.lister = slow_service;
    screen.app().settings.ai.service = Some("claude".into());
    screen.settle();
    assert_eq!((ASKED.load(Ordering::SeqCst), &screen.app().ai.state), (0, &State::Unknown), "no call, no question");

    let start = Instant::now();
    a_call(&mut screen, Text { is_ready: true, ..Text::default() });
    screen.wait("the question", |_| ASKED.load(Ordering::SeqCst) == 1);
    tell_the_model(&mut screen);
    // The service has not answered, and the window has drawn its next pictures already.
    assert!(start.elapsed() < HELD_AT_MOST, "the window waited for the list");
    assert_eq!(screen.app().ai.state, State::Checking);
    assert!(screen.has("Модель: Claude opus"), "the name the service uses, until its list has a better one");
    screen.click("Модель: Claude opus");
    assert!(screen.has("Список моделей загружается…"), "the menu is open, and says that the list is on its way");
    // Everything can be used meanwhile, the menu itself included: closed and opened again, it asks no second time.
    screen.press(Key::Escape);
    assert!(!screen.has("Список моделей загружается…"));
    assert!(answer_to(&mut screen, "stand-in, which arguments").contains("--model\nopus"), "hints come meanwhile");
    screen.click("Модель: Claude opus");
    assert!(screen.has("Список моделей загружается…") && !screen.has("Sonnet"));
    assert_eq!((ASKED.load(Ordering::SeqCst), &screen.app().ai.state), (1, &State::Checking), "asked once");

    // The answer arrives, and the open menu fills in by itself.
    HELD.store(false, Ordering::Release);
    screen.wait_for("the list", |screen| screen.has("Sonnet"));
    assert!(["Opus", "Sonnet", "Haiku", "Fable"].iter().all(|model| screen.has(model)));
    assert!(!screen.has("Список моделей загружается…"));
    assert!(screen.has("Модель: Claude Opus"), "and the button says the name for people");
    assert_eq!(screen.harness.get_by_label("Opus").accesskit_node().is_selected(), Some(true));
    screen.click("Fable");
    assert_eq!(model_of_the_call(&mut screen).as_deref(), Some("fable"));
    assert!(screen.has("Модель: Claude Fable"));
    // A list that is known is not asked for again, by the menu or by the next call.
    screen.click("Модель: Claude Fable");
    assert!(screen.has("Sonnet"));
    screen.press(Key::Escape);
    a_call(&mut screen, Text { is_ready: true, ..Text::default() });
    assert_eq!((ASKED.load(Ordering::SeqCst), screen.has("Модель: Claude Fable")), (1, true));
}

/// How often the service of the next test has refused, and whether somebody is signed in to it by now. Only one
/// test uses it.
static REFUSED: AtomicUsize = AtomicUsize::new(0);
static SIGNED_IN: AtomicBool = AtomicBool::new(false);

/// A service that wants somebody to be signed in. Its account has more models than a menu can show.
fn service_of_an_account(_: &Connection) -> anyhow::Result<Vec<Model>> {
    if SIGNED_IN.load(Ordering::Acquire) {
        return Ok((0..40).map(|n| Model { id: format!("vendor/model-{n}"), name: format!("Model {n}") }).collect());
    }
    REFUSED.fetch_add(1, Ordering::SeqCst);
    Err(Problem::SignedOut.into())
}

/// The list could not be had the last time somebody asked. The menu says why, and opening it asks once more.
#[test]
fn a_list_of_models_that_could_not_be_had_says_why_and_is_asked_for_again() {
    let mut screen = Screen::new(true);
    a_call_into(&mut screen, None);
    screen.app().ai.lister = service_of_an_account;
    screen.app().ai.state = State::Broken(Problem::SignedOut);
    screen.settle();
    assert_eq!(role(&screen, "Модель: Claude opus"), Role::Button, "the name stays a button: the list may come yet");
    assert_eq!(REFUSED.load(Ordering::SeqCst), 0, "a service that has refused is left alone until somebody asks");

    screen.click("Модель: Claude opus");
    screen.wait("the answer", |app| REFUSED.load(Ordering::SeqCst) == 1 && matches!(app.ai.state, State::Broken(_)));
    assert!(screen.has("Нужно войти в Claude Code"), "what is wrong, in the words of the settings");
    assert!(!screen.has("Список моделей загружается…") && !screen.has("Sonnet"));
    // Left open, the menu does not go on asking.
    screen.settle();
    assert_eq!(REFUSED.load(Ordering::SeqCst), 1);

    // Somebody signs in, in a terminal. The next look at the menu asks again, and the list arrives in the menu
    // that is open: a long one this time, with its search.
    SIGNED_IN.store(true, Ordering::Release);
    screen.press(Key::Escape);
    screen.click("Модель: Claude opus");
    screen.wait_for("the list", |screen| screen.has("Model 3"));
    assert!(!screen.has("Нужно войти в Claude Code") && !screen.has("Список моделей загружается…"));
    assert_eq!(REFUSED.load(Ordering::SeqCst), 1);
    screen.type_text("model 17");
    screen.press(Key::Enter);
    assert_eq!(model_of_the_call(&mut screen).as_deref(), Some("vendor/model-17"));
    assert!(screen.has("Модель: Claude Model 17") && !screen.has("Model 3"));
}

/// A service may call a model by a name that is longer than the panel of the hints is wide.
#[test]
fn a_name_that_is_longer_than_the_panel_is_cut_and_whole_for_the_pointer() {
    const LONG: &str = "Claude Opus 5.5 (self-moderated, extended thinking, preview of December)";
    let place = |screen: &Screen, label: &str| screen.harness.get_by_label(label).rect();
    let mut screen = Screen::new(true);
    a_call_into(&mut screen, None);
    let (button, words) = (place(&screen, "Модель: Claude Opus"), place(&screen, "знает только этот разговор"));
    assert!(button.right() < words.left() && (words.center().y - button.center().y).abs() < 0.5, "side by side");
    assert_eq!(screen.said_of("Модель: Claude Opus"), "", "a name that can be read whole needs no more words");

    let model = |id: &str, name: &str| Model { id: id.into(), name: name.into() };
    screen.app().ai.state = State::Ready(vec![model("opus", "Opus"), model("vendor/long", LONG)]);
    screen.click("Модель: Claude Opus");
    screen.click(LONG);
    screen.wait("what the new model is told", |app| app.talk.as_ref().unwrap().known().is_some());
    // The button at the foot is as wide as the panel lets anything be.
    let name = format!("Модель: {LONG}");
    let (button, panel) = (place(&screen, &name), place(&screen, "Подсказать"));
    assert!((button.left() - panel.left()).abs() < 0.5 && (button.right() - panel.right()).abs() < 0.5, "{button:?}");
    assert_eq!(screen.said_of(&name), LONG, "the whole name, for a pointer that rests on the one that was cut");
    // What the model knows has no room next to such a name, and stands under it.
    let words = place(&screen, "знает только этот разговор");
    assert!(button.bottom() <= words.top() && words.right() <= panel.right(), "{button:?} {words:?}");
    // The menu is still there, and leads back.
    screen.click(&name);
    screen.click("Opus");
    assert!(screen.has("Модель: Claude Opus") && !screen.has(&name));
}

/// A service with hundreds of models: their list is searched here as it is in the settings.
#[test]
fn a_long_list_of_models_is_searched_in_the_hints_as_in_the_settings() {
    let mut screen = Screen::new(true);
    a_call_into(&mut screen, None);
    let models = (0..300).map(|n| Model { id: format!("vendor/model-{n}"), name: format!("Model {n}") }).collect();
    screen.app().ai.state = State::Ready(models);
    screen.app().settings.ai.models.entry("claude".into()).or_default().hints = Some("vendor/model-7".into());
    screen.act(Action::SaveSettings);
    assert!(screen.has("Модель: Claude Model 7"));

    screen.click("Модель: Claude Model 7");
    // The cursor is in the search as soon as the list is open.
    screen.type_text("model 29");
    assert!(screen.has("Model 293") && screen.has("Model 29") && !screen.has("Model 30"), "typing narrows it down");
    screen.click("Model 293");
    assert!(!screen.has("Model 29"), "a choice closes the list");
    assert_eq!(screen.app().settings.ai.models["claude"].hints.as_deref(), Some("vendor/model-293"));
    assert_eq!(model_of_the_call(&mut screen).as_deref(), Some("vendor/model-293"));
    assert!(screen.has("Модель: Claude Model 293"));
    // Enter takes the first model that was found.
    screen.click("Модель: Claude Model 293");
    screen.type_text("model 12");
    screen.press(Key::Enter);
    assert_eq!(model_of_the_call(&mut screen).as_deref(), Some("vendor/model-12"));
    // A list that is closed without a choice forgets what was typed: opened again, it begins with every model.
    screen.click("Модель: Claude Model 12");
    screen.type_text("model 29");
    assert!(!screen.has("Model 0"));
    screen.press(Key::Escape);
    assert!(!screen.has("Model 293") && model_of_the_call(&mut screen).as_deref() == Some("vendor/model-12"));
    screen.click("Модель: Claude Model 12");
    assert!(screen.has("Model 0") && screen.has("Model 1"), "nothing narrows the list down");
}
