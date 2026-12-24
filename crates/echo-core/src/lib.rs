//! Echo without a user interface: the library on disk, transcription and export.
//!
//! Nothing here knows about egui, so the same core can later sit under a SwiftUI app or a command line tool.

pub mod analysis;
pub mod chat;
pub mod dictation;
pub mod documents;
pub mod download;
pub mod export;
pub mod library;
pub mod live;
pub mod model;
pub mod overview;
pub mod queue;
pub mod recording;
pub mod search;
pub mod settings;
pub mod text;
pub mod tools;
pub mod transcribe;

pub use library::Library;
pub use model::{Entry, Folder, Metadata, Note, Segment, Speaker, Summary, Tag};
pub use recording::Recording;
