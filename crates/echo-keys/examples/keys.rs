//! Looks at what dictation needs from this computer, and tries it only when told to.
//!
//! `cargo run -p echo-keys --example keys` prints what the system says: whether Echo may type and watch, where the
//! displays are and where a bubble would go, and whether the speech model fits into the memory. That changes nothing,
//! asks nothing and can be run at any time.
//!
//! The rest reaches beyond this program:
//!
//! - `-- --watch` listens to the modifier keys for ten seconds and prints every gesture. Nothing of the keys is
//!   kept, and no other key is told apart from another.
//! - `-- --type "text"` waits three seconds, for a click into the place where the text shall go, and types it as
//!   keys. `\n` in the text is a line break, which is typed as Enter.
//! - `-- --paste "text"` does the same through the clipboard, and says what became of the clipboard.
//! - `-- --ask` asks the system for every permission that is missing, which makes it show its question.
//! - `-- --settings` opens the page of the system's settings for the first permission that is missing.
//!
//! On a Mac the permissions belong to the program that was started by the user: in a terminal that is the terminal.

use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use echo_keys::insert::{self, Clipboard, LineBreak, Lost, Way};
use echo_keys::memory::{self, Pressure, Verdict};
use echo_keys::permission::{self, Permission, State};
use echo_keys::screen::{self, Units};
use echo_keys::watch::{self, Gesture, Modifier, Phase, Side, Timing, Trigger};

/// The file of large-v3-turbo, the speech model that Echo downloads: 1.6 GB.
const MODEL: u64 = 1_624_555_275;
/// A bubble for the look at the displays: its width and height, and its distance from the Dock, in points.
const BUBBLE: (f64, f64) = (180.0, 44.0);
const GAP: f64 = 12.0;

/// What to do when the system says no. Windows never does.
const ALLOW_FIRST: &str = "on a Mac, run this with `--ask` first, or switch the terminal on in Privacy & Security, \
                           Accessibility";

const PERMISSIONS: [(Permission, &str); 3] =
    [(Permission::Typing, "typing"), (Permission::Watching, "watching"), (Permission::Clipboard, "clipboard")];

fn main() -> Result<()> {
    let mut arguments = std::env::args().skip(1);
    match (arguments.next().as_deref(), arguments.next()) {
        (None, _) => look(),
        (Some("--watch"), None) => listen(),
        (Some("--type"), Some(text)) => put(&text, Way::Keys { line_break: LineBreak::Enter }),
        (Some("--paste"), Some(text)) => put(&text, Way::Paste),
        (Some("--ask"), None) => ask(),
        (Some("--settings"), None) => open_settings(),
        _ => bail!("expected nothing, `--watch`, `--type \"text\"`, `--paste \"text\"`, `--ask` or `--settings`"),
    }
}

fn look() -> Result<()> {
    println!("Permissions");
    print_permissions();
    println!("  a password field has the keyboard: {}", if watch::keys_are_hidden() { "yes" } else { "no" });

    println!("Displays");
    match screen::desktop() {
        Err(error) => println!("  not told: {error:#}"),
        Ok(desktop) => {
            let unit = if desktop.units == Units::Points { "points" } else { "pixels" };
            println!("  in {unit}, counted from the top left corner of the main display");
            let pointed = desktop.pointed();
            for (number, display) in desktop.displays.iter().enumerate() {
                let (frame, work) = (display.frame, display.work);
                let pointer = if pointed == Some(number) { ", with the pointer" } else { "" };
                println!(
                    "  {}: {} x {} at ({}, {}), {} pixels to a point{pointer}",
                    number + 1,
                    frame.width,
                    frame.height,
                    frame.x,
                    frame.y,
                    display.scale
                );
                println!("     free: {} x {} at ({}, {})", work.width, work.height, work.x, work.y);
                let place = desktop.above_the_dock_of(number, BUBBLE, GAP);
                // What egui is told when its zoom is 1 and the window is on this display already.
                let [x, y] = place.for_egui(1.0, display.scale as f32);
                println!(
                    "     a bubble of {} x {} points, {GAP} above the Dock or taskbar: at ({}, {}), for egui ({x}, {y})",
                    BUBBLE.0, BUBBLE.1, place.x, place.y
                );
            }
            println!("  the pointer is at ({}, {})", desktop.pointer.0, desktop.pointer.1);
        }
    }

    println!("Memory");
    match memory::read() {
        Err(error) => println!("  not told: {error:#}"),
        Ok(memory) => {
            let pressure = match memory.pressure {
                Pressure::Normal => "normal",
                Pressure::Warning => "a warning",
                Pressure::Critical => "critical",
            };
            println!(
                "  {} in all, {} ready, at most {} for a new program, the state of the system: {pressure}",
                gb(memory.total),
                gb(memory.ready),
                gb(memory.limit)
            );
            let verdict = match memory.verdict(MODEL) {
                Verdict::Fine => "fine",
                Verdict::Tight => "tight: it can be loaded, and the computer may be slow",
                Verdict::No => "no: it should not be loaded now",
            };
            println!("  the speech model of {} needs about {}: {verdict}", gb(MODEL), gb(memory::needed(MODEL)));
        }
    }
    Ok(())
}

fn print_permissions() {
    for (permission, name) in PERMISSIONS {
        let state = match permission::state(permission) {
            State::Allowed => "allowed",
            State::Asks => "the system asks the user every time",
            State::Missing => "not allowed",
        };
        println!("  {name}: {state}");
    }
}

fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

fn listen() -> Result<()> {
    let taps = [Modifier::Option, Modifier::Control, Modifier::Shift, Modifier::Command].map(Trigger::double_tap);
    let holds = [
        Trigger::hold(Modifier::Option).on(Side::Right),
        Trigger::hold(Modifier::Control).on(Side::Right),
        Trigger::hold(Modifier::Command).on(Side::Right),
        Trigger::hold(Modifier::Globe),
    ];
    let (watcher, events) =
        watch::start(&[taps.as_slice(), &holds].concat(), Timing::default()).context(ALLOW_FIRST)?;
    println!("Listening for ten seconds.");
    println!("Tap Option, Control, Shift or Command twice (Alt and the Windows key on Windows).");
    println!("Or hold the right Option, the right Control, the right Command or the globe key by itself.");
    println!("Then type something with them, such as Option+E or Shift with letters: nothing should be printed.");
    let started = Instant::now();
    let end = started + Duration::from_secs(10);
    while let Ok(event) = events.recv_timeout(end.saturating_duration_since(Instant::now())) {
        let gesture = match event.trigger.gesture {
            Gesture::DoubleTap => "double tap of",
            Gesture::Hold => "hold of",
        };
        let side = match event.trigger.side {
            None => "",
            Some(Side::Left) => " the left",
            Some(Side::Right) => " the right",
        };
        let phase = match event.phase {
            Phase::Began => "began",
            Phase::Ended => "ended",
            Phase::Cancelled => "was cancelled by another key",
        };
        println!(
            "{:7.3} s  {gesture}{side} {:?} {phase}, the key was down for {} ms",
            started.elapsed().as_secs_f64(),
            event.trigger.modifier,
            event.held.as_millis()
        );
    }
    drop(watcher);
    println!("Done, and nobody listens any more.");
    Ok(())
}

fn put(text: &str, way: Way) -> Result<()> {
    let text = text.replace("\\n", "\n");
    println!("Click where the text shall go. It comes in three seconds.");
    std::thread::sleep(Duration::from_secs(3));
    let clipboard = match insert::insert(&text, way).context(ALLOW_FIRST)? {
        Clipboard::Untouched => "The clipboard was not used.",
        Clipboard::Restored => "The clipboard has again what it had.",
        Clipboard::Empty => "The clipboard was empty and is empty again.",
        Clipboard::Newer => "Something newer was put on the clipboard meanwhile, and was left there.",
        Clipboard::Lost(Lost::NotAllowed) => {
            "The text is still on the clipboard: the system would have asked before Echo may read what was there."
        }
        Clipboard::Lost(Lost::Unreadable) => {
            "The text is still on the clipboard: what was there could not be read or put back."
        }
    };
    println!("Done. {clipboard}");
    Ok(())
}

fn ask() -> Result<()> {
    for (permission, name) in PERMISSIONS {
        if permission::state(permission) != State::Allowed {
            println!("Asking the system about {name}.");
            permission::ask(permission);
        }
    }
    println!("The system shows its question when it has not asked before, and the answer comes later:");
    print_permissions();
    Ok(())
}

fn open_settings() -> Result<()> {
    let missing = PERMISSIONS.iter().find(|(permission, _)| permission::state(*permission) != State::Allowed);
    let (permission, name) = missing.unwrap_or(&PERMISSIONS[0]);
    println!("Opening the settings of the system for {name}.");
    permission::open_settings(*permission)
}
