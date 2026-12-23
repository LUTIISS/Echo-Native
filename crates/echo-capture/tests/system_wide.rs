//! The microphone of the whole system, on the computer that the tests run on.
//!
//! The first test only looks, so it runs everywhere. The others change what every program on the computer gets. They
//! would cut into a call that is going on, so they are for a build machine with a sound card of its own: see
//! `.github/workflows/sound.yml`.

use echo_capture::system_wide;

/// Whatever shows the microphone asks for this again and again, on computers of every kind.
#[test]
fn looking_at_the_microphones_of_the_system_changes_nothing_and_never_fails_badly() {
    match system_wide::inputs() {
        // A computer without a sound service has no list, and says so in its own words.
        Err(error) => println!("no list of microphones here: {error:#}"),
        Ok(inputs) => {
            for (index, input) in inputs.iter().enumerate() {
                assert!(!input.id.is_empty() && !input.name.is_empty(), "{input:?}");
                assert!(inputs[..index].iter().all(|other| other.id != input.id), "listed twice: {input:?}");
            }
            let defaults = inputs.iter().filter(|input| input.is_default).count();
            assert!(defaults <= 1, "{defaults} microphones are marked as the one that programs get");
            println!("{} microphones, {defaults} of them the default", inputs.len());
        }
    }
    match system_wide::is_muted() {
        Err(error) => println!("nobody can say whether the microphone is on: {error:#}"),
        Ok(muted) => println!("the microphone is {}", if muted { "off" } else { "on" }),
    }
    // What every start of the app asks: in a folder without a note, Echo has left nothing switched off.
    let folder = tempfile::tempdir().unwrap();
    assert!(!system_wide::left_muted(folder.path()).unwrap());
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0, "looking writes nothing");
}

/// Not even built on a Mac: `cargo test -- --include-ignored` is run there, on computers that people have calls on.
/// On a Mac the same is tried by hand, with the example `system_wide`.
#[cfg(windows)]
mod on_a_build_machine {
    use std::time::{Duration, Instant};

    use echo_capture::system_wide::{self, Input};

    /// Both systems apply a change a moment after they were asked for it.
    fn wait_until(what: &str, happened: impl Fn() -> bool) {
        let start = Instant::now();
        while !happened() {
            assert!(start.elapsed() < Duration::from_secs(30), "{what} did not happen");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    #[ignore = "switches the default microphone of this computer off and on, only for a build machine"]
    fn the_default_microphone_of_this_computer_is_switched_and_put_back_as_it_was() {
        let folder = tempfile::tempdir().unwrap();
        let found = system_wide::is_muted().unwrap();
        for off in [!found, found] {
            system_wide::set_muted(off, folder.path()).unwrap();
            wait_until("the switch", || system_wide::is_muted().unwrap() == off);
            // Asking for what is so already is not an error, and leaves it so.
            system_wide::set_muted(off, folder.path()).unwrap();
            assert_eq!(system_wide::is_muted().unwrap(), off);
            // What a crash at this moment would leave for the next start: a note while the microphone is off.
            assert_eq!(system_wide::left_muted(folder.path()).unwrap(), off);
        }
    }

    #[test]
    #[ignore = "makes another microphone the default of this computer and the first one again, only for a build machine"]
    fn another_microphone_of_this_computer_becomes_the_default_and_the_first_one_comes_back() {
        let folder = tempfile::tempdir().unwrap();
        let default = |inputs: &[Input]| inputs.iter().find(|input| input.is_default).map(|input| input.id.clone());
        let inputs = system_wide::inputs().unwrap();
        let first = default(&inputs).expect("a microphone that programs get");
        // A build machine may have one microphone only. Then it is chosen again, which asks the same of the system.
        let another = inputs.iter().map(|input| input.id.clone()).find(|id| *id != first);
        let found = system_wide::is_muted().unwrap();
        for id in [another.as_ref().unwrap_or(&first), &first] {
            system_wide::use_input(id, folder.path()).unwrap();
            wait_until("the new default", || default(&system_wide::inputs().unwrap()).as_ref() == Some(id));
            // Whether the user is heard does not change with the microphone.
            wait_until("the switch as it was", || system_wide::is_muted().unwrap() == found);
        }
        let error = system_wide::use_input("no such microphone", folder.path()).unwrap_err();
        assert_eq!(error.to_string(), "this microphone is not connected");
        assert_eq!(default(&system_wide::inputs().unwrap()), Some(first));
    }
}
