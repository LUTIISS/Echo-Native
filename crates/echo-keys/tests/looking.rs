//! What the crate reads from the computer that the tests run on: its memory, its displays, and what it allows.
//!
//! Nothing here listens to a key, types, touches the clipboard or asks for a permission. Those are tried by hand, on
//! a computer whose owner knows about it, with the example `keys`.

use echo_keys::insert::{self, Clipboard, LineBreak, Way};
use echo_keys::memory::{self, Verdict};
use echo_keys::permission::{self, Permission, State};
use echo_keys::screen;

#[test]
fn the_memory_of_this_computer_is_told_in_numbers_that_fit_together() {
    let memory = match memory::read() {
        Ok(memory) => memory,
        // On the two systems that Echo is made for, the system has to answer. Elsewhere it says that it cannot.
        Err(error) if cfg!(any(target_os = "macos", windows)) => panic!("{error:#}"),
        Err(error) => return println!("no memory is told here: {error:#}"),
    };
    println!("{memory:?}");
    assert!(memory.total >= 1 << 30, "a computer with {} bytes", memory.total);
    assert!(memory.ready <= memory.total && memory.limit <= memory.total, "{memory:?}");
    // Whatever the state of this computer is, nothing is as large as all of its memory, and a model that needs
    // nothing but its own program fits unless the system is in trouble.
    assert_eq!(memory.verdict(memory.total), Verdict::No);
    println!("a model of 75 MiB: {:?}", memory.verdict(75 << 20));
    // Asking again gives the same computer.
    assert_eq!(memory::read().unwrap().total, memory.total);
}

#[test]
fn the_displays_of_this_computer_are_told_or_the_reason_why_not() {
    let desktop = match screen::desktop() {
        Ok(desktop) => desktop,
        Err(error) => {
            // A Mac tells about its displays on the main thread only, and a test never runs there. A build machine
            // may have no desktop for its programs at all.
            let said = format!("{error:#}");
            assert!(!cfg!(target_os = "macos") || said.contains("main thread"), "{said}");
            return println!("no displays are told here: {said}");
        }
    };
    println!("{desktop:?}");
    for display in &desktop.displays {
        let (frame, work) = (display.frame, display.work);
        assert!(frame.width > 0.0 && frame.height > 0.0 && display.scale > 0.0, "{display:?}");
        // What is free lies inside the display.
        assert!(work.x >= frame.x && work.y >= frame.y, "{display:?}");
        assert!(work.right() <= frame.right() && work.bottom() <= frame.bottom(), "{display:?}");
    }
    let Some(place) = desktop.above_the_dock((180.0, 44.0), 12.0) else {
        return assert!(desktop.displays.is_empty());
    };
    // The bubble lands on the display with the pointer, in the room that is free there.
    assert_eq!(Some(place.display), desktop.pointed());
    let work = desktop.displays[place.display].work;
    assert!(place.x >= work.x && place.y >= work.y && place.y < work.bottom(), "{place:?} in {work:?}");
}

#[test]
fn what_this_computer_allows_is_told_without_a_question_to_its_user() {
    for permission in [Permission::Typing, Permission::Watching, Permission::Clipboard] {
        let state = permission::state(permission);
        println!("{permission:?}: {state:?}");
        // Windows asks nobody about any of this.
        assert!(!cfg!(windows) || state == State::Allowed);
        // And asking twice is the same answer: looking has changed nothing.
        assert_eq!(permission::state(permission), state);
    }
}

#[test]
fn a_text_of_nothing_presses_no_key_and_leaves_the_clipboard_alone() {
    for way in [Way::Paste, Way::Keys { line_break: LineBreak::Enter }, Way::Keys { line_break: LineBreak::ShiftEnter }]
    {
        assert_eq!(insert::insert("", way).unwrap(), Clipboard::Untouched);
    }
}
