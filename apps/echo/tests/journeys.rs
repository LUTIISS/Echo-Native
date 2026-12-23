//! The two things Echo is for, from the first click to the library, with every part in its place: the window, the
//! recorder, the text during the call, the queue, the model and the library. Only the outside world is made up:
//! tones instead of voices, and stand-ins for ffmpeg, Whisper and Claude Code (see `crates/echo-stand-in`).

mod common;

use std::path::Path;

use common::{ANSWER, Screen, connected};
use echo::app::{Action, Call, Status, View};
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

    screen.click("Записать созвон");
    screen.click("Начать запись");
    screen.wait("the recorder", |app| matches!(app.call, Some(Call::Running(..))));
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
    screen.wait("the text and the hint", |app| {
        let talk = app.talk.as_ref().unwrap();
        talk.text.phrases.len() >= 2 && talk.hints.iter().any(|hint| hint.state == talk::State::Done)
    });
    let talk = screen.app().talk.as_ref().unwrap();
    let heard: Vec<(Speaker, String)> =
        talk.text.phrases.iter().take(2).map(|phrase| (phrase.speaker.unwrap(), phrase.text.clone())).collect();
    assert_eq!(
        heard,
        [
            (Speaker::Others, "А за сколько дней вы сделаете прототип?".to_owned()),
            (Speaker::Me, "Прототип сделаем за двенадцать рабочих дней.".to_owned())
        ]
    );
    assert_eq!(talk.hints[0].kind, talk::Kind::Heard("А за сколько дней вы сделаете прототип?".into()));
    assert_eq!(talk.hints[0].answer, ANSWER);
    let live = screen.app().live.clone().unwrap();
    assert!(echo::record::warning(screen.app(), &live).is_none(), "nothing to warn about");

    screen.click("Остановить");
    // The text of the call is in the library at once, with its summary on the way. Nobody waits for the exact text.
    screen.wait("the entry", |app| matches!(app.view, View::Entry(_)));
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
    assert_eq!(call.notes.len(), 1, "the hint is kept with the call");
    assert_eq!(call.notes[0].question, "А за сколько дней вы сделаете прототип?");
    assert!(call.audio_duration.is_some_and(|seconds| seconds > 2.0));
    assert!(screen.app().library.media_path(&call).is_some_and(|sound| sound.is_file()), "the sound is in the library");
    assert!(!folder.join("mic.wav").exists() && !folder.join("system.wav").exists(), "and the raw tracks are gone");
    assert_eq!(screen.names().len(), 8);
    assert!(screen.app().call.is_none() && screen.app().talk.is_none() && screen.app().live.is_none());
}

#[test]
fn a_dropped_file_becomes_a_transcript() {
    let dir = tempfile::tempdir().unwrap();
    let mut screen = Screen::with_tools(false, tools(dir.path()));
    let lecture = dir.path().join("Лекция о сетках.MP4");
    std::fs::write(&lecture, "a film").unwrap();
    let before = runs(dir.path(), "whisper");

    screen.drop_files(std::slice::from_ref(&lecture));
    assert!(matches!(screen.app().view, View::Session(_)), "the progress is shown");
    screen.wait("the text", |app| matches!(app.view, View::Entry(_)));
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
