//! Antigravity's `agy` as Echo uses it: `agy models`, and one conversation over the standard input and output.
//!
//! Every message gets the answer `apple`, in two pieces. `signed out` in a message is answered the way a program
//! is that nobody has signed in to, `long story` begins an answer and never ends it, and `crash` ends the program.
//! A message that says `stand-in, ` and then a wish gets that. The wishes are those of the stand-in for Claude Code,
//! without the ones that only make sense there, and with `which agent` (the agent file it has found).
//!
//! Files next to the program: with `signed-out` every start ends at once, with the words of a program that nobody
//! has signed in to.
//!
//! In the working folder: `.agents/agents/echo.md` is the agent that Echo brings along. Started without that file,
//! without what it has to say, or without `--agent echo`, the program tells which tools it has kept. So does the
//! model `keeps-tools`, whatever the agent says.

use std::time::Duration;

use crate::claude::{half, hold, last_words, rubbish, text, wish};
use crate::{after, has, json, lines, say};

pub fn run(arguments: &[String]) -> i32 {
    if has("signed-out") {
        eprintln!("Error: authentication required. Run agy to log in.");
        return 1;
    }
    if arguments.first().is_some_and(|first| first == "models") {
        // One line for people, and line ends the way a program for Windows writes them.
        print!("Available models:\r\ngemini-x-low\tGemini X (Low)\r\ngemini-x-high\tGemini X (High)\r\n");
        return 0;
    }
    let agent = std::fs::read_to_string(".agents/agents/echo.md").unwrap_or_default();
    let tools = if after(arguments, "--model") == Some("keeps-tools") {
        r#""shell""#
    } else if !arguments.join(" ").contains("--agent echo") {
        r#""command""#
    } else if !agent.contains("excludeDefaultComponents: true") {
        r#""read_file""#
    } else {
        ""
    };
    say(&format!(r#"{{"event":"init","init":{{"tools":[{tools}]}}}}"#));
    let mut held = None;
    for line in lines() {
        step("DONE", "user_input", None);
        match wish(&line) {
            "say it back" => {
                let said = text(&line, "content").unwrap_or_default();
                let (first, second) = said.split_at(said.floor_char_boundary(said.len() / 2));
                step("ACTIVE", "agent_response", Some(first));
                step("DONE", "agent_response", Some(second));
                done();
            }
            "which arguments" => answer(&arguments.join("\n")),
            "which agent" => answer(&agent),
            "the real way" => {
                step("ACTIVE", "thinking", Some("secret thoughts"));
                step("DONE", "thinking", None);
                step("ACTIVE", "agent_response", Some("Hel"));
                step("DONE", "agent_response", Some("lo"));
                say(r#"{"event":"usage","usage":{"output_tokens":5}}"#);
                say(r#"{"event":"result","result":{"status":"SUCCESS","response":"Hello"}}"#);
            }
            "with noise" => {
                rubbish();
                say(
                    "{\"event\":\"step_update\",\"step_update\":{\"step_type\":\"agent_response\",\"text_delta\":\"clean\"}}\r",
                );
                say("{\"event\":\"result\",\"result\":{\"status\":\"SUCCESS\"}}\r");
            }
            "half a line" => {
                half(
                    r#"{"event":"step_update","step_update":{"step_type":"agent_response","text_delta":"This must not be shown"}}"#,
                );
                return 1;
            }
            "slow story" => {
                step("ACTIVE", "agent_response", Some("One"));
                std::thread::sleep(Duration::from_millis(400));
                step("DONE", "agent_response", Some("Two"));
                done();
            }
            "keep silent" => {}
            "answer and leave" => {
                answer("leaving");
                return 0;
            }
            // Answers, and then does not even read what it is sent, the way a program does that hangs.
            "fall asleep" => {
                answer("asleep");
                std::thread::sleep(Duration::from_secs(60));
            }
            "used up" => failed(Some("Quota exceeded for this model.")),
            "went wrong" => failed(Some(" The model is overloaded. \n")),
            "went wrong without a word" => failed(None),
            "crash loudly" => {
                last_words();
                return 1;
            }
            "hold on to" => {
                held = hold(&line);
                answer(if held.is_some() { "holding" } else { "nobody there" });
            }
            _ if line.contains("signed out") => failed(Some("authentication required")),
            _ if line.contains("long story") => step("ACTIVE", "agent_response", Some("Once")),
            _ if line.contains("crash") => return 1,
            _ => {
                step("ACTIVE", "agent_response", Some("ap"));
                step("DONE", "agent_response", Some("ple"));
                say(r#"{"event":"result","result":{"status":"SUCCESS","response":"apple"}}"#);
            }
        }
    }
    drop(held);
    0
}

/// What the program is doing at the moment, with the next piece of text if there is one.
fn step(state: &str, kind: &str, text: Option<&str>) {
    let text = text.map(|text| format!(r#","text_delta":"{}""#, json(text))).unwrap_or_default();
    say(&format!(r#"{{"event":"step_update","step_update":{{"state":"{state}","step_type":"{kind}"{text}}}}}"#));
}

fn done() {
    say(r#"{"event":"result","result":{"status":"SUCCESS"}}"#);
}

fn answer(text: &str) {
    step("DONE", "agent_response", Some(text));
    done();
}

fn failed(error: Option<&str>) {
    let error = error.map(|error| format!(r#","error":"{}""#, json(error))).unwrap_or_default();
    say(&format!(r#"{{"event":"result","result":{{"status":"ERROR"{error}}}}}"#));
}
