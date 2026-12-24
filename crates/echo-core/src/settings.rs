//! Preferences, kept in one JSON file in the system's application data folder.

use std::collections::BTreeMap;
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
    /// The project of the last call, a folder of the library.
    pub call_folder: Option<String>,
    /// Shows the text of a call while it goes on.
    pub live_text: bool,
    /// The first steps on a new computer have been seen and put aside.
    pub setup_done: bool,
    /// The tour of the window has been shown. A file from before the tour says nothing about it: see
    /// [`Settings::load`].
    pub tour_seen: bool,
    /// Where the modes of the window are chosen.
    pub navigation: Navigation,
    /// The control bar of a call, as it was left.
    pub bar: BarSettings,
    /// The system is asked to keep the window of Echo out of a shared screen, where it does that.
    pub hide_window: bool,
    /// The keys that work while another program is in front: a hint, the recording, the microphone, the bar.
    pub global_keys: bool,
    /// Dictation into any program.
    pub dictation: DictationSettings,
    pub ai: AiSettings,
}

/// Dictation: what is said goes where the cursor is, in any program.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DictationSettings {
    /// Off until somebody switches it on: before that no key is listened to and no microphone is opened.
    pub enabled: bool,
    /// What begins and ends a dictation. `None` is what suits this system best.
    pub gesture: Option<DictationGesture>,
    /// Through the clipboard also where keys would do.
    pub paste: bool,
    /// A thin strip above the Dock while Echo waits for the gesture.
    pub strip: bool,
}

/// What is done to a key to begin and end a dictation. Which of them a system offers is the business of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DictationGesture {
    OptionTwice,
    ControlTwice,
    HoldRightOption,
    HoldRightCommand,
    HoldGlobe,
    HoldRightControl,
}

/// The place of the navigation in the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Navigation {
    /// A rail at the left edge.
    #[default]
    Left,
    /// A bar across the top.
    Top,
}

/// The control bar of a call: the narrow window that stays above all others while the browser is in front.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BarSettings {
    /// Where its upper left corner was left, counted the way the system counts its screens: in points on a Mac,
    /// in pixels on Windows. `None` until somebody has seen the bar.
    pub place: Option<[f32; 2]>,
    /// Left open, with the hints under its head.
    pub expanded: bool,
    /// Closed by hand. Then a hint that comes by itself lights a sign and opens nothing, until the user opens the bar
    /// again. As long as nobody has closed it, such a hint opens it.
    pub stays_closed: bool,
    /// What the user has said about keeping the bar out of a shared screen. `None` until somebody touches the
    /// switch. Until then the system is asked where it keeps a window out, and is not asked where it shows the
    /// window anyway.
    ///
    /// Not `hide`, which the version before wrote as `true` into every file it saved, chosen or not. Read as a
    /// choice, that would ask a system for something it does not do.
    pub hidden: Option<bool>,
}

/// Which language model helps, and with what. Keys are not here: the system keeps them with the passwords.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AiSettings {
    /// The name of the service, as `echo-ai` writes it. `None` means that nothing is sent anywhere.
    pub service: Option<String>,
    /// The models of each service that has been used, so that switching back and forth loses nothing.
    pub models: BTreeMap<String, Models>,
    /// The address of a server that Echo does not know.
    pub address: Option<String>,
    /// Hints appear by themselves when the others ask something.
    pub auto_hints: bool,
    /// A finished call is summed up without being asked.
    pub auto_summary: bool,
    /// And a model looks for the moments that say how it went, once its exact text is there.
    pub auto_analysis: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Models {
    /// For hints during a call.
    pub hints: Option<String>,
    pub summary: Option<String>,
    /// For answers: in the chat about a project, and to questions about a recording. While nobody has chosen
    /// one, the model for hints answers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answers: Option<String>,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            service: None,
            models: BTreeMap::new(),
            address: None,
            auto_hints: true,
            auto_summary: true,
            auto_analysis: true,
        }
    }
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
            call_folder: None,
            live_text: true,
            setup_done: false,
            tour_seen: false,
            navigation: Navigation::default(),
            bar: BarSettings::default(),
            hide_window: false,
            global_keys: true,
            dictation: DictationSettings::default(),
            ai: AiSettings::default(),
        }
    }
}

impl Settings {
    /// Missing or damaged settings fall back to defaults: losing a preference must not stop the app from opening.
    pub fn load(path: &Path) -> Self {
        let Ok(bytes) = std::fs::read(path) else { return Self::default() };
        let mut settings: Self = serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            log::warn!("cannot read settings: {error}");
            Self::rescued(&bytes)
        });
        // A file from before the tour does not say whether it was shown. Whoever has put the first steps aside
        // has worked with Echo and is not shown around. Whoever has not is new, and sees the tour after them.
        let says_it =
            serde_json::from_slice::<serde_json::Value>(&bytes).is_ok_and(|file| file.get("tourSeen").is_some());
        if !says_it {
            settings.tour_seen = settings.setup_done;
        }
        settings
    }

    /// What can still be read of settings that are not right as a whole. One choice written in a way that this
    /// version does not understand must not cost all the others: without the folder of the library Echo would open
    /// an empty one, and the user would take their recordings for lost.
    fn rescued(bytes: &[u8]) -> Self {
        let Ok(serde_json::Value::Object(mut written)) = serde_json::from_slice(bytes) else { return Self::default() };
        // The parts that are settings of their own keep what can be read of them, too.
        if let Some(serde_json::Value::Object(ai)) = written.remove("ai") {
            written.insert("ai".into(), readable::<AiSettings>(ai).into());
        }
        if let Some(serde_json::Value::Object(bar)) = written.remove("bar") {
            written.insert("bar".into(), readable::<BarSettings>(bar).into());
        }
        if let Some(serde_json::Value::Object(dictation)) = written.remove("dictation") {
            written.insert("dictation".into(), readable::<DictationSettings>(dictation).into());
        }
        serde_json::from_value(readable::<Self>(written).into()).unwrap_or_default()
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

/// The fields that `T` can be read from, one tried after the other. The rest is left out, and `T` fills it in.
fn readable<T: serde::de::DeserializeOwned>(
    written: serde_json::Map<String, serde_json::Value>,
) -> serde_json::Map<String, serde_json::Value> {
    let mut kept = serde_json::Map::new();
    for (key, value) in written {
        kept.insert(key.clone(), value);
        if serde_json::from_value::<T>(kept.clone().into()).is_err() {
            log::warn!("the setting {key} cannot be read and is left out");
            kept.remove(&key);
        }
    }
    kept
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

/// Tests keep what Echo would put into its own folder in a folder of theirs: models, and the files that the
/// programs of the subscriptions are started with.
#[doc(hidden)]
pub static DATA_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

pub fn data_dir() -> PathBuf {
    DATA_DIR.get().cloned().unwrap_or_else(|| app_data_root().join("Echo"))
}

/// Where the Electron app keeps its data. Read only: its models are large, so there is no point in a second copy.
pub fn electron_data_dir() -> PathBuf {
    app_data_root().join("echo-desktop")
}
