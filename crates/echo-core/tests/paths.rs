//! The real programs on a computer where the folders have names in Russian. Windows hands a program its arguments in a
//! code page of its own, and Whisper used to crash on such a path.
//!
//! `packaging/tools.sh macos assets/bin`, then `cargo test -p echo-core --test paths -- --ignored`. A finished build is
//! checked with its folder in `ECHO_BUILT`.

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use echo_core::tools::Tools;
use echo_core::transcribe::{Cancel, Options, Progress, to_wav, transcribe};

struct Computer {
    folder: tempfile::TempDir,
    root: PathBuf,
    built: PathBuf,
}

impl Computer {
    fn new() -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let built = std::env::var_os("ECHO_BUILT").map_or_else(|| root.join("assets"), |folder| root.join(folder));
        let computer = Self { folder: tempfile::tempdir().unwrap(), root, built };
        std::fs::create_dir(computer.desktop()).unwrap();
        computer
    }

    fn desktop(&self) -> PathBuf {
        self.folder.path().join("Рабочий стол 日本語")
    }

    fn bring(&self, file: &Path) -> PathBuf {
        let copy = self.desktop().join(file.file_name().unwrap());
        std::fs::copy(file, &copy).unwrap_or_else(|error| panic!("{}: {error}", file.display()));
        copy
    }

    fn program(&self, name: &str) -> PathBuf {
        self.bring(&self.built.join(format!("bin/{name}{}", std::env::consts::EXE_SUFFIX)))
    }

    /// The model hears nothing, because it has no weights. It is opened like a real one.
    fn model(&self) -> PathBuf {
        self.bring(&self.root.join("packaging/cache/for-tests-ggml-tiny.bin"))
    }

    fn speech_model(&self) -> PathBuf {
        self.bring(&self.built.join("models/ggml-silero-v5.1.2.bin"))
    }
}

#[test]
#[ignore = "needs the programs that packaging/tools.sh makes"]
fn a_recording_is_read_in_any_folder() {
    let computer = Computer::new();
    let tools = Tools {
        ffmpeg: Some(computer.program("ffmpeg")),
        whisper: Some(computer.program("whisper-cli")),
        model: Some(computer.model()),
        vad: Some(computer.speech_model()),
        ..Tools::default()
    };
    let recording = computer.desktop().join("Лекция №1.wav");
    std::fs::copy(computer.root.join("packaging/cache/jfk.wav"), &recording).unwrap();
    let wav = computer.desktop().join("track.wav");
    to_wav(&tools, &recording, &wav, &Cancel::default()).unwrap();
    for use_gpu in [false, true] {
        let mut restarted = false;
        let transcript = transcribe(
            &tools,
            &wav,
            &Options { use_gpu, ..Options::default() },
            &Cancel::default(),
            |progress| restarted |= progress == Progress::Restarted,
        )
        .unwrap();
        assert!((transcript.audio_duration - 11.0).abs() < 0.1, "{}", transcript.audio_duration);
        assert!(!restarted, "Whisper works with or without a graphics card");
    }
}

#[test]
#[ignore = "needs the programs that packaging/tools.sh makes"]
fn live_text_starts_in_any_folder() {
    let computer = Computer::new();
    let program = computer.program("whisper-live");
    for (part, model) in [("speech", computer.speech_model()), ("text", computer.model())] {
        let mut run = Command::new(&program);
        let mut run = run.arg(part).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        writeln!(run.stdin.as_mut().unwrap(), "{}", model.display()).unwrap();
        let mut answer = String::new();
        BufReader::new(run.stdout.take().unwrap()).read_line(&mut answer).unwrap();
        assert_eq!(answer.trim_end(), "ready", "{part}");
        // The end of its input is the end of the program.
        drop(run.stdin.take());
        assert!(run.wait().unwrap().success(), "{part}");
    }
}

#[cfg(windows)]
#[test]
#[ignore = "needs the programs that packaging/tools.sh makes"]
fn the_programs_start_without_a_graphics_driver() {
    let computer = Computer::new();
    for name in ["whisper-cli", "whisper-live"] {
        let program = std::fs::read(computer.program(name)).unwrap();
        // In plain letters the name stands in the list of libraries without which Windows does not start a program.
        // Our own search for the library, in `vulkan.c`, spells it in UTF-16.
        let is_required = program.windows(12).any(|bytes| bytes.eq_ignore_ascii_case(b"vulkan-1.dll"));
        assert!(!is_required, "{name}");
    }
}
