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

/// Adds a file to what ffmpeg reads.
pub(crate) fn add_input(run: &mut Command, file: &Path) {
    if says_too_little(file, std::fs::metadata(file).map_or(0, |file| file.len())) {
        run.args(["-ignore_length", "1"]);
    }
    run.arg("-i").arg(file);
}

/// A WAV file says at its beginning how long it is, and that number ends at 4 GB, after half a day of recording.
/// Beyond that, only the end of the file counts.
fn says_too_little(file: &Path, bytes: u64) -> bool {
    let is_wav = file.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("wav"));
    is_wav && bytes > u64::from(u32::MAX)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_a_day_of_recording_is_read_to_its_end() {
        const GIGABYTE: u64 = 1 << 30;
        assert!(says_too_little(Path::new("mic.wav"), 5 * GIGABYTE));
        assert!(says_too_little(Path::new("Запись лекции.WAV"), 4 * GIGABYTE));
        assert!(!says_too_little(Path::new("mic.wav"), 4 * GIGABYTE - 1), "as much as the number can say");
        assert!(!says_too_little(Path::new("mic.wav"), 0));
        // Other formats count for themselves.
        for film in ["film.mp4", "mic.wav.m4a", "wav", "mic"] {
            assert!(!says_too_little(Path::new(film), 50 * GIGABYTE), "{film}");
        }

        let dir = tempfile::tempdir().unwrap();
        let track = dir.path().join("Созвон с Мариной").join("mic.wav");
        let arguments = |file: &Path| {
            let mut run = command(Path::new("ffmpeg"));
            add_input(&mut run, file);
            run.get_args().map(|argument| argument.to_owned()).collect::<Vec<_>>()
        };
        assert_eq!(arguments(&track), ["-i".as_ref(), track.as_os_str()], "a file that is gone is ffmpeg's to report");
        std::fs::create_dir(track.parent().unwrap()).unwrap();
        std::fs::write(&track, "RIFF").unwrap();
        assert_eq!(arguments(&track), ["-i".as_ref(), track.as_os_str()]);
    }

    #[test]
    fn echo_is_ready_when_it_has_two_programs_and_a_model() {
        let file = || Some(PathBuf::from("found"));
        let needed = Tools { ffmpeg: file(), whisper: file(), model: file(), ..Tools::default() };
        assert!(needed.is_ready(), "text during a call and the search for speech are extras");
        assert!(!Tools::default().is_ready());
        for missing in [
            Tools { ffmpeg: None, ..needed.clone() },
            Tools { whisper: None, ..needed.clone() },
            Tools { model: None, ..needed.clone() },
        ] {
            assert!(!Tools { live: file(), vad: file(), ..missing }.is_ready());
        }
    }
}
