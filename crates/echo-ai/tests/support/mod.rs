//! What the tests of this crate share: stand-ins for the programs of the subscriptions, a small server in the place
//! of the services, and ways to wait for an answer.
#![allow(dead_code)]

use std::collections::VecDeque;
use std::io::{BufRead as _, BufReader, ErrorKind, Read as _, Write as _};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use echo_ai::chat::{Chat, Problem};
use echo_ai::program::STAND_INS;
use echo_ai::{Assistant, Event};
use echo_core::transcribe::Cancel;
use serde_json::{Value, json};

/// Puts stand-ins in the place of Claude Code, Codex and Antigravity, with `files` next to them that say what kind of
/// programs they are (see `crates/echo-stand-in`). Every test calls this first, or it would talk to the real
/// programs. All tests of one file share the folder, so they have to ask for the same files. The folder is named the
/// way the folders of real people are.
pub fn use_stand_ins(files: &[&str]) -> &'static Path {
    STAND_INS.get_or_init(|| {
        // One folder for each test file, made anew every time, so that nothing piles up in the temporary folder.
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(env!("CARGO_CRATE_NAME")).join("Программы и файлы");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["claude", "codex", "agy"] {
            echo_stand_in::place(&dir, name);
        }
        for file in files {
            std::fs::write(dir.join(file), "").unwrap();
        }
        // The programs are started in a folder of Echo's own. Not in the real one, where a real Echo may be at work.
        echo_core::settings::DATA_DIR.get_or_init(|| dir.join("Данные Echo"));
        dir
    })
}

/// Asks and returns the whole answer.
pub fn ask(chat: &mut dyn Chat, question: &str) -> anyhow::Result<String> {
    let mut answer = String::new();
    chat.ask(question, &Cancel::default(), &mut |text| answer.push_str(text))?;
    Ok(answer)
}

/// The next thing an assistant has to say.
pub fn event(assistant: &Assistant) -> Event {
    let start = Instant::now();
    loop {
        if let Some(event) = assistant.event() {
            return event;
        }
        assert!(start.elapsed() < Duration::from_secs(60), "nothing happens");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Everything an assistant says up to the end of a question, in the order in which it was said.
pub fn events(assistant: &Assistant, question: u64) -> Vec<Event> {
    let mut events = Vec::new();
    loop {
        let event = event(assistant);
        let is_last = matches!(&event, Event::Done(id) | Event::Failed(id, _) if *id == question);
        events.push(event);
        if is_last {
            return events;
        }
    }
}

/// The text of an answer among other things that were said.
pub fn text(events: &[Event], question: u64) -> String {
    let pieces = events.iter().filter_map(|event| match event {
        Event::Text(id, text) if *id == question => Some(text.as_str()),
        _ => None,
    });
    pieces.collect()
}

/// Waits for the answer to a question.
pub fn answer(assistant: &Assistant, question: u64) -> Result<String, Problem> {
    let events = events(assistant, question);
    match events.last() {
        Some(Event::Failed(_, problem)) => Err(problem.clone()),
        _ => Ok(text(&events, question)),
    }
}

/// Something a stand-in can hold on to, to show that it is still there: `stand-in, hold on to <address>`.
pub struct Hold(TcpListener);

impl Hold {
    pub fn new() -> Self {
        Self(TcpListener::bind("127.0.0.1:0").unwrap())
    }

    pub fn wish(&self) -> String {
        format!("stand-in, hold on to {}", self.0.local_addr().unwrap())
    }

    /// Call this after the stand-in has answered `holding`. Tells whether the program lets go within `patience`,
    /// which it does when it is gone, however it ended.
    pub fn is_let_go(&self, patience: Duration) -> bool {
        let (mut held, _) = self.0.accept().unwrap();
        held.set_read_timeout(Some(patience)).unwrap();
        // Nothing is ever sent, so the wait ends with the program or with the patience.
        !matches!(held.read(&mut [0]), Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut))
    }
}

pub struct Request {
    /// Which connection it came over.
    pub connection: usize,
    pub path: String,
    pub headers: String,
    pub body: Value,
}

/// How a reply ends.
#[derive(Clone, Copy, PartialEq)]
pub enum End {
    /// The way it should.
    Whole,
    /// The connection is closed in the middle of the reply.
    CutOff,
    /// Nothing more comes, and the connection stays open.
    Stalls,
}

/// What the server says to one request.
#[derive(Clone)]
pub struct Reply {
    pub status: u16,
    /// Sent one after the other, so that a test decides where the network cuts a reply.
    pub pieces: Vec<Vec<u8>>,
    /// Between two pieces.
    pub pause: Duration,
    pub end: End,
}

impl Reply {
    pub fn new(status: u16, pieces: impl IntoIterator<Item = impl Into<Vec<u8>>>) -> Self {
        let pieces = pieces.into_iter().map(Into::into).collect();
        Self { status, pieces, pause: Duration::from_millis(20), end: End::Whole }
    }

    /// A body cut into pieces of `size` bytes, wherever that may be.
    pub fn in_bits(status: u16, body: &str, size: usize) -> Self {
        Self { pause: Duration::ZERO, ..Self::new(status, body.as_bytes().chunks(size)) }
    }

    pub fn ending(self, end: End) -> Self {
        Self { end, ..self }
    }
}

impl From<(u16, Vec<String>)> for Reply {
    fn from((status, pieces): (u16, Vec<String>)) -> Self {
        Self::new(status, pieces)
    }
}

/// Answers every request with the next reply. Returns the address of the server and what arrives there.
pub fn serve(replies: Vec<impl Into<Reply>>) -> (String, Receiver<Request>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/v1", listener.local_addr().unwrap());
    let (sender, requests) = mpsc::channel();
    let replies: VecDeque<Reply> = replies.into_iter().map(Into::into).collect();
    let replies = Arc::new(Mutex::new(replies));
    std::thread::spawn(move || {
        for (connection, stream) in listener.incoming().enumerate() {
            let Ok(stream) = stream else { return };
            let (sender, replies) = (sender.clone(), replies.clone());
            // A thread for every connection: one that stalls must not hold up the next.
            std::thread::spawn(move || talk(connection, stream, &sender, &replies));
        }
    });
    (address, requests)
}

fn talk(connection: usize, mut stream: TcpStream, requests: &Sender<Request>, replies: &Mutex<VecDeque<Reply>>) {
    let _ = stream.set_nodelay(true);
    while let Some(mut request) = receive(&stream) {
        request.connection = connection;
        if requests.send(request).is_err() {
            return;
        }
        let Some(reply) = replies.lock().unwrap().pop_front() else { return };
        let head = format!(
            "HTTP/1.1 {} x\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n",
            reply.status
        );
        if stream.write_all(head.as_bytes()).is_err() {
            return;
        }
        for piece in reply.pieces.iter().filter(|piece| !piece.is_empty()) {
            let mut chunk = format!("{:x}\r\n", piece.len()).into_bytes();
            chunk.extend_from_slice(piece);
            chunk.extend_from_slice(b"\r\n");
            if stream.write_all(&chunk).is_err() {
                // Stopped by the other side.
                return;
            }
            std::thread::sleep(reply.pause);
        }
        match reply.end {
            End::Whole if stream.write_all(b"0\r\n\r\n").is_ok() => {}
            End::Whole => return,
            End::CutOff => {
                let _ = stream.shutdown(Shutdown::Both);
                return;
            }
            End::Stalls => {
                // Until the other side gives up.
                let _ = stream.read(&mut [0]);
                return;
            }
        }
    }
}

fn receive(stream: &TcpStream) -> Option<Request> {
    let mut reader = BufReader::new(stream);
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        if reader.read_line(&mut headers).ok()? == 0 {
            return None;
        }
    }
    let headers = headers.to_lowercase();
    let length =
        headers.split("content-length: ").nth(1).and_then(|rest| rest.lines().next()?.parse().ok()).unwrap_or(0);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    let path = headers.split_whitespace().nth(1)?.to_owned();
    Some(Request { connection: 0, path, headers, body: serde_json::from_slice(&body).unwrap_or_default() })
}

/// An answer the way OpenAI and nearly everybody else sends it.
pub fn openai(pieces: &[&str]) -> (u16, Vec<String>) {
    let mut events: Vec<String> = pieces
        .iter()
        .map(|text| format!("data: {}\n\n", json!({ "choices": [{ "delta": { "content": text } }] })))
        .collect();
    events.push("data: [DONE]\n\n".into());
    (200, events)
}

/// An answer the way Anthropic sends it.
pub fn anthropic(pieces: &[&str]) -> (u16, Vec<String>) {
    let mut events = vec!["event: message_start\ndata: {\"type\":\"message_start\",\"message\":{}}\n\n".to_owned()];
    events.extend(pieces.iter().map(|text| {
        let delta =
            json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": text } });
        format!("event: content_block_delta\ndata: {delta}\n\n")
    }));
    events.push("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".into());
    (200, events)
}

/// An answer the way Ollama sends it.
pub fn ollama(pieces: &[&str]) -> (u16, Vec<String>) {
    let line = |text: &str, done: bool| format!("{}\n", json!({ "message": { "content": text }, "done": done }));
    let mut lines: Vec<String> = pieces.iter().map(|text| line(text, false)).collect();
    lines.push(line("", true));
    (200, lines)
}
