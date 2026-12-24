//! The official programs of the subscriptions. Stand-ins that speak the same way take their place (see
//! `crates/echo-stand-in`), so no account is needed, and the tests run on Windows as they do on a Mac. Here everybody
//! is signed in: `signed_out.rs` and `old_programs.rs` have the programs that cannot be used.

mod support;

use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use echo_ai::chat::{self, Chat, Connection, Effort, Problem};
use echo_ai::{Assistant, Event, Role, Service};
use echo_core::transcribe::{Cancel, Cancelled};
use serde_json::{Value, json};
use support::{Hold, answer, ask, events, text};

const PROGRAMS: [Service; 3] = [Service::Claude, Service::ChatGpt, Service::Gemini];

/// Every test calls this first, or it would talk to the real programs.
fn use_stand_ins() -> &'static Path {
    support::use_stand_ins(&[])
}

fn open(service: Service) -> Box<dyn Chat> {
    use_stand_ins();
    chat::open(&Connection::new(service, None), "", Effort::Low).unwrap()
}

fn problem(chat: &mut dyn Chat, question: &str) -> Problem {
    Problem::of(&ask(chat, question).unwrap_err())
}

#[test]
fn one_program_carries_the_whole_conversation() {
    let mut claude = open(Service::Claude);
    assert_eq!(ask(&mut *claude, "one").unwrap(), "turn 1!");
    assert_eq!(ask(&mut *claude, "two").unwrap(), "turn 2!");
    let error = ask(&mut *claude, "limit").unwrap_err();
    assert_eq!(Problem::of(&error), Problem::Said("You have hit your limit".into()));
    for (service, answer) in [(Service::ChatGpt, "Hello"), (Service::Gemini, "apple")] {
        let mut chat = open(service);
        assert_eq!([(); 2].map(|()| ask(&mut *chat, "question").unwrap()), [answer; 2]);
    }
}

#[test]
fn an_answer_can_be_stopped_in_every_program() {
    for service in [Service::Claude, Service::ChatGpt] {
        let mut chat = open(service);
        let cancel = Cancel::default();
        let error = chat.ask("a long story", &cancel, &mut |_| cancel.cancel()).unwrap_err();
        // The story never ends by itself, and a program that does not stop in time gives another error.
        assert!(error.is::<Cancelled>(), "{service:?}: {error:#}");
        assert!(!ask(&mut *chat, "next").unwrap().is_empty(), "the conversation goes on");
    }
    // Antigravity cannot stop a single answer, so its program is closed.
    let mut gemini = open(Service::Gemini);
    let cancel = Cancel::default();
    assert!(gemini.ask("a long story", &cancel, &mut |_| cancel.cancel()).unwrap_err().is::<Cancelled>());
    assert_eq!(problem(&mut *gemini, "next"), Problem::Ended);
}

/// A model may think for a long time before its first word. Nobody has to wait for that.
#[test]
fn a_question_can_be_taken_back_before_the_first_word() {
    for service in PROGRAMS {
        let mut chat = open(service);
        let cancel = Cancel::default();
        std::thread::spawn({
            let cancel = cancel.clone();
            move || {
                std::thread::sleep(Duration::from_millis(200));
                cancel.cancel();
            }
        });
        let mut heard = String::new();
        let error = chat.ask("stand-in, keep silent", &cancel, &mut |text| heard.push_str(text)).unwrap_err();
        assert!(error.is::<Cancelled>() && heard.is_empty(), "{service:?}: {error:#}");
        if service != Service::Gemini {
            assert!(!ask(&mut *chat, "next").unwrap().is_empty(), "{service:?}: the conversation goes on");
        }
    }
}

/// Two questions in the same moment: the first is taken back before its program has even noticed it.
#[test]
fn a_question_that_is_taken_back_at_once_does_not_hold_up_the_next() {
    for service in [Service::Claude, Service::ChatGpt] {
        let mut chat = open(service);
        let cancel = Cancel::default();
        cancel.cancel();
        let error = chat.ask("a long story", &cancel, &mut |_| {}).unwrap_err();
        assert!(error.is::<Cancelled>(), "{service:?}: {error:#}");
        assert!(!ask(&mut *chat, "next").unwrap().is_empty(), "the conversation goes on");
    }
}

/// An answer may be complete in the moment in which it is taken back. Then there is nothing left to stop, and what the
/// program says about that must not be taken for the answer to the next question.
#[test]
fn a_question_that_is_taken_back_when_its_answer_is_complete_does_not_spoil_the_next() {
    for service in [Service::Claude, Service::ChatGpt] {
        let mut chat = open(service);
        for _ in 0..5 {
            let cancel = Cancel::default();
            cancel.cancel();
            let error = chat.ask("a short one", &cancel, &mut |_| {}).unwrap_err();
            assert!(error.is::<Cancelled>(), "{service:?}: {error:#}");
            assert!(!ask(&mut *chat, "next").unwrap().is_empty(), "{service:?}: the next question has its answer");
        }
    }
}

/// Claude Code confirms a request to stop that comes before it has begun, and then writes the whole answer. During a
/// call that was the wait for the second of two questions in a row.
#[test]
fn a_question_that_is_taken_back_before_the_program_has_begun_is_stopped_when_it_begins() {
    let mut chat = open(Service::Claude);
    let cancel = Cancel::default();
    cancel.cancel();
    let start = Instant::now();
    let error = chat.ask("stand-in, begin late", &cancel, &mut |_| {}).unwrap_err();
    // Whoever waits for the end of that answer gives up after five seconds, and with it the whole conversation.
    assert!(error.is::<Cancelled>(), "{error:#}");
    assert!(start.elapsed() < Duration::from_secs(4), "{:?}", start.elapsed());
    let next = ask(&mut *chat, "next").unwrap();
    assert!(next.starts_with("turn ") && next != "turn 1!", "the same program goes on: {next}");
}

/// What people say on a call must never turn into an action.
#[test]
fn nobody_brings_tools_along() {
    let dir = use_stand_ins();
    let instructions = "Отвечай коротко";
    let arguments = |chat: &mut dyn Chat| -> Vec<String> {
        ask(chat, "stand-in, which arguments").unwrap().split('\n').map(str::to_owned).collect()
    };

    let mut claude = chat::open(&Connection::new(Service::Claude, None), instructions, Effort::Low).unwrap();
    let mut started = arguments(&mut *claude);
    let file = started.pop().unwrap();
    assert_eq!(
        started,
        [
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--include-partial-messages",
            "--verbose",
            "--no-session-persistence",
            "--tools",
            "",
            "--strict-mcp-config",
            "--setting-sources",
            "",
            "--disable-slash-commands",
            "--effort",
            "low",
            "--model",
            "opus",
            "--system-prompt-file",
        ]
    );
    assert_eq!(std::fs::read_to_string(file).unwrap(), instructions);

    let connection = Connection::new(Service::ChatGpt, Some("gpt-x".into()));
    let mut codex = chat::open(&connection, instructions, Effort::Medium).unwrap();
    let mut expected = vec!["app-server".to_owned()];
    for feature in ["shell_tool", "unified_exec", "apps", "plugins", "browser_use", "computer_use", "multi_agent"] {
        expected.extend(["-c".to_owned(), format!("features.{feature}=false")]);
    }
    // The stand-in says that the user has given Codex two tool servers, `files` and `my-mail`.
    for setting in ["web_search=\"disabled\"", "mcp_servers.files.enabled=false", "mcp_servers.my-mail.enabled=false"] {
        expected.extend(["-c".to_owned(), setting.to_owned()]);
    }
    assert_eq!(arguments(&mut *codex), expected);
    let thread: Value = serde_json::from_str(&ask(&mut *codex, "stand-in, which thread").unwrap()).unwrap();
    let begun = &thread["params"];
    assert_eq!(
        [&begun["sandbox"], &begun["approvalPolicy"], &begun["ephemeral"], &begun["baseInstructions"], &begun["model"]],
        [&json!("read-only"), &json!("never"), &json!(true), &json!(instructions), &json!("gpt-x")]
    );
    assert!(std::fs::read_to_string(dir.join("codex-arguments")).unwrap().contains("mcp_servers.files.enabled=false"));

    let connection = Connection::new(Service::Gemini, Some("gemini-x-low".into()));
    let mut gemini = chat::open(&connection, instructions, Effort::Low).unwrap();
    assert_eq!(
        arguments(&mut *gemini),
        [
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--sandbox",
            "--disable-slash-commands",
            "--agent",
            "echo",
            "--model",
            "gemini-x-low",
        ]
    );
    let agent = ask(&mut *gemini, "stand-in, which agent").unwrap();
    assert!(agent.contains("name: echo") && agent.contains("excludeDefaultComponents: true"), "{agent}");
    // Without a model of the user's choice, Antigravity is told how much to think.
    let mut gemini = chat::open(&Connection::new(Service::Gemini, None), "", Effort::Medium).unwrap();
    assert_eq!(arguments(&mut *gemini)[8..], ["--effort", "medium"]);
}

/// A version of Antigravity that does not do without its tools, whatever it is told.
#[test]
fn a_program_that_keeps_its_tools_is_not_talked_to() {
    use_stand_ins();
    let connection = Connection::new(Service::Gemini, Some("keeps-tools".into()));
    let mut gemini = chat::open(&connection, "", Effort::Low).unwrap();
    let mut heard = String::new();
    let error = gemini.ask("question", &Cancel::default(), &mut |text| heard.push_str(text)).unwrap_err();
    assert!(matches!(Problem::of(&error), Problem::Said(said) if said.contains("tools") && said.contains("shell")));
    assert_eq!(heard, "");
    assert_eq!(problem(&mut *gemini, "question"), Problem::Ended, "the program has been closed");
}

#[test]
fn models_and_accounts_are_understood() {
    let dir = use_stand_ins();
    let models = |service| -> Vec<(String, String)> {
        let models = chat::models(&Connection::new(service, None)).unwrap();
        models.into_iter().map(|model| (model.id, model.name)).collect()
    };
    let pair = |id: &str, name: &str| (id.to_owned(), name.to_owned());
    assert_eq!(models(Service::Claude)[0], pair("opus", "Opus"));
    assert_eq!(models(Service::ChatGpt), [pair("gpt-x", "GPT X"), pair("gpt-y", "gpt-y")]);
    // The stand-in ends its lines the way programs for Windows do, and begins with a line for people.
    assert_eq!(
        models(Service::Gemini),
        [pair("gemini-x-low", "Gemini X (Low)"), pair("gemini-x-high", "Gemini X (High)")]
    );
    let mut gemini = open(Service::Gemini);
    assert_eq!(problem(&mut *gemini, "signed out"), Problem::SignedOut);

    let program = |name: &str| dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    assert_eq!(Service::Claude.sign_in(), Some((program("claude"), "auth login")));
    assert_eq!(Service::ChatGpt.sign_in(), Some((program("codex"), "login")));
    assert_eq!(Service::Gemini.sign_in(), Some((program("agy"), "")));
    assert_eq!(Service::Anthropic.sign_in(), None);
}

/// Russian words, quotation marks and line breaks go through a pipe in both directions, on Windows too, where
/// programs like to turn them into the code page of the system.
#[test]
fn every_letter_crosses_the_pipes_unharmed() {
    use_stand_ins();
    let said =
        "stand-in, say it back\nПривет, «мир»! \"quotes\" 'single' \\ C:\\Users\\Сергей 日本語 🙂\tтаб\r\nи ещё строка";
    for service in [Service::Claude, Service::ChatGpt] {
        let mut chat = open(service);
        assert_eq!(ask(&mut *chat, said).unwrap(), said, "{service:?}");
    }
    // Antigravity has no option for instructions, so they travel with the first message, and only with the first.
    let instructions = "Отвечай коротко.\nТолько по-русски.";
    let mut gemini = chat::open(&Connection::new(Service::Gemini, None), instructions, Effort::Low).unwrap();
    assert_eq!(ask(&mut *gemini, said).unwrap(), format!("{instructions}\n\n{said}"));
    assert_eq!(ask(&mut *gemini, said).unwrap(), said);
}

/// A command line on Windows ends after 32 767 letters and cannot hold a line break.
#[test]
fn long_instructions_reach_every_program_whole() {
    use_stand_ins();
    let instructions = "Говори «по делу».\nNever say \"maybe\".\n".repeat(1200);
    assert!(instructions.len() > 40_000);
    let mut claude = chat::open(&Connection::new(Service::Claude, None), &instructions, Effort::Low).unwrap();
    assert_eq!(ask(&mut *claude, "stand-in, which instructions").unwrap(), instructions);
    let mut codex = chat::open(&Connection::new(Service::ChatGpt, None), &instructions, Effort::Low).unwrap();
    let thread: Value = serde_json::from_str(&ask(&mut *codex, "stand-in, which thread").unwrap()).unwrap();
    assert_eq!(thread["params"]["baseInstructions"], instructions);
    let mut gemini = chat::open(&Connection::new(Service::Gemini, None), &instructions, Effort::Low).unwrap();
    let said = ask(&mut *gemini, "stand-in, say it back").unwrap();
    assert_eq!(said, format!("{instructions}\n\nstand-in, say it back"));
}

/// Claude Code is started in a folder of Echo's own, so that it picks up nobody's project with its notes and rules.
#[test]
fn a_program_works_in_a_folder_of_our_own() {
    let mut claude = open(Service::Claude);
    let folder = ask(&mut *claude, "stand-in, which folder").unwrap();
    let ours = echo_core::settings::data_dir().join("ai");
    assert_eq!(std::fs::canonicalize(folder).unwrap(), std::fs::canonicalize(ours).unwrap());
}

/// Warnings, colours, empty lines, things that only look like a message, and line ends from Windows.
#[test]
fn rubbish_between_the_lines_is_not_an_answer() {
    for service in PROGRAMS {
        let mut chat = open(service);
        assert_eq!(ask(&mut *chat, "stand-in, with noise").unwrap(), "clean", "{service:?}");
        assert!(!ask(&mut *chat, "next").unwrap().is_empty(), "{service:?}: the conversation goes on");
    }
}

/// The programs think aloud, repeat the finished answer as a whole and keep notes. Only the answer is for the user.
#[test]
fn only_the_answer_is_passed_on_and_only_once() {
    for service in PROGRAMS {
        let mut chat = open(service);
        assert_eq!(ask(&mut *chat, "stand-in, the real way").unwrap(), "Hello", "{service:?}");
    }
    // When the connection is bad, Claude Code asks once more and hands over the answer in one piece.
    let mut claude = open(Service::Claude);
    assert_eq!(ask(&mut *claude, "stand-in, in one piece").unwrap(), "All of it");
    assert_eq!(ask(&mut *claude, "stand-in, say nothing").unwrap(), "");
}

#[test]
fn an_answer_is_passed_on_while_it_is_written() {
    for service in PROGRAMS {
        let mut chat = open(service);
        let mut pieces = Vec::new();
        chat.ask("stand-in, slow story", &Cancel::default(), &mut |text| {
            pieces.push((text.to_owned(), Instant::now()))
        })
        .unwrap();
        let pieces: Vec<_> = pieces.into_iter().filter(|(text, _)| !text.is_empty()).collect();
        assert_eq!(pieces.iter().map(|(text, _)| text.as_str()).collect::<Vec<_>>(), ["One", "Two"], "{service:?}");
        // The stand-in waits 400 ms between the two.
        assert!(pieces[1].1 - pieces[0].1 > Duration::from_millis(100), "{service:?}: both came at the end");
    }
}

#[test]
fn problems_are_told_in_the_words_of_the_program() {
    let said = |text: &str| Problem::Said(text.into());
    let mut claude = open(Service::Claude);
    assert_eq!(problem(&mut *claude, "stand-in, used up"), said("You have hit your limit"));
    assert_eq!(problem(&mut *claude, "stand-in, signed out"), Problem::SignedOut);
    assert_eq!(problem(&mut *claude, "stand-in, went wrong"), said("The request went wrong"));
    assert_eq!(problem(&mut *claude, "stand-in, went wrong without a word"), said("Claude Code failed"));
    assert_eq!(ask(&mut *claude, "next").unwrap(), "turn 5!", "the conversation goes on");

    let mut codex = open(Service::ChatGpt);
    assert_eq!(problem(&mut *codex, "stand-in, used up"), said("You've hit your usage limit."));
    assert_eq!(problem(&mut *codex, "stand-in, signed out"), Problem::SignedOut);
    assert_eq!(problem(&mut *codex, "stand-in, went wrong"), said("thread not found"));
    assert_eq!(ask(&mut *codex, "next").unwrap(), "Hello", "the conversation goes on");
    let refused = chat::open(&Connection::new(Service::ChatGpt, Some("gpt-refused".into())), "", Effort::Low);
    assert_eq!(Problem::of(&refused.err().unwrap()), said("The model gpt-refused does not exist."));

    let mut gemini = open(Service::Gemini);
    assert_eq!(problem(&mut *gemini, "stand-in, used up"), said("Quota exceeded for this model."));
    assert_eq!(problem(&mut *gemini, "stand-in, signed out"), Problem::SignedOut);
    assert_eq!(problem(&mut *gemini, "stand-in, went wrong"), said("The model is overloaded."));
    assert_eq!(problem(&mut *gemini, "stand-in, went wrong without a word"), said("Antigravity failed"));
    assert_eq!(ask(&mut *gemini, "next").unwrap(), "apple", "the conversation goes on");
}

#[test]
fn a_program_that_ends_in_the_middle_of_a_line_has_not_said_it() {
    for service in PROGRAMS {
        let mut chat = open(service);
        let mut heard = String::new();
        let error =
            chat.ask("stand-in, half a line", &Cancel::default(), &mut |text| heard.push_str(text)).unwrap_err();
        assert_eq!((Problem::of(&error), heard.as_str()), (Problem::Ended, ""), "{service:?}");
    }
}

/// Echo keeps the last eight lines of what a program says about its own end.
#[test]
fn the_last_words_of_a_program_are_the_reason_for_its_end() {
    for service in PROGRAMS {
        let mut chat = open(service);
        let Problem::Said(said) = problem(&mut *chat, "stand-in, crash loudly") else { panic!("{service:?}") };
        let lines: Vec<&str> = said.lines().collect();
        assert_eq!((lines.len(), lines[0], lines[7]), (8, "at step 6", "Fatal: out of memory"), "{service:?}: {said}");
    }
}

/// Every call starts programs, and every look at the settings does. None of them may stay behind, not even one
/// that hangs and does not notice that nobody talks to it any more.
#[test]
fn a_closed_conversation_leaves_no_program_behind() {
    for service in PROGRAMS {
        let mut chat = open(service);
        let hold = Hold::new();
        assert_eq!(ask(&mut *chat, &hold.wish()).unwrap(), "holding", "{service:?}");
        // From here on the stand-in reads nothing for a minute.
        assert_eq!(ask(&mut *chat, "stand-in, fall asleep").unwrap(), "asleep", "{service:?}");
        let start = Instant::now();
        drop(chat);
        assert!(hold.is_let_go(Duration::from_secs(20)), "{service:?} is still running");
        assert!(start.elapsed() < Duration::from_secs(30), "{service:?}: closing waited for the program");
    }
}

/// A program takes what it is sent only as fast as it reads. One that hangs reads nothing, and a long message to it
/// must not wait for ever, with every later question behind it.
#[test]
fn a_program_that_has_stopped_reading_does_not_hold_a_question_for_ever() {
    let mut claude = open(Service::Claude);
    assert_eq!(ask(&mut *claude, "stand-in, fall asleep").unwrap(), "asleep");
    // More than a pipe takes on any system while nobody reads from it.
    let long = "слово ".repeat(200_000);
    let (sender, ended) = mpsc::channel();
    std::thread::spawn(move || {
        let cancel = Cancel::default();
        std::thread::spawn({
            let cancel = cancel.clone();
            // The user waits a moment and gives up.
            move || {
                std::thread::sleep(Duration::from_millis(300));
                cancel.cancel();
            }
        });
        let result = claude.ask(&long, &cancel, &mut |_| {});
        let _ = sender.send(result.map_err(|error| Problem::of(&error)));
    });
    // The stand-in sleeps for a minute. Giving it up takes the five seconds of a program that does not stop.
    let result = ended.recv_timeout(Duration::from_secs(30)).expect("the question still waits for the program");
    assert!(result.is_err(), "{result:?}");
}

fn role(service: Service, instructions: &'static str, background: &'static str) -> Role {
    let background = Box::new(|| background.to_owned());
    Role { connection: Connection::new(service, None), instructions, background, effort: Effort::Low }
}

#[test]
fn a_program_that_breaks_off_is_started_again() {
    use_stand_ins();
    let mut assistant = Assistant::new(role(Service::Claude, "", "background"), || {});
    let first = assistant.ask("[00:01] Others: hello\n".into(), "hint".into());
    assert_eq!(answer(&assistant, first).unwrap(), "turn 1!");
    let crash = assistant.ask(String::new(), "crash".into());
    assert_eq!(answer(&assistant, crash), Err(Problem::Ended), "it breaks off twice, so this is no accident");
    let next = assistant.ask("[00:09] Others: and now?\n".into(), "hint".into());
    assert_eq!(answer(&assistant, next).unwrap(), "turn 1!", "a new conversation");
}

/// The computer slept, or the program was closed in some other way while nobody looked. The next question starts a
/// new one and tells it everything again.
#[test]
fn a_program_that_is_gone_when_the_next_question_comes_is_started_again() {
    use_stand_ins();
    for service in PROGRAMS {
        let mut assistant = Assistant::new(role(service, "Be brief.", "Offer: 12 days."), || {});
        let first = assistant.ask("[00:01] Others: one\n".into(), "stand-in, answer and leave".into());
        assert_eq!(answer(&assistant, first).as_deref(), Ok("leaving"), "{service:?}");
        let next = assistant.ask("[00:02] Others: two\n".into(), "stand-in, say it back".into());
        let told = answer(&assistant, next).unwrap();
        let all = "Offer: 12 days.\n\n[00:01] Others: one\n[00:02] Others: two\n\nstand-in, say it back";
        assert!(told.ends_with(all), "{service:?}: {told}");
    }
}

#[test]
fn only_the_newest_question_is_answered() {
    use_stand_ins();
    for service in [Service::Claude, Service::ChatGpt] {
        let mut assistant = Assistant::new(role(service, "", ""), || {});
        // The first answer is under way when the second question comes.
        let old = assistant.ask("one\n".into(), "a long story".into());
        let mut said = vec![support::event(&assistant)];
        assert!(matches!(&said[0], Event::Text(id, _) if *id == old), "{service:?}: {said:?}");
        let new = assistant.ask("two\n".into(), "hint".into());
        said.extend(events(&assistant, new));
        // And two questions in the same moment.
        let skipped = assistant.ask("three\n".into(), "a long story".into());
        let last = assistant.ask("four\n".into(), "hint".into());
        said.extend(events(&assistant, last));

        let ended: Vec<&Event> =
            said.iter().filter(|event| matches!(event, Event::Done(_) | Event::Failed(..))).collect();
        assert_eq!(ended, [&Event::Done(new), &Event::Done(last)], "{service:?}: {said:?}");
        assert!(!text(&said, new).is_empty() && !text(&said, last).is_empty(), "{service:?}: {said:?}");
        assert!(old < new && new < skipped && skipped < last);
        assert_eq!(assistant.event(), None, "{service:?}");
    }
}

/// The worst case: a program that goes on writing and does not hear the request to stop. If a later version changes
/// how it wants to be asked, this is what it will look like. It costs five seconds, not the rest of the answer, and
/// then the next question gets a program of its own.
#[test]
fn a_program_that_does_not_stop_is_replaced() {
    use_stand_ins();
    std::thread::scope(|scope| {
        for (service, answer) in [(Service::Claude, "turn 1!"), (Service::ChatGpt, "Hello")] {
            scope.spawn(move || {
                let mut assistant = Assistant::new(role(service, "", ""), || {});
                let old = assistant.ask("one\n".into(), "stand-in, talk on".into());
                assert_eq!(support::event(&assistant), Event::Text(old, "on ".into()), "{service:?}");
                let start = Instant::now();
                let next = assistant.ask("two\n".into(), "hint".into());
                let said = events(&assistant, next);
                // The stand-in writes for 25 seconds.
                assert!(start.elapsed() < Duration::from_secs(15), "{service:?}: {:?}", start.elapsed());
                // The user has taken the first question back, so its failure is nothing to show.
                assert_eq!(said.last(), Some(&Event::Done(next)), "{service:?}: {said:?}");
                assert!(said.iter().all(|event| !matches!(event, Event::Failed(..))), "{service:?}: {said:?}");
                assert_eq!(text(&said, next), answer, "{service:?}: a new program");
            });
        }
    });
}

/// Antigravity cannot stop a single answer. Its program is closed, and the next question tells a new one everything.
#[test]
fn a_stopped_answer_of_antigravity_costs_a_new_start_and_nothing_else() {
    use_stand_ins();
    let mut assistant = Assistant::new(role(Service::Gemini, "Be brief.", "Offer: 12 days."), || {});
    let stopped = assistant.ask("[00:01] Others: one\n".into(), "a long story".into());
    assert_eq!(support::event(&assistant), Event::Text(stopped, "Once".into()));
    let next = assistant.ask("[00:02] Others: two\n".into(), "stand-in, say it back".into());
    assert_eq!(
        answer(&assistant, next).unwrap(),
        "Be brief.\n\nOffer: 12 days.\n\n[00:01] Others: one\n[00:02] Others: two\n\nstand-in, say it back"
    );
}
