//! The password store of this computer: `cargo test -p echo-ai --test secrets -- --ignored`.

mod support;

use echo_ai::chat::{self, Connection, Effort, Problem};
use echo_ai::{Service, secret};
use support::{ask, openai, serve};

#[test]
#[ignore = "writes to the password store of this computer"]
fn a_key_is_kept_replaced_and_removed() {
    let service = Service::VseGpt;
    assert_eq!(secret::load(service).unwrap(), None, "a real key must not be touched");
    for key in ["test-key-1", "test-key-2 с кириллицей"] {
        secret::save(service, key).unwrap();
        assert_eq!(secret::load(service).unwrap().as_deref(), Some(key));
    }
    secret::save(service, "").unwrap();
    assert_eq!(secret::load(service).unwrap(), None);
    secret::save(service, "").unwrap();
}

/// The settings hold no key. A conversation takes it from the password store when it begins.
#[test]
#[ignore = "writes to the password store of this computer"]
fn a_conversation_takes_its_key_from_the_password_store() {
    let service = Service::AiTunnel;
    assert_eq!(secret::load(service).unwrap(), None, "a real key must not be touched");
    let (address, requests) = serve(vec![openai(&["Да"])]);
    let connection = Connection { address: Some(address), ..Connection::new(service, Some("test-model".into())) };
    let without = chat::open(&connection, "", Effort::Low).err().unwrap();
    assert_eq!(Problem::of(&without), Problem::NoKey);
    assert!(requests.try_recv().is_err(), "nobody is asked without a key");

    secret::save(service, "test-key-3").unwrap();
    let answer = chat::open(&connection, "", Effort::Low).and_then(|mut chat| ask(&mut *chat, "Привет"));
    secret::save(service, "").unwrap();
    assert_eq!(answer.unwrap(), "Да");
    assert!(requests.recv().unwrap().headers.contains("authorization: bearer test-key-3\r\n"));
}
