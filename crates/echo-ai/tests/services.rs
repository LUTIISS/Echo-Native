//! Conversations over HTTP, with a small server of our own in the place of the real services.

mod support;

use std::net::TcpListener;
use std::time::{Duration, Instant};

use echo_ai::chat::{self, Connection, Effort, Problem};
use echo_ai::service::{Kind, Service};
use echo_ai::{Assistant, Event, Role};
use echo_core::transcribe::{Cancel, Cancelled};
use serde_json::json;
use support::{Reply, Request, anthropic, ollama, openai, serve};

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

/// Every service gets the key in its own header, and nobody gets it anywhere else.
#[test]
fn a_key_goes_into_its_header_and_nowhere_else() {
    for service in Service::ALL {
        let reply = match service {
            Service::Anthropic => anthropic(&["Да"]),
            Service::Ollama => ollama(&["Да"]),
            _ => openai(&["Да"]),
        };
        let header = match service.kind() {
            Kind::Subscription => continue,
            // A model on this computer needs no key, and gets none even if there is one.
            Kind::Local => None,
            _ if service == Service::Anthropic => Some("x-api-key: secret\r\n"),
            _ => Some("authorization: bearer secret\r\n"),
        };
        let (address, requests) = serve(vec![reply]);
        let mut chat = chat::open(&connection(service, address), "", Effort::Low).unwrap();
        assert_eq!(ask(&mut *chat, "Привет").unwrap(), ["Да"], "{service:?}");
        let request = requests.recv().unwrap();
        assert_eq!(request.headers.matches("secret").count(), usize::from(header.is_some()), "{service:?}");
        assert!(header.is_none_or(|header| request.headers.contains(header)), "{service:?}: {}", request.headers);
        assert!(!request.path.contains("secret") && !request.body.to_string().contains("secret"), "{service:?}");
    }
}

/// A service may repeat the key in what it says, and what it says is shown and written into the log.
#[test]
fn a_key_never_shows_up_in_a_problem() {
    let wrong = r#"{"error":{"message":"Incorrect API key provided: secret. Find your key at example.com."}}"#;
    let expired = format!("data: {}\n\n", json!({ "error": { "message": "The token secret has expired" } }));
    let replies = vec![
        Reply::new(401, [wrong]),
        Reply::new(200, [expired]),
        Reply::new(403, ["No entry for secret"]),
        Reply::new(401, [wrong]),
    ];
    let (address, _requests) = serve(replies);
    let connection = connection(Service::OpenAi, address);
    let mut chat = chat::open(&connection, "", Effort::Low).unwrap();
    let mut problems: Vec<Problem> = (0..3).map(|_| Problem::of(&ask(&mut *chat, "Привет").unwrap_err())).collect();
    problems.push(Problem::of(&chat::models(&connection).unwrap_err()));
    let wrong = Problem::WrongKey("Incorrect API key provided: ***. Find your key at example.com.".into());
    assert_eq!(
        problems,
        [
            wrong.clone(),
            Problem::Said("The token *** has expired".into()),
            Problem::WrongKey("No entry for ***".into()),
            wrong
        ]
    );
    // And a connection that is printed for a log.
    let printed = format!("{connection:?}");
    assert!(!printed.contains("secret") && printed.contains("OpenAi") && printed.contains("test-model"), "{printed}");
}

/// The requests as they leave. A change to any of them is a change to what a service is asked to do.
#[test]
fn every_service_is_spoken_to_in_its_own_way_and_none_is_given_tools() {
    let system = json!({ "role": "system", "content": "Отвечай коротко" });
    let user = json!({ "role": "user", "content": "Привет" });
    let ask_once = |service, model: &str, address: String, effort| {
        let connection = Connection { model: Some(model.into()), ..connection(service, address) };
        let mut chat = chat::open(&connection, "Отвечай коротко", effort).unwrap();
        ask(&mut *chat, "Привет").unwrap();
    };

    // OpenAI and everybody who copies it. An address may come with spaces and a slash from the settings.
    let (address, requests) = serve(vec![openai(&["Да"]); 2]);
    ask_once(Service::DeepSeek, "test-model", format!(" {address}/ "), Effort::Low);
    ask_once(Service::DeepSeek, "test-model", address, Effort::Medium);
    let (quick, calm) = (requests.recv().unwrap(), requests.recv().unwrap());
    assert_eq!(quick.path, "/v1/chat/completions");
    assert_eq!(
        quick.body,
        json!({ "model": "test-model", "stream": true, "reasoning_effort": "low", "messages": [system, user] })
    );
    assert_eq!(calm.body, json!({ "model": "test-model", "stream": true, "messages": [system, user] }));

    // Ollama is asked directly, because only then can it be told how much it has to remember.
    let (address, requests) = serve(vec![ollama(&["Да"])]);
    ask_once(Service::Ollama, "test-model", address, Effort::Low);
    let local = requests.recv().unwrap();
    assert_eq!(local.path, "/api/chat");
    assert_eq!(
        local.body,
        json!({
            "model": "test-model", "stream": true, "think": false, "keep_alive": "30m",
            "options": { "num_ctx": 16_384 }, "messages": [system, user],
        })
    );

    let (address, requests) = serve(vec![anthropic(&["Да"]); 2]);
    ask_once(Service::Anthropic, "claude-opus-5-5", address.clone(), Effort::Medium);
    ask_once(Service::Anthropic, "claude-haiku-5-5", address, Effort::Low);
    let (large, small) = (requests.recv().unwrap(), requests.recv().unwrap());
    assert_eq!(large.path, "/v1/messages");
    assert!(large.headers.contains("anthropic-version: ") && large.headers.contains("anthropic-beta: "));
    let cache = json!({ "type": "ephemeral" });
    assert_eq!(
        large.body,
        json!({
            "model": "claude-opus-5-5", "max_tokens": 32_000, "stream": true, "cache_control": cache,
            "system": [{ "type": "text", "text": "Отвечай коротко", "cache_control": cache }],
            "messages": [user], "output_config": { "effort": "medium" }, "fallbacks": "default",
        })
    );
    assert_eq!(small.body["output_config"]["effort"], "low");
    assert!(small.body.get("fallbacks").is_none(), "the small model has nobody to fall back to");

    for request in [quick, calm, local, large, small] {
        for hands in ["tools", "tool_choice", "functions", "function_call", "mcp_servers", "plugins"] {
            assert!(request.body.get(hands).is_none(), "{} with {hands}", request.path);
        }
    }
}

/// Too many requests, or a service that is overloaded for a moment.
#[test]
fn a_service_that_is_busy_for_a_moment_is_asked_again_but_not_for_ever() {
    let busy = |status| Reply::new(status, [r#"{"error":{"message":"Overloaded"}}"#]);
    let done = |text| Reply::from(openai(&[text]));
    let (address, requests) = serve(vec![busy(529), done("Готово"), busy(429), busy(503), busy(500), done("Поздно")]);
    let mut chat = chat::open(&connection(Service::OpenAi, address), "", Effort::Low).unwrap();
    assert_eq!(ask(&mut *chat, "Привет").unwrap(), ["Готово"]);
    assert_eq!(requests.try_iter().count(), 2);
    assert_eq!(Problem::of(&ask(&mut *chat, "Ещё").unwrap_err()), Problem::Said("Overloaded".into()));
    assert_eq!(requests.try_iter().count(), 3, "three tries and no more");
}

/// A router that wants a sign-in, a proxy with a page of its own: markup is not what the user wants to read.
#[test]
fn a_page_for_people_is_neither_an_answer_nor_a_list_of_models() {
    let page = "<!DOCTYPE html>\n<html><head><title>Sign in to this network</title></head><body>Hello</body></html>";
    let replies = vec![
        Reply::new(404, [page]),
        Reply::new(403, [page]),
        Reply::new(404, ["  no such route \n"]),
        Reply::new(418, [""]),
        Reply::new(200, [page]),
        Reply::new(200, [page]),
    ];
    let (address, _requests) = serve(replies);
    let connection = connection(Service::Custom, address);
    let mut chat = chat::open(&connection, "", Effort::Low).unwrap();
    let mut problem = || Problem::of(&ask(&mut *chat, "Привет").unwrap_err());
    assert_eq!(problem(), Problem::Said("404 Not Found".into()));
    assert_eq!(problem(), Problem::WrongKey("403 Forbidden".into()));
    assert_eq!(problem(), Problem::Said("no such route".into()));
    assert_eq!(problem(), Problem::Said("418 I'm a teapot".into()));
    assert_eq!(problem(), Problem::Unreachable("the answer was cut short".into()));
    assert!(chat::models(&connection).is_err(), "a page is not an empty list");
}

#[test]
fn the_models_of_anthropic_are_asked_for_in_its_own_way() {
    let list = json!({
        "data": [
            { "type": "model", "id": "claude-opus-5-5", "display_name": "Claude Opus 5.5" },
            { "type": "model", "id": "claude-haiku-5-5", "display_name": "Claude Haiku 5.5" },
        ],
        "has_more": false,
    });
    let (address, requests) = serve(vec![(200, vec![list.to_string()]), (200, vec!["{}".to_owned()])]);
    let connection = connection(Service::Anthropic, address);
    let models = chat::models(&connection).unwrap();
    assert_eq!(
        models.iter().map(|m| (&*m.id, &*m.name)).collect::<Vec<_>>(),
        [("claude-opus-5-5", "Claude Opus 5.5"), ("claude-haiku-5-5", "Claude Haiku 5.5")],
        "in the order of the service, newest first"
    );
    let request = requests.recv().unwrap();
    assert!(request.path == "/v1/models?limit=100" && request.headers.contains("x-api-key: secret"));
    assert!(chat::models(&connection).unwrap().is_empty(), "an answer without a list has no models");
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
