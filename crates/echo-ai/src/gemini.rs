//! Gemini through Antigravity's `agy`, the official program for Google's subscriptions.

use anyhow::{Context as _, Result, bail};
use echo_core::library::write_atomic;
use echo_core::transcribe::{Cancel, Cancelled};
use serde_json::{Value, json};

use crate::chat::{Chat, Connection, Effort, Model, Problem};
use crate::program::{Program, prepare};

/// It is made for writing code and has no switch for its tools. An agent of our own does without them.
const AGENT: &str = "---
name: echo
description: Answers questions about a conversation. It only talks.
excludeDefaultComponents: true
---
You answer questions about a conversation. You have no tools and need none.
";

pub(crate) struct Gemini {
    program: Option<Program>,
    /// It has no option for instructions, so they travel with the first message.
    instructions: Option<String>,
}

impl Gemini {
    pub fn open(connection: &Connection, instructions: &str, effort: Effort) -> Result<Self> {
        let mut run = prepare("agy")?;
        let agents = run.get_current_dir().context("no folder")?.join(".agents/agents");
        std::fs::create_dir_all(&agents)?;
        write_atomic(&agents.join("echo.md"), AGENT.as_bytes())?;
        run.args(["--input-format", "stream-json", "--output-format", "stream-json", "--sandbox"]);
        run.args(["--disable-slash-commands", "--agent", "echo"]);
        match connection.model() {
            // The names of its models already say how much they think.
            Some(model) => run.args(["--model", model]),
            None => run.args(["--effort", effort.name()]),
        };
        Ok(Self { program: Some(Program::start(run)?), instructions: Some(instructions.to_owned()) })
    }
}

impl Chat for Gemini {
    fn ask(&mut self, message: &str, cancel: &Cancel, on_text: &mut dyn FnMut(&str)) -> Result<()> {
        let Some(program) = &mut self.program else { bail!(Problem::Ended) };
        let message = match self.instructions.take() {
            Some(instructions) => format!("{instructions}\n\n{message}"),
            None => message.to_owned(),
        };
        program.send(&json!({ "event": "user", "message": { "content": message } })).map_err(last_words)?;
        loop {
            let message = match program.message(cancel) {
                Err(error) => {
                    if error.is::<Cancelled>() {
                        // There is no way to stop a single answer, so the conversation has to be opened again.
                        self.program = None;
                    }
                    return Err(last_words(error));
                }
                Ok(message) => message,
            };
            match message["event"].as_str() {
                Some("init") => {
                    let tools = message["init"]["tools"].as_array().map(Vec::as_slice).unwrap_or_default();
                    if !tools.is_empty() {
                        // Nothing that people say on a call may turn into an action, so there is no conversation.
                        self.program = None;
                        let tools = Value::from(tools);
                        bail!(Problem::Said(format!("Antigravity did not leave its tools behind: {tools}")));
                    }
                }
                Some("step_update") => {
                    let step = &message["step_update"];
                    if step["step_type"] == "agent_response"
                        && let Some(text) = step["text_delta"].as_str()
                    {
                        on_text(text);
                    }
                }
                Some("result") => {
                    let result = &message["result"];
                    return match result["error"].as_str() {
                        _ if result["status"] == "SUCCESS" => Ok(()),
                        said => Err(problem(said.unwrap_or("Antigravity failed")).into()),
                    };
                }
                _ => {}
            }
        }
    }
}

fn problem(said: &str) -> Problem {
    if said.contains("authentication") { Problem::SignedOut } else { Problem::Said(said.trim().to_owned()) }
}

/// A program that nobody has signed in to ends at once, and says why in the same words as one that goes on.
fn last_words(error: anyhow::Error) -> anyhow::Error {
    match error.downcast_ref::<Problem>() {
        Some(Problem::Said(said)) => problem(said).into(),
        _ => error,
    }
}

/// One line per model: its name for the program, a tab, and its name for people.
pub(crate) fn models() -> Result<Vec<Model>> {
    let mut run = prepare("agy")?;
    let output = run.arg("models").output()?;
    let models: Vec<Model> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(id, name)| Model { id: id.trim().into(), name: name.trim().into() })
        .collect();
    if models.is_empty() {
        let said = String::from_utf8_lossy(&output.stderr);
        return Err(problem(if said.trim().is_empty() { "authentication required" } else { &said }).into());
    }
    Ok(models)
}
