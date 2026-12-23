//! Services with a key, and models on this computer, over HTTP.
//!
//! There are three dialects: Anthropic has one of its own, nearly everybody else copies OpenAI, and Ollama is spoken
//! to directly, because only then can it be told how long a text it has to remember.

use std::io::BufReader;
use std::sync::LazyLock;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use anyhow::{Result, bail};
use echo_core::transcribe::{Cancel, Cancelled};
use serde_json::{Value, json};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::{Agent, Body, http::Response};

use crate::chat::{Chat, Connection, Effort, Model, Problem};
use crate::program::{Lines, SILENCE};
use crate::service::{Kind, Service};

/// Shared by all conversations, so that an open connection is used again and the next answer starts sooner.
static AGENT: LazyLock<Agent> = LazyLock::new(|| {
    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
    Agent::config_builder()
        .tls_config(tls)
        .http_status_as_error(false)
        .user_agent("Echo")
        .timeout_connect(Some(Duration::from_secs(10)))
        .max_idle_age(Duration::from_secs(120))
        .build()
        .into()
});

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dialect {
    Anthropic,
    OpenAi,
    Ollama,
}

/// Where the requests go, and how.
#[derive(Clone)]
struct Line {
    dialect: Dialect,
    address: String,
    key: Option<String>,
    /// How long the service may think before it says the first word.
    patience: Duration,
}

impl Line {
    fn new(connection: &Connection) -> Result<Self> {
        let dialect = match connection.service {
            Service::Anthropic => Dialect::Anthropic,
            Service::Ollama => Dialect::Ollama,
            _ => Dialect::OpenAi,
        };
        // An old computer may read a long text for minutes before its model begins to answer.
        let is_local = connection.service.kind() == Kind::Local;
        let patience = if is_local { Duration::from_secs(30 * 60) } else { SILENCE };
        Ok(Self { dialect, address: connection.address()?, key: connection.key()?, patience })
    }

    fn headers(&self) -> Vec<(&str, String)> {
        match (self.dialect, &self.key) {
            (Dialect::Anthropic, key) => vec![
                ("x-api-key", key.clone().unwrap_or_default()),
                ("anthropic-version", "2026-10-21".to_owned()),
                ("anthropic-beta", "server-side-fallback-2026-07-01".to_owned()),
            ],
            (_, Some(key)) => vec![("authorization", format!("Bearer {key}"))],
            (_, None) => Vec::new(),
        }
    }

    fn post(&self, body: &Value) -> Result<Response<Body>> {
        let url = match self.dialect {
            Dialect::Anthropic => format!("{}/messages", self.address),
            Dialect::OpenAi => format!("{}/chat/completions", self.address),
            Dialect::Ollama => format!("{}/api/chat", self.address.trim_end_matches("/v1")),
        };
        let request =
            self.headers().into_iter().fold(AGENT.post(url), |request, (name, value)| request.header(name, value));
        let request = request.config().timeout_recv_response(Some(self.patience)).build();
        request.send_json(body).map_err(unreachable)
    }

    fn get(&self, path: &str) -> Result<Value> {
        let url = format!("{}/{path}", self.address);
        let request =
            self.headers().into_iter().fold(AGENT.get(url), |request, (name, value)| request.header(name, value));
        let request = request.config().timeout_recv_response(Some(SILENCE)).build();
        let mut response = request.call().map_err(unreachable)?;
        if !response.status().is_success() {
            bail!(self.refusal(&mut response));
        }
        Ok(response.body_mut().read_json()?)
    }

    /// What the service says when it turns a request down.
    fn refusal(&self, response: &mut Response<Body>) -> Problem {
        self.without_key(refusal(response))
    }

    /// A service may repeat the key it was sent. From here its words go into the log and onto the screen.
    fn without_key(&self, problem: Problem) -> Problem {
        let Some(key) = self.key.as_deref().filter(|key| !key.is_empty()) else { return problem };
        let hide = |said: String| said.replace(key, "***");
        match problem {
            Problem::WrongKey(said) => Problem::WrongKey(hide(said)),
            Problem::Unreachable(said) => Problem::Unreachable(hide(said)),
            Problem::Said(said) => Problem::Said(hide(said)),
            other => other,
        }
    }
}

fn unreachable(error: ureq::Error) -> anyhow::Error {
    Problem::Unreachable(error.to_string()).into()
}

fn refusal(response: &mut Response<Body>) -> Problem {
    let status = response.status();
    let body = response.body_mut().read_to_string().unwrap_or_default();
    let said = match serde_json::from_str::<Value>(&body) {
        Ok(json) => said(&json).unwrap_or(body),
        // A page for people, from a proxy or a router. Its number says more than its markup.
        Err(_) if body.trim_start().starts_with('<') => String::new(),
        Err(_) => body.trim().to_owned(),
    };
    let said = if said.trim().is_empty() { status.to_string() } else { said };
    if matches!(status.as_u16(), 401 | 403) { Problem::WrongKey(said) } else { Problem::Said(said) }
}

/// Everybody reports errors a little differently.
fn said(body: &Value) -> Option<String> {
    let error = &body["error"];
    [&error["message"], error, &body["detail"], &body["message"]]
        .iter()
        .find_map(|text| text.as_str())
        .map(str::to_owned)
}

pub(crate) struct Http {
    line: Line,
    model: String,
    instructions: String,
    messages: Vec<Value>,
    /// Settings that make answers quicker or safer. Not every model knows them: one that is turned down is left out
    /// from then on.
    extras: Vec<(&'static str, Value)>,
}

impl Http {
    pub fn open(connection: &Connection, instructions: &str, effort: Effort) -> Result<Self> {
        let line = Line::new(connection)?;
        let model = connection.model().ok_or(Problem::NoModel)?.to_owned();
        let extras = match line.dialect {
            Dialect::Anthropic => {
                let mut extras = vec![("output_config", json!({ "effort": effort.name() }))];
                if !model.contains("haiku") {
                    // If the safety filter of the newest models stops an answer, an older one gives it.
                    extras.push(("fallbacks", json!("default")));
                }
                extras
            }
            Dialect::OpenAi if effort == Effort::Low => vec![("reasoning_effort", json!("low"))],
            Dialect::OpenAi => Vec::new(),
            Dialect::Ollama => vec![("think", json!(false))],
        };
        Ok(Self { line, model, instructions: instructions.to_owned(), messages: Vec::new(), extras })
    }

    fn body(&self) -> Value {
        let mut body = match self.line.dialect {
            Dialect::Anthropic => json!({
                "model": self.model,
                "max_tokens": 32_000,
                "stream": true,
                "system": [{ "type": "text", "text": self.instructions, "cache_control": { "type": "ephemeral" } }],
                "messages": self.messages,
                // Everything said so far is read from the cache by the next question.
                "cache_control": { "type": "ephemeral" },
            }),
            Dialect::OpenAi | Dialect::Ollama => {
                let instructions = json!({ "role": "system", "content": self.instructions });
                let messages: Vec<&Value> = std::iter::once(&instructions).chain(&self.messages).collect();
                json!({ "model": self.model, "stream": true, "messages": messages })
            }
        };
        if self.line.dialect == Dialect::Ollama {
            // By default it forgets everything but the last few pages, without a word.
            body["options"] = json!({ "num_ctx": 16_384 });
            body["keep_alive"] = json!("30m");
        }
        for (name, value) in &self.extras {
            body[*name] = value.clone();
        }
        body
    }

    /// Sends the conversation until the service begins to answer.
    fn send(&mut self, cancel: &Cancel) -> Result<Response<Body>> {
        let mut patience = 2;
        loop {
            let mut response = self.post(cancel)?;
            let status = response.status().as_u16();
            if response.status().is_success() {
                return Ok(response);
            }
            let problem = self.line.refusal(&mut response);
            if status == 400
                && let Problem::Said(said) = &problem
                && let Some(index) = self.extras.iter().position(|(name, _)| said.contains(name))
            {
                log::info!("{} does not know {}", self.model, self.extras[index].0);
                self.extras.remove(index);
                continue;
            }
            // Too many requests, or the service is overloaded for a moment.
            if matches!(status, 429 | 500 | 502 | 503 | 529) && patience > 0 && !cancel.is_cancelled() {
                patience -= 1;
                std::thread::sleep(Duration::from_millis(700));
                continue;
            }
            bail!(problem);
        }
    }

    /// Waits for the service on another thread, because nothing can interrupt that. A question that has been taken back
    /// must not hold up the next one.
    fn post(&self, cancel: &Cancel) -> Result<Response<Body>> {
        let (sender, response) = mpsc::channel();
        let (line, body) = (self.line.clone(), self.body());
        std::thread::spawn(move || drop(sender.send(line.post(&body))));
        loop {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            match response.recv_timeout(Duration::from_millis(30)) {
                Ok(response) => return response,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => bail!(Problem::Unreachable("the request was lost".into())),
            }
        }
    }

    fn answer(&mut self, cancel: &Cancel, on_text: &mut dyn FnMut(&str)) -> Result<()> {
        let response = self.send(cancel)?;
        // The connection is read on a thread of its own, so that stopping an answer never waits for the network.
        let lines = Lines::read(BufReader::new(response.into_body().into_with_config().limit(u64::MAX).reader()));
        while let Some(line) = lines.next(cancel, self.line.patience)? {
            let piece = read(self.line.dialect, &line).map_err(|error| match error.downcast::<Problem>() {
                Ok(problem) => self.line.without_key(problem).into(),
                Err(error) => error,
            })?;
            match piece {
                Piece::Text(text) => on_text(&text),
                Piece::End => {
                    // A connection that has been read to its end can carry the next question.
                    while let Ok(Some(_)) = lines.next(&Cancel::default(), Duration::from_millis(200)) {}
                    return Ok(());
                }
                Piece::Nothing => {}
            }
        }
        bail!(Problem::Unreachable("the answer was cut short".into()))
    }
}

impl Chat for Http {
    fn ask(&mut self, message: &str, cancel: &Cancel, on_text: &mut dyn FnMut(&str)) -> Result<()> {
        self.messages.push(json!({ "role": "user", "content": message }));
        let mut answer = String::new();
        let result = self.answer(cancel, &mut |text| {
            answer.push_str(text);
            on_text(text);
        });
        // The two sides have to take turns, so an answer that was stopped stays as far as it got.
        if answer.trim().is_empty() {
            answer = "(stopped)".into();
        }
        self.messages.push(json!({ "role": "assistant", "content": answer }));
        result
    }
}

#[derive(Debug, PartialEq)]
enum Piece {
    Text(String),
    End,
    Nothing,
}

/// Understands one line of an answer.
fn read(dialect: Dialect, line: &str) -> Result<Piece> {
    let data = match dialect {
        Dialect::Ollama => line,
        // Server-sent events. The other fields only repeat what the data says.
        _ => match line.strip_prefix("data:") {
            Some(data) => data.trim(),
            None => return Ok(Piece::Nothing),
        },
    };
    if data == "[DONE]" {
        return Ok(Piece::End);
    }
    let Ok(event) = serde_json::from_str::<Value>(data) else { return Ok(Piece::Nothing) };
    if !event["error"].is_null() {
        bail!(Problem::Said(said(&event).unwrap_or_else(|| event["error"].to_string())));
    }
    let (text, end) = match dialect {
        Dialect::Anthropic => {
            if event["delta"]["stop_reason"] == "refusal" {
                let why = event["delta"]["stop_details"]["explanation"].as_str();
                bail!(Problem::Said(why.unwrap_or("The model declined to answer.").to_owned()));
            }
            (&event["delta"]["text"], event["type"] == "message_stop")
        }
        // The end is announced by [DONE]. Some servers forget it, and then the last piece has a reason to finish.
        Dialect::OpenAi => (&event["choices"][0]["delta"]["content"], false),
        Dialect::Ollama => (&event["message"]["content"], event["done"] == true),
    };
    Ok(match text.as_str() {
        _ if end => Piece::End,
        Some(text) if !text.is_empty() => Piece::Text(text.to_owned()),
        _ if event["choices"][0]["finish_reason"].is_string() => Piece::End,
        _ => Piece::Nothing,
    })
}

pub(crate) fn models(connection: &Connection) -> Result<Vec<Model>> {
    /// Models that cannot hold a conversation.
    const OTHERS: [&str; 13] = [
        "embed",
        "tts",
        "whisper",
        "dall-e",
        "moderation",
        "image",
        "realtime",
        "transcribe",
        "sora",
        "rerank",
        "audio",
        "speech",
        "video",
    ];
    let line = Line::new(connection)?;
    let list = line.get(if line.dialect == Dialect::Anthropic { "models?limit=100" } else { "models" })?;
    let mut models: Vec<Model> = list["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|model| {
            let id = model["id"].as_str()?;
            let name = model["display_name"].as_str().or(model["name"].as_str()).unwrap_or(id);
            // Google writes "models/gemini…" and does not want it back.
            let id = id.strip_prefix("models/").unwrap_or(id);
            let name = name.strip_prefix("models/").unwrap_or(name);
            (!OTHERS.iter().any(|other| id.contains(other))).then(|| Model { id: id.into(), name: name.into() })
        })
        .collect();
    if line.dialect == Dialect::OpenAi {
        models.sort_by_key(|model| model.name.to_lowercase());
    }
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Piece {
        Piece::Text(text.into())
    }

    #[test]
    fn reads_every_dialect() {
        let anthropic = |line: &str| read(Dialect::Anthropic, line).unwrap();
        assert_eq!(anthropic("event: content_block_delta"), Piece::Nothing);
        let delta = r#"data: {"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Привет"}}"#;
        assert_eq!(anthropic(delta), text("Привет"));
        assert_eq!(anthropic(r#"data: {"type":"message_stop"}"#), Piece::End);

        let openai = |line: &str| read(Dialect::OpenAi, line).unwrap();
        assert_eq!(openai(r#"data: {"choices":[{"delta":{"role":"assistant","content":""}}]}"#), Piece::Nothing);
        assert_eq!(openai(r#"data: {"choices":[{"delta":{"content":" мир"}}]}"#), text(" мир"));
        assert_eq!(openai(r#"data: {"choices":[],"usage":{"total_tokens":3}}"#), Piece::Nothing);
        assert_eq!(openai("data: [DONE]"), Piece::End);
        assert_eq!(openai(": keep-alive"), Piece::Nothing);

        let ollama = |line: &str| read(Dialect::Ollama, line).unwrap();
        assert_eq!(ollama(r#"{"message":{"role":"assistant","content":"Да"},"done":false}"#), text("Да"));
        assert_eq!(ollama(r#"{"message":{"content":""},"done":true,"prompt_eval_count":26}"#), Piece::End);
    }

    /// Thoughts, signs of life, numbers for the bill, tool calls that nobody asked for, and lines cut in half.
    #[test]
    fn lines_without_words_for_the_user_are_passed_over() {
        let silent = [
            (Dialect::Anthropic, ""),
            (Dialect::Anthropic, "event: ping"),
            (Dialect::Anthropic, "retry: 3000"),
            (Dialect::Anthropic, "data:"),
            (Dialect::Anthropic, r#"data: {"type": "ping"}"#),
            (Dialect::Anthropic, r#"data: {"type":"content_block_start","content_block":{"type":"text","text":""}}"#),
            (
                Dialect::Anthropic,
                r#"data: {"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"м"}}"#,
            ),
            (
                Dialect::Anthropic,
                r#"data: {"type":"content_block_delta","delta":{"type":"signature_delta","signature":"a"}}"#,
            ),
            (Dialect::Anthropic, r#"data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{}}"#),
            (Dialect::Anthropic, r#"data: {"type":"content_block_delta","delta":{"type":"text_del"#),
            (Dialect::OpenAi, r#"data: {"id":"x","object":"chat.completion.chunk"}"#),
            (Dialect::OpenAi, r#"data: {"choices":[{"delta":{"content":null,"reasoning_content":"мысли"}}]}"#),
            (Dialect::OpenAi, r#"data: {"choices":[{"delta":{"tool_calls":[{"function":{"name":"shell"}}]}}]}"#),
            (Dialect::OpenAi, r#"data: {"choices":[{"delta":{"content":"Д"#),
            (Dialect::OpenAi, r#"{"choices":[{"delta":{"content":"not an event"}}]}"#),
            (Dialect::Ollama, ""),
            (Dialect::Ollama, "not json"),
            (Dialect::Ollama, r#"{"message":{"role":"assistant","content":"","thinking":"мысли"},"done":false}"#),
        ];
        for (dialect, line) in silent {
            assert_eq!(read(dialect, line).unwrap(), Piece::Nothing, "{line}");
        }
        let words = [
            (Dialect::Anthropic, r#"data:{"type":"content_block_delta","delta":{"type":"text_delta","text":"Да"}}"#),
            (Dialect::OpenAi, r#"data:{"choices":[{"delta":{"content":"Да"},"finish_reason":null}]}"#),
            (Dialect::Ollama, r#"{"message":{"content":"Да"}}"#),
        ];
        for (dialect, line) in words {
            assert_eq!(read(dialect, line).unwrap(), text("Да"), "{line}");
        }
        // Servers that never send `[DONE]` say in the last piece why the answer ends.
        for reason in ["stop", "length", "content_filter"] {
            let line = format!(r#"data: {{"choices":[{{"delta":{{}},"finish_reason":"{reason}"}}]}}"#);
            assert_eq!(read(Dialect::OpenAi, &line).unwrap(), Piece::End);
        }
    }

    #[test]
    fn an_error_in_the_middle_of_an_answer_is_not_text() {
        for line in [
            r#"data: {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
            r#"data: {"error":{"message":"Overloaded","code":529},"choices":[]}"#,
        ] {
            let error = read(Dialect::OpenAi, line).unwrap_err();
            assert_eq!(Problem::of(&error), Problem::Said("Overloaded".into()));
        }
        assert_eq!(said(&json!({ "detail": "Invalid API Key" })).as_deref(), Some("Invalid API Key"));
        assert_eq!(said(&json!({ "error": "model not found" })).as_deref(), Some("model not found"));
    }
}
