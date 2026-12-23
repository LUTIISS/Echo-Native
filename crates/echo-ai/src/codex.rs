//! ChatGPT through Codex, the official program. Its background server keeps the conversation and passes on the answer
//! word by word, which the simpler `codex exec` does not.

use std::time::Duration;

use anyhow::{Result, bail};
use echo_core::transcribe::{Cancel, Cancelled};
use serde_json::{Value, json};

use crate::chat::{Chat, Connection, Effort, Model, Problem};
use crate::program::{Program, prepare};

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

    fn interrupt(&mut self, turn: Option<&str>) -> Result<()> {
        if let Some(turn) = turn {
            self.server.send("turn/interrupt", json!({ "threadId": self.thread, "turnId": turn }))?;
        }
        let patience = Cancel::default();
        while let Some(line) = self.server.program.line(&patience, Duration::from_secs(5))? {
            if serde_json::from_str::<Value>(&line).is_ok_and(|message| message["method"] == "turn/completed") {
                return Ok(());
            }
        }
        bail!(Problem::Ended)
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
                    self.interrupt(turn.as_deref())?;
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
                Some("turn/completed") => {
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

/// The tool servers that the user has given to Codex. There is no switch for all of them, and an empty list of our own
/// would only be added to theirs.
fn tool_servers() -> Result<Vec<String>> {
    let output = prepare("codex")?.args(["mcp", "list", "--json"]).output()?;
    let printed = String::from_utf8_lossy(&output.stdout);
    let list = printed.find('[').and_then(|start| serde_json::from_str::<Vec<Value>>(&printed[start..]).ok());
    let Some(list) = list else {
        // Better no answers than a model with hands.
        bail!(Problem::Said("Codex does not say which tools it has. Please update it.".into()));
    };
    Ok(list.iter().filter_map(|server| server["name"].as_str().map(str::to_owned)).collect())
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
