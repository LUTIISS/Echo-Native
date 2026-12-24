//! Codex as Echo uses it: `codex mcp list --json`, and `codex app-server`, which answers requests line by line.
//!
//! Every question gets the answer `Hello`. `long story` in a question begins an answer and never ends it, `crash`
//! ends the program, and the model `gpt-refused` is turned down when a conversation begins. A question that says
//! `stand-in, ` and then a wish gets that. The wishes are those of the stand-in for Claude Code, without the ones
//! that only make sense there, and with `which thread` (the request that began the conversation, as it arrived).
//!
//! Files next to the program: every `app-server` adds its arguments to `codex-arguments`. With `signed-out` nobody
//! is signed in. With `old-version` the program cannot say which tool servers it has.

use std::net::TcpStream;
use std::time::Duration;

use crate::claude::{half, hold, last_words, rubbish, text, wish};
use crate::{has, json, lines, note, number, say};

pub fn run(arguments: &[String]) -> i32 {
    if arguments.first().is_some_and(|first| first == "mcp") {
        if has("old-version") {
            eprintln!("error: unexpected argument '--json' found");
            return 2;
        }
        say("a warning");
        say(r#"[{"name": "files", "enabled": true}, {"name": "my-mail"}]"#);
        return 0;
    }
    note("codex-arguments", &arguments.join(" "));
    let mut server = Server { arguments, thread: String::new(), is_writing: false, held: None };
    for line in lines() {
        let id = number(&line, "\"id\":").unwrap_or_default();
        match text(&line, "method").unwrap_or_default().as_str() {
            "initialize" => answer(id, "{}"),
            "account/read" if has("signed-out") => answer(id, r#"{"account":null,"requiresOpenaiAuth":true}"#),
            "account/read" => answer(id, r#"{"account":{"type":"chatgpt"},"requiresOpenaiAuth":true}"#),
            "model/list" => answer(id, r#"{"data":[{"model":"gpt-x","displayName":"GPT X"},{"id":"gpt-y"}]}"#),
            "thread/start" if line.contains("gpt-refused") => refuse(id, "The model gpt-refused does not exist."),
            "thread/start" => {
                server.thread = line;
                say(r#"{"method":"thread/started","params":{}}"#);
                answer(id, r#"{"thread":{"id":"t1"}}"#);
            }
            "turn/interrupt" if server.is_writing => {
                server.is_writing = false;
                completed("interrupted", None);
                // The real server confirms the request too, after the answer has ended.
                answer(id, "{}");
            }
            "turn/interrupt" => refuse(id, "no active turn to interrupt"),
            "turn/start" => {
                if let Some(code) = server.turn(id, &line) {
                    return code;
                }
            }
            _ => {}
        }
    }
    0
}

struct Server<'a> {
    arguments: &'a [String],
    /// The request that began the conversation, as it arrived.
    thread: String,
    /// An answer has begun and not ended.
    is_writing: bool,
    held: Option<TcpStream>,
}

impl Server<'_> {
    /// Answers one question. `Some` ends the program.
    fn turn(&mut self, id: u64, line: &str) -> Option<i32> {
        let wish = wish(line);
        if wish == "went wrong" {
            refuse(id, "thread not found");
            return None;
        }
        answer(id, r#"{"turn":{"id":"u1"}}"#);
        match wish {
            "say it back" => {
                let said = text(line, "text").unwrap_or_default();
                let (first, second) = said.split_at(said.floor_char_boundary(said.len() / 2));
                delta(first);
                delta(second);
                completed("completed", None);
            }
            "which arguments" => told(&self.arguments.join("\n")),
            "which thread" => told(&self.thread),
            "the real way" => the_real_way(),
            "with noise" => {
                rubbish();
                say(r#"{"id":999999,"result":{"turn":{"id":"someone else's"}}}"#);
                say("{\"method\":\"item/agentMessage/delta\",\"params\":{\"delta\":\"clean\"}}\r");
                say(
                    "{\"method\":\"turn/completed\",\"params\":{\"turn\":{\"status\":\"completed\",\"error\":null}}}\r",
                );
            }
            "half a line" => {
                half(r#"{"method":"item/agentMessage/delta","params":{"delta":"This must not be shown at all"}}"#);
                return Some(1);
            }
            "slow story" => {
                delta("One");
                std::thread::sleep(Duration::from_millis(400));
                delta("Two");
                completed("completed", None);
            }
            "keep silent" => self.is_writing = true,
            "answer and leave" => {
                told("leaving");
                return Some(0);
            }
            // Answers, and then does not even read what it is sent, the way a program does that hangs.
            "fall asleep" => {
                told("asleep");
                std::thread::sleep(Duration::from_secs(60));
            }
            // Hears nothing while it writes, not even the request to stop.
            "talk on" => {
                for _ in 0..500 {
                    delta("on ");
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            "signed out" => completed("failed", Some("unexpected status 401 Unauthorized")),
            "used up" => completed("failed", Some("You've hit your usage limit.")),
            "crash loudly" => {
                last_words();
                return Some(1);
            }
            "hold on to" => {
                self.held = hold(line);
                told(if self.held.is_some() { "holding" } else { "nobody there" });
            }
            _ if line.contains("long story") => {
                delta("Hello");
                self.is_writing = true;
            }
            _ if line.contains("crash") => return Some(1),
            _ => told("Hello"),
        }
        None
    }
}

fn answer(id: u64, result: &str) {
    say(&format!(r#"{{"id":{id},"result":{result}}}"#));
}

fn refuse(id: u64, message: &str) {
    say(&format!(r#"{{"id":{id},"error":{{"code":-32600,"message":"{}"}}}}"#, json(message)));
}

/// A part of an answer, the way it arrives while the model writes.
fn delta(text: &str) {
    say(&format!(r#"{{"method":"item/agentMessage/delta","params":{{"delta":"{}"}}}}"#, json(text)));
}

fn completed(status: &str, error: Option<&str>) {
    let error = error.map_or("null".to_owned(), |error| format!(r#"{{"message":"{}"}}"#, json(error)));
    say(&format!(r#"{{"method":"turn/completed","params":{{"turn":{{"status":"{status}","error":{error}}}}}}}"#));
}

fn told(text: &str) {
    delta(text);
    completed("completed", None);
}

/// Everything the real server sends for one answer: its thoughts, the answer in pieces, the answer once more as a
/// whole, and notes for itself. Only `Hello` is meant to be read.
fn the_real_way() {
    say(r#"{"method":"turn/started","params":{"turn":{"id":"u1","status":"inProgress"}}}"#);
    say(r#"{"method":"item/started","params":{"item":{"type":"reasoning","id":"r1"}}}"#);
    say(r#"{"method":"item/reasoning/summaryTextDelta","params":{"delta":"secret thoughts","itemId":"r1"}}"#);
    say(r#"{"method":"item/completed","params":{"item":{"type":"reasoning","id":"r1"}}}"#);
    say(r#"{"method":"item/started","params":{"item":{"type":"agentMessage","id":"m1","text":""}}}"#);
    delta("Hel");
    delta("lo");
    say(r#"{"method":"item/completed","params":{"item":{"type":"agentMessage","id":"m1","text":"Hello"}}}"#);
    say(r#"{"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"total":{"outputTokens":5}}}}"#);
    completed("completed", None);
}
