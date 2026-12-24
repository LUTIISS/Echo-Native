//! ChatGPT through Codex, the official program. Its background server keeps the conversation and passes on the answer
//! word by word, which the simpler `codex exec` does not.

use std::time::Instant;

use anyhow::{Result, bail};
use echo_core::transcribe::{Cancel, Cancelled};
use serde_json::{Value, json};

use crate::chat::{Chat, Connection, Effort, Model, Problem};
use crate::program::{Program, STOPPING, prepare};

pub(crate) struct Codex {
    server: Server,
    thread: String,
    effort: Effort,
}

impl Codex {
    pub fn open(connection: &Connection, instructions: &str, effort: Effort) -> Result<Self> {
        let mut server = Server::start()?;
        server.check_account()?;
        let started = server.request(
            "thread/start",
            json!({
                "ephemeral": true, "sandbox": "read-only", "approvalPolicy": "never",
                "baseInstructions": instructions, "model": connection.model(),
            }),
        )?;
        let Some(thread) = started["thread"]["id"].as_str() else { bail!("Codex did not start a conversation") };
        Ok(Self { thread: thread.to_owned(), server, effort })
    }

    /// Asks the server to stop, and reads up to the end of the answer so that the next one starts clean. `request` is
    /// the question, and `turn` the answer to it, if the server has already said which one that is.
    fn interrupt(&mut self, request: u64, mut turn: Option<String>) -> Result<()> {
        let patience = Cancel::default();
        // For all of it: a server that does not hear the request may go on writing for minutes.
        let limit = Instant::now() + STOPPING;
        let mut asked = false;
        loop {
            if !asked && let Some(turn) = &turn {
                self.server.send("turn/interrupt", json!({ "threadId": self.thread, "turnId": turn }))?;
                asked = true;
            }
            let left = limit.saturating_duration_since(Instant::now());
            if left.is_zero() {
                bail!("Codex does not stop");
            }
            let Some(line) = self.server.program.line(&patience, left)? else { bail!(Problem::Ended) };
            let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
            if message["method"] == "turn/completed" {
                return Ok(());
            }
            // A question that is taken back at once has no answer to stop yet. Without this the whole answer would
            // be written first, and the next question would have to wait for it.
            if message["id"] == request {
                if !message["error"].is_null() {
                    return Ok(());
                }
                turn = message["result"]["turn"]["id"].as_str().map(str::to_owned);
            }
        }
    }
}

impl Chat for Codex {
    fn ask(&mut self, message: &str, cancel: &Cancel, on_text: &mut dyn FnMut(&str)) -> Result<()> {
        let input = json!([{ "type": "text", "text": message }]);
        let params = json!({ "threadId": self.thread, "input": input, "effort": self.effort.name() });
        let request = self.server.send("turn/start", params)?;
        let mut turn = None;
        loop {
            let message = match self.server.program.message(cancel) {
                Err(error) if error.is::<Cancelled>() => {
                    self.interrupt(request, turn)?;
                    return Err(error);
                }
                message => message?,
            };
            if message["id"] == request {
                if let Some(said) = message["error"]["message"].as_str() {
                    bail!(Problem::Said(said.to_owned()));
                }
                turn = message["result"]["turn"]["id"].as_str().map(str::to_owned);
            }
            match message["method"].as_str() {
                Some("item/agentMessage/delta") => on_text(message["params"]["delta"].as_str().unwrap_or_default()),
                // The end of an answer that was stopped may arrive late. It is not the end of this one.
                Some("turn/completed") if is_end_of(turn.as_deref(), &message) => {
                    let turn = &message["params"]["turn"];
                    return match turn["error"]["message"].as_str() {
                        Some(said) if said.contains("401") => Err(Problem::SignedOut.into()),
                        Some(said) => Err(Problem::Said(said.to_owned()).into()),
                        None => Ok(()),
                    };
                }
                _ => {}
            }
        }
    }
}

/// Whether a message ends the answer with this name. The server names an answer before it says anything about it.
fn is_end_of(turn: Option<&str>, message: &Value) -> bool {
    turn.is_some_and(|turn| message["params"]["turn"]["id"].as_str().is_none_or(|ended| ended == turn))
}

/// The tool servers that the user has given to Codex. There is no switch for all of them, and an empty list of our own
/// would only be added to theirs.
fn tool_servers() -> Result<Vec<String>> {
    let output = prepare("codex")?.args(["mcp", "list", "--json"]).output()?;
    Ok(listed(&String::from_utf8_lossy(&output.stdout))?)
}

/// Reads the list that Codex prints after its warnings. Better no answers than a model with hands: a server that
/// cannot be switched off by its name is a reason not to begin.
fn listed(printed: &str) -> Result<Vec<String>, Problem> {
    // A warning may have brackets of its own.
    let lists = printed.match_indices('[').map(|(start, _)| serde_json::from_str::<Vec<Value>>(&printed[start..]));
    let Some(list) = lists.flatten().next() else {
        return Err(Problem::Said("Codex does not say which tools it has. Please update it.".into()));
    };
    let name = |server: &Value| {
        let name = server["name"].as_str().unwrap_or_default();
        // The name becomes part of a setting, where a dot or a space would mean something else.
        let is_plain = name.chars().all(|letter| letter.is_ascii_alphanumeric() || matches!(letter, '-' | '_'));
        if name.is_empty() || !is_plain {
            return Err(Problem::Said(format!("Codex has a tool server that Echo cannot switch off: {server}")));
        }
        Ok(name.to_owned())
    };
    list.iter().map(name).collect()
}

struct Server {
    program: Program,
    requests: u64,
}

impl Server {
    fn start() -> Result<Self> {
        let mut run = prepare("codex")?;
        run.arg("app-server");
        // It is made for writing code. Here it only talks, so it gets no hands. Settings that a version of Codex does
        // not know are ignored.
        for feature in ["shell_tool", "unified_exec", "apps", "plugins", "browser_use", "computer_use", "multi_agent"] {
            run.args(["-c", &format!("features.{feature}=false")]);
        }
        run.args(["-c", "web_search=\"disabled\""]);
        for server in tool_servers()? {
            run.args(["-c", &format!("mcp_servers.{server}.enabled=false")]);
        }
        let mut server = Self { program: Program::start(run)?, requests: 0 };
        let client = json!({ "name": "echo", "title": "Echo", "version": env!("CARGO_PKG_VERSION") });
        server.request("initialize", json!({ "clientInfo": client }))?;
        server.program.send(&json!({ "method": "initialized" }))?;
        Ok(server)
    }

    /// Without an account Codex would try to reach OpenAI for twenty seconds before it gives up.
    fn check_account(&mut self) -> Result<()> {
        let account = self.request("account/read", json!({}))?;
        if account["account"].is_null() && account["requiresOpenaiAuth"] == true {
            bail!(Problem::SignedOut);
        }
        Ok(())
    }

    fn send(&mut self, method: &str, params: Value) -> Result<u64> {
        self.requests += 1;
        self.program.send(&json!({ "id": self.requests, "method": method, "params": params }))?;
        Ok(self.requests)
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.send(method, params)?;
        loop {
            let mut message = self.program.message(&Cancel::default())?;
            if message["id"] != id {
                continue;
            }
            if let Some(said) = message["error"]["message"].as_str() {
                bail!(Problem::Said(said.to_owned()));
            }
            return Ok(message["result"].take());
        }
    }
}

pub(crate) fn models(_: &Connection) -> Result<Vec<Model>> {
    let mut server = Server::start()?;
    server.check_account()?;
    let list = server.request("model/list", json!({}))?;
    let models = list["data"].as_array().into_iter().flatten().filter_map(|model| {
        let id = model["model"].as_str().or(model["id"].as_str())?;
        Some(Model { id: id.into(), name: model["displayName"].as_str().unwrap_or(id).into() })
    });
    Ok(models.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What people say on a call must never reach a tool, so every tool server has to be switched off by its name.
    #[test]
    fn the_end_of_an_answer_that_was_stopped_is_not_the_end_of_the_next_one() {
        let ended = |turn: Value| json!({ "method": "turn/completed", "params": { "turn": turn } });
        assert!(is_end_of(Some("u2"), &ended(json!({ "id": "u2", "status": "completed" }))));
        assert!(!is_end_of(Some("u2"), &ended(json!({ "id": "u1", "status": "interrupted" }))));
        // The server has not even said which answer it is about to give.
        assert!(!is_end_of(None, &ended(json!({ "id": "u1", "status": "interrupted" }))));
        // A version that does not name them is believed.
        assert!(is_end_of(Some("u2"), &ended(json!({ "status": "completed" }))));
    }

    #[test]
    fn every_tool_server_is_known_by_name_or_codex_is_not_used() {
        let names = |printed: &str| listed(printed).map_err(|problem| problem.to_string());
        assert_eq!(
            names(r#"[{"name": "files", "enabled": true}, {"name": "my_mail-2"}]"#).unwrap(),
            ["files", "my_mail-2"]
        );
        assert_eq!(names("[]\r\n").unwrap(), [""; 0]);
        let after_warnings = "WARN [config] an old setting\n[1/2] loading\n[{\"name\":\"files\"}]\n";
        assert_eq!(names(after_warnings).unwrap(), ["files"]);

        for nothing in ["", "error: unexpected argument '--json' found", "{\"files\": {}}", "[{\"name\": \"files\"}"] {
            assert!(names(nothing).unwrap_err().contains("Please update"), "{nothing}");
        }
        for unknown in [r#"[{"id": "files"}]"#, r#"["files"]"#, r#"[{"name": ""}]"#, r#"[{"name": 7}]"#] {
            assert!(names(unknown).unwrap_err().contains("cannot switch off"), "{unknown}");
        }
        // `mcp_servers.my.mail.enabled=false` would switch off something that does not exist.
        for odd in ["my.mail", "my mail", "почта", "a=b", "a\"b"] {
            let printed = serde_json::json!([{ "name": "files" }, { "name": odd }]).to_string();
            assert!(names(&printed).unwrap_err().contains("cannot switch off"), "{odd}");
        }
    }
}
