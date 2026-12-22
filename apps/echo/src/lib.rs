//! Echo's window. The work itself happens in `echo-core` and `echo-capture`.

pub mod app;
mod drop_zone;
pub mod i18n;
pub mod logger;
mod player;
mod processing;
pub mod record;
pub mod settings_window;
pub mod sidebar;
mod store;
mod theme;
mod transcript;
mod video;
pub mod watchdog;
mod widgets;

pub use app::EchoApp;
