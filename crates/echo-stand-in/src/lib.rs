//! Stand-ins for the programs Echo starts: ffmpeg, whisper-cli, whisper-live, Claude Code, Codex, Antigravity, and
//! Echo itself as the bubble of a dictation.
//!
//! Tests must not need a model, an account or a network, and they have to run on Windows as well as on a Mac. A shell
//! script cannot do that, so there is one small program here, compiled for the system the tests run on. Copied into a
//! folder under the name of a real program, it behaves like that program: see the file of the same name in `src`.
//!
//! A test steers its stand-in the way it would steer a script: with what it sends, and with files next to the
//! program. Each stand-in says at its top which files it looks at.

use std::path::{Path, PathBuf};

/// The compiled stand-in, before it has a name.
pub fn program() -> &'static Path {
    Path::new(env!("ECHO_STAND_IN"))
}

/// Puts a stand-in for the program `name` into `dir`, and returns where it is.
///
/// ```ignore
/// let whisper = echo_stand_in::place(dir.path(), "whisper-cli");
/// ```
pub fn place(dir: &Path, name: &str) -> PathBuf {
    assert!(NAMES.contains(&name), "there is no stand-in for {name}, only for {NAMES:?}");
    let file = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    let _ = std::fs::remove_file(&file);
    // A second name for the one program that was built, where the folder is on the same disk. A system checks every
    // new program before it lets it run: a Mac holds a copy back at its very first step, for minutes when many
    // copies appear at once, and ends a program whose file was written over since it last ran. A second name is not
    // a new program, so there is nothing to check.
    if std::fs::hard_link(program(), &file).is_ok() {
        return file;
    }
    // Another disk, as on the build machines of GitHub. Windows keeps the file of a program for a moment after the
    // program has ended, and a virus scanner reads every new program before anybody else may touch it.
    let mut tries = 0;
    while let Err(error) = std::fs::copy(program(), &file) {
        tries += 1;
        assert!(tries < 50, "cannot copy the stand-in to {}: {error}", file.display());
        std::thread::sleep(std::time::Duration::from_millis(20));
        let _ = std::fs::remove_file(&file);
    }
    file
}

/// The programs that have a stand-in.
pub const NAMES: [&str; 7] = ["ffmpeg", "whisper-cli", "whisper-live", "claude", "codex", "agy", "echo"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stand_in_answers_under_any_name_and_in_any_folder() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Рабочий стол 日本語");
        std::fs::create_dir(&folder).unwrap();
        let claude = place(&folder, "claude");
        let said = std::process::Command::new(&claude).arg("auth").output().unwrap();
        assert!(said.status.success(), "{}", String::from_utf8_lossy(&said.stderr));
        assert_eq!(String::from_utf8_lossy(&said.stdout).trim(), r#"{"loggedIn": true}"#);
    }

    /// A test may put the same stand-in into the same folder again, also after the first one was stopped by force.
    #[test]
    fn a_stand_in_can_be_put_in_its_place_again() {
        let dir = tempfile::tempdir().unwrap();
        for _ in 0..4 {
            let claude = place(dir.path(), "claude");
            let mut running = std::process::Command::new(&claude).stdin(std::process::Stdio::piped()).spawn().unwrap();
            running.kill().unwrap();
            running.wait().unwrap();
            let said = std::process::Command::new(place(dir.path(), "claude")).arg("auth").output().unwrap();
            assert!(said.status.success(), "{:?}", said.status);
        }
    }

    #[test]
    fn a_program_without_a_stand_in_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(format!("node{}", std::env::consts::EXE_SUFFIX));
        std::fs::copy(program(), &file).unwrap();
        let said = std::process::Command::new(&file).output().unwrap();
        assert_eq!(said.status.code(), Some(64));
        assert!(String::from_utf8_lossy(&said.stderr).contains("node"));
    }
}
