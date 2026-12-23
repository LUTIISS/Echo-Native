//! What Echo finds on a computer at its first start and at every later one: its own folders, the programs it needs
//! and the Whisper model.
//!
//! The folders come from the environment of the process. So every look is taken by another process, one that
//! believes it runs on a computer of its own.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use echo_core::settings::{data_dir, default_library_dir, electron_data_dir};
use echo_core::tools::{Tools, models_dir};

/// Not a test of its own: the other process, which tells what it sees.
#[test]
fn a_look_around() {
    if std::env::var_os("ECHO_TEST_LOOK").is_none() {
        return;
    }
    let tools = Tools::find();
    let found = [
        ("ffmpeg", &tools.ffmpeg),
        ("whisper", &tools.whisper),
        ("live", &tools.live),
        ("model", &tools.model),
        ("speech", &tools.vad),
    ];
    for (name, path) in found {
        println!("look:{name}={}", path.as_deref().map_or_else(|| "-".into(), |path| path.display().to_string()));
    }
    println!("look:ready={}", tools.is_ready());
    println!("look:data={}", data_dir().display());
    println!("look:models={}", models_dir().display());
    println!("look:old app={}", electron_data_dir().display());
    println!("look:library={}", default_library_dir().display());
}

struct Computer {
    home: tempfile::TempDir,
}

impl Computer {
    fn new() -> Self {
        let computer = Self { home: tempfile::tempdir().unwrap() };
        std::fs::create_dir_all(computer.path_folder()).unwrap();
        computer
    }

    fn home(&self) -> &Path {
        self.home.path()
    }

    /// Where the system keeps the private folders of its apps.
    fn app_data(&self) -> PathBuf {
        if cfg!(target_os = "macos") {
            self.home().join("Library").join("Application Support")
        } else if cfg!(windows) {
            self.home().join("AppData").join("Roaming")
        } else {
            self.home().join(".config")
        }
    }

    fn echo(&self) -> PathBuf {
        self.app_data().join("Echo")
    }

    fn old_app(&self) -> PathBuf {
        self.app_data().join("echo-desktop")
    }

    /// The only folder in which this computer looks for programs by their name.
    fn path_folder(&self) -> PathBuf {
        self.home().join("Программы")
    }

    fn put(&self, file: PathBuf) -> String {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "").unwrap();
        file.display().to_string()
    }

    fn look(&self) -> HashMap<String, String> {
        let said = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "a_look_around", "--nocapture", "--test-threads=1"])
            .env("ECHO_TEST_LOOK", "1")
            .env("HOME", self.home())
            .env("USERPROFILE", self.home())
            .env("APPDATA", self.app_data())
            .env_remove("XDG_CONFIG_HOME")
            .env("PATH", self.path_folder())
            .output()
            .unwrap();
        assert!(said.status.success(), "{}", String::from_utf8_lossy(&said.stderr));
        let said = String::from_utf8_lossy(&said.stdout).into_owned();
        // The first line stands behind what the test runner says about the test.
        said.lines()
            .filter_map(|line| line.split_once("look:")?.1.split_once('='))
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect()
    }
}

#[test]
fn a_new_computer_has_no_model_and_echo_knows_its_folders() {
    let computer = Computer::new();
    let seen = computer.look();
    assert_eq!((seen["model"].as_str(), seen["ready"].as_str()), ("-", "false"), "{seen:?}");
    assert_eq!(seen["data"], computer.echo().display().to_string());
    assert_eq!(seen["models"], computer.echo().join("models").display().to_string());
    assert_eq!(seen["old app"], computer.old_app().display().to_string());
    assert_eq!(seen["library"], computer.home().join("Documents").join("EchoTranscripts").display().to_string());
    assert!(!computer.echo().exists(), "a look around changes nothing");
}

#[test]
fn the_model_of_the_old_app_serves_and_the_best_model_is_taken() {
    let computer = Computer::new();
    let (own, old) = (computer.echo().join("models"), computer.old_app().join("models"));

    // A download that has not come to its end, and a folder with the name of a model.
    computer.put(own.join("ggml-large-v3-turbo.bin.part"));
    std::fs::create_dir_all(old.join("ggml-large-v3-turbo.bin")).unwrap();
    assert_eq!(computer.look()["model"], "-");

    let old_medium = computer.put(old.join("ggml-medium.bin"));
    assert_eq!(computer.look()["model"], old_medium, "no second download of what is there already");
    let own_medium = computer.put(own.join("ggml-medium.bin"));
    assert_eq!(computer.look()["model"], own_medium);
    let old_small = computer.put(old.join("ggml-large-v3-turbo-q5_0.bin"));
    assert_eq!(computer.look()["model"], old_small, "a better model counts more than whose folder it is in");
    std::fs::remove_dir(old.join("ggml-large-v3-turbo.bin")).unwrap();
    let old_best = computer.put(old.join("ggml-large-v3-turbo.bin"));
    assert_eq!(computer.look()["model"], old_best);
    let own_best = computer.put(own.join("ggml-large-v3-turbo.bin"));
    assert_eq!(computer.look()["model"], own_best);
}

#[test]
fn programs_are_found_by_their_name_and_next_to_the_data() {
    let computer = Computer::new();
    let program = |name: &str| format!("{name}{}", std::env::consts::EXE_SUFFIX);
    computer.put(computer.path_folder().join(program("ffmpeg")));
    computer.put(computer.echo().join("bin").join(program("whisper-cli")));
    computer.put(computer.echo().join("bin").join(program("whisper-live")));
    computer.put(computer.echo().join("models").join("ggml-silero-v5.1.2.bin"));
    let seen = computer.look();
    // A computer on which Echo is being developed has them in other places as well, and those may come first.
    for name in ["ffmpeg", "whisper", "live", "speech"] {
        assert!(Path::new(&seen[name]).is_file(), "{name}: {seen:?}");
    }
    assert_eq!(seen["ready"], "false", "without a model nothing can be written down");

    computer.put(computer.echo().join("models").join("ggml-medium.bin"));
    assert_eq!(computer.look()["ready"], "true");
}
