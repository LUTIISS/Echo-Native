//! Echo's window. The work itself happens in `echo-core` and `echo-capture`.

pub mod ai;
mod ai_settings;
pub mod analysis;
pub mod app;
pub mod bar;
mod call_screen;
pub mod chat;
mod chooser;
pub mod dictation;
mod drop_zone;
pub mod export;
mod find;
mod frame;
pub mod hotkey;
pub mod i18n;
pub mod logger;
mod markdown;
mod media;
#[cfg(target_os = "macos")]
pub mod menu;
pub mod microphone;
mod model_button;
pub mod overview;
mod player;
mod processing;
pub mod project_window;
pub mod record;
mod rows;
pub mod settings_window;
pub mod setup;
pub mod sidebar;
mod store;
pub mod study;
pub mod talk;
mod theme;
pub mod tour;
mod transcript;
mod video;
pub mod watchdog;
mod widgets;

pub use app::EchoApp;
