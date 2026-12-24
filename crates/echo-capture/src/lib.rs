//! Records a call as two tracks: the microphone and the sound of the call.
//!
//! The call's sound comes from one app or from the whole system, so it does not matter whether people talk in
//! Google Meet, Zoom or Telegram. Each system has its own way to get at it: see `macos.rs` and `windows.rs`.
//!
//! [`system_wide`] is for what reaches beyond Echo during a call: the microphone that every program gets, and whether
//! it is switched on.

mod made_up;
mod microphone;
mod recorder;
pub mod system_wide;
mod track;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(any(target_os = "macos", windows)), path = "unsupported.rs")]
mod system;

pub use microphone::{Denied, microphones};
pub use recorder::{Config, Finished, GONE, Heard, Listener, Microphone, Recorder, Side, TrackStatus};
pub use system::apps;

/// An app whose sound can be recorded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    /// Stays the same between launches: the bundle path on a Mac, the program's file name on Windows.
    pub id: String,
    pub name: String,
    /// The app is making a sound right now.
    pub is_playing: bool,
}

/// Where the sound of the call comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallSource {
    /// Everything the computer plays, except Echo itself.
    System,
    /// One app, by its [`App::id`].
    App(String),
}

/// A running capture. Dropping it stops the sound.
trait Stream {
    /// Called about twice a second, for example to follow an app that restarted.
    fn refresh(&mut self) -> anyhow::Result<()> {
        Ok(())
    }

    /// Whether samples should be arriving at this moment. A microphone always sends some. The sound of an app may
    /// stop coming while the app is quiet, and only while it plays does a pause mean that the stream is dead.
    fn expects_data(&self) -> bool {
        true
    }
}

/// A capture together with the sample rate it delivers.
struct Opened {
    stream: Box<dyn Stream>,
    rate: u32,
}
