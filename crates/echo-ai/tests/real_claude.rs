//! The real Claude Code: `cargo test -p echo-ai --test real_claude -- --ignored`. In a file of its own, because
//! stand-ins take the place of the programs for everything else that runs in the same test program.

use std::time::{Duration, Instant};

use echo_ai::chat::{Connection, Effort, Problem};
use echo_ai::{Assistant, Event, Role, Service, prompts};

/// Waits for the answer to a question.
fn answer(assistant: &Assistant, question: u64) -> Result<String, Problem> {
    let mut answer = String::new();
    let start = Instant::now();
    loop {
        assert!(start.elapsed() < Duration::from_secs(60), "no answer");
        match assistant.event() {
            Some(Event::Text(id, text)) if id == question => answer.push_str(&text),
            Some(Event::Done(id)) if id == question => return Ok(answer),
            Some(Event::Failed(id, problem)) if id == question => return Err(problem),
            Some(_) => {}
            None => std::thread::sleep(Duration::from_millis(2)),
        }
    }
}

/// The whole way with the real thing: a call made up for this test, a document, and questions while the call goes on.
#[test]
#[ignore = "needs Claude Code, signed in, and uses a little of the subscription"]
fn claude_helps_in_a_call() {
    let background = "# Documents of the project\n\n## Offer.docx\nMobile app for a bakery. Prototype: 12 working days. \
                      Design system: 9 working days. Price of the prototype: 180 000 roubles.";
    let role = Role {
        connection: Connection::new(Service::Claude, None),
        instructions: prompts::LIVE,
        background: Box::new(|| background.to_owned()),
        effort: Effort::Low,
    };
    let mut assistant = Assistant::new(role, || {});
    std::thread::sleep(Duration::from_secs(2));
    let mut take = |news: &str, task: String| {
        let start = Instant::now();
        let id = assistant.ask(news.into(), task);
        let answer = answer(&assistant, id).unwrap();
        println!("--- {:.1} s\n{answer}", start.elapsed().as_secs_f32());
        answer
    };
    let call = "[00:04] Others: Добрый день! Мы посмотрели ваше предложение, в целом всё нравится.\n\
                [00:11] Me: Здравствуйте, рад слышать.\n[00:14] Others: А за сколько дней вы сделаете прототип?\n";
    let hint = take(call, prompts::heard_question("А за сколько дней вы сделаете прототип?"));
    assert!(hint.contains("12") || hint.contains("двенадцат"), "the number is in the document");
    let small_talk = take(
        "[00:31] Others: Слушайте, а меня вообще слышно?\n",
        prompts::heard_question("Слушайте, а меня вообще слышно?"),
    );
    assert!(prompts::is_nothing(&small_talk), "a sound check needs no hint");
    take("[00:40] Others: И сколько будет стоить поддержка приложения после запуска?\n", prompts::HINT.into());
    take("", prompts::aside("что они сказали о предложении?"));
}
