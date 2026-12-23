//! Programs that nobody has signed in to: the stand-ins find a file `signed-out` next to them.

mod support;

use echo_ai::chat::{self, Connection, Effort, Problem};
use echo_ai::{Assistant, Event, Role, Service};
use support::{answer, ask};

/// One test, because its end signs in again, and everything in this file would see that.
#[test]
fn a_program_that_nobody_has_signed_in_to_says_so_and_can_be_used_after_the_sign_in() {
    let dir = support::use_stand_ins(&["signed-out"]);
    for service in [Service::Claude, Service::ChatGpt, Service::Gemini] {
        let models = chat::models(&Connection::new(service, None));
        assert_eq!(Problem::of(&models.unwrap_err()), Problem::SignedOut, "{service:?}");
    }
    // Claude Code and Antigravity say it when they are asked something, Codex is asked before the first question.
    for service in [Service::Claude, Service::Gemini] {
        let mut chat = chat::open(&Connection::new(service, None), "", Effort::Low).unwrap();
        let error = ask(&mut *chat, "question").unwrap_err();
        assert_eq!(Problem::of(&error), Problem::SignedOut, "{service:?}");
    }
    let codex = Connection::new(Service::ChatGpt, None);
    assert_eq!(Problem::of(&chat::open(&codex, "", Effort::Low).err().unwrap()), Problem::SignedOut);

    // During a call the user learns it at once, and the next question after the sign-in is answered.
    let role = Role { connection: codex, instructions: "", background: Box::new(String::new), effort: Effort::Low };
    let mut assistant = Assistant::new(role, || {});
    assert_eq!(support::event(&assistant), Event::Closed(Problem::SignedOut));
    let question = assistant.ask("[00:01] Others: hello\n".into(), "hint".into());
    assert_eq!(answer(&assistant, question), Err(Problem::SignedOut));
    std::fs::remove_file(dir.join("signed-out")).unwrap();
    let question = assistant.ask("[00:05] Others: are you there?\n".into(), "stand-in, say it back".into());
    let told = "[00:01] Others: hello\n[00:05] Others: are you there?\n\nstand-in, say it back";
    assert_eq!(answer(&assistant, question).as_deref(), Ok(told), "nothing that was said in between is lost");
}
