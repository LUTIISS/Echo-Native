//! Linux: the microphone works, the sound of other apps is not there yet. PipeWire is the way to add it.

use anyhow::{Result, bail};

use crate::system_wide::SoundSettings;
use crate::track::Sink;
use crate::{App, CallSource, Opened};

pub fn apps() -> Result<Vec<App>> {
    Ok(Vec::new())
}

pub(crate) fn open(_: &CallSource, _: Sink) -> Result<Opened> {
    bail!("recording other apps is not supported on this system yet")
}

/// Sound settings that nobody can open, so there is nothing that they could be asked.
pub(crate) enum NoSettings {}

pub(crate) fn sound_settings() -> Result<NoSettings> {
    bail!("the sound settings are not supported on this system yet")
}

impl SoundSettings for NoSettings {
    fn inputs(&self) -> Result<Vec<(String, String)>> {
        match *self {}
    }

    fn defaults(&self) -> Result<Vec<String>> {
        match *self {}
    }

    fn set_default(&self, _: &str) -> Result<()> {
        match *self {}
    }

    fn mute(&self, _: &str) -> Result<Option<bool>> {
        match *self {}
    }

    fn set_mute(&self, _: &str, _: bool) -> Result<()> {
        match *self {}
    }
}
