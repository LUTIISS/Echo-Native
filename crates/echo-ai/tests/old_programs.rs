//! Versions of the programs that are older than what Echo was written for: the stand-ins find a file `old-version`
//! next to them.

mod support;

use std::path::Path;

use echo_ai::Service;
use echo_ai::chat::{self, Connection, Effort, Problem};
use support::ask;

fn use_stand_ins() -> &'static Path {
    support::use_stand_ins(&["old-version"])
}

/// An old Claude Code cannot say whether somebody is signed in. It will tell when it is asked something.
#[test]
fn a_claude_code_that_cannot_tell_who_is_signed_in_is_used_all_the_same() {
    use_stand_ins();
    let connection = Connection::new(Service::Claude, None);
    let models: Vec<String> = chat::models(&connection).unwrap().into_iter().map(|model| model.id).collect();
    assert_eq!(models, ["opus", "sonnet", "haiku", "fable"]);
    let mut claude = chat::open(&connection, "", Effort::Low).unwrap();
    assert_eq!(ask(&mut *claude, "question").unwrap(), "turn 1!");
}

/// Without the list of its tool servers there is no way to switch them off, and then Codex is not even started.
#[test]
fn a_codex_that_cannot_list_its_tools_is_not_used() {
    let dir = use_stand_ins();
    let connection = Connection::new(Service::ChatGpt, None);
    let problems = [
        Problem::of(&chat::models(&connection).unwrap_err()),
        Problem::of(&chat::open(&connection, "", Effort::Low).err().unwrap()),
    ];
    for problem in problems {
        assert!(matches!(&problem, Problem::Said(said) if said.contains("Please update")), "{problem:?}");
    }
    assert!(!dir.join("codex-arguments").exists(), "the stand-in writes this file when its server is started");
}
