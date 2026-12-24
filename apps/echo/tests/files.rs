//! Files on their way to becoming text: what is taken, what is refused, and what a running job lets the user do.

mod common;

use std::path::PathBuf;

use common::{Screen, id};
use echo::app::{Action, Mode, Status, View};
use echo_core::queue::{Event, Source};
use echo_core::tools::Tools;
use egui::ViewportCommand;
use egui_kittest::kittest::Queryable as _;

/// Programs that are "installed" but can never be started, so a job fails at once and nothing real is run.
fn broken_tools(dir: &std::path::Path) -> Tools {
    let missing = |name: &str| Some(dir.join("nowhere").join(name));
    Tools {
        ffmpeg: missing("ffmpeg"),
        whisper: missing("whisper-cli"),
        live: None,
        model: missing("model.bin"),
        vad: None,
    }
}

fn files(dir: &std::path::Path, names: &[&str]) -> Vec<PathBuf> {
    names
        .iter()
        .map(|name| {
            let file = dir.join(name);
            std::fs::write(&file, "not really sound").unwrap();
            file
        })
        .collect()
}

fn session_names(screen: &mut Screen) -> Vec<String> {
    screen.app().sessions.iter().map(|session| session.name.clone()).collect()
}

#[test]
fn only_sound_and_video_are_taken() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = Screen::with_tools(true, broken_tools(dir.path()));

    screen.act(Action::AddFiles(files(dir.path(), &["Заметки.txt"])));
    assert!(screen.shows("\"Заметки.txt\" — неподдерживаемый формат"));
    assert!(screen.app().sessions.is_empty() && screen.app().view() == View::Records, "nothing has changed");

    // A folder is not a recording, whatever its name ends with.
    let folder = dir.path().join("Папка.mp3");
    std::fs::create_dir(&folder).unwrap();
    let mut nothing = files(dir.path(), &["Таблица.xlsx", "без расширения"]);
    nothing.extend([folder, dir.path().join("Такого файла нет.wav")]);
    screen.act(Action::AddFiles(nothing));
    assert!(screen.shows("4 файла не поддерживаются"), "the reason is told");
    assert!(screen.shows("mp3"), "and what would be taken instead");
    assert!(screen.app().sessions.is_empty());

    // Capital letters in the ending are the same format, and one bad file does not hold back the good ones.
    screen.act(Action::AddFiles(files(dir.path(), &["Интервью.MP3", "Сканы.pdf", "Лекция.Mov"])));
    assert_eq!(session_names(&mut screen), ["Интервью.MP3", "Лекция.Mov"]);
    assert!(screen.shows("1 файл пропущен"));
    let first = screen.app().sessions[0].id.clone();
    assert_eq!(screen.app().view(), View::Session(first), "the first one is shown");
    assert_eq!(screen.app().mode, Mode::Media, "in the mode for files");
}

#[test]
fn files_dropped_on_the_window_arrive_like_chosen_ones() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = Screen::with_tools(false, broken_tools(dir.path()));
    // On whatever screen the user is.
    screen.act(Action::Show(View::Entry(id(1))));
    screen.drop_files(&files(dir.path(), &["Созвон с подрядчиком.m4a"]));
    assert_eq!(session_names(&mut screen), ["Созвон с подрядчиком.m4a"]);
    assert!(matches!(screen.app().view(), View::Session(_)), "the window goes to the file and shows its progress");
    // The recording that was open is still open in its own mode.
    screen.click("Записи");
    assert_eq!(screen.app().view(), View::Entry(id(1)));
}

/// On a new computer there is no model yet. A job would only fail then, with the words of a program.
#[test]
fn nothing_is_started_before_the_model_is_there() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = Screen::with_tools(true, Tools { model: None, ..broken_tools(dir.path()) });
    let good = files(dir.path(), &["Интервью.mp3"]);

    screen.act(Action::Show(View::Entry(id(2))));
    screen.drop_files(&good);
    assert!(screen.app().sessions.is_empty(), "nothing is queued");
    assert!(screen.shows("Сначала скачайте модель распознавания"));
    assert_eq!(screen.app().view(), View::Media, "the button for it is on this screen");
    assert!(screen.has("Скачать модель распознавания (1.6 ГБ)"));

    // The same for a recording that waits for its text, and for another try.
    let failed = screen.app().add_session_for_test("Интервью.mp3", Source::File(good[0].clone()));
    screen.app().on_event(&failed, Event::Failed("the Whisper model is not downloaded".into()));
    for action in [Action::Transcribe(id(2)), Action::Retry(failed.clone())] {
        screen.act(Action::Show(View::Entry(id(2))));
        screen.act(action);
        assert_eq!(screen.app().view(), View::Media);
        assert_eq!(session_names(&mut screen), ["Интервью.mp3"], "nothing new is queued");
    }

    // A broken installation is told apart from a missing model.
    screen.app().tools.ffmpeg = None;
    screen.act(Action::AddFiles(good));
    assert!(screen.shows("Для транскрипции не хватает: ffmpeg, модель Whisper"));
    assert!(!screen.has("Скачать модель распознавания (1.6 ГБ)"), "a download would not help");
}

#[test]
fn a_running_job_is_cancelled_only_after_a_question() {
    let mut screen = Screen::new(true);
    let session = screen.app().add_session_for_test("Вебинар.mp4", Source::File("Вебинар.mp4".into()));
    let cancel = screen.app().session(&session).unwrap().cancel.clone();
    screen.app().on_event(&session, Event::Started);
    screen.act(Action::Show(View::Session(session.clone())));

    // There are two ways to ask for it: the cross in the list on the left, and the button under the progress.
    screen.click_first("Отмена");
    assert!(screen.shows("\"Вебинар.mp4\" прекратит обработку"), "the question names the file");
    screen.click("Продолжить");
    assert!(!cancel.is_cancelled() && screen.app().session(&session).is_some(), "backing out changes nothing");

    screen.click_last("Отмена");
    assert!(screen.has("Продолжить"));
    screen.press(egui::Key::Escape);
    assert!(!screen.has("Продолжить") && !cancel.is_cancelled(), "Escape is a no");

    screen.click_last("Отмена");
    screen.click_last("Отменить транскрипцию?");
    assert!(cancel.is_cancelled(), "the program is told to stop");
    assert!(screen.app().sessions.is_empty());
    assert_eq!(screen.app().view(), View::Media, "the place for the next file");

    // What the job still reports after that changes nothing.
    screen.app().on_event(&session, Event::Fraction { fraction: 0.9, eta: None });
    screen.app().on_event(&session, Event::Cancelled);
    screen.settle();
    assert!(screen.app().sessions.is_empty() && screen.app().view() == View::Media);
}

#[test]
fn a_failed_job_can_be_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = Screen::with_tools(true, broken_tools(dir.path()));
    let file = files(dir.path(), &["Лекция.wav"]).remove(0);
    let session = screen.app().add_session_for_test("Лекция.wav", Source::File(file));
    screen.app().on_event(&session, Event::Started);
    screen.app().on_event(&session, Event::Failed("ffmpeg: Invalid data found when processing input".into()));
    screen.act(Action::Show(View::Session(session.clone())));
    assert!(screen.shows("Invalid data found"), "the reason can be read");
    assert_eq!(
        screen.app().session(&session).unwrap().status,
        Status::Failed("ffmpeg: Invalid data found when processing input".into())
    );

    screen.click("Повторить");
    assert!(screen.app().session(&session).is_none(), "the failed try is gone");
    assert_eq!(session_names(&mut screen), ["Лекция.wav"], "and a new one has taken its place");
    let again = screen.app().sessions[0].id.clone();
    assert_eq!(screen.app().view(), View::Session(again));
}

#[test]
fn a_finished_job_shows_its_text_only_to_those_who_were_waiting_for_it() {
    let mut screen = Screen::new(true);
    let library = screen.app().library.clone();
    let ready = |screen: &mut Screen, name: &str, hour: u32| {
        let session = screen.app().add_session_for_test(name, Source::File(name.into()));
        screen.app().on_event(&session, Event::Started);
        let mut entry = library.entry(&id(3)).unwrap();
        (entry.id, entry.file_name) = (echo_core::model::new_id(), name.to_owned());
        entry.created_at = format!("2026-12-23T{hour}:00:00.000Z");
        library.add(&entry).unwrap();
        (session, entry)
    };

    // Watched: the text takes the place of the progress.
    let (session, entry) = ready(&mut screen, "Первый.m4a", 10);
    screen.act(Action::Show(View::Session(session.clone())));
    screen.app().on_event(&session, Event::Done(Box::new(entry.clone())));
    screen.settle();
    assert_eq!(screen.app().view(), View::Entry(entry.id.clone()), "among the recordings");
    assert_eq!(screen.names()[0], "Первый.m4a", "the newest is on top");

    // Not watched: the user stays where they are, and the entry appears in the list.
    let (session, second) = ready(&mut screen, "Второй.m4a", 11);
    screen.app().on_event(&session, Event::Done(Box::new(second)));
    screen.settle();
    assert_eq!(screen.app().view(), View::Entry(entry.id));
    assert_eq!(screen.names()[..2], ["Второй.m4a", "Первый.m4a"]);
    assert!(screen.app().sessions.is_empty());
}

/// Closing the window would end the program that makes the text, and half an hour of work with it.
#[test]
fn closing_the_window_asks_first_while_a_text_is_being_made() {
    let mut screen = Screen::new(true);
    let closes = |commands: &[ViewportCommand]| commands.contains(&ViewportCommand::Close);
    let session = screen.app().add_session_for_test("Вебинар.mp4", Source::File("Вебинар.mp4".into()));
    screen.app().on_event(&session, Event::Started);

    let commands = screen.close();
    assert!(commands.contains(&ViewportCommand::CancelClose), "{commands:?}");
    assert!(commands.contains(&ViewportCommand::Focus), "the question has to be seen");
    assert!(screen.shows("Транскрипция в процессе"));
    screen.click_last("Отмена");
    assert!(screen.app().session(&session).is_some());

    // Once more, and this time for good.
    screen.close();
    let commands = screen.commands_after(|screen| screen.harness.get_by_label("Закрыть").click());
    assert!(closes(&commands), "{commands:?}");
    let commands = screen.close();
    assert!(!commands.contains(&ViewportCommand::CancelClose), "the answer was given: {commands:?}");
}

#[test]
fn a_window_with_nothing_to_lose_closes_at_once() {
    let mut screen = Screen::new(true);
    assert!(screen.close().is_empty());
    // A job that has failed is nothing to wait for.
    let session = screen.app().add_session_for_test("Вебинар.mp4", Source::File("Вебинар.mp4".into()));
    screen.app().on_event(&session, Event::Failed("no luck".into()));
    assert!(screen.close().is_empty());
}

/// A message at the bottom of the window stays long enough to be read, and then makes room.
#[test]
fn a_message_goes_away_by_itself_and_a_newer_one_takes_its_place() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = Screen::with_tools(true, broken_tools(dir.path()));
    screen.act(Action::AddFiles(files(dir.path(), &["Заметки.txt"])));
    assert!(screen.shows("\"Заметки.txt\" — неподдерживаемый формат"));
    screen.act(Action::AddFiles(files(dir.path(), &["Таблица.xlsx"])));
    assert!(screen.shows("\"Таблица.xlsx\" — неподдерживаемый формат") && !screen.shows("Заметки.txt"));
    // Each step is a quarter of a second on the clock of the window.
    screen.harness.run_steps(12);
    assert!(screen.shows("Таблица.xlsx"), "three seconds are not enough to read it");
    screen.harness.run_steps(20);
    assert!(!screen.shows("Таблица.xlsx"), "after eight seconds it is in the way");
}
