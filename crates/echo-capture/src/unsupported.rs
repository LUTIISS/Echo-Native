//! Linux: the microphone works, the sound of other apps is not there yet. PipeWire is the way to add it.

use anyhow::{Result, bail};

use crate::track::Sink;
use crate::{App, CallSource, Opened};

pub fn apps() -> Result<Vec<App>> {
    Ok(Vec::new())
}

pub(crate) fn open(_: &CallSource, _: Sink) -> Result<Opened> {
    bail!("recording other apps is not supported on this system yet")
}
