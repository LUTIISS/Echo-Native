//! Reads a document in a process of its own.
//!
//! Documents come from everywhere, and some are broken in ways that take down whoever reads them. A call may be going on
//! at that moment, so Echo starts itself once more for every document, and only that copy is at risk.

use std::ffi::OsStr;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};

use super::read::read;
use crate::tools::command;

/// The program that reads documents: Echo itself. Without it, as in tests, they are read right here.
pub static READER: OnceLock<PathBuf> = OnceLock::new();
/// What Echo is started with to read a document.
pub const ARGUMENT: &str = "--read-document";
/// The text follows this line. Whatever a library has printed before does not belong to it.
const MARK: &str = "\necho-document\n";

/// The other side: reads a document, prints its text and returns the exit code.
pub fn answer(path: Option<&OsStr>) -> i32 {
    let result = path.context("no document").and_then(|path| read(Path::new(path)));
    let (text, code) = match result {
        Ok(text) => (text, 0),
        Err(error) => (format!("{error:#}"), 1),
    };
    let mut output = std::io::stdout().lock();
    let printed = output.write_all(MARK.as_bytes()).and_then(|()| output.write_all(text.as_bytes()));
    if printed.and_then(|()| output.flush()).is_ok() { code } else { 2 }
}

pub fn read_apart(path: &Path) -> Result<String> {
    /// A little longer than a PDF may take.
    const PATIENCE: Duration = Duration::from_secs(70);
    let Some(reader) = READER.get() else { return read(path) };
    let mut run = command(reader);
    run.arg(ARGUMENT).arg(path).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = run.spawn().context("cannot read documents")?;
    let mut output = child.stdout.take().context("no output")?;
    let (sender, printed) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = output.read_to_end(&mut bytes);
        let _ = sender.send(bytes);
    });
    let printed = printed.recv_timeout(PATIENCE);
    if printed.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let Ok(printed) = printed else { bail!("this document takes too long to read") };
    let printed = String::from_utf8_lossy(&printed);
    match printed.split_once(MARK) {
        Some((_, text)) if status.success() => Ok(text.to_owned()),
        Some((_, problem)) => bail!("{problem}"),
        None => bail!("this document is damaged"),
    }
}
