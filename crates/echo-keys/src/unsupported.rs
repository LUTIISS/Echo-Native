//! Other systems: nothing of this is there yet. Linux has two ways for each part, one for X11 and one for Wayland,
//! and neither is written.

use std::time::Duration;

use anyhow::{Result, bail};

use crate::insert::{Clipboard, LineBreak, Pace, Stroke};
use crate::memory::Memory;
use crate::permission::{Permission, State};
use crate::screen::Desktop;
use crate::watch::Feed;

/// Nothing listens, so there is nothing to end.
pub(crate) struct Watching;

pub(crate) fn watch(_: Feed) -> Result<Watching> {
    bail!("gestures on modifier keys are not supported on this system yet")
}

pub(crate) fn keys_are_hidden() -> bool {
    false
}

pub(crate) const UNITS_AT_ONCE: usize = 20;

pub(crate) fn type_out(_: &[Stroke], _: LineBreak, _: Duration) -> Result<()> {
    bail!("typing into other programs is not supported on this system yet")
}

pub(crate) fn paste(_: &str, _: &Pace) -> Result<Clipboard> {
    bail!("pasting into other programs is not supported on this system yet")
}

pub(crate) fn copy(_: &str) -> Result<()> {
    bail!("the clipboard is not supported on this system yet")
}

pub(crate) fn desktop() -> Result<Desktop> {
    bail!("the displays cannot be asked about on this system yet")
}

pub(crate) fn float(_: raw_window_handle::RawWindowHandle) -> Result<()> {
    bail!("a window cannot be made to float on this system yet")
}

/// Nothing can be done here, so nothing is allowed.
pub(crate) fn permission(_: Permission) -> State {
    State::Missing
}

pub(crate) fn ask(_: Permission) {}

pub(crate) fn open_settings(_: Permission) -> Result<()> {
    bail!("this system has no settings for what Echo may do")
}

pub(crate) fn memory() -> Result<Memory> {
    bail!("the memory cannot be asked about on this system yet")
}
