//! Whether the system lets Echo type and watch, its question about that, and the page of its settings.
//!
//! Only a Mac asks. On Windows all of it is allowed to every program, and on other systems none of it is there.
//!
//! `cargo run -p echo-keys --example keys` prints the states, which changes and asks nothing. `-- --ask` asks.
//!
//! # What a Mac wants
//!
//! - **Up to macOS 27.2 one switch is enough**: Echo in the list "Accessibility" of Privacy & Security. Pressing
//!   keys in other programs is a permission of its own, which System Settings has always shown in that list, and a
//!   program that is trusted there may listen to the keys as well. An engineer of Apple in the developer forums
//!   (developer.apple.com/forums/thread/857997): "Historically, Input Monitor gated access to CGEventTap, but you
//!   could also gain access to it via Accessibility."
//! - **"Input Monitoring" is the other way to watch**, and is what [`ask`] asks for with [`Permission::Watching`].
//!   It lets a program listen and nothing else.
//! - **The clipboard is a third matter**, and only for the paste of [`crate::insert`]: see [`Permission::Clipboard`].
//! - **macOS 27.3 moves the switch.** Apple has announced (developer.apple.com/news/?id=oqng0zjk and
//!   support.apple.com/en-us/149699) that "Accessibility" is kept for assistive programs. Every other program is
//!   listed under "System & App Protection Override", where the user may also name the programs that it may control,
//!   and have the system ask first. Nobody has run this crate there. What [`state`] says comes from the system's own
//!   answers, so it should stay true. The question of [`ask`] and the page of [`open_settings`] may be other ones.
//! - **The permission belongs to the program that the user started.** For Echo that is `Echo.app`, by its signature.
//!   The example in a terminal is judged by what the terminal may do.
//! - **A switch that is turned on later** is seen by [`state`] at once or after a restart of Echo: for Input
//!   Monitoring the system offers to quit and reopen the program. A watcher that was started before it hears nothing
//!   until it is started again.

use anyhow::Result;

use crate::system;

/// What Echo needs to be allowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Permission {
    /// Press keys in other programs: a text as keys, and the keys for "paste".
    Typing,
    /// Hear the modifier keys while another program is in front.
    Watching,
    /// Read the clipboard, so that a paste can put back what was on it. Putting a text there is always allowed.
    /// A Mac from 15.4 on knows this setting as "Paste from Other Apps". A program is listed there once it has been
    /// asked about, and many systems never ask: then this is allowed.
    Clipboard,
}

/// What the system says about a permission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Allowed,
    /// The system asks the user every time. Only the clipboard of a Mac has this.
    Asks,
    /// Not allowed: never asked for, or refused. The system does not tell which.
    Missing,
}

/// What fails when a permission is missing. The app finds it in an error with `downcast_ref`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Denied(pub Permission);

impl std::fmt::Display for Denied {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self.0 {
            Permission::Typing => "the system does not allow Echo to press keys in other programs",
            Permission::Watching => "the system does not allow Echo to hear the keys of other programs",
            Permission::Clipboard => "the system does not allow Echo to read the clipboard",
        })
    }
}

impl std::error::Error for Denied {}

/// What the system says right now. Reading it changes nothing and shows nothing.
///
/// The clipboard of a Mac is asked on the main thread. From another thread this waits for it for a moment, and
/// says [`State::Asks`] when it is busy: the answer after which nothing is read.
pub fn state(permission: Permission) -> State {
    system::permission(permission)
}

/// Asks the system to show its question, which it does when the permission is missing and it has not asked before.
/// The answer comes whenever the user gives it: ask [`state`] again. For the clipboard the question is a first look
/// at it, so there is something to see only on a system that asks.
pub fn ask(permission: Permission) {
    system::ask(permission);
}

/// Opens the page of the system's settings where the user gives the permission.
pub fn open_settings(permission: Permission) -> Result<()> {
    system::open_settings(permission)
}

/// May Echo press keys: it is trusted for Accessibility (`AXIsProcessTrusted`), or it may post events
/// (`CGPreflightPostEventAccess`), which is the narrower permission that the system keeps in the same list.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn typing(is_trusted: bool, may_post: bool) -> State {
    if is_trusted || may_post { State::Allowed } else { State::Missing }
}

/// May Echo hear the keys: it is trusted for Accessibility, or it has Input Monitoring
/// (`CGPreflightListenEventAccess`).
#[cfg(any(target_os = "macos", test))]
pub(crate) fn watching(is_trusted: bool, may_listen: bool) -> State {
    if is_trusted || may_listen { State::Allowed } else { State::Missing }
}

/// May Echo read the clipboard without a question to the user. `behavior` is what the clipboard says about itself
/// (`NSPasteboard.accessBehavior`), and `None` on a system before 15.4, which has no such thing.
///
/// "Default" counts as allowed. It is what a program has that never made the system ask, and the system asks only
/// where this protection is switched on, which Apple has not done for everybody: there a first look makes it ask
/// once, and from then on the answer is "ask".
#[cfg(any(target_os = "macos", test))]
pub(crate) fn clipboard(behavior: Option<isize>) -> State {
    const DEFAULT: isize = 0;
    const ASK: isize = 1;
    const ALWAYS_ALLOW: isize = 2;
    match behavior {
        None | Some(DEFAULT | ALWAYS_ALLOW) => State::Allowed,
        Some(ASK) => State::Asks,
        // "Always deny", and whatever a later system may add: not read without knowing what it means.
        Some(_) => State::Missing,
    }
}

/// The page of System Settings for a permission.
///
/// Apple documents this form of address for one page of Privacy & Security, the one for Full Disk Access, in
/// `EndpointSecurity/ESClient.h`. The names of the other pages are not documented anywhere: these are the ones that
/// the settings of macOS 27.2 hold. An address that the system does not know opens Privacy & Security, or nothing.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn settings_address(permission: Permission) -> String {
    let page = match permission {
        Permission::Typing => "Privacy_Accessibility",
        Permission::Watching => "Privacy_ListenEvent",
        Permission::Clipboard => "Privacy_Pasteboard",
    };
    format!("x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?{page}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_switch_in_the_settings_of_a_mac_allows_typing_and_watching() {
        // Nothing was given.
        assert_eq!((typing(false, false), watching(false, false)), (State::Missing, State::Missing));
        // Echo is switched on under Accessibility, and nowhere else.
        assert_eq!((typing(true, false), watching(true, false)), (State::Allowed, State::Allowed));
        // Only Input Monitoring: the gestures are heard, and nothing can be typed.
        assert_eq!((typing(false, false), watching(false, true)), (State::Missing, State::Allowed));
        // Only the permission to press keys, as a later system may give it by itself.
        assert_eq!((typing(false, true), watching(false, false)), (State::Allowed, State::Missing));
    }

    #[test]
    fn the_clipboard_of_a_mac_is_read_unless_the_system_would_ask_the_user_or_says_no() {
        assert_eq!(clipboard(None), State::Allowed, "a system that has no such setting");
        assert_eq!(clipboard(Some(0)), State::Allowed, "the system has never asked about Echo");
        assert_eq!(clipboard(Some(2)), State::Allowed, "the user has chosen Allow");
        assert_eq!(clipboard(Some(1)), State::Asks);
        assert_eq!(clipboard(Some(3)), State::Missing, "the user has chosen Deny");
        assert_eq!(clipboard(Some(4)), State::Missing, "an answer that no system gives yet");
    }

    #[test]
    fn every_permission_has_its_page_in_the_settings_and_its_words_for_the_user() {
        let pages = [Permission::Typing, Permission::Watching, Permission::Clipboard].map(settings_address);
        assert_eq!(
            pages,
            [
                "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_Accessibility",
                "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_ListenEvent",
                "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_Pasteboard",
            ]
        );
        // What fails without a permission says which one, and is found again in an error of any depth.
        let error = anyhow::Error::from(Denied(Permission::Typing)).context("cannot type the dictated text");
        assert_eq!(error.downcast_ref::<Denied>(), Some(&Denied(Permission::Typing)));
        assert_eq!(
            format!("{error:#}"),
            "cannot type the dictated text: the system does not allow Echo to press keys in other programs"
        );
        assert_ne!(Denied(Permission::Watching).to_string(), Denied(Permission::Clipboard).to_string());
    }
}
