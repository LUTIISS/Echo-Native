//! How an answer arrives over a network: in pieces of any size, with other things between the words, with an error in
//! the middle, or not to its end.

mod support;

use std::time::{Duration, Instant};

use echo_ai::chat::{self, Chat, Connection, Effort, Problem};
use echo_ai::service::Service;
use echo_core::transcribe::{Cancel, Cancelled};
use serde_json::json;
use support::{End, Reply, Request, anthropic, ollama, openai, serve};

fn open(service: Service, address: String) -> Box<dyn Chat> {
    let model = Some("test-model".into());
    let connection = Connection { service, model, address: Some(address), key: Some("secret".into()) };
    chat::open(&connection, "", Effort::Low).unwrap()
}

/// What was passed on, and how it ended.
fn hear(chat: &mut dyn Chat, question: &str) -> (String, Result<(), Problem>) {
    let mut heard = String::new();
    let result = chat.ask(question, &Cancel::default(), &mut |text| heard.push_str(text));
    (heard, result.map_err(|error| Problem::of(&error)))
}

fn heard(text: &str) -> (String, Result<(), Problem>) {
    (text.to_owned(), Ok(()))
}

/// What the two sides have said so far, as the service is told with a question.
fn said(request: &Request) -> Vec<&str> {
    let messages = request.body["messages"].as_array().unwrap();
    messages.iter().map(|message| message["content"].as_str().unwrap()).collect()
}

/// Everything the real services send around the words of an answer: thoughts, signs of life, empty lines, line ends
/// of both kinds, numbers for the bill.
const ANTHROPIC: &str = concat!(
    "event: message_start\r\ndata: {\"type\":\"message_start\",\"message\":{\"role\":\"assistant\"}}\r\n\r\n",
    "event: ping\r\ndata: {\"type\": \"ping\"}\r\n\r\n",
    "event: content_block_start\r\n",
    "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\r\n\r\n",
    "event: content_block_delta\r\n",
    "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"мысли\"}}\r\n\r\n",
    "event: content_block_delta\r\n",
    "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"Привет, \"}}\r\n\r\n",
    "event: content_block_delta\n",
    "data:{\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"мир 🙂\"}}\n\n",
    "event: message_delta\r\n",
    "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":7}}\r\n\r\n",
    "event: message_stop\r\ndata: {\"type\":\"message_stop\"}\r\n\r\n",
);
const OPENAI: &str = concat!(
    ": OPENROUTER PROCESSING\n\n",
    "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\",\"content\":\"\"}}]}\n\n",
    "data: {\"choices\":[{\"delta\":{\"content\":null,\"reasoning_content\":\"мысли\"}}]}\n\n",
    "data: {\"choices\":[{\"delta\":{\"content\":\"Привет, \"},\"finish_reason\":null}]}\n\n",
    "\n",
    "data:{\"choices\":[{\"delta\":{\"content\":\"мир 🙂\"}}]}\r\n\r\n",
    "data: {\"choices\":[],\"usage\":{\"total_tokens\":9}}\n\n",
    "data: [DONE]\n\n",
);
const OLLAMA: &str = concat!(
    "{\"model\":\"m\",\"message\":{\"role\":\"assistant\",\"content\":\"\",\"thinking\":\"мысли\"},\"done\":false}\n",
    "{\"model\":\"m\",\"message\":{\"role\":\"assistant\",\"content\":\"Привет, \"},\"done\":false}\r\n",
    "{\"model\":\"m\",\"message\":{\"role\":\"assistant\",\"content\":\"мир 🙂\"},\"done\":false}\n",
    "{\"model\":\"m\",\"message\":{\"role\":\"assistant\",\"content\":\"\"},\"done\":true,\"eval_count\":5}\n",
);

/// A network cuts wherever it likes: in the middle of a letter, of a line, of a line end.
#[test]
fn an_answer_arrives_whole_wherever_the_network_cuts_it() {
    for (service, body) in [(Service::Anthropic, ANTHROPIC), (Service::OpenRouter, OPENAI), (Service::Ollama, OLLAMA)] {
        for size in [1, 2, 3, 5, 7, 64, 100_000] {
            let (address, _requests) = serve(vec![Reply::in_bits(200, body, size)]);
            let mut chat = open(service, address);
            assert_eq!(hear(&mut *chat, "Привет"), heard("Привет, мир 🙂"), "{service:?} in pieces of {size} bytes");
        }
    }
}

/// A lost connection, or a server that stops in the middle. What had arrived is kept, also for the model.
#[test]
fn an_answer_that_is_not_finished_is_a_problem_and_keeps_what_arrived() {
    let events = openai(&["Сначала ", "потом"]).1;
    let half = &events[1].as_bytes()[..events[1].len() / 2];
    let cuts = [
        Reply::new(200, [events[0].as_bytes()]).ending(End::CutOff),
        Reply::new(200, [events[0].as_bytes(), half]).ending(End::CutOff),
        // It says goodbye properly, but not that the answer is complete.
        Reply::new(200, [events[0].as_bytes(), half]),
    ];
    for cut in cuts {
        let (address, requests) = serve(vec![cut, openai(&["Да"]).into()]);
        let mut chat = open(Service::OpenAi, address);
        let cut_short = Problem::Unreachable("the answer was cut short".into());
        assert_eq!(hear(&mut *chat, "Расскажи"), ("Сначала ".to_owned(), Err(cut_short)));
        assert_eq!(hear(&mut *chat, "Дальше"), heard("Да"));
        let last = requests.try_iter().last().unwrap();
        assert_eq!(said(&last), ["", "Расскажи", "Сначала ", "Дальше"], "the two sides still take turns");
    }
}

/// Some servers never send the last line of the protocol. The last piece then says why the answer ends.
#[test]
fn a_server_that_forgets_the_last_line_has_finished_all_the_same() {
    let text =
        format!("data: {}\n\n", json!({ "choices": [{ "delta": { "content": "Готово" }, "finish_reason": null }] }));
    let end = format!("data: {}\n\n", json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }] }));
    let nothing = Reply::new(200, ["data: [DONE]\n\n"]);
    let (address, requests) = serve(vec![Reply::new(200, [text, end]), nothing, openai(&["Да"]).into()]);
    let mut chat = open(Service::LmStudio, address);
    assert_eq!(hear(&mut *chat, "Привет"), heard("Готово"));
    // Nothing at all is an answer too. The model is told that there was none, so that the two sides take turns.
    assert_eq!(hear(&mut *chat, "Ещё"), heard(""));
    assert_eq!(hear(&mut *chat, "И ещё"), heard("Да"));
    let last = requests.try_iter().last().unwrap();
    assert_eq!(said(&last), ["", "Привет", "Готово", "Ещё", "(stopped)", "И ещё"]);
}

#[test]
fn an_error_in_the_middle_of_an_answer_ends_it_in_the_words_of_the_service() {
    let more = openai(&["Начало ", "и то, чего уже не будет"]).1;
    let limit = format!("data: {}\n\n", json!({ "error": { "message": "Rate limit reached", "code": 429 } }));
    let openai = Reply::new(200, [more[0].clone(), limit, more[1].clone()]);

    let begun = anthropic(&["Начало "]).1;
    let overloaded = json!({ "type": "error", "error": { "type": "overloaded_error", "message": "Overloaded" } });
    let overloaded = format!("event: error\ndata: {overloaded}\n\n");
    let anthropic = Reply::new(200, [begun[0].clone(), begun[1].clone(), overloaded]);

    let stopped = format!("{}\n", json!({ "error": "model runner has unexpectedly stopped" }));
    let ollama = Reply::new(200, [ollama(&["Начало "]).1.remove(0), stopped]);

    let problems = [
        (Service::OpenAi, openai, "Rate limit reached"),
        (Service::Anthropic, anthropic, "Overloaded"),
        (Service::Ollama, ollama, "model runner has unexpectedly stopped"),
    ];
    for (service, reply, words) in problems {
        let (address, _requests) = serve(vec![reply]);
        let mut chat = open(service, address);
        assert_eq!(hear(&mut *chat, "Привет"), ("Начало ".to_owned(), Err(Problem::Said(words.into()))), "{service:?}");
    }
}

/// The newest models of Anthropic may decline, and say why.
#[test]
fn a_model_that_declines_says_so() {
    let declined = |details: serde_json::Value| {
        let mut delta = json!({ "type": "message_delta", "delta": { "stop_reason": "refusal" } });
        delta["delta"]["stop_details"] = details;
        let events = [format!("event: message_delta\ndata: {delta}\n\n"), anthropic(&[]).1.remove(1)];
        let (address, _requests) = serve(vec![Reply::new(200, events)]);
        hear(&mut *open(Service::Anthropic, address), "Привет").1.unwrap_err()
    };
    let explained = declined(json!({ "type": "refusal", "explanation": "This request was declined." }));
    assert_eq!(explained, Problem::Said("This request was declined.".into()));
    assert_eq!(declined(json!(null)), Problem::Said("The model declined to answer.".into()));
}

/// The service is there and has begun, and then nothing more comes. Only the user can end that.
#[test]
fn an_answer_that_stalls_can_be_stopped_and_does_not_block_the_next_question() {
    let begun = Reply::new(200, [openai(&["Начало "]).1.remove(0)]).ending(End::Stalls);
    let (address, requests) = serve(vec![begun, openai(&["Хорошо"]).into()]);
    let mut chat = open(Service::OpenAi, address);
    let cancel = Cancel::default();
    let mut heard_so_far = String::new();
    let mut first = None;
    let error = chat
        .ask("Расскажи", &cancel, &mut |text| {
            heard_so_far.push_str(text);
            // The user waits a moment and gives up.
            first.get_or_insert_with(|| {
                let cancel = cancel.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(150));
                    cancel.cancel();
                });
                Instant::now()
            });
        })
        .unwrap_err();
    assert!(error.is::<Cancelled>(), "{error:#}");
    assert!(first.unwrap().elapsed() < Duration::from_secs(5), "stopping must not wait for the service");
    assert_eq!(heard_so_far, "Начало ");
    assert_eq!(hear(&mut *chat, "Дальше"), heard("Хорошо"));
    let requests: Vec<Request> = requests.try_iter().collect();
    assert_ne!(requests[0].connection, requests[1].connection, "the connection that stalled is not used again");
    assert_eq!(said(&requests[1]), ["", "Расскажи", "Начало ", "Дальше"]);
}
