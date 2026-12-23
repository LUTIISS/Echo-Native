//! Echo's window. The work itself happens in `echo-core` and `echo-capture`.

pub mod ai;
mod ai_settings;
pub mod app;
mod call_screen;
mod drop_zone;
pub mod export;
mod find;
mod hotkey;
pub mod i18n;
pub mod logger;
mod markdown;
#[cfg(target_os = "macos")]
pub mod menu;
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
mod transcript;
mod video;
pub mod watchdog;
mod widgets;

pub use app::EchoApp;
