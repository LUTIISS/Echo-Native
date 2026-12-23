//! Conversations over HTTP, with a small server of our own in the place of the real services.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use echo_ai::chat::{self, Connection, Effort, Problem};
use echo_ai::service::Service;
use echo_ai::{Assistant, Event, Role};
use echo_core::transcribe::{Cancel, Cancelled};
use serde_json::{Value, json};

struct Request {
    /// Which connection it came over.
    connection: usize,
    path: String,
    headers: String,
    body: Value,
}

/// Answers every request with the next reply: a status, and the pieces of a body.
fn serve(replies: Vec<(u16, Vec<String>)>) -> (String, Receiver<Request>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/v1", listener.local_addr().unwrap());
    let (sender, requests) = mpsc::channel();
    std::thread::spawn(move || {
        let mut replies = replies.into_iter();
        for (connection, stream) in listener.incoming().enumerate() {
            let mut stream = stream.unwrap();
            'questions: while let Some(mut request) = receive(&stream) {
                request.connection = connection;
                sender.send(request).unwrap();
                let Some((status, pieces)) = replies.next() else { return };
                let head = format!(
                    "HTTP/1.1 {status} x\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n"
                );
                stream.write_all(head.as_bytes()).unwrap();
                for piece in pieces {
                    if stream.write_all(format!("{:x}\r\n{piece}\r\n", piece.len()).as_bytes()).is_err() {
                        // Stopped by the other side.
                        break 'questions;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                stream.write_all(b"0\r\n\r\n").unwrap();
            }
        }
    });
    (address, requests)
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

fn openai(pieces: &[&str]) -> (u16, Vec<String>) {
    let mut events: Vec<String> = pieces
        .iter()
        .map(|text| format!("data: {}\n\n", json!({ "choices": [{ "delta": { "content": text } }] })))
        .collect();
    events.push("data: [DONE]\n\n".into());
    (200, events)
}

fn anthropic(pieces: &[&str]) -> (u16, Vec<String>) {
    let mut events = vec!["event: message_start\ndata: {\"type\":\"message_start\",\"message\":{}}\n\n".to_owned()];
    events.extend(pieces.iter().map(|text| {
        let delta =
            json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "text_delta", "text": text } });
        format!("event: content_block_delta\ndata: {delta}\n\n")
    }));
    events.push("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".into());
    (200, events)
}

fn connection(service: Service, address: String) -> Connection {
    Connection { service, model: Some("test-model".into()), address: Some(address), key: Some("secret".into()) }
}

/// Asks and collects the pieces.
fn ask(chat: &mut dyn chat::Chat, question: &str) -> anyhow::Result<Vec<String>> {
    let mut pieces = Vec::new();
    chat.ask(question, &Cancel::default(), &mut |text| pieces.push(text.to_owned()))?;
    Ok(pieces)
}

/// A model on an old computer may think for minutes before it begins.
#[test]
fn a_question_can_be_taken_back_while_the_service_thinks() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/v1", listener.local_addr().unwrap());
    let mut chat = chat::open(&connection(Service::Custom, address), "", Effort::Low).unwrap();
    let cancel = Cancel::default();
    std::thread::spawn({
        let cancel = cancel.clone();
        move || {
            std::thread::sleep(Duration::from_millis(100));
            cancel.cancel();
        }
    });
    let start = Instant::now();
    let error = chat.ask("question", &cancel, &mut |_| {}).unwrap_err();
    assert!(error.is::<Cancelled>() && start.elapsed() < Duration::from_secs(1), "{error:#}");
}

/// Models on this computer have a short memory. When it is full, the conversation begins anew with the last part, and
/// after that there has to be some room again.
#[test]
fn a_long_call_does_not_begin_anew_with_every_question() {
    let answer = |text: &str| {
        let line = |done: bool| format!("{}\n", json!({ "message": { "content": text }, "done": done }));
        (200, vec![line(false), line(true)])
    };
    let (address, requests) = serve(vec![answer("Да"); 40]);
    let role = Role {
        connection: connection(Service::Ollama, address),
        instructions: "",
        background: Box::new(String::new),
        effort: Effort::Low,
    };
    let mut assistant = Assistant::new(role, || {});
    for minute in 0..40 {
        // About a minute of Russian.
        let id = assistant.ask(format!("[{minute:02}:00] Others: {}\n", "слово ".repeat(180)), "hint".into());
        let start = Instant::now();
        while assistant.event() != Some(Event::Done(id)) {
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    let beginnings = requests.try_iter().filter(|request| request.body["messages"].as_array().unwrap().len() == 2);
    let beginnings = beginnings.count();
    assert!((2..=6).contains(&beginnings), "{beginnings} times from the beginning");
}

#[test]
fn claude_with_a_key_remembers_the_conversation() {
    let (address, requests) = serve(vec![anthropic(&["При", "вет"]), anthropic(&["Да"])]);
    let mut chat = chat::open(&connection(Service::Anthropic, address), "Отвечай коротко", Effort::Low).unwrap();
    assert_eq!(ask(&mut *chat, "Здравствуй").unwrap(), ["При", "вет"]);
    assert_eq!(ask(&mut *chat, "Ты здесь?").unwrap(), ["Да"]);

    let (first, second) = (requests.recv().unwrap(), requests.recv().unwrap());
    assert_eq!(first.path, "/v1/messages");
    assert!(first.headers.contains("x-api-key: secret") && first.headers.contains("anthropic-version:"));
    assert_eq!(first.body["output_config"]["effort"], "low");
    assert_eq!(first.body["system"][0]["text"], "Отвечай коротко");
    let said: Vec<_> =
        second.body["messages"].as_array().unwrap().iter().map(|m| (&m["role"], &m["content"])).collect();
    assert_eq!(
        said,
        [
            (&json!("user"), &json!("Здравствуй")),
            (&json!("assistant"), &json!("Привет")),
            (&json!("user"), &json!("Ты здесь?")),
        ]
    );
    assert_eq!(second.connection, 0, "the second question uses the open connection");
}

#[test]
fn a_setting_that_a_model_does_not_know_is_left_out() {
    let refusal = r#"{"error":{"message":"Unsupported parameter: 'reasoning_effort'","type":"invalid_request_error"}}"#;
    let (address, requests) = serve(vec![(400, vec![refusal.into()]), openai(&["Готово"]), openai(&["Ещё"])]);
    let mut chat = chat::open(&connection(Service::OpenRouter, address), "", Effort::Low).unwrap();
    assert_eq!(ask(&mut *chat, "Привет").unwrap(), ["Готово"]);
    ask(&mut *chat, "Привет").unwrap();
    let requests: Vec<Request> = requests.try_iter().collect();
    let sent: Vec<bool> = requests.iter().map(|request| request.body["reasoning_effort"] == "low").collect();
    assert_eq!(sent, [true, false, false]);
    assert!(requests[0].path == "/v1/chat/completions" && requests[0].headers.contains("authorization: bearer secret"));
}

#[test]
fn problems_are_told_in_the_words_of_the_service() {
    let problem = |status: u16, body: &str, service| {
        let (address, _requests) = serve(vec![(status, vec![body.into()])]);
        let mut chat = chat::open(&connection(service, address), "", Effort::Medium).unwrap();
        Problem::of(&ask(&mut *chat, "Привет").unwrap_err())
    };
    let wrong = r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#;
    assert_eq!(problem(401, wrong, Service::Anthropic), Problem::WrongKey("invalid x-api-key".into()));
    let missing = r#"{"error":"model \"test-model\" not found"}"#;
    assert_eq!(problem(404, missing, Service::Ollama), Problem::Said("model \"test-model\" not found".into()));

    let nobody = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let mut chat = chat::open(&connection(Service::Custom, format!("http://{nobody}/v1")), "", Effort::Low).unwrap();
    assert!(matches!(Problem::of(&ask(&mut *chat, "Привет").unwrap_err()), Problem::Unreachable(_)));
}

#[test]
fn an_answer_can_be_stopped_and_the_conversation_goes_on() {
    let slow = (200, (0..400).map(|_| openai(&["слово "]).1.remove(0)).collect());
    let (address, requests) = serve(vec![slow, openai(&["Хорошо"])]);
    let mut chat = chat::open(&connection(Service::OpenAi, address), "", Effort::Low).unwrap();
    let cancel = Cancel::default();
    let mut stopped = None;
    let error = chat
        .ask("Расскажи длинную историю", &cancel, &mut |_| {
            stopped.get_or_insert_with(Instant::now);
            cancel.cancel();
        })
        .unwrap_err();
    assert!(error.is::<Cancelled>());
    assert!(stopped.unwrap().elapsed() < Duration::from_millis(150), "stopping must not wait for the network");
    assert_eq!(ask(&mut *chat, "А коротко?").unwrap(), ["Хорошо"]);
    let last = requests.try_iter().last().unwrap();
    assert_eq!(last.body["messages"][2]["content"], "слово ", "what had been said stays in the conversation");
}

#[test]
fn models_that_cannot_talk_are_not_offered() {
    let list = json!({ "data": [{ "id": "whisper-1" }, { "id": "models/gemini-9" }, { "id": "b", "name": "Alpha" }] });
    let (address, requests) = serve(vec![(200, vec![list.to_string()])]);
    let models = chat::models(&connection(Service::GoogleAi, address)).unwrap();
    assert_eq!(
        models.iter().map(|m| (&*m.id, &*m.name)).collect::<Vec<_>>(),
        [("b", "Alpha"), ("gemini-9", "gemini-9")]
    );
    assert_eq!(requests.recv().unwrap().path, "/v1/models");
}

/// `OLLAMA_MODEL=<name> cargo test -p echo-ai --test services -- --ignored`
#[test]
#[ignore = "needs a running Ollama"]
fn a_model_on_this_computer_answers() {
    let connection = Connection::new(Service::Ollama, Some(std::env::var("OLLAMA_MODEL").unwrap()));
    assert!(chat::models(&connection).unwrap().iter().any(|model| Some(&model.id) == connection.model.as_ref()));
    let mut chat = chat::open(&connection, "Answer with one word.", Effort::Low).unwrap();
    // Longer than the memory Ollama gives a model by default. The fact at the very beginning must survive.
    let filler = "The weather is fine today and nothing happens at all. ".repeat(700);
    let question = format!("The password is LIGHTHOUSE.\n{filler}\nWhat is the password?");
    let start = Instant::now();
    let answer = ask(&mut *chat, &question).unwrap().concat();
    println!("{answer:?} after {:?}", start.elapsed());
    assert!(answer.to_uppercase().contains("LIGHTHOUSE"));
}
