//! Conversations with language models: through the user's own subscriptions, a key, or a model on this computer.
//!
//! Nothing here can act on the computer. Every connection is opened without tools, because a transcript holds the
//! words of other people, and those must never turn into commands.

pub mod assistant;
pub mod chat;
mod claude;
mod codex;
mod gemini;
mod http;
#[doc(hidden)]
pub mod program;
pub mod prompts;
pub mod secret;
pub mod service;

pub use assistant::{Assistant, Event, Role};
pub use chat::{Chat, Connection, Effort, Problem};
pub use service::{Kind, Service};
