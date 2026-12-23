//! The JSON that Echo keeps in `.echo/`. Field names match the Electron app, so both read the same library.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Who is talking in a recorded call. Files dropped into Echo have no speakers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Speaker {
    /// The microphone track.
    Me,
    /// The sound of the call.
    Others,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    pub id: String,
    /// Seconds from the start of the media.
    pub start_time: f64,
    pub end_time: f64,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<Speaker>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: String,
    pub file_name: String,
    #[serde(default)]
    pub file_extension: Option<String>,
    #[serde(default)]
    pub source_file_path: Option<String>,
    /// ISO 8601, as JavaScript writes it.
    pub created_at: String,
    #[serde(default)]
    pub detected_language: Option<String>,
    #[serde(default)]
    pub audio_duration: Option<f64>,
    #[serde(default)]
    pub transcription_duration: Option<f64>,
    #[serde(default)]
    pub word_count: Option<u64>,
    #[serde(default)]
    pub character_count: Option<u64>,
    #[serde(default)]
    pub segments: Vec<Segment>,
    #[serde(default)]
    pub folder_id: Option<String>,
    #[serde(default)]
    pub tag_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<EntryKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<Summary>,
    /// Questions and answers, in the order in which they were asked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<Note>,
    /// Fields written by another version of Echo. Kept as they are, so saving an entry never loses them.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// What a recording comes down to, written by a language model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    /// Markdown.
    pub text: String,
    /// Who wrote it.
    pub model: String,
    /// ISO 8601.
    pub created_at: String,
}

/// Something a language model was asked about a recording.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub question: String,
    /// Markdown.
    pub answer: String,
    /// Seconds into the call, for a hint that was given while it went on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EntryKind {
    /// Recorded by Echo itself, so Echo also owns the audio files.
    Meeting,
}

const VIDEO_EXTENSIONS: [&str; 5] = ["mp4", "mov", "webm", "mkv", "m4v"];
pub const SUPPORTED_EXTENSIONS: [&str; 11] =
    ["mp4", "mp3", "webm", "m4a", "wav", "mov", "ogg", "mkv", "m4v", "opus", "flac"];

impl Entry {
    pub fn is_video(&self) -> bool {
        self.file_extension.as_deref().is_some_and(|e| VIDEO_EXTENSIONS.contains(&e.to_lowercase().as_str()))
    }

    pub fn is_meeting(&self) -> bool {
        self.kind == Some(EntryKind::Meeting)
    }

    /// The file name without its extension, as used for the exported text file.
    pub fn base_name(&self) -> &str {
        base_name(&self.file_name)
    }

    /// By what it says, because its place in the list may have changed since it was shown.
    pub fn delete_note(&mut self, note: &Note) {
        if let Some(index) = self.notes.iter().position(|known| known == note) {
            self.notes.remove(index);
        }
    }

    /// How many seconds of media one second of processing covered.
    pub fn speed_ratio(&self) -> f64 {
        match (self.audio_duration, self.transcription_duration) {
            (Some(audio), Some(took)) if took > 0.0 => audio / took,
            _ => 0.0,
        }
    }
}

/// Drops the last extension: `talk.final.mp4` becomes `talk.final`.
pub fn base_name(file_name: &str) -> &str {
    match file_name.rsplit_once('.') {
        Some((base, ext)) if !base.is_empty() && !ext.is_empty() => base,
        _ => file_name,
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    pub created_at: String,
    #[serde(default)]
    pub order: i64,
    /// What the folder is about, in the user's words. Together with the documents it makes the folder a project: the
    /// models know it when they help in a call or sum it up.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
    /// Files and folders that belong to the project. They stay where they are.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub documents: Vec<PathBuf>,
    /// Fields written by another version of Echo.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Folder {
    pub fn is_project(&self) -> bool {
        !self.about.is_empty() || !self.documents.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tag {
    pub id: String,
    pub name: String,
    /// `#rrggbb`.
    pub color: String,
}

/// Folders and tags, stored together in `.echo/_metadata.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Metadata {
    #[serde(default)]
    pub folders: Vec<Folder>,
    #[serde(default)]
    pub tags: Vec<Tag>,
    /// Fields written by another version of Echo.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Metadata {
    pub fn folder(&self, id: &str) -> Option<&Folder> {
        self.folders.iter().find(|f| f.id == id)
    }

    /// Direct children in display order. `None` lists the top level.
    pub fn children(&self, parent: Option<&str>) -> Vec<&Folder> {
        let mut children: Vec<_> = self.folders.iter().filter(|f| f.parent_id.as_deref() == parent).collect();
        children.sort_by_key(|f| f.order);
        children
    }

    /// The folder itself and everything nested in it.
    pub fn subtree(&self, id: &str) -> Vec<String> {
        let mut ids = vec![id.to_owned()];
        let mut next = 0;
        while next < ids.len() {
            let parent = ids[next].clone();
            for child in self.children(Some(&parent)) {
                // A damaged file could make a folder its own ancestor.
                if !ids.contains(&child.id) {
                    ids.push(child.id.clone());
                }
            }
            next += 1;
        }
        ids
    }
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// The current moment the way JavaScript's `toISOString` writes it.
pub fn now_iso() -> String {
    format!("{:.3}", jiff::Timestamp::now())
}
