//! A finished recording on the screen: with text, without it, and without its sound.

mod common;

use common::{ANSWER, Screen, connected, id};
use echo::EchoApp;
use echo::app::{Action, View};
use echo::study::Tab;
use echo_ai::chat::Problem;
use echo_core::tools::Tools;
use egui_kittest::kittest::Queryable as _;

/// A recording whose sound is in the library and whose text was never made, as after a call on a new computer.
fn without_text(screen: &mut Screen) -> String {
    let library = screen.app().library.clone();
    let mut entry = library.entry(&id(3)).unwrap();
    entry.id = echo_core::model::new_id();
    entry.file_name = "Созвон без текста.m4a".into();
    entry.created_at = "2026-12-22T11:00:00.000Z".into();
    (entry.segments, entry.transcription_duration, entry.summary) = (Vec::new(), None, None);
    library.add(&entry).unwrap();
    std::fs::write(library.media_dir().join(format!("{}.m4a", entry.id)), "").unwrap();
    screen.act(Action::OpenLibrary);
    entry.id
}

#[test]
fn a_recording_without_text_offers_to_make_it() {
    let mut screen = Screen::new(true);
    let entry = without_text(&mut screen);
    screen.click("Созвон без текста.m4a");
    assert!(screen.shows("Текста пока нет") && screen.shows("Звук сохранён"));
    assert!(!screen.has("Итоги"), "there is nothing to sum up yet");

    screen.click("Сделать текст");
    assert!(matches!(screen.app().view, View::Session(_)), "the work is shown");
    assert_eq!(screen.app().sessions[0].name, "Созвон без текста.m4a");
    assert!(screen.app().entry(&entry).is_some(), "and the recording stays in the list meanwhile");
}

#[test]
fn without_the_model_the_button_says_what_is_missing() {
    let mut screen = Screen::with_tools(true, Tools { model: None, ..common::installed() });
    without_text(&mut screen);
    screen.click("Созвон без текста.m4a");
    screen.click("Сделать текст");
    assert!(screen.shows("Сначала скачайте модель распознавания"));
    assert!(screen.app().sessions.is_empty());
    assert!(screen.has("Скачать модель распознавания (1.6 ГБ)"), "and the way out is on the screen");
}

#[test]
fn a_recording_in_which_nobody_spoke_says_so() {
    let mut screen = Screen::new(true);
    let entry = without_text(&mut screen);
    let library = screen.app().library.clone();
    let mut silent = library.entry(&entry).unwrap();
    silent.transcription_duration = Some(4.2);
    library.add(&silent).unwrap();
    screen.act(Action::OpenLibrary);
    screen.click("Созвон без текста.m4a");
    assert!(screen.shows("В этой записи не нашлось речи"));
    assert!(!screen.shows("Текста пока нет"));
}

#[test]
fn a_recording_whose_sound_is_gone_can_still_be_read() {
    let mut screen = Screen::new(true);
    // Only the first recording of the made-up library has a file with sound.
    screen.click("Интервью с пользователем.m4a");
    assert!(screen.shows("Медиафайл недоступен"));
    assert!(!screen.has("Слушать"), "nothing to play, so no player");
    let words = screen.app().entry(&id(2)).unwrap().segments[0].text.trim().to_owned();
    assert!(screen.shows(&words[..words.floor_char_boundary(20)]), "the text is there");

    screen.click("Созвон по редизайну.m4a");
    assert!(!screen.shows("Медиафайл недоступен") && screen.has("Слушать"));
}

/// Whoever looks at the summary of one recording and opens another one sees that one's own parts.
#[test]
fn every_recording_opens_with_parts_that_it_has() {
    let mut screen = Screen::new(true);
    let entry = without_text(&mut screen);
    screen.act(Action::Show(View::Entry(id(1))));
    screen.click("Вопросы");
    assert_eq!(screen.app().tab, Tab::Questions);
    screen.act(Action::Show(View::Entry(entry)));
    assert!(screen.shows("Текста пока нет"), "a recording without text has no questions to show");
    // Deleted while it is open, from another place.
    let library = screen.app().library.clone();
    let open = screen.app().view.clone();
    let View::Entry(open) = open else { panic!("an entry is open") };
    library.delete(&open).unwrap();
    screen.act(Action::OpenLibrary);
    assert_eq!(screen.app().view, View::Drop);
}

fn problem(app: &EchoApp) -> Option<Problem> {
    app.studies.get(&id(1))?.asked.as_ref()?.problem.clone()
}

fn notes(app: &EchoApp) -> Vec<(String, String)> {
    let entry = app.library.entry(&id(1)).unwrap();
    entry.notes.into_iter().map(|note| (note.question, note.answer)).collect()
}

/// The stand-in for Claude Code refuses a question with "limit" in it, and ends when it reads "crash".
#[test]
fn a_question_that_fails_says_why_and_the_next_one_is_answered() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    screen.act(Action::Show(View::Entry(id(1))));
    screen.click("Вопросы");

    // Typed and sent with Enter, the way it is done by hand. The search field comes first, this one last.
    screen.harness.get_all_by_role(egui::accesskit::Role::TextInput).last().unwrap().focus();
    screen.settle();
    screen.type_text("What is my limit?");
    screen.press(egui::Key::Enter);
    screen.wait("the refusal", |app| problem(app).is_some());
    assert_eq!(problem(screen.app()), Some(Problem::Said("You have hit your limit".into())));
    assert!(screen.shows("You have hit your limit"), "in the words of the service");
    assert!(notes(screen.app()).is_empty(), "a refusal is not an answer worth keeping");

    screen.act(Action::AskAbout(id(1), "Какие задачи на мне?".into()));
    screen.wait("the answer", |app| !notes(app).is_empty());
    assert_eq!(notes(screen.app()), [("Какие задачи на мне?".to_owned(), ANSWER.to_owned())]);

    // The program of the subscription ends in the middle of the conversation.
    screen.act(Action::AskAbout(id(1), "Please crash now".into()));
    screen.wait("the end of the program", |app| problem(app).is_some());
    assert_eq!(notes(screen.app()).len(), 1);
    screen.act(Action::AskAbout(id(1), "О чём не договорились?".into()));
    screen.wait("the next answer", |app| notes(app).len() == 2);
    assert_eq!(notes(screen.app())[1].0, "О чём не договорились?");
}

/// Somebody asks a second question before the first one is answered. Only the newest counts.
#[test]
fn a_new_question_takes_the_place_of_one_that_is_still_being_answered() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    screen.act(Action::Show(View::Entry(id(1))));
    // The stand-in begins this answer and never ends it.
    screen.act(Action::AskAbout(id(1), "Tell me a long story".into()));
    screen.wait("the first words", |app| {
        app.studies.get(&id(1)).and_then(|study| study.asked.as_ref()).is_some_and(|answer| answer.text == "Once")
    });
    screen.act(Action::AskAbout(id(1), "Какие задачи на мне?".into()));
    screen.wait("the answer", |app| !notes(app).is_empty());
    assert_eq!(notes(screen.app()), [("Какие задачи на мне?".to_owned(), ANSWER.to_owned())]);
    assert!(problem(screen.app()).is_none());
}
