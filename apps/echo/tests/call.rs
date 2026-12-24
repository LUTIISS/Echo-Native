//! A call as the window sees it: how it starts, what it warns about, and how it ends. Its control bar is in `bar.rs`.

mod common;

use std::sync::mpsc;
use std::time::Duration;

use common::{ANSWER, Screen, connected, talking};
use echo::EchoApp;
use echo::app::{Action, Call, Mode, View};
use echo::record::Live;
use echo::settings_window::Section;
use echo::talk::{self, Hint, Kind, Talk};
use echo_ai::chat::Problem;
use echo_capture::{Denied, TrackStatus};
use echo_core::Recording;
use echo_core::library::new_recording_dir;
use echo_core::live::{self, Text};
use echo_core::tools::Tools;
use echo_core::{Segment, Speaker};
use egui::ViewportCommand;
use egui_kittest::kittest::Queryable as _;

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

    // The control bar has no room for a question, so the big window comes back to ask it.
    screen.app().live = Some(talking(30));
    screen.act(Action::SetBar(true));
    assert!(screen.app().bar.is_some() && screen.size() == egui::vec2(324.0, 48.0));
    let commands = screen.close();
    assert!(commands.contains(&ViewportCommand::CancelClose), "{commands:?}");
    assert!(screen.app().bar.is_none() && screen.size() == egui::vec2(1300.0, 750.0), "{:?}", screen.size());
    assert!(screen.has("Закрыть") && screen.shows("Идёт запись"));
    screen.click_last("Отмена");
    assert!(screen.app().call.is_some());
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
    hear_at(app, 757.0, speaker, words, auto_hints);
}

/// Somebody has finished a phrase at this second of the call.
fn hear_at(app: &mut EchoApp, second: f64, speaker: Speaker, words: &str, auto_hints: bool) {
    let phrase = Segment {
        id: format!("{second} {words}"),
        start_time: second - 2.0,
        end_time: second,
        text: words.into(),
        speaker: Some(speaker),
    };
    app.talk.as_mut().unwrap().hear(live::Event::Phrase(phrase), Duration::from_secs_f64(second), auto_hints);
}

/// Takes in what the model has said so far. In a real call the recorder keeps this going.
fn hints(app: &mut EchoApp) -> Vec<(Kind, talk::State, String)> {
    hints_at(app, 757.5)
}

/// The same at this second of the call, with the hints that come by themselves switched on.
fn hints_at(app: &mut EchoApp, second: f64) -> Vec<(Kind, talk::State, String)> {
    let talk = app.talk.as_mut().unwrap();
    talk.update(Duration::from_secs_f64(second), true, true);
    talk.hints.iter().map(|hint| (hint.kind.clone(), hint.state.clone(), hint.answer.clone())).collect()
}

/// Waits until nothing is being written any more, at this second of the call, and returns the hints.
fn settled_at(screen: &mut Screen, second: f64) -> Vec<(Kind, talk::State, String)> {
    screen.wait("the model", |app| hints_at(app, second).iter().all(|(_, state, _)| *state != talk::State::Writing));
    hints_at(screen.app(), second)
}

fn noticed(words: &str) -> Kind {
    Kind::Noticed(words.into())
}

#[test]
fn a_question_of_the_others_brings_a_hint_at_once_and_my_own_does_not() {
    let mut screen = with_hints();
    hear(screen.app(), Speaker::Others, "Да? Правда?", true);
    hear(screen.app(), Speaker::Me, "А сколько это будет стоить?", true);
    hear(screen.app(), Speaker::Others, "Мы посмотрели предложение.", true);
    hear(screen.app(), Speaker::Others, "А что с поддержкой?", false);
    assert!(hints(screen.app()).is_empty(), "my own questions, small talk, statements, and hints switched off");

    // Two questions in a row belong together: one answer for both, not two that overtake each other.
    hear(screen.app(), Speaker::Others, "А сколько это будет стоить?", true);
    hear(screen.app(), Speaker::Others, "И когда вы сможете начать?", true);
    screen.wait("the answer", |app| hints(app).iter().any(|(_, state, _)| *state == talk::State::Done));
    let both = Kind::Heard("А сколько это будет стоить? И когда вы сможете начать?".into());
    assert_eq!(hints(screen.app()), [(both, talk::State::Done, ANSWER.to_owned())]);
}

/// Nobody presses a button in the middle of a call. The model follows it, and speaks up when there is something to say:
/// most of what needs an answer is no question, and speech recognition loses question marks.
#[test]
fn a_hint_comes_by_itself_when_the_others_have_said_something_and_pause() {
    const PRICE: &str = "Честно говоря, сто восемьдесят тысяч для прототипа это дороговато";
    let mut screen = with_hints();
    hear_at(screen.app(), 100.0, Speaker::Others, "Да, хорошо.", true);
    assert!(hints_at(screen.app(), 110.0).is_empty(), "a few words are no reason to look");
    hear_at(screen.app(), 120.0, Speaker::Others, PRICE, true);
    assert!(hints_at(screen.app(), 120.5).is_empty(), "they may only be taking a breath");
    let shown = settled_at(&mut screen, 122.0);
    assert_eq!(shown, [(noticed(PRICE), talk::State::Done, ANSWER.to_owned())], "with the words that it is about");

    // Every look is a question to the model. The next one waits for a while, however much is said.
    hear_at(
        screen.app(),
        126.0,
        Speaker::Others,
        "Другие предлагали нам то же самое заметно дешевле, вот и думаем",
        true,
    );
    assert_eq!(hints_at(screen.app(), 130.0).len(), 1, "a quarter of a minute has not passed");
    assert_eq!(settled_at(&mut screen, 137.5).len(), 2);
    // What was looked at once is not looked at again.
    assert_eq!(settled_at(&mut screen, 300.0).len(), 2, "nobody has said anything since then");
    // What I say myself is no reason to look, once the others have been heard.
    hear_at(screen.app(), 310.0, Speaker::Me, "Давайте я тогда покажу, из чего складывается эта цена", true);
    assert_eq!(settled_at(&mut screen, 330.0).len(), 2);

    // Switched off, nothing comes unasked, and switched on again it goes on.
    hear_at(screen.app(), 340.0, Speaker::Others, "Ладно, а поддержку мы тогда считаем включённой в эту цену", false);
    let talk = screen.app().talk.as_mut().unwrap();
    talk.update(Duration::from_secs(350), false, true);
    assert_eq!(talk.hints.len(), 2);
    assert_eq!(settled_at(&mut screen, 351.0).len(), 3);
}

/// What the model is asked, and that it may keep quiet: then nobody ever sees that it has looked.
#[test]
fn a_look_that_finds_nothing_to_say_leaves_no_trace_and_one_that_finds_something_knows_the_call() {
    let mut screen = with_hints();
    hear_at(screen.app(), 100.0, Speaker::Others, "stand-in, say nothing и ещё несколько слов для порядка", true);
    assert!(hints_at(screen.app(), 102.0).iter().all(|(.., answer)| answer.is_empty()));
    assert!(settled_at(&mut screen, 103.0).is_empty(), "no card, not even an empty one");

    hear_at(screen.app(), 120.0, Speaker::Me, "Прототип займёт двенадцать дней", true);
    hear_at(
        screen.app(),
        121.0,
        Speaker::Others,
        "stand-in, say it back, и тогда десятого января уже показываем",
        true,
    );
    let told = settled_at(&mut screen, 123.0).pop().unwrap().2;
    assert!(told.contains("Me: Прототип займёт двенадцать дней"), "it knows both sides: {told}");
    assert!(told.contains("I have not asked for anything") && told.contains("a single dash"), "{told}");
    assert!(!told.contains("one microphone"), "the others have been heard");
}

/// At a table there is one microphone and nobody on the other side, and so it is for somebody who tries Echo alone.
#[test]
fn with_nobody_on_the_other_side_the_microphone_is_what_the_hints_follow() {
    let mut screen = with_hints();
    hear_at(screen.app(), 8.0, Speaker::Me, "Коллеги, добрый день, а меня вообще хорошо слышно?", true);
    assert!(hints_at(screen.app(), 12.0).is_empty(), "in a call the first words may well be one's own");
    hear_at(screen.app(), 30.0, Speaker::Me, "stand-in, say it back, а сколько это будет стоить?", true);
    let asked = settled_at(&mut screen, 31.0).pop().unwrap();
    assert!(matches!(asked.0, Kind::Heard(_)), "a question is answered at once");
    assert!(asked.2.contains("Everybody talks into one microphone"), "{}", asked.2);
    hear_at(screen.app(), 60.0, Speaker::Me, "И всё-таки сто восемьдесят тысяч за прототип это дорого", true);
    assert_eq!(settled_at(&mut screen, 62.0).len(), 2, "and a doubt is noticed");

    // Somebody has been heard on the other side after all. From now on it is a call like any other.
    hear_at(screen.app(), 80.0, Speaker::Others, "Добрый день.", true);
    hear_at(screen.app(), 90.0, Speaker::Me, "А сколько это будет стоить, как вы сами думаете?", true);
    assert_eq!(settled_at(&mut screen, 100.0).len(), 2);
}

#[test]
fn a_question_takes_the_place_of_a_look_that_nobody_has_seen_and_waits_for_one_that_is_being_read() {
    let mut screen = with_hints();
    // The model looks, and has not said anything yet.
    hear_at(screen.app(), 100.0, Speaker::Others, "stand-in, keep silent и ещё несколько слов для порядка", true);
    assert_eq!(hints_at(screen.app(), 102.0).len(), 1);
    assert!(screen.app().talk.as_ref().unwrap().is_looking());
    const QUESTION: &str = "stand-in, in one piece, а когда вы сможете начать?";
    hear_at(screen.app(), 103.0, Speaker::Others, QUESTION, true);
    let shown = settled_at(&mut screen, 104.0);
    let question = Kind::Heard(QUESTION.into());
    assert_eq!(shown, [(question.clone(), talk::State::Done, "All of it".to_owned())]);

    // This one has begun to speak and does not end. Somebody may be reading it, so it is not torn away.
    hear_at(screen.app(), 130.0, Speaker::Others, "Another long story, и ещё несколько слов для порядка", true);
    screen.wait("the first words", |app| hints_at(app, 132.0).last().is_some_and(|(.., answer)| answer == "Once"));
    assert!(!screen.app().talk.as_ref().unwrap().is_looking(), "it is on the screen already");
    hear_at(screen.app(), 133.0, Speaker::Others, QUESTION, true);
    assert_eq!(hints_at(screen.app(), 134.0).last().unwrap().2, "Once");
    screen.act(Action::StopHint);
    let shown = settled_at(&mut screen, 135.0);
    assert_eq!((shown.len(), &shown[2].0), (3, &question), "and the question had its turn afterwards");
}

/// A subscription that is used up says no to every look. One card says so, and it is not asked every moment.
#[test]
fn a_service_that_refuses_is_left_alone_for_a_while_and_says_so_once() {
    const SAID: &str = "stand-in, used up и ещё несколько слов для порядка";
    let mut screen = with_hints();
    hear_at(screen.app(), 100.0, Speaker::Others, SAID, true);
    let shown = settled_at(&mut screen, 102.0);
    assert!(matches!(&shown[..], [(Kind::Noticed(_), talk::State::Failed(Problem::Said(_)), _)]), "{shown:?}");
    hear_at(screen.app(), 125.0, Speaker::Others, SAID, true);
    assert!(!hints_at(screen.app(), 130.0).iter().any(|(_, state, _)| *state == talk::State::Writing), "not yet");
    hints_at(screen.app(), 180.0);
    assert_eq!(settled_at(&mut screen, 181.0).len(), 1, "it was asked again, and there is still one card");
}

/// Somebody who waits for a hint has to see that Echo listens, and that there is nothing to press.
#[test]
fn an_empty_panel_says_that_echo_listens_and_when_it_thinks() {
    const LISTENS: &str =
        "Слушаю разговор. Подсказка появится сама, когда будет что сказать. Ничего нажимать не нужно.";
    let mut screen = with_hints();
    screen.app().mode = Mode::Live;
    screen.settle();
    assert!(screen.has(LISTENS));
    screen.save("hints-listening-dark");
    hear_at(screen.app(), 740.0, Speaker::Others, "stand-in, keep silent и ещё несколько слов для порядка", true);
    hints_at(screen.app(), 750.0);
    screen.settle();
    assert!(screen.has("Думаю, что подсказать…") && !screen.has(LISTENS));
    screen.act(Action::StopHint);
    assert!(screen.has(LISTENS));

    // Above a hint that is there the same words stand in a line of their own.
    screen.act(Action::Help(Kind::Aside("stand-in, in one piece".into())));
    screen
        .wait("the answer", |app| hints_at(app, 757.0).last().is_some_and(|(_, state, _)| *state == talk::State::Done));
    hear_at(screen.app(), 780.0, Speaker::Others, "stand-in, keep silent и ещё несколько слов для порядка", true);
    hints_at(screen.app(), 790.0);
    screen.settle();
    assert!(screen.has("Думаю, что подсказать…") && screen.has("All of it"));
    screen.save("hints-looking-dark");
    // The control bar listens as well.
    screen.act(Action::StopHint);
    screen.app().talk = Some(Talk::for_test(Text { is_ready: true, ..Text::default() }, Vec::new(), None));
    screen.act(Action::SaveSettings);
    screen.act(Action::SetBar(true));
    screen.act(Action::ExpandBar(true));
    assert!(screen.has("Слушаю разговор. Подсказка появится сама."));
    screen.save_any("bar-listening-dark");
    screen.app().settings.ai.auto_hints = false;
    screen.settle();
    assert!(!screen.shows("появится сама") && screen.shows("Подсказок пока нет"), "switched off, it says how to ask");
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

/// What was asked and when is painted above every hint, and so is the reason why no hint comes. Whoever listens
/// to the screen has to find them too.
#[test]
fn what_was_asked_when_and_why_no_hint_comes_can_be_heard() {
    let mut screen = Screen::new(true);
    connected(&mut screen);
    let heard =
        Hint::for_test(Kind::Heard("А сколько это будет стоить?".into()), 706.0, "От 120 тысяч.", talk::State::Done);
    let asked = Hint::for_test(Kind::Now, 748.0, "Спросите про сроки.", talk::State::Done);
    screen.app().mode = Mode::Live;
    screen.app().live = Some(talking(754));
    screen.app().talk = Some(Talk::for_test(Text { is_ready: true, ..Text::default() }, vec![heard, asked], None));
    screen.settle();
    // On the screen of the call: the question of the others, the button of the user, and the time of each.
    for said in ["А сколько это будет стоить?", "11:46", "Что сказать сейчас", "12:28"]
    {
        assert!(screen.has(said), "{said}");
    }
    let (question, time, answer) = (
        screen.harness.get_by_label("А сколько это будет стоить?").rect(),
        screen.harness.get_by_label("11:46").rect(),
        screen.harness.get_by_label("От 120 тысяч.").rect(),
    );
    assert!(question.right() <= time.left() && question.bottom() <= answer.top(), "where they are painted");
    // The same in the control bar.
    screen.act(Action::SetBar(true));
    screen.act(Action::ExpandBar(true));
    for said in ["А сколько это будет стоить?", "11:46", "Что сказать сейчас", "12:28"]
    {
        assert!(screen.has(said), "the bar: {said}");
    }
    screen.act(Action::SetBar(false));

    // Nobody is signed in any more: the reason stands above the button that leads to the settings.
    screen.app().talk.as_mut().unwrap().problem = Some(Problem::SignedOut);
    screen.settle();
    let why = screen.app().t().ai_signed_out.replace("{program}", "Claude Code");
    assert!(screen.has(&why) && screen.has("Подключить"), "{why}");
    // And nobody was ever connected.
    screen.app().talk.as_mut().unwrap().problem = None;
    screen.app().settings.ai.service = None;
    screen.settle();
    assert!(screen.has("Подключите нейросеть, и она будет подсказывать по ходу разговора."));
}

/// Cmd+Enter asks for a hint on the screen of a call. A window that lies above that screen keeps the keys: whoever
/// writes about a project there must not set off a hint behind it.
#[test]
fn the_key_for_a_hint_asks_nothing_while_a_window_lies_above_the_call() {
    let mut screen = with_hints();
    screen.app().mode = Mode::Live;
    screen.settle();
    let press = |screen: &mut Screen| {
        screen.harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
        screen.settle();
    };
    // The window of a project, and the settings.
    for opens in [Action::OpenProject(common::id(901)), Action::OpenSettings(Some(Section::General))] {
        screen.act(opens);
        assert!(screen.app().project_window.is_some() || screen.app().settings_section.is_some());
        press(&mut screen);
        assert!(hints(screen.app()).is_empty(), "nothing was asked behind the window");
        screen.app().project_window = None;
        screen.act(Action::OpenSettings(None));
    }
    // With the call in front again, the key works.
    press(&mut screen);
    screen.wait("the answer", |app| hints(app).iter().any(|(_, state, _)| *state == talk::State::Done));
    assert_eq!(hints(screen.app()), [(Kind::Now, talk::State::Done, ANSWER.to_owned())]);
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
