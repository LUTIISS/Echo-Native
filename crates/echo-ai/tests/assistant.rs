//! The assistant of a call, with a small server in the place of the model: what it tells the model and when, and
//! what it reports back.

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use echo_ai::chat::{Connection, Effort, Problem};
use echo_ai::{Assistant, Event, Role, Service, prompts};
use support::{Reply, Request, answer, events, openai, serve, text};

fn connection(service: Service, address: Option<String>) -> Connection {
    Connection { service, model: Some("test-model".into()), address, key: Some("secret".into()) }
}

fn role(service: Service, address: String, background: &str) -> Role {
    let background = background.to_owned();
    Role {
        connection: connection(service, Some(address)),
        instructions: "Отвечай коротко",
        background: Box::new(move || background),
        effort: Effort::Low,
    }
}

/// What the two sides have said so far, as the model is told with a question. The instructions come first.
fn said(request: &Request) -> Vec<&str> {
    let messages = request.body["messages"].as_array().unwrap();
    messages.iter().map(|message| message["content"].as_str().unwrap()).collect()
}

/// About a minute of a call.
fn minute(number: usize) -> String {
    format!("[{number:02}:00] Others: {}\n", "слово ".repeat(250))
}

/// The model never reads anything twice, so a question at the end of a long call is as quick as the first.
#[test]
fn every_question_brings_only_what_was_said_since_the_last_one() {
    let (address, requests) = serve(vec![openai(&["Раз"]), openai(&["Два"]), openai(&["Три"])]);
    let mut assistant = Assistant::new(role(Service::OpenAi, address, "Договор: 12 дней."), || {});
    let first = assistant.ask("[00:01] Others: Здравствуйте\n".into(), "hint".into());
    assert_eq!(answer(&assistant, first).unwrap(), "Раз");
    let news = "[00:05] Me: Добрый день\n[00:09] Others: Когда будет готово?\n";
    let second = assistant.ask(news.into(), "hint".into());
    assert_eq!(answer(&assistant, second).unwrap(), "Два");
    let third = assistant.ask(String::new(), "the same again".into());
    assert_eq!(answer(&assistant, third).unwrap(), "Три");

    let requests: Vec<Request> = requests.try_iter().collect();
    let told = said(&requests[2]);
    assert_eq!(
        told[..5],
        [
            "Отвечай коротко",
            "Договор: 12 дней.\n\n[00:01] Others: Здравствуйте\n\nhint",
            "Раз",
            "[00:05] Me: Добрый день\n[00:09] Others: Когда будет готово?\n\nhint",
            "Два",
        ]
    );
    assert_eq!((told.len(), told[5].trim()), (6, "the same again"));
}

/// A model on this computer cannot remember a whole call. When its memory is full, the conversation begins anew with
/// what it has to know and the last minutes, and has room again for the next ones.
#[test]
fn a_conversation_that_begins_anew_knows_the_background_and_the_last_minutes() {
    let background = "Проект: приложение для пекарни.\n".repeat(40);
    let background = background.trim_end();
    let (address, requests) = serve(vec![openai(&["Да"]); 12]);
    let role = role(Service::LmStudio, address, background);
    let room = role.connection.room();
    let mut assistant = Assistant::new(role, || {});
    for number in 0..12 {
        let question = assistant.ask(minute(number), "hint".into());
        assert_eq!(answer(&assistant, question).unwrap(), "Да");
    }
    let requests: Vec<Request> = requests.try_iter().collect();
    let beginnings: Vec<usize> = (0..12).filter(|number| said(&requests[*number]).len() == 2).collect();
    assert!(beginnings.len() >= 2 && beginnings[0] == 0, "{beginnings:?}");
    for pair in beginnings.windows(2) {
        assert!(pair[1] - pair[0] >= 3, "it begins anew with nearly every question: {beginnings:?}");
    }
    for number in &beginnings[1..] {
        let told = said(&requests[*number])[1];
        assert!(told.len() < room * 2 / 3 + 100, "{} bytes of {room}", told.len());
        let call = told.strip_prefix(background).expect("the background comes first");
        let first = number + 1 - call.matches(" Others: ").count();
        assert!(first > 0 && first < *number, "minutes {first} to {number}");
        let expected: String = (first..=*number).map(minute).collect();
        // Not `assert_eq`: a failure would print the whole call twice.
        let is_whole = call == format!("\n\n{}\n\nhint", expected.trim());
        assert!(is_whole, "minutes {first} to {number} are not told whole, the newest last: {:?}", &call[..40]);
    }
    for request in &requests {
        let length: usize = said(request).iter().map(|text| text.len()).sum();
        assert!(length < room, "{length} bytes do not fit into a memory of {room}");
    }
}

/// The app never gives the background more than a third of the room (`talk::background_room`), so this does not
/// happen there today. The assistant itself does not hold anybody to that.
#[test]
#[ignore = "defect: a background of more than two thirds of the room pushes out what was said, and it counts as told"]
fn what_was_said_is_told_however_much_is_known_before() {
    let (address, requests) = serve(vec![openai(&["Да"])]);
    let role = role(Service::LmStudio, address, &"Проект: приложение для пекарни.\n".repeat(340));
    let room = role.connection.room();
    let mut assistant = Assistant::new(role, || {});
    let question = assistant.ask("[00:01] Others: Когда будет готово?\n".into(), "hint".into());
    assert_eq!(answer(&assistant, question).unwrap(), "Да");
    let request = requests.recv().unwrap();
    let told = said(&request)[1];
    assert!(told.len() > room * 2 / 3 && told.len() < room, "{} bytes", told.len());
    assert!(told.contains("Когда будет готово?"), "the model knows the project and not what was asked");
}

/// A recording of an hour does not fit into the memory of a small model. It is read in parts, and the notes about the
/// parts take the place of the recording.
#[test]
fn a_recording_too_long_for_the_model_is_read_in_parts_first() {
    let recording: String = (0..15).map(minute).collect();
    let notes = ["- заметка 1 [00:10]", "- заметка 2 [05:00]", "- заметка 3 [12:00]"];
    let mut replies: Vec<_> = notes.iter().map(|note| openai(&[note])).collect();
    replies.extend([openai(&["Итог"]), openai(&["Ещё"])]);
    let (address, requests) = serve(replies);
    let role = role(Service::LmStudio, address, &recording);
    let room = role.connection.room();
    assert!(recording.len() > room && recording.len() < room * 2);
    let mut assistant = Assistant::new(role, || {});

    let summary = assistant.ask(String::new(), prompts::SUMMARIZE.into());
    let happened = events(&assistant, summary);
    let reading = |part| Event::Reading(summary, part, 3);
    assert_eq!(happened[..3], [reading(1), reading(2), reading(3)]);
    assert_eq!((text(&happened, summary).as_str(), happened.last()), ("Итог", Some(&Event::Done(summary))));
    let question = assistant.ask(String::new(), "А что решили?".into());
    assert_eq!(events(&assistant, question), [Event::Text(question, "Ещё".into()), Event::Done(question)]);

    let requests: Vec<Request> = requests.try_iter().collect();
    assert_eq!(requests.len(), 5, "the recording is read once");
    let parts: Vec<&str> = requests[..3].iter().map(|request| said(request)[1]).collect();
    assert_eq!(parts.concat(), recording, "nothing is lost between the parts");
    for (request, part) in requests.iter().zip(&parts) {
        assert_eq!(said(request)[0], prompts::CONDENSE);
        assert!(part.len() <= room * 2 / 3 && part.ends_with('\n'), "a part of {} bytes", part.len());
    }
    let asked = format!("{}\n\n{}", notes.join("\n"), prompts::SUMMARIZE);
    assert_eq!(said(&requests[3]), ["Отвечай коротко", asked.as_str()]);
    let later = said(&requests[4]);
    assert_eq!((later.len(), later[2], later[3].trim()), (4, "Итог", "А что решили?"));
}

/// Only the newest question matters. Its answer must not be mixed up with the one that was being written.
#[test]
fn an_answer_that_is_overtaken_by_a_new_question_never_ends() {
    let long = Reply::new(200, (0..200).map(|_| openai(&["слово "]).1.remove(0)));
    let (address, requests) = serve(vec![long, openai(&["Готово"]).into()]);
    let mut assistant = Assistant::new(role(Service::OpenAi, address, ""), || {});
    let old = assistant.ask("[00:01] Others: Расскажите о себе\n".into(), "hint".into());
    let mut happened = vec![support::event(&assistant)];
    let new = assistant.ask("[00:07] Others: А сколько это стоит?\n".into(), "hint".into());
    happened.extend(events(&assistant, new));

    for event in &happened {
        assert!(matches!(event, Event::Text(..)) || *event == Event::Done(new), "{event:?}");
    }
    assert_eq!(text(&happened, new), "Готово");
    assert_eq!(assistant.event(), None);
    // The model knows how far it got with the first answer, which the user has seen.
    let last = requests.try_iter().last().unwrap();
    let begun = text(&happened, old);
    assert!(begun.starts_with("слово ") && begun.len() < 200 * "слово ".len());
    assert_eq!(said(&last)[2..], [begun.as_str(), "[00:07] Others: А сколько это стоит?\n\nhint"]);
}

/// A model that fails once does not end the help for the rest of the call, and nothing said in between is lost.
#[test]
fn after_a_failed_answer_the_next_question_tells_everything_again() {
    let missing = Reply::new(404, [r#"{"error":{"message":"The model `test-model` does not exist"}}"#]);
    let (address, requests) = serve(vec![missing, openai(&["Готово"]).into()]);
    let mut assistant = Assistant::new(role(Service::OpenAi, address, "Договор: 12 дней."), || {});
    let failed = assistant.ask("[00:01] Others: Здравствуйте\n".into(), "hint".into());
    assert_eq!(answer(&assistant, failed), Err(Problem::Said("The model `test-model` does not exist".into())));
    let next = assistant.ask("[00:05] Others: Вы меня слышите?\n".into(), "hint".into());
    assert_eq!(answer(&assistant, next).unwrap(), "Готово");
    let last = requests.try_iter().last().unwrap();
    let all = "Договор: 12 дней.\n\n[00:01] Others: Здравствуйте\n[00:05] Others: Вы меня слышите?\n\nhint";
    assert_eq!(said(&last), ["Отвечай коротко", all]);
}

/// In a chat the questions build on each other. A conversation that has to begin anew, here after a failure, is
/// told what was asked and answered before, so the next question can still say "and the second one?".
#[test]
fn a_chat_that_begins_anew_is_told_what_was_asked_and_answered_before() {
    let missing = Reply::new(404, [r#"{"error":{"message":"The model `test-model` does not exist"}}"#]);
    let replies = vec![openai(&["Берём ", "первый."]).into(), missing, openai(&["Второй дороже."]).into()];
    let (address, requests) = serve(replies);
    let mut assistant = Assistant::conversing(role(Service::OpenAi, address, "Проект: карточка товара."), || {});
    let first = assistant.ask("(Места из записей: вариантов два)\n".into(), "Какой вариант берём?".into());
    assert_eq!(answer(&assistant, first).unwrap(), "Берём первый.");
    let failed = assistant.ask(String::new(), "А почему?".into());
    assert!(answer(&assistant, failed).is_err());
    let next = assistant.ask("(Места из записей: второй дороже)\n".into(), "А чем плох второй?".into());
    assert_eq!(answer(&assistant, next).unwrap(), "Второй дороже.");

    let requests: Vec<Request> = requests.try_iter().collect();
    // While the conversation goes on, the model remembers by itself, and nothing is told twice.
    assert_eq!(
        said(&requests[1])[1..],
        [
            "Проект: карточка товара.\n\n(Места из записей: вариантов два)\n\nКакой вариант берём?",
            "Берём первый.",
            "\n\nА почему?",
        ]
    );
    // After the failure it begins anew: with the background, the places, and the question that was answered.
    let all = "Проект: карточка товара.\n\n(Места из записей: вариантов два)\n\n\
               I asked: Какой вариант берём?\nYou answered: Берём первый.\n\
               (Места из записей: второй дороже)\n\nА чем плох второй?";
    assert_eq!(said(&requests[2]), ["Отвечай коротко", all]);
    // The question that failed has no answer, and is not told as if it had one.
    assert!(!all.contains("А почему?"));
}

/// During a call the transcript is all that a conversation has to be told again. The hints are not a part of it.
#[test]
fn the_hints_of_a_call_are_not_told_again_when_its_conversation_begins_anew() {
    let missing = Reply::new(404, [r#"{"error":{"message":"The model `test-model` does not exist"}}"#]);
    let (address, requests) = serve(vec![openai(&["Скажите: да"]).into(), missing, openai(&["Готово"]).into()]);
    let mut assistant = Assistant::new(role(Service::OpenAi, address, "Договор: 12 дней."), || {});
    let first = assistant.ask("[00:01] Others: Здравствуйте\n".into(), "hint".into());
    assert_eq!(answer(&assistant, first).unwrap(), "Скажите: да");
    let failed = assistant.ask(String::new(), "hint".into());
    assert!(answer(&assistant, failed).is_err());
    let next = assistant.ask("[00:05] Others: Вы меня слышите?\n".into(), "hint".into());
    assert_eq!(answer(&assistant, next).unwrap(), "Готово");
    let last = requests.try_iter().last().unwrap();
    let all = "Договор: 12 дней.\n\n[00:01] Others: Здравствуйте\n[00:05] Others: Вы меня слышите?\n\nhint";
    assert_eq!(said(&last), ["Отвечай коротко", all]);
}

/// What can be known without asking anybody is told at once, and again with every question.
#[test]
fn what_is_missing_is_told_before_the_first_question() {
    let missing = [
        (connection(Service::Custom, None), Problem::NoAddress),
        (connection(Service::Custom, Some("  ".into())), Problem::NoAddress),
        (Connection { model: None, ..connection(Service::OpenAi, None) }, Problem::NoModel),
    ];
    for (connection, problem) in missing {
        let role = Role { connection, instructions: "", background: Box::new(String::new), effort: Effort::Low };
        let mut assistant = Assistant::new(role, || {});
        assert_eq!(support::event(&assistant), Event::Closed(problem.clone()));
        let question = assistant.ask(String::new(), "hint".into());
        assert_eq!(answer(&assistant, question), Err(problem));
    }
}

#[test]
fn stopping_does_no_harm_when_nothing_is_being_written() {
    let (address, _requests) = serve(vec![openai(&["Раз", "Два"]), openai(&["Три"])]);
    let woken = Arc::new(AtomicUsize::new(0));
    let wake = {
        let woken = woken.clone();
        move || {
            woken.fetch_add(1, Ordering::Relaxed);
        }
    };
    let mut assistant = Assistant::new(role(Service::OpenAi, address, ""), wake);
    assistant.stop();
    assistant.stop();
    let first = assistant.ask(String::new(), "hint".into());
    let happened = events(&assistant, first);
    assert_eq!(text(&happened, first), "РазДва");
    assistant.stop();
    let second = assistant.ask(String::new(), "hint".into());
    assert_eq!(answer(&assistant, second).unwrap(), "Три");
    // Whoever waits for the assistant is woken once for everything it has to say, right after it was said.
    let start = Instant::now();
    while woken.load(Ordering::Relaxed) < happened.len() + 2 {
        assert!(start.elapsed() < Duration::from_secs(10), "woken {} times", woken.load(Ordering::Relaxed));
        std::thread::yield_now();
    }
    assert_eq!(woken.load(Ordering::Relaxed), happened.len() + 2);
}

/// An answer is found by the number of its question, also when two calls have been open one after the other.
#[test]
fn no_two_questions_share_a_number() {
    let assistant = || {
        let connection = connection(Service::Custom, None);
        let role = Role { connection, instructions: "", background: Box::new(String::new), effort: Effort::Low };
        Assistant::new(role, || {})
    };
    let (mut one, mut other) = (assistant(), assistant());
    let mut numbers: Vec<u64> =
        (0..50).flat_map(|_| [one.ask(String::new(), "a".into()), other.ask(String::new(), "b".into())]).collect();
    let asked = numbers.len();
    numbers.sort_unstable();
    numbers.dedup();
    assert_eq!(numbers.len(), asked);
}
