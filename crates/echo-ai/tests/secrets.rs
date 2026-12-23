//! The password store of this computer: `cargo test -p echo-ai --test secrets -- --ignored`.

use echo_ai::{Service, secret};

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
