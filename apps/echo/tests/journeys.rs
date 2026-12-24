//! The two things Echo is for, from the first click to the library, with every part in its place: the window, the
//! recorder, the text during the call, the queue, the model and the library. Only the outside world is made up:
//! tones instead of voices, and stand-ins for ffmpeg, Whisper and Claude Code (see `crates/echo-stand-in`).

mod common;

use std::path::Path;

use common::{ANSWER, Screen, connected, id, sum_up};
use echo::app::{Action, Call, Mode, Status, View};
use echo::talk;
use echo_capture::Recorder;
use echo_core::tools::Tools;
use echo_core::{Entry, Library, Recording, Speaker};

/// Everything installed, in a folder of this test: its stand-ins can be steered and asked without touching others.
fn tools(dir: &Path) -> Tools {
    let model = dir.join("ggml-large-v3-turbo.bin");
    std::fs::write(&model, "not a model").unwrap();
    Tools {
        ffmpeg: Some(echo_stand_in::place(dir, "ffmpeg")),
        whisper: Some(echo_stand_in::place(dir, "whisper-cli")),
        live: Some(echo_stand_in::place(dir, "whisper-live")),
        vad: Some(model.clone()),
        model: Some(model),
    }
}

fn runs(dir: &Path, program: &str) -> usize {
    std::fs::read_to_string(dir.join(format!("{program}-runs"))).unwrap_or_default().lines().count()
}

fn newest(screen: &mut Screen) -> Entry {
    let id = screen.app().entries[0].id.clone();
    screen.app().library.entry(&id).unwrap()
}

#[test]
fn a_call_from_the_first_click_to_its_summary() {
    let dir = tempfile::tempdir().unwrap();
    // The others begin, and ask something. "Me" answers a moment later.
    let said = "А за сколько дней вы сделаете прототип?\nПрототип сделаем за двенадцать рабочих дней.\n";
    std::fs::write(dir.path().join("whisper-live-says"), said).unwrap();
    let mut screen = Screen::with_tools(true, tools(dir.path()));
    connected(&mut screen);
    screen.app().recorder = Recorder::start_made_up;

    screen.begin_call();
    assert!(screen.has("Остановить") && !screen.has("Начать запись"));
    let folder = match &screen.app().call {
        Some(Call::Running(recording, _)) => recording.dir.clone(),
        _ => unreachable!(),
    };
    assert!(
        folder.join("recording.json").is_file(),
        "from the first moment a crash would leave a call that can be found"
    );

    // Both sides are heard, written down, and the question of the others is answered without anybody asking.
    screen.wait("both sides", |app| {
        let live = app.live.as_ref().unwrap();
        live.call.is_some_and(|track| track.heard) && live.microphone.is_some_and(|track| track.heard)
    });
    // The others begin. When "Me" is written down, in a computer with a lot to do, is not said here: the made-up voices
    // speak in turns, and the text of a phrase may have to wait.
    screen.wait("the text of both sides and the hint", |app| {
        let talk = app.talk.as_ref().unwrap();
        let has_spoken = |speaker| talk.text.phrases.iter().any(|phrase| phrase.speaker == Some(speaker));
        has_spoken(Speaker::Me) && talk.hints.iter().any(|hint| hint.state == talk::State::Done)
    });
    let talk = screen.app().talk.as_ref().unwrap();
    let first = &talk.text.phrases[0];
    let question = "А за сколько дней вы сделаете прототип?";
    assert_eq!((first.speaker, first.text.as_str()), (Some(Speaker::Others), question));
    assert_eq!(talk.hints[0].kind, talk::Kind::Heard("А за сколько дней вы сделаете прототип?".into()));
    assert_eq!(talk.hints[0].answer, ANSWER);
    // Above the hint stands who has written it. This call goes into no folder, so that model knows only the call.
    assert_eq!(talk.known(), Some(talk::Known::default()));
    assert!(screen.has("Модель: Claude Opus") && screen.has("знает только этот разговор"));
    let live = screen.app().live.clone().unwrap();
    assert!(echo::record::warning(screen.app(), &live).is_none(), "nothing to warn about");

    screen.click("Остановить");
    // The text of the call is in the library at once, with its summary on the way. Nobody waits for the exact text.
    // It opens among the recordings, and the mode of the call is free for the next one.
    screen.wait("the entry", |app| matches!(app.view(), View::Entry(_)));
    assert_eq!(screen.app().mode, Mode::Records);
    screen.wait("the exact text and the summary", |app| {
        app.sessions.is_empty() && app.entries.first().is_some_and(|entry| entry.summary.is_some())
    });
    let call = newest(&mut screen);
    assert!(call.is_meeting() && call.file_name.ends_with(".m4a"), "{}", call.file_name);
    // Each side was a track of its own, and each track was written down once more, without hurry.
    let exact: Vec<(Option<Speaker>, &str)> =
        call.segments.iter().map(|phrase| (phrase.speaker, phrase.text.as_str())).collect();
    assert_eq!(exact.len(), 2, "the exact transcript has taken the place of the quick one: {exact:?}");
    assert!(exact.iter().all(|(_, text)| *text == "Точный текст"), "{exact:?}");
    assert!(exact.iter().any(|(speaker, _)| *speaker == Some(Speaker::Me)), "{exact:?}");
    assert!(exact.iter().any(|(speaker, _)| *speaker == Some(Speaker::Others)), "{exact:?}");
    assert_eq!(runs(dir.path(), "whisper"), 2, "once for each side");
    assert_eq!(call.summary.as_ref().map(|summary| summary.text.as_str()), Some(ANSWER));
    // On a slow computer the call lasts longer, and more hints may have come by themselves.
    assert_eq!(call.notes[0].question, "А за сколько дней вы сделаете прототип?", "the hint is kept with the call");
    assert_eq!(call.notes[0].model.as_deref(), Some("Claude Opus"), "and it says who has written it");
    assert!(call.audio_duration.is_some_and(|seconds| seconds > 2.0));
    assert!(screen.app().library.media_path(&call).is_some_and(|sound| sound.is_file()), "the sound is in the library");
    assert!(!folder.join("mic.wav").exists() && !folder.join("system.wav").exists(), "and the raw tracks are gone");
    assert_eq!(screen.names().len(), 8);
    assert!(screen.app().call.is_none() && screen.app().talk.is_none() && screen.app().live.is_none());
}

/// The same call the way it is usually held: the browser is in front, and Echo is its control bar. The recorder,
/// the text and the model go on behind it, and the bar is where the hint is asked for, read, and the call stopped.
#[test]
fn a_call_held_through_its_control_bar_from_the_first_click_to_the_library() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("whisper-live-says"), "Мы посмотрели ваше предложение.\nХорошо.\n").unwrap();
    let mut screen = Screen::with_tools(true, tools(dir.path()));
    connected(&mut screen);
    screen.app().recorder = Recorder::start_made_up;
    // This one is about the button. A hint that comes by itself would open the bar.
    screen.app().settings.ai.auto_hints = false;
    screen.begin_call();

    // The window becomes the bar: its head, and nothing else.
    screen.click("Пульт поверх остальных окон");
    assert!(screen.app().bar.is_some() && screen.size() == egui::vec2(324.0, 48.0));
    assert!(screen.has("Вернуть обычное окно") && screen.has("Подсказать") && screen.has("Остановить запись"));
    // The recording goes on, and the head goes on showing it: both sides are heard, and the time runs.
    screen.wait("both sides", |app| {
        let live = app.live.as_ref().unwrap();
        live.call.is_some_and(|track| track.heard) && live.microphone.is_some_and(|track| track.heard)
    });
    screen.wait("the text", |app| app.talk.as_ref().unwrap().text.phrases.len() >= 2);
    // The time in the head is the time of the recorder: it has left its first second behind.
    screen.wait_for("the time to run", |screen| screen.shows("Идёт запись, ") && !screen.has("Идёт запись, 00:00"));
    assert!(screen.has("Развернуть пульт"), "nobody has asked anything, and nothing has opened");

    // Its button asks, the bar opens, and the answer is written into it while the call goes on.
    screen.click("Подсказать");
    assert!(screen.has("Свернуть пульт") && screen.has("Что сказать сейчас"));
    // The words come before the end of the answer, and only an answer that has ended can be copied.
    screen.wait_for("the answer", |screen| screen.shows("Всё решили") && screen.has("Скопировать"));
    assert!(screen.size().y > 150.0, "{:?}", screen.size());
    assert!(matches!(screen.app().call, Some(Call::Running(..))), "and the call is still being recorded");

    // The red button ends the call. The big window is back, and the call goes on to the library with its hint.
    screen.click("Остановить запись");
    assert!(screen.app().bar.is_none() && screen.size() == egui::vec2(1300.0, 750.0));
    screen.wait("the entry", |app| matches!(app.view(), View::Entry(_)));
    screen.wait("the exact text and the summary", |app| {
        app.sessions.is_empty() && app.entries.first().is_some_and(|entry| entry.summary.is_some())
    });
    let call = newest(&mut screen);
    assert!(call.is_meeting() && call.segments.len() == 2, "{:?}", call.segments);
    assert_eq!(call.notes.len(), 1, "the hint that was asked for in the bar is kept with the call");
    assert_eq!(call.notes[0].answer, ANSWER);
    assert!(screen.app().call.is_none() && screen.app().talk.is_none() && screen.app().live.is_none());
    // The next call begins with its bar as this one was left: open.
    assert!(screen.app().settings.bar.expanded);
}

/// A project remembers its calls for the model of the next one. What the user has taken out of that memory never
/// reaches a model. The stand-in for Claude Code says back what it was told, word for word.
#[test]
fn a_call_in_a_project_tells_the_model_what_the_project_remembers() {
    let dir = tempfile::tempdir().unwrap();
    // Nobody asks anything in this call, so the only question is the one that is typed below.
    std::fs::write(dir.path().join("whisper-live-says"), "Добрый день.\nЗдравствуйте.\n").unwrap();
    let mut screen = Screen::with_tools(true, tools(dir.path()));
    connected(&mut screen);
    screen.app().recorder = Recorder::start_made_up;
    // What the model is told is asked for here. A hint that comes by itself would answer with something else.
    screen.app().settings.ai.auto_hints = false;

    // "Работа" is a project with one document. Two recordings lie in "Созвоны" inside it, and the interview joins
    // them in the project itself. The lecture is in "Учёба", which is no project.
    let brief = dir.path().join("Бриф.txt");
    std::fs::write(&brief, "Срок 12 дней").unwrap();
    let library = screen.app().library.clone();
    library.set_project(&id(901), "Редизайн карточки товара".into(), vec![brief]).unwrap();
    library.move_to_folder(&id(2), Some(&id(901))).unwrap();
    sum_up(&mut screen, &[1, 2, 5, 6]);
    // The user takes the oldest one out, with the switch of that recording.
    screen.act(Action::Show(View::Entry(id(6))));
    screen.click("В памяти проекта");
    assert!(!library.entry(&id(6)).unwrap().in_project_memory);

    // The next call of the project is recorded into "Созвоны": the folder that is chosen in the list is the one
    // that the form of a call begins with.
    screen.choose("Созвоны");
    screen.click("Эфир");
    assert!(screen.has("    Созвоны"), "the form names the folder, one step inside its project");
    screen.begin_call();
    screen.act(Action::Help(talk::Kind::Aside("stand-in, say it back".into())));
    screen.wait("the answer", |app| {
        let hints = &app.talk.as_ref().unwrap().hints;
        hints.last().is_some_and(|hint| hint.state == talk::State::Done)
    });
    let talk = screen.app().talk.as_ref().unwrap();
    let told = talk.hints.last().unwrap().answer.clone();
    assert!(told.starts_with("# Project: Работа\n\nРедизайн карточки товара\n"), "{told}");
    assert!(told.contains("\n## Бриф.txt\nСрок 12 дней\n"), "the document of the project:\n{told}");
    let place = |words: &str| told.find(words).unwrap_or_else(|| panic!("{words:?} is missing in:\n{told}"));
    let (first, second) = (
        place("\n## Созвон по редизайну, 2026-12-22\n## Кратко\nИтоги записи 1: берём первый вариант."),
        place("\n## Интервью с пользователем, 2026-12-22\n## Кратко\nИтоги записи 2: берём первый вариант."),
    );
    assert!(place("# Notes from earlier calls of this project, the newest first") < first && first < second, "{told}");
    assert!(!told.contains("Планёрка") && !told.contains("Итоги записи 6"), "taken out of the memory:\n{told}");
    assert!(!told.contains("Лекция") && !told.contains("Итоги записи 5"), "of no project:\n{told}");
    // The numbers for the screen are the numbers of what was told, and the hints show them next to the name of the
    // model that writes them.
    assert_eq!(talk.known(), Some(talk::Known { documents: 1, calls: 2 }));
    assert!(screen.has("Модель: Claude Opus") && screen.has("знает 1 документ и 2 созвона"));
    // Another model is chosen there in the middle of the call. The call goes on with it, and it is told the same.
    screen.click("Модель: Claude Opus");
    screen.click("Haiku");
    screen.wait("what the new model is told", |app| app.talk.as_ref().unwrap().known().is_some());
    let talk = screen.app().talk.as_ref().unwrap();
    assert_eq!(talk.connection().unwrap().model.as_deref(), Some("haiku"));
    assert_eq!(talk.known(), Some(talk::Known { documents: 1, calls: 2 }));
    assert!(screen.has("Модель: Claude Haiku") && screen.has("знает 1 документ и 2 созвона"));
    // What it knows leads to the project of the call, which is recorded into a folder inside that project.
    screen.click("знает 1 документ и 2 созвона");
    assert_eq!(screen.app().project_window.as_ref().map(|window| window.folder.id.clone()), Some(id(901)));
    screen.click("Готово");
    assert!(matches!(screen.app().call, Some(Call::Running(..))), "and the call goes on meanwhile");

    // This call ends in the same folder, and once it is summed up the project remembers it as well.
    screen.click("Остановить");
    screen.wait("the call in the library", |app| {
        app.call.is_none()
            && app.sessions.is_empty()
            && app.entries.first().is_some_and(|entry| entry.summary.is_some())
    });
    let call = newest(&mut screen);
    assert_eq!((call.folder_id.as_deref(), call.in_project_memory), (Some(id(902).as_str()), true));
    let app = screen.app();
    assert_eq!(app.meta.remembers(&call).map(|project| project.name.as_str()), Some("Работа"));
    let remembered: Vec<&str> = app
        .meta
        .memory(&id(901), app.entries.iter().map(|entry| entry.as_ref()))
        .map(|entry| entry.base_name())
        .collect();
    assert_eq!(
        remembered.len(),
        3,
        "the new call and the two from before, not the one that was taken out: {remembered:?}"
    );
    assert!(!remembered.contains(&"Планёрка"));
}

/// A folder that is no project remembers its own calls, as it did before a recording could be taken out of a memory.
/// There are no documents then, and the numbers for the screen say so.
#[test]
fn a_call_in_a_folder_that_is_no_project_tells_the_model_about_the_earlier_calls_of_that_folder() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("whisper-live-says"), "Добрый день.\nЗдравствуйте.\n").unwrap();
    let mut screen = Screen::with_tools(true, tools(dir.path()));
    connected(&mut screen);
    screen.app().recorder = Recorder::start_made_up;
    // What the model is told is asked for here. A hint that comes by itself would answer with something else.
    screen.app().settings.ai.auto_hints = false;

    // Nothing in the made-up library is a project. "Созвоны" holds two recordings, and the voice note joins them.
    // The lecture is in another folder, "Учёба", and the interview in none.
    let library = screen.app().library.clone();
    library.move_to_folder(&id(3), Some(&id(902))).unwrap();
    sum_up(&mut screen, &[1, 2, 3, 5, 6]);
    // The user takes the voice note out, with the switch that a recording in a folder has.
    screen.act(Action::Show(View::Entry(id(3))));
    screen.click("В памяти проекта");
    assert!(!library.entry(&id(3)).unwrap().in_project_memory);

    screen.app().settings.call_folder = Some(id(902));
    screen.begin_call();
    screen.act(Action::Help(talk::Kind::Aside("stand-in, say it back".into())));
    screen.wait("the answer", |app| {
        let hints = &app.talk.as_ref().unwrap().hints;
        hints.last().is_some_and(|hint| hint.state == talk::State::Done)
    });
    let talk = screen.app().talk.as_ref().unwrap();
    let told = talk.hints.last().unwrap().answer.clone();
    assert!(told.starts_with("# Notes from earlier calls"), "no project and no documents come first:\n{told}");
    let place = |words: &str| told.find(words).unwrap_or_else(|| panic!("{words:?} is missing in:\n{told}"));
    let (first, second) = (
        place("\n## Созвон по редизайну, 2026-12-22\n## Кратко\nИтоги записи 1: берём первый вариант."),
        place("\n## Планёрка, 2026-12-07\n## Кратко\nИтоги записи 6: берём первый вариант."),
    );
    assert!(first < second, "the newest first:\n{told}");
    assert!(
        !told.contains("Голосовая заметка") && !told.contains("Итоги записи 3"),
        "taken out of the memory:\n{told}"
    );
    assert!(!told.contains("Лекция") && !told.contains("Итоги записи 5"), "of another folder:\n{told}");
    assert!(!told.contains("Интервью") && !told.contains("Итоги записи 2"), "of no folder:\n{told}");
    assert_eq!(talk.known(), Some(talk::Known { documents: 0, calls: 2 }));
    assert!(screen.has("знает 2 созвона"), "the hints say what the model knows: no documents, so none are named");

    // This call ends in the same folder, and once it is summed up the folder remembers it as well.
    screen.click("Остановить");
    screen.wait("the call in the library", |app| {
        app.call.is_none()
            && app.sessions.is_empty()
            && app.entries.first().is_some_and(|entry| entry.summary.is_some())
    });
    let call = newest(&mut screen);
    let app = screen.app();
    assert_eq!(app.meta.remembers(&call).map(|folder| folder.name.as_str()), Some("Созвоны"));
    assert_eq!(app.meta.memory(&id(902), app.entries.iter().map(|entry| entry.as_ref())).count(), 3);
}

#[test]
fn a_dropped_file_becomes_a_transcript() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = Screen::with_tools(false, tools(dir.path()));
    let lecture = dir.path().join("Лекция о сетках.MP4");
    std::fs::write(&lecture, "a film").unwrap();
    let before = runs(dir.path(), "whisper");

    screen.drop_files(std::slice::from_ref(&lecture));
    assert!(matches!(screen.app().view(), View::Session(_)), "the progress is shown, in the mode for files");
    screen.wait("the text", |app| matches!(app.view(), View::Entry(_)));
    let entry = newest(&mut screen);
    assert_eq!(entry.file_name, "Лекция о сетках.MP4");
    assert_eq!(entry.segments.len(), 1);
    assert_eq!(entry.segments[0].text, "Точный текст");
    assert_eq!(entry.detected_language.as_deref(), Some("Russian"));
    assert!(!entry.is_meeting() && entry.summary.is_none(), "a file is not summed up unless somebody asks for it");
    assert!(screen.app().sessions.is_empty());
    assert_eq!(runs(dir.path(), "whisper"), before + 1, "once, and not for every look at it");
    assert!(lecture.is_file(), "the file of the user stays where it was");
    assert!(screen.shows("Точный текст"), "and the text is on the screen");
    // A film is shown, too. Its picture comes straight from ffmpeg, which once left a file with an odd name here.
    assert!(!Path::new("pipe:1").exists(), "nothing is written next to the program");
}

/// The computer is switched off in the middle of a call: Echo is ended without a question and has a moment to
/// leave things in order. The next start finds the call and makes an entry of it.
#[test]
fn a_call_cut_off_by_the_end_of_echo_is_in_the_library_after_the_next_start() {
    let (dir, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut screen = Screen::start(home.path());
    screen.app().tools = tools(dir.path());
    screen.app().recorder = Recorder::start_made_up;
    screen.act(Action::StartRecording);
    screen.wait("the recorder", |app| matches!(app.call, Some(Call::Running(..))));
    screen.wait("some sound", |app| app.live.as_ref().is_some_and(|live| live.elapsed.as_secs_f64() > 1.5));

    let asked = std::time::Instant::now();
    eframe::App::on_exit(screen.app());
    assert!(asked.elapsed() < std::time::Duration::from_secs(4), "the system does not wait for long");
    assert!(screen.app().call.is_none());
    drop(screen);

    let library = Library::at(home.path().join("library"));
    let found = Recording::unfinished(&library);
    assert_eq!(found.len(), 1, "the call waits to be finished");
    assert!(found[0].duration.is_some_and(|seconds| seconds > 1.0), "{:?}", found[0].duration);
    for track in ["mic.wav", "system.wav"] {
        let sound = std::fs::read(found[0].dir.join(track)).unwrap();
        assert!(sound.starts_with(b"RIFF") && sound.len() > 40_000, "{track}: {} bytes", sound.len());
    }
    drop(found);

    // The next start, on a computer where the programs cannot be started yet. The call is not lost by that either.
    let mut screen = Screen::start(home.path());
    screen.wait("the failed try", |app| app.sessions.iter().any(|session| matches!(session.status, Status::Failed(_))));
    assert_eq!(screen.app().sessions.len(), 1);
    screen.app().tools = tools(dir.path());
    let session = screen.app().sessions[0].id.clone();
    screen.act(Action::Retry(session));
    screen.wait("the call in the library", |app| {
        app.sessions.is_empty() && app.entries.first().is_some_and(|entry| entry.transcription_duration.is_some())
    });
    let call = newest(&mut screen);
    assert!(call.is_meeting() && call.segments.iter().all(|phrase| phrase.text == "Точный текст"));
    assert!(screen.app().library.media_path(&call).is_some_and(|sound| sound.is_file()));
    assert!(Recording::unfinished(&library).is_empty(), "nothing is left to be finished");
    assert_eq!(screen.names().len(), 8);
}
