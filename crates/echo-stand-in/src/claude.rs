//! Claude Code as Echo uses it: `claude auth status`, and one conversation over the standard input and output.
//!
//! Every message gets the answer `turn N` and `!`, in two pieces. A file `claude-answer` next to the program holds
//! another answer, which is also sent in two pieces. Words in a message change what happens: `interrupt` is taken
//! for the request to stop, `long story` begins an answer and never ends it, `crash` ends the program, and `limit`
//! is answered the way a used-up subscription is.
//!
//! The request to stop is answered as the real program was seen to do it. In the middle of an answer it confirms and
//! ends the answer as failed. With nothing to stop it only confirms. A request that comes before the program has
//! begun is confirmed and forgotten (`begin late`).
//!
//! A message that says `stand-in, ` and then a wish gets that, as in `stand-in, say it back`. The wishes: `say it
//! back` (the message itself), `which arguments`, `which instructions`, `which folder`, `the real way` (thoughts, the
//! answer once more as a whole and notes around `Hello`), `in one piece`, `say nothing`, `with noise`, `slow story`
//! (two pieces, 400 ms apart), `keep silent`, `begin late` (begins after the first
//! request to stop, and then never ends by itself), `talk on` (writes for 25 seconds and hears nothing meanwhile, not
//! even the request to stop), `fall asleep` (answers, and then reads nothing for a minute), `answer and leave` (ends
//! quietly after its answer), `half a line`, `crash loudly`, `signed out`, `used up`, `went wrong`, `went wrong
//! without a word`, `hold on to <address>` (keeps a connection there for as long as it lives), `which turn` (the
//! number of this message in the conversation of this program, as `turn N`), and `used up unless sonnet` (refuses
//! like a used-up subscription, unless the program was started with a model called `sonnet`).
//!
//! Files next to the program: `claude-answer`, see above. With `signed-out` nobody is signed in. With `old-version`
//! the program does not know `auth status` yet.
//!
//! A message that asks for the moments of a call (`Point at the moments of this call`) is answered from a file of
//! its own, `moments of <name>.txt`, where the name is that of the recording as the message has it after
//! `# Recording: `. Every line of the file is a line of the answer, sent in two pieces. A line that names a moment
//! with `"at": "12:34"` is only sent if the message has a line of that moment, `[12:34]`: a model that is given a
//! part of a recording points at nothing outside it. `(wait)` waits a third of a second, `(stay)` leaves the answer
//! unfinished, `(refuse)` ends it the way a used-up subscription does, and `(silent)` ends it without a word. Without
//! the file the answer is a dash, and so is an answer that has no line for this message: nothing to point at. What the program was started with and told is written down for the test, a line of JSON for
//! every time it was asked, in `asked about <name>.txt`: its `arguments`, its `instructions` and the `message`.
//!
//! The helpers at the end are shared with the stand-ins of Codex and Antigravity.

use std::io::Write as _;
use std::net::TcpStream;
use std::time::Duration;

use crate::{after, has, json, lines, note, read, say};

const SIGNED_OUT: &str = r#"{"type":"result","is_error":true,"result":"Not logged in · Please run /login"}"#;
const DONE: &str = r#"{"type":"result","is_error":false,"result":"turn"}"#;

pub fn run(arguments: &[String]) -> i32 {
    if arguments.first().is_some_and(|first| first == "auth") {
        return account();
    }
    say(r#"{"type":"system","subtype":"init"}"#);
    let mut held = None;
    // An answer that has begun and not ended, and one that has not begun yet.
    let (mut is_writing, mut begins_late) = (false, false);
    for (turn, line) in lines().enumerate() {
        if line.contains("interrupt") {
            say(r#"{"type":"control_response"}"#);
            if std::mem::take(&mut is_writing) {
                say(r#"{"type":"result","subtype":"error_during_execution","is_error":true}"#);
            }
            if std::mem::take(&mut begins_late) {
                say(r#"{"type":"system","subtype":"init"}"#);
                piece("Late");
                is_writing = true;
            }
            continue;
        }
        if has("signed-out") {
            say(SIGNED_OUT);
            continue;
        }
        match wish(&line) {
            "say it back" => {
                let said = text(&line, "content").unwrap_or_default();
                let (first, second) = said.split_at(said.floor_char_boundary(said.len() / 2));
                piece(first);
                piece(second);
                say(DONE);
            }
            "which arguments" => answer(&arguments.join("\n")),
            "which instructions" => {
                let file = after(arguments, "--system-prompt-file").unwrap_or_default();
                answer(&std::fs::read_to_string(file).unwrap_or_default());
            }
            "which folder" => answer(&std::env::current_dir().unwrap_or_default().to_string_lossy()),
            // A conversation that has gone on in this program says so: its questions are numbered.
            "which turn" => answer(&format!("turn {}", turn + 1)),
            "used up unless sonnet" if after(arguments, "--model") != Some("sonnet") => {
                say(r#"{"type":"result","is_error":true,"result":"You have hit your limit"}"#);
            }
            "used up unless sonnet" => answer("Sonnet has room"),
            // When the connection is bad, the real program asks again and passes the answer on in one piece.
            "in one piece" => say(r#"{"type":"result","is_error":false,"result":"All of it"}"#),
            "say nothing" => say(r#"{"type":"result","is_error":false,"result":""}"#),
            "the real way" => the_real_way(),
            "with noise" => {
                rubbish();
                say("{\"type\":\"stream_event\",\"event\":{\"delta\":{\"type\":\"text_delta\",\"text\":\"clean\"}}}\r");
                say(&format!("{DONE}\r"));
            }
            "half a line" => {
                half(
                    r#"{"type":"stream_event","event":{"delta":{"type":"text_delta","text":"This must not be shown"}}}"#,
                );
                return 1;
            }
            "slow story" => {
                piece("One");
                std::thread::sleep(Duration::from_millis(400));
                piece("Two");
                say(DONE);
            }
            "keep silent" => is_writing = true,
            "begin late" => begins_late = true,
            "answer and leave" => {
                answer("leaving");
                return 0;
            }
            // Hears nothing while it writes, not even the request to stop.
            "talk on" => {
                for _ in 0..500 {
                    piece("on ");
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            // Answers, and then does not even read what it is sent, the way a program does that hangs.
            "fall asleep" => {
                answer("asleep");
                std::thread::sleep(Duration::from_secs(60));
            }
            "signed out" => say(SIGNED_OUT),
            "used up" => say(r#"{"type":"result","is_error":true,"result":"You have hit your limit"}"#),
            "went wrong" => say(r#"{"type":"result","is_error":true,"errors":["The request went wrong"]}"#),
            "went wrong without a word" => say(r#"{"type":"result","is_error":true}"#),
            "crash loudly" => {
                last_words();
                return 1;
            }
            "hold on to" => {
                held = hold(&line);
                answer(if held.is_some() { "holding" } else { "nobody there" });
            }
            _ if line.contains("Point at the moments of this call") => {
                match point_at(&text(&line, "content").unwrap_or_default(), arguments) {
                    Pointed::Ended => say(DONE),
                    Pointed::Unfinished => is_writing = true,
                    Pointed::Refused => {
                        say(r#"{"type":"result","is_error":true,"result":"You have hit your limit"}"#);
                    }
                    Pointed::Silent => say(r#"{"type":"result","is_error":false,"result":""}"#),
                }
            }
            _ if line.contains("long story") => {
                piece("Once");
                is_writing = true;
            }
            _ if line.contains("crash") => return 1,
            _ if line.contains("limit") => {
                say(r#"{"type":"result","is_error":true,"result":"You have hit your limit"}"#);
            }
            _ => {
                match read("claude-answer") {
                    Some(answer) => {
                        let answer = answer.trim_end();
                        let (first, second) = answer.split_at(answer.floor_char_boundary(answer.len() / 2));
                        piece(first);
                        piece(second);
                    }
                    None => {
                        piece(&format!("turn {}", turn + 1));
                        piece("!");
                    }
                }
                say(DONE);
            }
        }
    }
    drop(held);
    0
}

/// How an answer about the moments of a call has ended.
enum Pointed {
    Ended,
    Unfinished,
    Refused,
    Silent,
}

/// Answers a message that asks for the moments of a call, see the top of this file.
fn point_at(message: &str, arguments: &[String]) -> Pointed {
    let head = message.split("# Recording: ").nth(1).and_then(|rest| rest.lines().next()).unwrap_or_default();
    // The name, and after its last comma the day.
    let name = head.rsplit_once(", ").map_or(head, |(name, _)| name);
    let instructions = after(arguments, "--system-prompt-file").and_then(|file| std::fs::read_to_string(file).ok());
    let asked = [
        ("arguments", arguments.join(" ")),
        ("instructions", instructions.unwrap_or_default()),
        ("message", message.to_owned()),
    ];
    let asked = asked.map(|(key, value)| format!(r#""{key}": "{}""#, json(&value)));
    note(&format!("asked about {name}.txt"), &format!("{{{}}}", asked.join(", ")));
    let answer = read(&format!("moments of {name}.txt")).unwrap_or_default();
    let mut has_pointed = false;
    for line in answer.lines() {
        match line.trim() {
            "(wait)" => std::thread::sleep(Duration::from_millis(330)),
            "(stay)" => return Pointed::Unfinished,
            "(refuse)" => return Pointed::Refused,
            "(silent)" => return Pointed::Silent,
            _ => {
                let at = line.split_once("\"at\": \"").and_then(|(_, rest)| rest.split_once('"')).map(|(at, _)| at);
                if at.is_none_or(|at| message.contains(&format!("[{at}]"))) {
                    let (first, second) = line.split_at(line.floor_char_boundary(line.len() / 2));
                    piece(first);
                    piece(&format!("{second}\n"));
                    has_pointed = true;
                }
            }
        }
    }
    // A model that finds nothing in what it was given says so.
    if !has_pointed {
        piece("-");
    }
    Pointed::Ended
}

/// `claude auth status --json`.
fn account() -> i32 {
    if has("old-version") {
        eprintln!("error: unknown command 'auth'");
        return 1;
    }
    if has("signed-out") {
        say(r#"{"loggedIn": false, "authMethod": "none"}"#);
        return 1;
    }
    say(r#"{"loggedIn": true}"#);
    0
}

/// A part of an answer, the way it arrives while the model writes.
fn piece(text: &str) {
    let text = json(text);
    say(&format!(
        r#"{{"type":"stream_event","event":{{"type":"content_block_delta","delta":{{"type":"text_delta","text":"{text}"}}}}}}"#
    ));
}

fn answer(text: &str) {
    piece(text);
    say(DONE);
}

/// Everything the real program sends for one answer: its thoughts, the answer in pieces, the answer once more as a
/// whole, and notes for itself. Only `Hello` is meant to be read.
fn the_real_way() {
    let event = |event: &str| say(&format!(r#"{{"type":"stream_event","event":{event},"session_id":"s1"}}"#));
    say(r#"{"type":"system","subtype":"api_retry","attempt":1}"#);
    event(r#"{"type":"message_start","message":{"role":"assistant","content":[]}}"#);
    event(r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}"#);
    event(r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"secret thoughts"}}"#);
    event(r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"abc"}}"#);
    event(r#"{"type":"content_block_stop","index":0}"#);
    event(r#"{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}"#);
    event(r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Hel"}}"#);
    event(r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"lo"}}"#);
    event(r#"{"type":"content_block_stop","index":1}"#);
    say(r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Hello"}]}}"#);
    event(r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":5}}"#);
    event(r#"{"type":"message_stop"}"#);
    say(r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed"}}"#);
    say(r#"{"type":"result","subtype":"success","is_error":false,"result":"Hello","duration_ms":12}"#);
}

/// What a message asks this program to do: the words after `stand-in, `. A message may bring along what was said
/// before it, wishes and all, or a question that was stopped before it was sent. The question itself comes last, so the
/// last wish is the one that counts.
pub fn wish(line: &str) -> &str {
    let Some((_, rest)) = line.rsplit_once("stand-in, ") else { return "" };
    let end = rest.find(|letter: char| !(letter.is_ascii_lowercase() || letter == ' ')).unwrap_or(rest.len());
    rest[..end].trim_end()
}

/// The text that follows `key` in a line of JSON, such as `hello` in `"content":"hello"`.
pub fn text(line: &str, key: &str) -> Option<String> {
    let mark = format!("\"{key}\":\"");
    let mut letters = line[line.find(&mark)? + mark.len()..].chars();
    let mut text = String::new();
    loop {
        match letters.next()? {
            '"' => return Some(text),
            '\\' => match letters.next()? {
                'n' => text.push('\n'),
                'r' => text.push('\r'),
                't' => text.push('\t'),
                'u' => {
                    let code: String = letters.by_ref().take(4).collect();
                    text.push(char::from_u32(u32::from_str_radix(&code, 16).ok()?)?);
                }
                other => text.push(other),
            },
            letter => text.push(letter),
        }
    }
}

/// What programs print that is not meant for Echo: warnings, colours, empty lines, things that only look like a
/// message, and a line that ends the way Windows ends lines.
pub fn rubbish() {
    say("");
    say("npm warn deprecated: something old");
    say("\u{1b}[33mWarning:\u{1b}[0m an update is available");
    say("{ not a message");
    say("\"a text\"");
    say("42");
    say("[1, 2]");
    say("null");
    say("{}");
    say(
        "{\"type\":\"something new\",\"event\":\"something new\",\"method\":\"something/new\",\"text\":\"not for you\"}\r",
    );
    say("   ");
}

/// Half a line and nothing after it: what is left of a program that ends while it writes.
pub fn half(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(&line.as_bytes()[..line.len() / 2]).and_then(|()| out.flush());
}

/// The last words of a program that ends badly. More lines than Echo keeps.
pub fn last_words() {
    for step in 1..=12 {
        eprintln!("at step {step}");
    }
    eprintln!("Fatal: out of memory");
}

/// Connects to the address in a message like `hold on to 127.0.0.1:5000` and keeps the connection. Whoever listens
/// there learns when this program is gone, however it ends.
pub fn hold(line: &str) -> Option<TcpStream> {
    let (_, rest) = line.split_once("hold on to ")?;
    let address: String =
        rest.chars().take_while(|letter| letter.is_ascii_digit() || matches!(letter, '.' | ':')).collect();
    TcpStream::connect(address).ok()
}
