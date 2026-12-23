//! The official programs of the subscriptions. Stand-ins that speak the same way take their place, so no account is
//! needed. One test uses the real Claude Code: `cargo test -p echo-ai --test subscriptions -- --ignored`.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use echo_ai::chat::{self, Connection, Effort, Problem};
use echo_ai::program::STAND_INS;
use echo_ai::{Assistant, Event, Role, Service, prompts};
use echo_core::transcribe::{Cancel, Cancelled};

const CLAUDE: &str = r#"#!/bin/sh
[ "$1" = auth ] && { echo '{"loggedIn": true}'; exit; }
say() { printf '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"%s"}}}\n' "$1"; }
echo '{"type":"system","subtype":"init"}'
turn=0
while read -r line; do
    turn=$((turn + 1))
    case "$line" in
    *interrupt*) echo '{"type":"control_response"}'; echo '{"type":"result","subtype":"error_during_execution","is_error":true}' ;;
    *"long story"*) say "Once" ;;
    *crash*) exit 1 ;;
    *limit*) echo '{"type":"result","is_error":true,"result":"You have hit your limit"}' ;;
    *) say "turn $turn"; say "!"; echo '{"type":"result","is_error":false,"result":"turn"}' ;;
    esac
done
"#;

const CODEX: &str = r#"#!/bin/sh
[ "$1" = mcp ] && { echo 'a warning'; echo '[{"name": "files", "enabled": true}, {"name": "my-mail"}]'; exit; }
echo "$*" > "${0%/*}/codex-arguments"
while read -r line; do
    id=$(echo "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
    case "$line" in
    *'"initialize"'*) echo "{\"id\":$id,\"result\":{}}" ;;
    *account/read*) echo "{\"id\":$id,\"result\":{\"account\":{\"type\":\"chatgpt\"},\"requiresOpenaiAuth\":true}}" ;;
    *model/list*) echo "{\"id\":$id,\"result\":{\"data\":[{\"model\":\"gpt-x\",\"displayName\":\"GPT X\"}]}}" ;;
    *thread/start*) echo '{"method":"thread/started","params":{}}'; echo "{\"id\":$id,\"result\":{\"thread\":{\"id\":\"t1\"}}}" ;;
    *turn/interrupt*) echo '{"method":"turn/completed","params":{"turn":{"status":"interrupted"}}}' ;;
    *turn/start*)
        echo "{\"id\":$id,\"result\":{\"turn\":{\"id\":\"u1\"}}}"
        echo '{"method":"item/agentMessage/delta","params":{"delta":"Hello"}}'
        case "$line" in *"long story"*) ;; *) echo '{"method":"turn/completed","params":{"turn":{"status":"completed","error":null}}}' ;; esac ;;
    esac
done
"#;

const AGY: &str = r#"#!/bin/sh
[ -e "${0%/*}/signed-out" ] && { echo 'Error: authentication required. Run agy to log in.' >&2; exit 1; }
[ "$1" = models ] && { printf 'gemini-x-low\tGemini X (Low)\n'; exit; }
case "$*" in *"--agent echo"*) tools='' ;; *) tools='"command"' ;; esac
[ -e .agents/agents/echo.md ] || tools='"read_file"'
echo "{\"event\":\"init\",\"init\":{\"tools\":[$tools]}}"
while read -r line; do
    echo '{"event":"step_update","step_update":{"state":"DONE","step_type":"user_input"}}'
    echo '{"event":"step_update","step_update":{"state":"ACTIVE","step_type":"agent_response","text_delta":"ap"}}'
    echo '{"event":"step_update","step_update":{"state":"DONE","step_type":"agent_response","text_delta":"ple"}}'
    case "$line" in *"signed out"*) echo '{"event":"result","result":{"status":"ERROR","error":"authentication required"}}' ;;
    *) echo '{"event":"result","result":{"status":"SUCCESS","response":"apple"}}' ;; esac
done
"#;

/// Every test calls this first, or it would talk to the real programs.
fn use_stand_ins() {
    static DIR: LazyLock<PathBuf> = LazyLock::new(|| {
        let dir = tempfile::tempdir().unwrap().keep();
        for (name, script) in [("claude", CLAUDE), ("codex", CODEX), ("agy", AGY)] {
            let file = dir.join(name);
            std::fs::write(&file, script).unwrap();
            std::fs::set_permissions(&file, PermissionsExt::from_mode(0o755)).unwrap();
        }
        dir
    });
    STAND_INS.get_or_init(|| DIR.clone());
}

fn ask(chat: &mut dyn chat::Chat, question: &str) -> anyhow::Result<String> {
    let mut answer = String::new();
    chat.ask(question, &Cancel::default(), &mut |text| answer.push_str(text))?;
    Ok(answer)
}

#[test]
fn one_program_carries_the_whole_conversation() {
    use_stand_ins();
    let mut claude = chat::open(&Connection::new(Service::Claude, None), "", Effort::Low).unwrap();
    assert_eq!(ask(&mut *claude, "one").unwrap(), "turn 1!");
    assert_eq!(ask(&mut *claude, "two").unwrap(), "turn 2!");
    let error = ask(&mut *claude, "limit").unwrap_err();
    assert_eq!(Problem::of(&error), Problem::Said("You have hit your limit".into()));
    for (service, answer) in [(Service::ChatGpt, "Hello"), (Service::Gemini, "apple")] {
        let mut chat = chat::open(&Connection::new(service, None), "", Effort::Low).unwrap();
        assert_eq!([(); 2].map(|()| ask(&mut *chat, "question").unwrap()), [answer; 2]);
    }
}

#[test]
fn an_answer_can_be_stopped_in_every_program() {
    use_stand_ins();
    for service in [Service::Claude, Service::ChatGpt] {
        let mut chat = chat::open(&Connection::new(service, None), "", Effort::Low).unwrap();
        let cancel = Cancel::default();
        let start = Instant::now();
        let error = chat.ask("a long story", &cancel, &mut |_| cancel.cancel()).unwrap_err();
        assert!(error.is::<Cancelled>() && start.elapsed() < Duration::from_secs(2));
        assert!(!ask(&mut *chat, "next").unwrap().is_empty(), "the conversation goes on");
    }
}

/// What people say on a call must never turn into an action.
#[test]
fn nobody_brings_tools_along() {
    use_stand_ins();
    let mut codex = chat::open(&Connection::new(Service::ChatGpt, None), "", Effort::Low).unwrap();
    assert_eq!(ask(&mut *codex, "question").unwrap(), "Hello");
    let arguments = std::fs::read_to_string(STAND_INS.get().unwrap().join("codex-arguments")).unwrap();
    for off in ["shell_tool=false", "mcp_servers.files.enabled=false", "mcp_servers.my-mail.enabled=false"] {
        assert!(arguments.contains(off), "{arguments}");
    }
}

#[test]
fn models_and_accounts_are_understood() {
    use_stand_ins();
    let names =
        |service| chat::models(&Connection::new(service, None)).unwrap().into_iter().map(|m| m.id).collect::<Vec<_>>();
    assert_eq!(names(Service::Claude)[0], "opus");
    assert_eq!(names(Service::ChatGpt), ["gpt-x"]);
    assert_eq!(names(Service::Gemini), ["gemini-x-low"]);
    let mut gemini = chat::open(&Connection::new(Service::Gemini, None), "", Effort::Low).unwrap();
    assert_eq!(Problem::of(&ask(&mut *gemini, "signed out").unwrap_err()), Problem::SignedOut);
}

fn role(service: Service, instructions: &'static str, background: &'static str) -> Role {
    let background = Box::new(|| background.to_owned());
    Role { connection: Connection::new(service, None), instructions, background, effort: Effort::Low }
}

/// Waits for the answer to a question.
fn answer(assistant: &Assistant, question: u64) -> Result<String, Problem> {
    let mut answer = String::new();
    let start = Instant::now();
    loop {
        assert!(start.elapsed() < Duration::from_secs(60), "no answer");
        match assistant.event() {
            Some(Event::Text(id, text)) if id == question => answer.push_str(&text),
            Some(Event::Done(id)) if id == question => return Ok(answer),
            Some(Event::Failed(id, problem)) if id == question => return Err(problem),
            Some(_) => {}
            None => std::thread::sleep(Duration::from_millis(2)),
        }
    }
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

#[test]
fn a_missing_key_is_told_before_the_first_question() {
    // A server without an address stands for everything that can be wrong from the start.
    let assistant = Assistant::new(role(Service::Custom, "", ""), || {});
    let start = Instant::now();
    let event =
        std::iter::from_fn(|| (start.elapsed() < Duration::from_secs(5)).then(|| assistant.event())).flatten().next();
    assert_eq!(event, Some(Event::Closed(Problem::NoAddress)));
}

#[test]
fn only_the_newest_question_is_answered() {
    use_stand_ins();
    let mut assistant = Assistant::new(role(Service::Claude, "", ""), || {});
    assistant.ask("one\n".into(), "a long story".into());
    std::thread::sleep(Duration::from_millis(300));
    let last = assistant.ask("two\n".into(), "hint".into());
    assert!(answer(&assistant, last).is_ok());
    assert_eq!(assistant.event(), None);
}

/// The whole way with the real thing: a call made up for this test, a document, and questions while the call goes on.
#[test]
#[ignore = "needs Claude Code, signed in, and uses a little of the subscription"]
fn claude_helps_in_a_call() {
    let background = "# Documents of the project\n\n## Offer.docx\nMobile app for a bakery. Prototype: 12 working days. \
                      Design system: 9 working days. Price of the prototype: 180 000 roubles.";
    let mut assistant = Assistant::new(role(Service::Claude, prompts::LIVE, background), || {});
    std::thread::sleep(Duration::from_secs(2));
    let mut take = |news: &str, task: String| {
        let start = Instant::now();
        let id = assistant.ask(news.into(), task);
        let answer = answer(&assistant, id).unwrap();
        println!("--- {:.1} s\n{answer}", start.elapsed().as_secs_f32());
        answer
    };
    let call = "[00:04] Others: Добрый день! Мы посмотрели ваше предложение, в целом всё нравится.\n\
                [00:11] Me: Здравствуйте, рад слышать.\n[00:14] Others: А за сколько дней вы сделаете прототип?\n";
    let hint = take(call, prompts::heard_question("А за сколько дней вы сделаете прототип?"));
    assert!(hint.contains("12") || hint.contains("двенадцат"), "the number is in the document");
    let small_talk = take(
        "[00:31] Others: Слушайте, а меня вообще слышно?\n",
        prompts::heard_question("Слушайте, а меня вообще слышно?"),
    );
    assert!(prompts::is_nothing(&small_talk), "a sound check needs no hint");
    take("[00:40] Others: И сколько будет стоить поддержка приложения после запуска?\n", prompts::HINT.into());
    take("", prompts::aside("что они сказали о предложении?"));
}
