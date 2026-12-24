//! A small window that is seen wherever the user works, and takes nothing away from the program in front.
//!
//! The sign that Echo listens belongs where somebody dictates. On a Mac that is often a program that fills the
//! screen, or one on another Space, and an ordinary window stays behind on the Space where it was made. On Windows
//! an ordinary window has a place in Alt+Tab and can become the active one, which would take the keyboard away
//! from the program that the text is meant for.
//!
//! [`float`] asks the system for the opposite:
//!
//! - **A Mac**: the window joins every Space, may stand beside a window in full screen, and stays where it is when
//!   Mission Control moves the others (`canJoinAllSpaces`, `fullScreenAuxiliary`, `stationary`). Its level is the
//!   one of status items: above whatever a program draws, the Dock and the menu bar included, and below a menu
//!   that is open. The system lets a window onto the full-screen Space of another program only when its own
//!   process is an accessory, without a Dock icon. That is for the caller to say when it starts.
//! - **Windows**: the window is a tool window that is never made the active one (`WS_EX_TOOLWINDOW`,
//!   `WS_EX_NOACTIVATE`), and is not forced onto the taskbar (`WS_EX_APPWINDOW` goes).
//!
//! Asking again changes nothing and costs next to nothing, unless somebody has taken it back in the meantime.
//! winit does, on Windows: it writes all styles of a window anew from what it knows itself, each time the window is
//! shown, hidden or changed. So a window that winit has made asks in every step, and not once.
//!
//! What is decided here is plain numbers, and tested. What touches a window is in `macos.rs` and `windows.rs`.

use anyhow::{Result, anyhow};
use raw_window_handle::HasWindowHandle;

use crate::system;

/// Makes a window float, as the head of this file says. To be called on the thread that the window lives on, which
/// on a Mac is the main one.
pub fn float(window: &impl HasWindowHandle) -> Result<()> {
    let handle = window.window_handle().map_err(|error| anyhow!("the window is not there yet: {error}"))?;
    system::float(handle.as_raw())
}

/// The extended styles of Windows that decide this, with the numbers of `WinUser.h`.
#[cfg(any(windows, test))]
pub(crate) mod style {
    /// `WS_EX_TOOLWINDOW`: no button on the taskbar, and no place in Alt+Tab.
    pub(crate) const TOOL_WINDOW: u32 = 0x0000_0080;
    /// `WS_EX_APPWINDOW`: a button on the taskbar whatever else is said.
    pub(crate) const APP_WINDOW: u32 = 0x0004_0000;
    /// `WS_EX_NOACTIVATE`: never the active window, not even by a click.
    pub(crate) const NO_ACTIVATE: u32 = 0x0800_0000;
}

/// The extended style that a window has to get so that it floats, or `None` when it floats already: then the
/// system is left alone.
#[cfg(any(windows, test))]
pub(crate) fn styled(now: u32) -> Option<u32> {
    let wanted = (now | style::TOOL_WINDOW | style::NO_ACTIVATE) & !style::APP_WINDOW;
    (wanted != now).then_some(wanted)
}

#[cfg(test)]
mod tests {
    use raw_window_handle::{HandleError, RawWindowHandle, WebWindowHandle, WindowHandle};

    use super::*;

    /// What winit writes for a window that is always on top and lets clicks through: `WS_EX_TOPMOST`,
    /// `WS_EX_TRANSPARENT` and `WS_EX_LAYERED`, with the two that each of its windows has, `WS_EX_WINDOWEDGE` and
    /// `WS_EX_ACCEPTFILES`.
    const AS_WINIT_MAKES_IT: u32 = 0x0000_0008 | 0x0000_0020 | 0x0008_0000 | 0x0000_0100 | 0x0000_0010;

    #[test]
    fn a_window_becomes_a_tool_window_that_is_never_active_and_keeps_everything_else() {
        let floating = styled(AS_WINIT_MAKES_IT).unwrap();
        assert_eq!(floating, AS_WINIT_MAKES_IT | 0x0000_0080 | 0x0800_0000);
        // A window that was forced onto the taskbar is not any more: a tool window with a button there is neither.
        assert_eq!(styled(AS_WINIT_MAKES_IT | 0x0004_0000), Some(floating));
    }

    #[test]
    fn a_window_that_floats_already_is_left_alone_however_often_it_is_asked() {
        let floating = styled(AS_WINIT_MAKES_IT).unwrap();
        assert_eq!(styled(floating), None);
        // winit has shown the window again and has written its own styles: the next step asks once more.
        assert_eq!(styled(AS_WINIT_MAKES_IT), Some(floating));
        // One of the two bits is not enough.
        assert_eq!(styled(AS_WINIT_MAKES_IT | 0x0000_0080), Some(floating));
        assert_eq!(styled(AS_WINIT_MAKES_IT | 0x0800_0000), Some(floating));
    }

    /// What eframe says before it has made its window.
    struct NotYet;

    impl HasWindowHandle for NotYet {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            Err(HandleError::Unavailable)
        }
    }

    #[test]
    fn a_window_that_is_not_there_yet_or_is_of_another_system_is_refused_in_words() {
        let none = float(&NotYet).unwrap_err();
        assert!(format!("{none:#}").starts_with("the window is not there yet"), "{none:#}");
        // A window of a browser is a number and nothing that this system could ask anything of. It is refused
        // before anything is touched.
        let other = system::float(RawWindowHandle::Web(WebWindowHandle::new(7))).unwrap_err();
        assert!(format!("{other:#}").contains("window"), "{other:#}");
    }
}
