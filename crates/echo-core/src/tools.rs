//! Finding the programs and models Echo runs: ffmpeg, whisper-cli and the Whisper model.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::settings::{data_dir, electron_data_dir};

/// Best first. The same models the Electron app offers.
const MODELS: [&str; 3] = ["ggml-large-v3-turbo.bin", "ggml-large-v3-turbo-q5_0.bin", "ggml-medium.bin"];
const VAD_MODEL: &str = "ggml-silero-v5.1.2.bin";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tools {
    pub ffmpeg: Option<PathBuf>,
    pub whisper: Option<PathBuf>,
    /// Writes down a call while it goes on. Optional.
    pub live: Option<PathBuf>,
    pub model: Option<PathBuf>,
    /// Finds speech, so that Whisper does not invent text for silence. Optional.
    pub vad: Option<PathBuf>,
}

impl Tools {
    pub fn find() -> Self {
        let model_dirs = [models_dir(), electron_data_dir().join("models")];
        let model = |names: &[&str]| {
            names.iter().flat_map(|name| model_dirs.iter().map(move |dir| dir.join(name))).find(|path| path.is_file())
        };
        Self {
            ffmpeg: find_program("ffmpeg"),
            whisper: find_program("whisper-cli"),
            live: find_program("whisper-live"),
            model: model(&MODELS),
            vad: bundled(&format!("models/{VAD_MODEL}")).or_else(|| model(&[VAD_MODEL])),
        }
    }

    pub fn is_ready(&self) -> bool {
        self.ffmpeg.is_some() && self.whisper.is_some() && self.model.is_some()
    }
}

/// Models that Echo has downloaded itself.
pub fn models_dir() -> PathBuf {
    data_dir().join("models")
}

/// A file shipped with the app: `Contents/Resources` in a Mac bundle, next to the program elsewhere.
fn bundled(name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let mut places = vec![dir.join("../Resources"), dir.to_path_buf()];
    if cfg!(debug_assertions) {
        places.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets"));
    }
    places.into_iter().map(|place| place.join(name)).find(|path| path.is_file())
}

/// Programs shipped with the app: `Contents/Helpers` in a Mac bundle, `bin` elsewhere.
fn bundled_program(file: &str) -> Option<PathBuf> {
    let helper = std::env::current_exe().ok()?.parent()?.join("../Helpers").join(file);
    if helper.is_file() { Some(helper) } else { bundled(&format!("bin/{file}")) }
}

pub(crate) fn find_program(name: &str) -> Option<PathBuf> {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let path = std::env::var_os("PATH").unwrap_or_default();
    // An app opened from the Finder gets a bare PATH without Homebrew.
    let homebrew = ["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from);
    bundled_program(&file).or_else(|| {
        std::env::split_paths(&path)
            .chain(homebrew)
            .chain([data_dir().join("bin")])
            .map(|dir| dir.join(&file))
            .find(|path| path.is_file())
    })
}

/// Adds a file to what ffmpeg reads. A WAV file says at its beginning how long it is, and that number ends at 4 GB,
/// after half a day of recording. Beyond that, only the end of the file counts.
pub(crate) fn add_input(run: &mut Command, file: &Path) {
    let is_wav = file.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("wav"));
    if is_wav && std::fs::metadata(file).is_ok_and(|file| file.len() > u64::from(u32::MAX)) {
        run.args(["-ignore_length", "1"]);
    }
    run.arg("-i").arg(file);
}

/// A command that does not flash a console window on Windows.
pub fn command(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}
