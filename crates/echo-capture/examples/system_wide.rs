//! Looks at the microphone of the whole system, and changes it only when told to. Records nothing.
//!
//! `cargo run -p echo-capture --example system_wide` lists the microphones, says whether the default one is off, and
//! whether an earlier run has left one off. That changes nothing and can be run at any time.
//!
//! The rest reaches every program on this computer, a meeting that is going on included:
//!
//! - `-- mute` switches the microphone off, waits for Enter and switches it on again. End it with Enter. After
//!   Ctrl+C the microphone stays off, which is the way to try what a crash of Echo leaves behind.
//! - `-- unmute` switches it on, with everything that an earlier run has left off.
//! - `-- use <id>` makes another microphone the default one.
//!
//! What is switched off is noted in the folder `ECHO_SANDBOX`, or else in one among the temporary files.

use std::io::BufRead as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Result, bail};
use echo_capture::system_wide::{self, MuteControl};

fn main() -> Result<()> {
    let folder = match std::env::var_os("ECHO_SANDBOX") {
        Some(folder) => PathBuf::from(folder),
        None => std::env::temp_dir().join("echo-system-wide"),
    };
    let mut arguments = std::env::args().skip(1);
    match (arguments.next().as_deref(), arguments.next()) {
        (None, _) => return look(&folder),
        (Some("mute"), None) => {
            system_wide::set_muted(true, &folder)?;
            look_after_a_moment(&folder)?;
            println!("\nPress Enter to switch the microphone on again.");
            std::io::stdin().lock().lines().next();
            system_wide::set_muted(false, &folder)?;
        }
        (Some("unmute"), None) => system_wide::set_muted(false, &folder)?,
        (Some("use"), Some(id)) => system_wide::use_input(&id, &folder)?,
        _ => bail!("expected nothing, `mute`, `unmute` or `use <id>`"),
    }
    look_after_a_moment(&folder)
}

/// Both systems apply a change a moment after they were asked for it.
fn look_after_a_moment(folder: &Path) -> Result<()> {
    std::thread::sleep(Duration::from_millis(300));
    look(folder)
}

fn look(folder: &Path) -> Result<()> {
    for input in system_wide::inputs()? {
        let mute = match input.mute {
            MuteControl::Switch => "has a switch",
            MuteControl::Volume => "is turned down instead of switched off",
            MuteControl::Missing => "cannot be switched off",
        };
        let mark = if input.is_default { "default" } else { "       " };
        println!("{mark} {}  ({})  {mute}", input.name, input.id);
    }
    println!("the microphone is {}", if system_wide::is_muted()? { "off" } else { "on" });
    if system_wide::left_muted(folder)? {
        println!("a microphone that Echo has switched off is still off, as {} says", folder.display());
    }
    Ok(())
}
