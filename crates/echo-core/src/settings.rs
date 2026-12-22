//! Preferences, kept in one JSON file in the system's application data folder.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// `en`, `ru`, `de` or `fr`. `None` follows the system.
    pub ui_language: Option<String>,
    /// A Whisper language code. `None` detects the language.
    pub language: Option<String>,
    pub dark: Option<bool>,
    pub use_gpu: bool,
    pub library_dir: Option<PathBuf>,
    /// What the last call was recorded from. `None` is the sound of the whole system.
    pub call_app: Option<String>,
    /// The microphone's name. `None` follows the system default.
    pub microphone: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ui_language: None,
            language: None,
            dark: None,
            use_gpu: true,
            library_dir: None,
            call_app: None,
            microphone: None,
        }
    }
}

impl Settings {
    /// Missing or damaged settings fall back to defaults: losing a preference must not stop the app from opening.
    pub fn load(path: &Path) -> Self {
        let Ok(bytes) = std::fs::read(path) else { return Self::default() };
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            log::warn!("cannot read settings: {error}");
            Self::default()
        })
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        crate::library::write_atomic(path, &serde_json::to_vec_pretty(self)?)
    }

    pub fn library_dir(&self) -> PathBuf {
        self.library_dir.clone().unwrap_or_else(default_library_dir)
    }
}

pub fn home_dir() -> PathBuf {
    let variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(variable).map(PathBuf::from).unwrap_or_default()
}

/// The folder the Electron app uses, so existing transcripts show up without an import.
pub fn default_library_dir() -> PathBuf {
    home_dir().join("Documents").join("EchoTranscripts")
}

/// The parent of every app's private folder on this system.
fn app_data_root() -> PathBuf {
    if cfg!(target_os = "macos") {
        home_dir().join("Library/Application Support")
    } else if cfg!(windows) {
        std::env::var_os("APPDATA").map_or_else(|| home_dir().join("AppData/Roaming"), PathBuf::from)
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home_dir().join(".config"), PathBuf::from)
    }
}

pub fn data_dir() -> PathBuf {
    app_data_root().join("Echo")
}

/// Where the Electron app keeps its data. Read only: its models are large, so there is no point in a second copy.
pub fn electron_data_dir() -> PathBuf {
    app_data_root().join("echo-desktop")
}
