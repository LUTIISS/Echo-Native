//! Keys held anywhere, and text typed into the program in front.
//!
//! What dictation needs from the system, and nothing of dictation itself: no window, no microphone, no model.
//!
//! - [`watch`]: a modifier key tapped twice or held alone while another program is in front.
//! - [`insert`]: a text put into that program, as keystrokes or through the clipboard.
//! - [`screen`]: the display with the pointer, and the place above its Dock or taskbar for a small window.
//! - [`floating`]: that window made to be seen on every Space and above a program in full screen, and to stay out
//!   of Alt+Tab and never be the active one.
//! - [`permission`]: whether the system lets Echo do the first two, the question about it, and the page of the
//!   settings.
//! - [`memory`]: whether a speech model still fits into the memory of the computer.
//!
//! Every part keeps what it decides apart from what it asks the system. The first is plain Rust and is tested with
//! made-up keys, texts, displays and numbers. The second is in `macos.rs` and `windows.rs`, and other systems get
//! `unsupported.rs`, which says no.
//!
//! `cargo run -p echo-keys --example keys` prints what can be read without changing or asking anything.

// On a system that has none of this, what would feed it lies unused.
#![cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]

pub mod floating;
pub mod insert;
pub mod memory;
pub mod permission;
pub mod screen;
pub mod watch;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(any(target_os = "macos", windows)), path = "unsupported.rs")]
mod system;
