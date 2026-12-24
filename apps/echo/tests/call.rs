//! A call as the window sees it: how it starts, what it warns about, how it ends, and what the small window does.

mod common;

use std::sync::mpsc;
use std::time::Duration;

use common::{ANSWER, Screen, connected, talking};
use echo::EchoApp;
use echo::app::{Action, Call, Mode, View};
use echo::record::Live;
use echo::settings_window::Section;
use echo::talk::{self, Kind, Talk};
use echo_capture::{Denied, TrackStatus};
use echo_core::Recording;
use echo_core::library::new_recording_dir;
use echo_core::live::{self, Text};
use echo_core::tools::Tools;
use echo_core::{Segment, Speaker};
use egui::{ViewportCommand, WindowLevel, vec2};

/// A call that has been asked for and whose devices are still being opened. The other end decides how it goes on.
fn starting(screen: &mut Screen) -> mpsc::Sender<anyhow::Result<(Recording, echo_capture::Recorder)>> {
    let (sender, receiver) = mpsc::channel();
    let app = screen.app();
    app.call = Some(Call::Starting(receiver));
    app.talk = Some(Talk::for_test(Text::default(), Vec::new(), None));
    app.mode = Mode::Live;
    screen.settle();
    sender
}

/// Nothing here may start a real program.
fn quiet() -> Screen {
    Screen::with_tools(true, Tools::default())
}

#[test]
fn a_call_that_may_not_use_the_microphone_leads_to_the_settings_of_the_system() {
    let mut screen = quiet();
    let sender = starting(&mut screen);
    assert!(matches!(screen.app().call, Some(Call::Starting(_))), "it waits as long as the system takes");
    assert!(!screen.has("Начать запись"), "and cannot be started twice");

    sender.send(Err(Denied.into())).unwrap();
    screen.settle();
    assert!(screen.app().call.is_none() && screen.app().talk.is_none() && screen.app().live.is_none());
    assert!(screen.shows("Echo нельзя пользоваться микрофоном"));
    assert!(screen.has("Открыть настройки системы"));
    assert!(screen.has("Начать запись"), "another try is possible");
}

#[test]
fn a_call_that_cannot_start_says_why() {
    let mut screen = quiet();
    let sender = starting(&mut screen);
    sender.send(Err(anyhow::anyhow!("cannot record the sound of the call: no output device"))).unwrap();
    screen.settle();
    assert!(screen.app().call.is_none());
    assert!(screen.shows("Запись не началась. cannot record the sound of the call: no output device"));
    assert!(!screen.has("Открыть настройки системы"), "that would not help here");

    // The thread that opens the devices may die without a word. The window must not wait for it forever.
    drop(starting(&mut screen));
    screen.settle();
    assert!(screen.app().call.is_none());
    assert!(screen.shows("Запись не началась"));
}

fn recording(screen: &mut Screen, name: &str) -> Recording {
    let library = screen.app().library.clone();
    Recording::new(new_recording_dir(&library, name).unwrap(), name)
}

/// The files are being closed. The other end says how that went.
fn stopping(screen: &mut Screen) -> mpsc::Sender<(Recording, anyhow::Result<()>)> {
    let (sender, receiver) = mpsc::channel();
    screen.app().call = Some(Call::Stopping(receiver));
    screen.app().mode = Mode::Live;
    screen.settle();
    sender
}

#[test]
fn a_call_that_has_ended_goes_on_to_become_text() {
    let mut screen = quiet();
    let sender = stopping(&mut screen);
    let call = recording(&mut screen, "Созвон 23.12.2026 10.00");
    sender.send((call, Ok(()))).unwrap();
    screen.settle();
    assert!(screen.app().call.is_none());
    let sessions: Vec<String> = screen.app().sessions.iter().map(|session| session.name.clone()).collect();
    assert_eq!(sessions, ["Созвон 23.12.2026 10.00"]);
    assert!(matches!(screen.app().view(), View::Session(_)), "the user sees what happens to it");
    assert!(screen.has("В работе (1)") || screen.has("Все файлы"), "among the files in work");
}

/// A track that was not closed properly still holds most of the call.
#[test]
fn a_call_with_a_damaged_track_is_kept_and_the_user_is_told() {
    let mut screen = quiet();
    let sender = stopping(&mut screen);
    // The user has gone on to something else in the meantime.
    screen.act(Action::Show(View::Records));
    let call = recording(&mut screen, "Созвон");
    sender.send((call, Err(anyhow::anyhow!("disk full")))).unwrap();
    screen.settle();
    assert!(screen.shows("Не удалось сохранить запись"));
    assert_eq!(screen.app().sessions.len(), 1, "whatever is on disk is worth saving");
    assert_eq!(screen.app().view(), View::Records, "and nobody is pulled away from what they are doing");
}

/// The thread that closes the files has died without a word. The next start of Echo finds the call and finishes it.
#[test]
fn a_call_whose_end_was_never_reported_does_not_leave_the_window_waiting() {
    let mut screen = quiet();
    drop(stopping(&mut screen));
    screen.settle();
    assert!(screen.app().call.is_none());
    assert!(screen.shows("Не удалось сохранить запись"));
    assert!(screen.app().sessions.is_empty());
    assert!(screen.has("Начать запись"), "a new call can be recorded");
}

#[test]
fn closing_the_window_never_ends_a_call_without_a_question() {
    let mut screen = quiet();
    let _sender = starting(&mut screen);
    let commands = screen.close();
    assert!(commands.contains(&ViewportCommand::CancelClose), "{commands:?}");
    assert!(screen.shows("Идёт запись"));
    screen.click_last("Отмена");
    assert!(screen.app().call.is_some());

    // The same from the small window, where there is little room for a question.
    screen.app().live = Some(talking(30));
    screen.act(Action::SetMini(true));
    let commands = screen.close();
    assert!(commands.contains(&ViewportCommand::CancelClose), "{commands:?}");
    assert!(screen.has("Закрыть") && screen.shows("Идёт запись"));
}

#[test]
fn a_silent_side_is_noticed_and_a_lost_track_at_once() {
    let mut screen = quiet();
    let heard = TrackStatus { heard: true, level: 0.2, ..TrackStatus::default() };
    let silent = TrackStatus::default();
    let live = |seconds, call, microphone| Live {
        elapsed: Duration::from_secs(seconds),
        call: Some(call),
        microphone,
        ..Live::default()
    };
    let warning =
        |screen: &mut Screen, live: &Live| echo::record::warning(screen.app(), live).map(|w| (w.text, w.is_lost));
    let t = screen.app().t();

    assert_eq!(warning(&mut screen, &live(5, silent, Some(silent))), None, "people may not have begun to talk");
    assert_eq!(warning(&mut screen, &live(9, silent, Some(heard))), Some((t.call_silent.as_str(), false)));
    assert_eq!(warning(&mut screen, &live(9, heard, Some(silent))), Some((t.microphone_silent.as_str(), false)));
    assert_eq!(warning(&mut screen, &live(900, heard, Some(heard))), None);
    assert_eq!(warning(&mut screen, &live(900, heard, None)), None, "a microphone that is switched off is not missed");
    let lost = TrackStatus { lost: true, ..heard };
    assert_eq!(warning(&mut screen, &live(1, heard, Some(lost))), Some((t.track_lost.as_str(), true)));
    assert_eq!(warning(&mut screen, &live(1, lost, Some(silent))), Some((t.track_lost.as_str(), true)));

    // And it is on the screen, in the big window and in the one with the text.
    screen.app().mode = Mode::Live;
    screen.app().live = Some(live(9, silent, Some(heard)));
    screen.settle();
    assert!(screen.shows("Звука созвона пока нет") && screen.has("Открыть настройки системы"));
    screen.app().talk = Some(Talk::for_test(Text::default(), Vec::new(), None));
    screen.app().live = Some(live(1, heard, Some(lost)));
    screen.settle();
    assert!(screen.shows("Одна из дорожек больше не записывается"));
    assert!(!screen.has("Открыть настройки системы"), "a permission is not what is missing");
}

fn level(commands: &[ViewportCommand]) -> Option<WindowLevel> {
    commands.iter().rev().find_map(|command| match command {
        ViewportCommand::WindowLevel(level) => Some(*level),
        _ => None,
    })
}

#[test]
fn the_small_window_stays_above_the_call_and_gives_the_big_one_back() {
    let mut screen = quiet();
    let _sender = starting(&mut screen);
    screen.app().live = Some(talking(30));
    screen.set_window(|window| {
        window.outer_rect = Some(egui::Rect::from_min_size(egui::pos2(100.0, 50.0), vec2(1300.0, 780.0)))
    });

    let commands = screen.commands_after(|screen| screen.app().act(Action::SetMini(true)));
    assert_eq!(level(&commands), Some(WindowLevel::AlwaysOnTop), "{commands:?}");
    assert!(commands.contains(&ViewportCommand::InnerSize(vec2(400.0, 620.0))));
    assert!(
        commands.contains(&ViewportCommand::OuterPosition(egui::pos2(1000.0, 50.0))),
        "in its own corner: {commands:?}"
    );
    assert!(screen.app().mini.is_some());
    // Asked twice, it stays as it is, and does not forget where the big window was.
    let commands = screen.commands_after(|screen| screen.app().act(Action::SetMini(true)));
    assert!(commands.is_empty(), "{commands:?}");

    let commands = screen.commands_after(|screen| screen.app().act(Action::SetMini(false)));
    assert_eq!(level(&commands), Some(WindowLevel::Normal));
    assert!(commands.contains(&ViewportCommand::InnerSize(vec2(1300.0, 750.0))), "{commands:?}");
    assert!(commands.contains(&ViewportCommand::OuterPosition(egui::pos2(100.0, 50.0))));
    assert!(commands.contains(&ViewportCommand::MinInnerSize(echo::app::MIN_SIZE)));
    assert!(screen.app().mini.is_none());

    // The settings do not fit into the small window, so they bring the big one back.
    screen.act(Action::SetMini(true));
    screen.act(Action::OpenSettings(Some(Section::General)));
    assert!(screen.app().mini.is_none() && screen.app().settings_section == Some(Section::General));
}

#[test]
fn a_window_that_fills_the_screen_leaves_it_before_it_becomes_small() {
    let mut screen = quiet();
    let _sender = starting(&mut screen);
    screen.app().live = Some(talking(30));

    screen.set_window(|window| window.maximized = Some(true));
    let commands = screen.commands_after(|screen| screen.app().act(Action::SetMini(true)));
    assert!(commands.contains(&ViewportCommand::Maximized(false)), "{commands:?}");
    let commands = screen.commands_after(|screen| screen.app().act(Action::SetMini(false)));
    assert_eq!(commands.last(), Some(&ViewportCommand::Maximized(true)), "{commands:?}");
    screen.set_window(|window| window.maximized = Some(false));

    // macOS takes a moment to leave the full screen, and forgets everything else it is told in that time.
    screen.set_window(|window| window.fullscreen = Some(true));
    let commands = screen.commands_after(|screen| screen.app().act(Action::SetMini(true)));
    assert_eq!(commands, [ViewportCommand::Fullscreen(false)]);
    assert!(screen.app().mini.is_none(), "not yet");
    screen.settle();
    assert!(screen.app().mini.is_none(), "still on the full screen");
    let commands = screen.commands_after(|screen| screen.set_window(|window| window.fullscreen = Some(false)));
    assert_eq!(level(&commands), Some(WindowLevel::AlwaysOnTop), "{commands:?}");
    assert!(screen.app().mini.is_some());
}

/// The key for hints is pressed while the browser is in front. The answer has to be seen there.
#[test]
fn a_hint_asked_for_from_another_program_comes_in_the_small_window() {
    let mut screen = quiet();
    let _sender = starting(&mut screen);
    screen.app().live = Some(talking(30));
    screen.set_window(|window| window.focused = Some(false));
    let commands = screen.commands_after(|screen| screen.app().act(Action::HelpFromElsewhere));
    assert!(commands.contains(&ViewportCommand::Minimized(false)), "{commands:?}");
    assert_eq!(level(&commands), Some(WindowLevel::AlwaysOnTop));
    assert!(screen.app().mini.is_some());

    // With Echo in front nothing has to move.
    let mut screen = quiet();
    let _sender = starting(&mut screen);
    screen.app().live = Some(talking(30));
    let commands = screen.commands_after(|screen| screen.app().act(Action::HelpFromElsewhere));
    assert!(commands.is_empty() && screen.app().mini.is_none(), "{commands:?}");
}

/// A call with text and a connected model, but without a recorder: the test says what is heard.
fn with_hints() -> Screen {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    screen.app().live = Some(talking(754));
    screen.app().talk = Some(Talk::for_test(Text { is_ready: true, ..Text::default() }, Vec::new(), None));
    screen.act(Action::SaveSettings);
    assert!(screen.app().talk.as_ref().unwrap().is_connected());
    screen
}

fn hear(app: &mut EchoApp, speaker: Speaker, words: &str, auto_hints: bool) {
    let phrase =
        Segment { id: words.into(), start_time: 755.0, end_time: 757.0, text: words.into(), speaker: Some(speaker) };
    app.talk.as_mut().unwrap().hear(live::Event::Phrase(phrase), Duration::from_secs(757), auto_hints);
}

/// Takes in what the model has said so far. In a real call the recorder keeps this going.
fn hints(app: &mut EchoApp) -> Vec<(Kind, talk::State, String)> {
    let talk = app.talk.as_mut().unwrap();
    talk.update(Duration::from_secs(760), true, true);
    talk.hints.iter().map(|hint| (hint.kind.clone(), hint.state.clone(), hint.answer.clone())).collect()
}

#[test]
fn only_questions_of_the_others_bring_a_hint_by_themselves() {
    let mut screen = with_hints();
    hear(screen.app(), Speaker::Me, "А сколько это будет стоить?", true);
    hear(screen.app(), Speaker::Others, "Да? Правда?", true);
    hear(screen.app(), Speaker::Others, "Мы посмотрели ваше предложение.", true);
    hear(screen.app(), Speaker::Others, "А что с поддержкой после запуска?", false);
    assert!(hints(screen.app()).is_empty(), "my own questions, small talk, statements, and hints switched off");

    // Two questions in a row belong together: one answer for both, not two that overtake each other.
    hear(screen.app(), Speaker::Others, "А сколько это будет стоить?", true);
    hear(screen.app(), Speaker::Others, "И когда вы сможете начать?", true);
    screen.wait("the answer", |app| hints(app).iter().any(|(_, state, _)| *state == talk::State::Done));
    let both = Kind::Heard("А сколько это будет стоить? И когда вы сможете начать?".into());
    assert_eq!(hints(screen.app()), [(both, talk::State::Done, ANSWER.to_owned())]);
}

#[test]
fn an_answer_can_be_stopped_and_the_next_question_is_still_answered() {
    let mut screen = with_hints();
    // The stand-in begins this answer and never ends it.
    screen.act(Action::Help(Kind::Aside("Tell me a long story".into())));
    screen.wait("the first words", |app| hints(app).first().is_some_and(|(.., answer)| answer == "Once"));
    screen.act(Action::StopHint);
    assert_eq!(hints(screen.app())[0].1, talk::State::Done, "what was said stays");

    screen.act(Action::Help(Kind::Now));
    screen.wait("the next answer", |app| hints(app).last().is_some_and(|(_, state, _)| *state == talk::State::Done));
    let all = hints(screen.app());
    assert_eq!(all.len(), 2);
    assert_eq!((all[0].2.as_str(), all[1].2.as_str()), ("Once", ANSWER));

    // Stopped before the first word, a card would only be in the way.
    screen.app().act(Action::Help(Kind::Aside("Another long story".into())));
    screen.app().act(Action::StopHint);
    screen.settle();
    assert_eq!(hints(screen.app()).len(), 2);
}

/// The computer lost power in the middle of a call. The next start finds what is on disk, without being asked.
#[test]
fn a_call_that_was_cut_off_is_picked_up_at_the_next_start() {
    let home = tempfile::tempdir().unwrap();
    common::fill_library(&home.path().join("library"));
    let library = echo_core::Library::at(home.path().join("library"));
    let dir = new_recording_dir(&library, "Созвон 22.12.2026 18.30").unwrap();
    let call = Recording::new(dir.clone(), "Созвон 22.12.2026 18.30");
    call.save_note().unwrap();
    std::fs::write(dir.join("system.wav"), [b"RIFF".as_slice(), &[0u8; 4096]].concat()).unwrap();
    // A call that went down in its first moment has left a file full of nothing. There is no sound to save.
    let empty = new_recording_dir(&library, "Пусто").unwrap();
    Recording::new(empty.clone(), "Пусто").save_note().unwrap();
    std::fs::write(empty.join("mic.wav"), [0u8; 4096]).unwrap();
    // The Echo that recorded it is gone.
    drop(call);

    let mut screen = Screen::start(home.path());
    let sessions: Vec<String> = screen.app().sessions.iter().map(|session| session.name.clone()).collect();
    assert_eq!(sessions, ["Созвон 22.12.2026 18.30"]);
    assert_eq!(screen.app().view(), View::Records, "nobody is pulled away for it");
    // A second Echo that is started now must not take the same call.
    assert!(Recording::unfinished(&library).is_empty());
}
