//! Downloads the Whisper model: goes on where it stopped, and checks that the file is the right one.

use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use anyhow::{Context as _, Result, anyhow, bail};
use sha2::{Digest as _, Sha256};

use crate::tools::{command, find_program};
use crate::transcribe::{Cancel, run_to_end};

#[derive(Debug)]
pub struct Model {
    pub file: &'static str,
    pub bytes: u64,
    sha256: &'static str,
    source: &'static str,
}

/// The default of the Electron app: the best balance of quality and speed.
pub static LARGE_TURBO: Model = Model {
    file: "ggml-large-v3-turbo.bin",
    bytes: 1_624_555_275,
    sha256: "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69",
    source: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo.bin",
};

/// A download that runs on its own thread. Dropping it stops the download and keeps what has arrived.
pub struct Download {
    partial: PathBuf,
    total: u64,
    cancel: Cancel,
    result: Receiver<Result<()>>,
}

impl Download {
    /// `wake` is called when the download has ended, one way or the other.
    pub fn start(model: &'static Model, dir: &Path, wake: impl FnOnce() + Send + 'static) -> Self {
        let partial = dir.join(format!("{}.part", model.file));
        let target = dir.join(model.file);
        let cancel = Cancel::default();
        let (sender, result) = mpsc::channel();
        std::thread::spawn({
            let (partial, cancel) = (partial.clone(), cancel.clone());
            move || {
                let _ = sender.send(run(model, &partial, &target, &cancel));
                wake();
            }
        });
        Self { partial, total: model.bytes, cancel, result }
    }

    /// Bytes on disk so far.
    pub fn received(&self) -> u64 {
        std::fs::metadata(&self.partial).map_or(0, |file| file.len()).min(self.total)
    }

    pub fn fraction(&self) -> f32 {
        self.received() as f32 / self.total as f32
    }

    /// `Some` once, when the download has ended.
    pub fn finished(&self) -> Option<Result<()>> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(anyhow!("the download stopped"))),
        }
    }
}

impl Drop for Download {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn run(model: &Model, partial: &Path, target: &Path, cancel: &Cancel) -> Result<()> {
    let dir = partial.parent().context("no folder for the model")?;
    std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let received = || std::fs::metadata(partial).map_or(0, |file| file.len());
    if received() > model.bytes {
        std::fs::remove_file(partial)?;
    }
    if received() < model.bytes {
        // curl is part of macOS and of Windows, and it knows the proxy settings and certificates of the system.
        let curl = find_program("curl").context("curl was not found")?;
        let mut run = command(&curl);
        run.args(["-fL", "--silent", "--show-error", "--retry", "5", "--continue-at", "-", "--output"]);
        run.arg(partial).arg(model.source);
        run_to_end(run, cancel, |_| {}).context("the download was interrupted")?;
    }
    if received() != model.bytes || checksum(partial)? != model.sha256 {
        // Going on from a damaged file would never end well.
        let _ = std::fs::remove_file(partial);
        bail!("the downloaded file is damaged, please try again");
    }
    std::fs::rename(partial, target)?;
    Ok(())
}

fn checksum(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        match file.read(&mut buffer)? {
            0 => break,
            count => hasher.update(&buffer[..count]),
        }
    }
    Ok(hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
}

/// The addresses of files are written like this on a Mac and on Linux only.
#[cfg(all(test, unix))]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// "hello" from a file on this computer, so the test needs no network.
    fn model(source: &Path, sha256: &'static str) -> &'static Model {
        let source = format!("file://{}", source.display()).leak();
        Box::leak(Box::new(Model { file: "model.bin", bytes: 5, sha256, source }))
    }

    const HELLO: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

    fn wait(download: &Download) -> Result<()> {
        let start = Instant::now();
        loop {
            if let Some(result) = download.finished() {
                return result;
            }
            assert!(start.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_download_goes_on_where_it_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.bin");
        std::fs::write(&source, "hello").unwrap();
        let models = dir.path().join("models");
        std::fs::create_dir(&models).unwrap();
        std::fs::write(models.join("model.bin.part"), "he").unwrap();
        wait(&Download::start(model(&source, HELLO), &models, || {})).unwrap();
        assert_eq!(std::fs::read_to_string(models.join("model.bin")).unwrap(), "hello");
        assert!(!models.join("model.bin.part").exists());
    }

    #[test]
    fn a_wrong_file_is_never_used() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.bin");
        std::fs::write(&source, "hallo").unwrap();
        let error = wait(&Download::start(model(&source, HELLO), dir.path(), || {})).unwrap_err();
        assert!(error.to_string().contains("damaged"));
        assert!(!dir.path().join("model.bin").exists() && !dir.path().join("model.bin.part").exists());
    }
}
