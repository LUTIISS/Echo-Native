//! Claude through Claude Code, the official program. One process carries the whole conversation: it takes about a
//! second to start, and after that the first word of an answer arrives in two thirds of one.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context as _, Result, bail};
use echo_core::library::write_atomic;
use echo_core::transcribe::{Cancel, Cancelled};
use serde_json::{Value, json};

use crate::chat::{Chat, Connection, Effort, Model, Problem};
use crate::program::{Program, STOPPING, prepare};

pub(crate) struct Claude {
    program: Program,
}

impl Claude {
    pub fn open(connection: &Connection, instructions: &str, effort: Effort) -> Result<Self> {
        let mut run = prepare("claude")?;
        let file = instructions_file(run.get_current_dir().context("no folder")?, instructions)?;
        run.args(["-p", "--input-format", "stream-json", "--output-format", "stream-json"]);
        run.args(["--include-partial-messages", "--verbose", "--no-session-persistence"]);
        // No tools, no plugins, no settings and no notes of the user: it only talks.
        run.args(["--tools", "", "--strict-mcp-config", "--setting-sources", "", "--disable-slash-commands"]);
        run.args(["--effort", effort.name(), "--model", connection.model().unwrap_or("opus")]);
        run.arg("--system-prompt-file").arg(file);
        Ok(Self { program: Program::start(run)? })
    }

    /// Asks the program to stop, and reads up to the end of the answer so that the next one starts clean.
    ///
    /// A question that is taken back at once finds a program that has not begun yet. It says that it has stopped, and
    /// then it begins and writes the whole answer. So it is told once more when it begins. With nothing to stop, it
    /// only says so again, and that is passed over.
    fn interrupt(&mut self) -> Result<()> {
        let stop = json!({
            "type": "control_request", "request_id": "stop", "request": { "subtype": "interrupt" }
        });
        self.program.send(&stop)?;
        let mut has_answered = false;
        let patience = Cancel::default();
        // For all of it: a program that does not hear the request may go on writing for minutes.
        let limit = Instant::now() + STOPPING;
        loop {
            let left = limit.saturating_duration_since(Instant::now());
            if left.is_zero() {
                bail!("Claude Code does not stop");
            }
            let Some(line) = self.program.line(&patience, left)? else { bail!(Problem::Ended) };
            let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
            match message["type"].as_str() {
                Some("result") => return Ok(()),
                Some("control_response") => has_answered = true,
                Some("system" | "stream_event") if has_answered => {
                    self.program.send(&stop)?;
                    has_answered = false;
                }
                _ => {}
            }
        }
    }
}

/// Instructions travel in a file: a command line on Windows is too short for them and cannot hold line breaks. The name
/// depends on the text, because conversations of different kinds may begin at the same moment.
fn instructions_file(dir: &Path, instructions: &str) -> Result<PathBuf> {
    let mut hasher = DefaultHasher::new();
    instructions.hash(&mut hasher);
    let file = dir.join(format!("instructions-{:016x}.txt", hasher.finish()));
    if std::fs::read_to_string(&file).ok().as_deref() != Some(instructions) {
        write_atomic(&file, instructions.as_bytes())?;
    }
    Ok(file)
}

impl Chat for Claude {
    fn ask(&mut self, message: &str, cancel: &Cancel, on_text: &mut dyn FnMut(&str)) -> Result<()> {
        self.program.send(&json!({ "type": "user", "message": { "role": "user", "content": message } }))?;
        let mut has_text = false;
        loop {
            let message = match self.program.message(cancel) {
                Err(error) if error.is::<Cancelled>() => {
                    self.interrupt()?;
                    return Err(error);
                }
                message => message?,
            };
            match message["type"].as_str() {
                Some("stream_event") => {
                    if let Some(text) = message["event"]["delta"]["text"].as_str() {
                        has_text |= !text.is_empty();
                        on_text(text);
                    }
                }
                Some("result") if message["is_error"] == true => return Err(problem(&message).into()),
                Some("result") => {
                    // When the connection is bad, Claude Code asks once more and gets the answer in one piece.
                    if let Some(text) = message["result"].as_str().filter(|_| !has_text) {
                        on_text(text);
                    }
                    return Ok(());
                }
                _ => {}
            }
        }
    }
}

fn problem(result: &Value) -> Problem {
    let said = result["result"].as_str().or(result["errors"][0].as_str()).unwrap_or("Claude Code failed");
    if said.contains("Not logged in") || said.contains("/login") {
        return Problem::SignedOut;
    }
    Problem::Said(said.to_owned())
}

/// The short names always mean the newest version of each model.
pub(crate) fn models() -> Result<Vec<Model>> {
    let mut run = prepare("claude")?;
    run.args(["auth", "status", "--json"]);
    let output = run.output()?;
    // An old version does not know the question. It will tell when it is asked something.
    let status: Value = serde_json::from_slice(&output.stdout).unwrap_or_default();
    if status["loggedIn"] == false {
        return Err(Problem::SignedOut.into());
    }
    let models = [("opus", "Opus"), ("sonnet", "Sonnet"), ("haiku", "Haiku"), ("fable", "Fable")];
    Ok(models.map(|(id, name)| Model { id: id.into(), name: name.into() }).to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_kinds_of_conversations_do_not_share_their_instructions() {
        let dir = tempfile::tempdir().unwrap();
        let summary = instructions_file(dir.path(), "write notes").unwrap();
        let questions = instructions_file(dir.path(), "answer").unwrap();
        assert_eq!(std::fs::read_to_string(&summary).unwrap(), "write notes");
        assert_eq!(std::fs::read_to_string(&questions).unwrap(), "answer");
        assert_eq!(instructions_file(dir.path(), "answer").unwrap(), questions);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn a_program_that_nobody_has_signed_in_to_is_known_by_its_words() {
        for said in ["Not logged in · Please run /login", "Invalid API key · Please run /login"] {
            assert_eq!(problem(&json!({ "is_error": true, "result": said })), Problem::SignedOut);
        }
        let low = json!({ "is_error": true, "errors": ["Credit balance is too low"] });
        assert_eq!(problem(&low), Problem::Said("Credit balance is too low".into()));
        assert_eq!(problem(&json!({ "is_error": true })), Problem::Said("Claude Code failed".into()));
    }
}
