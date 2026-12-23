//! Downloads the Whisper model: goes on where it stopped, and checks that the file is the right one.

use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread::JoinHandle;

use anyhow::{Context as _, Result, anyhow, bail};
use sha2::{Digest as _, Sha256};

use crate::tools::{command, find_program};
use crate::transcribe::{Cancel, Cancelled, run_to_end};

#[derive(Debug)]
pub struct Model {
    pub file: &'static str,
    pub bytes: u64,
    sha256: &'static str,
    source: &'static str,
}

impl Model {
    /// A small model of a test's own, from whatever address the test wants it to come.
    #[doc(hidden)]
    pub fn for_test(file: &'static str, content: &[u8], source: String) -> &'static Self {
        Self::made_up(file, content.len() as u64, hex(&Sha256::digest(content)), source)
    }

    /// A model that a test only talks about: as large as it says, and never to arrive in one piece.
    #[doc(hidden)]
    pub fn made_up(file: &'static str, bytes: u64, sha256: String, source: String) -> &'static Self {
        Box::leak(Box::new(Self { file, bytes, sha256: sha256.leak(), source: source.leak() }))
    }
}

/// The default of the Electron app: the best balance of quality and speed.
pub static LARGE_TURBO: Model = Model {
    file: "ggml-large-v3-turbo.bin",
    bytes: 1_624_555_275,
    sha256: "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69",
    // A fixed state of that place, not whatever is newest there. Should the file ever be replaced, the number of
    // bytes and the sum above would no longer fit, and every download would end as "damaged".
    source: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo.bin",
};

/// A download that runs on its own thread. Dropping it stops the download and keeps what has arrived.
pub struct Download {
    partial: PathBuf,
    total: u64,
    cancel: Cancel,
    result: Receiver<Result<()>>,
    worker: Option<JoinHandle<()>>,
}

impl Download {
    /// `wake` is called when the download has ended, one way or the other.
    pub fn start(model: &'static Model, dir: &Path, wake: impl FnOnce() + Send + 'static) -> Self {
        let partial = dir.join(format!("{}.part", model.file));
        let target = dir.join(model.file);
        let cancel = Cancel::default();
        let (sender, result) = mpsc::channel();
        let worker = std::thread::spawn({
            let (partial, cancel) = (partial.clone(), cancel.clone());
            move || {
                let _ = sender.send(run(model, &partial, &target, &cancel));
                wake();
            }
        });
        Self { partial, total: model.bytes, cancel, result, worker: Some(worker) }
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
        // curl is gone when this returns, a moment later. A download that begins right afterwards would otherwise
        // write into the same file as the old one, and end with a file that is good for nothing.
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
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
        let fetch = || {
            let mut run = command(&curl);
            // curl is started in the folder and told only the name of the file. On Windows it reads what it is
            // started with in the code page of the system, and the folder of a user may have letters from another
            // one: with the whole path curl could not write a single byte for somebody called Сергей.
            run.current_dir(dir);
            run.args(["-fL", "--silent", "--show-error", "--retry", "5", "--continue-at", "-", "--output"]);
            run.arg(partial.file_name().context("no name for the model")?).arg(model.source);
            run_to_end(run, cancel, |_| {})
        };
        let mut fetched = fetch();
        // Error 33 of curl: this server, or something between it and us, cannot go on in the middle of a file. What
        // is there already can never be finished, so the download begins anew, once.
        if let Err(error) = &fetched
            && received() > 0
            && format!("{error:#}").contains("curl: (33)")
        {
            log::warn!("the download cannot go on where it stopped and begins anew: {error:#}");
            std::fs::remove_file(partial)?;
            fetched = fetch();
        }
        fetched.context("the download was interrupted")?;
    }
    if received() != model.bytes || checksum(partial, cancel)? != model.sha256 {
        // Going on from a damaged file would never end well.
        let _ = std::fs::remove_file(partial);
        bail!("the downloaded file is damaged, please try again");
    }
    std::fs::rename(partial, target)?;
    Ok(())
}

/// Reads all of a file that takes a second or two to read, unless nobody waits for it any more.
fn checksum(path: &Path, cancel: &Cancel) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        if cancel.is_cancelled() {
            return Err(Cancelled.into());
        }
        match file.read(&mut buffer)? {
            0 => break,
            count => hasher.update(&buffer[..count]),
        }
    }
    Ok(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use super::*;

    /// How a place on the network behaves.
    #[derive(Clone, Copy, PartialEq)]
    enum Manner {
        Good,
        /// Sends everything from the first byte, whatever it is asked for.
        CannotResume,
        Gone,
        /// A few kilobytes now and then.
        Slow,
    }

    /// A place on this computer that hands out a model, so the tests need no network.
    struct Place {
        address: &'static str,
        content: Arc<Vec<u8>>,
        manner: Arc<Mutex<Manner>>,
        /// The byte at which each request so far began. `None` asks for everything.
        requests: Arc<Mutex<Vec<Option<u64>>>>,
    }

    impl Place {
        fn with(content: &[u8]) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = format!("http://{}/model.bin", listener.local_addr().unwrap()).leak();
            let place = Self {
                address,
                content: Arc::new(content.to_vec()),
                manner: Arc::new(Mutex::new(Manner::Good)),
                requests: Arc::default(),
            };
            let (content, manner, requests) = (place.content.clone(), place.manner.clone(), place.requests.clone());
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let (content, manner, requests) = (content.clone(), manner.clone(), requests.clone());
                    std::thread::spawn(move || answer(stream, &content, &manner, &requests));
                }
            });
            place
        }

        fn behave(&self, manner: Manner) {
            *self.manner.lock().unwrap() = manner;
        }

        fn requests(&self) -> Vec<Option<u64>> {
            self.requests.lock().unwrap().clone()
        }

        /// The model this place has, or one that only claims to be here.
        fn model_like(&self, content: &[u8]) -> &'static Model {
            let sha256 = hex(&Sha256::digest(content)).leak();
            Box::leak(Box::new(Model { file: "model.bin", bytes: content.len() as u64, sha256, source: self.address }))
        }

        fn model(&self) -> &'static Model {
            self.model_like(&self.content)
        }
    }

    fn answer(mut stream: TcpStream, content: &[u8], manner: &Mutex<Manner>, requests: &Mutex<Vec<Option<u64>>>) {
        let mut asked = BufReader::new(stream.try_clone().unwrap());
        let mut from = None;
        loop {
            let mut line = String::new();
            if asked.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                break;
            }
            if let Some(range) = line.to_lowercase().strip_prefix("range: bytes=") {
                from = range.trim().trim_end_matches('-').parse::<u64>().ok();
            }
        }
        requests.lock().unwrap().push(from);
        let manner = *manner.lock().unwrap();
        let (status, body) = match (manner, from) {
            (Manner::Gone, _) => ("404 Not Found", &b"no such file"[..]),
            (Manner::CannotResume, _) | (_, None) => ("200 OK", content),
            (_, Some(from)) if from as usize >= content.len() => ("416 Range Not Satisfiable", &b""[..]),
            (_, Some(from)) => ("206 Partial Content", &content[from as usize..]),
        };
        let mut head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
        if let (true, Some(from)) = (status.starts_with("206"), from) {
            head += &format!("Content-Range: bytes {from}-{}/{}\r\n", content.len() - 1, content.len());
        }
        if stream.write_all(format!("{head}\r\n").as_bytes()).is_err() {
            return;
        }
        for piece in body.chunks(4096) {
            if stream.write_all(piece).is_err() {
                return;
            }
            if manner == Manner::Slow {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    /// As long as a model is for a test: a megabyte in which no two parts are the same.
    fn content() -> Vec<u8> {
        (0..1u32 << 18).flat_map(|number| number.wrapping_mul(2_654_435_761).to_le_bytes()).collect()
    }

    fn wait(download: &Download) -> Result<()> {
        let start = Instant::now();
        loop {
            if let Some(result) = download.finished() {
                return result;
            }
            assert!(start.elapsed() < Duration::from_secs(120), "the download never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|file| file.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_new_computer_gets_the_whole_model() {
        let place = Place::with(&content());
        let dir = tempfile::tempdir().unwrap();
        // The folder for the models is not there yet, and its name has a space and Russian letters.
        let models = dir.path().join("Application Support").join("Эхо").join("models");
        let download = Download::start(place.model(), &models, || {});
        assert!((0.0..=1.0).contains(&download.fraction()));
        wait(&download).unwrap();
        assert_eq!(std::fs::read(models.join("model.bin")).unwrap(), *place.content);
        assert_eq!(files(&models), ["model.bin"]);
        assert_eq!(place.requests(), [None]);
    }

    #[test]
    fn a_download_goes_on_where_it_stopped() {
        let place = Place::with(&content());
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("model.bin.part"), &place.content[..300_000]).unwrap();
        // An older model with the same name is in the way.
        std::fs::write(dir.path().join("model.bin"), "old").unwrap();
        let download = Download::start(place.model(), dir.path(), || {});
        assert_eq!(download.received(), 300_000);
        wait(&download).unwrap();
        assert_eq!(std::fs::read(dir.path().join("model.bin")).unwrap(), *place.content);
        assert_eq!(files(dir.path()), ["model.bin"]);
        assert_eq!(place.requests(), [Some(300_000)], "nothing is fetched twice");
    }

    #[test]
    fn a_wrong_file_is_never_used() {
        let place = Place::with(&content());
        let dir = tempfile::tempdir().unwrap();
        let mut expected = content();
        expected[500_000] ^= 1;
        let error = wait(&Download::start(place.model_like(&expected), dir.path(), || {})).unwrap_err();
        assert!(error.to_string().contains("damaged"), "{error:#}");
        assert!(files(dir.path()).is_empty(), "the next try begins with nothing");
    }

    #[test]
    fn what_an_earlier_try_has_left_is_checked_before_it_is_used() {
        let place = Place::with(&content());
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("model.bin.part");
        let model = dir.path().join("model.bin");

        // Everything had arrived, and then the computer went down before the file got its name.
        std::fs::write(&part, &*place.content).unwrap();
        wait(&Download::start(place.model(), dir.path(), || {})).unwrap();
        assert_eq!(files(dir.path()), ["model.bin"]);
        assert!(place.requests().is_empty(), "nothing had to be fetched");
        std::fs::remove_file(&model).unwrap();

        // As long as the model, but not the model.
        std::fs::write(&part, vec![7u8; place.content.len()]).unwrap();
        let error = wait(&Download::start(place.model(), dir.path(), || {})).unwrap_err();
        assert!(error.to_string().contains("damaged"), "{error:#}");
        assert!(files(dir.path()).is_empty() && place.requests().is_empty());

        // Longer than the model: whatever it is, it is not the beginning of it.
        std::fs::write(&part, [&place.content[..], b"and more"].concat()).unwrap();
        wait(&Download::start(place.model(), dir.path(), || {})).unwrap();
        assert_eq!(std::fs::read(&model).unwrap(), *place.content);
        assert_eq!(place.requests(), [None]);
    }

    /// Without this the first try that was interrupted would be the last one: every later try would ask for the rest,
    /// be refused, and leave the file as it is.
    #[test]
    fn a_place_that_cannot_go_on_in_the_middle_is_asked_for_everything() {
        let place = Place::with(&content());
        place.behave(Manner::CannotResume);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("model.bin.part"), &place.content[..300_000]).unwrap();
        wait(&Download::start(place.model(), dir.path(), || {})).unwrap();
        assert_eq!(std::fs::read(dir.path().join("model.bin")).unwrap(), *place.content);
        assert_eq!(place.requests(), [Some(300_000), None]);
    }

    #[test]
    fn a_place_without_the_model_is_an_error_that_says_so() {
        let place = Place::with(&content());
        place.behave(Manner::Gone);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("model.bin.part"), &place.content[..300_000]).unwrap();
        let error = format!("{:#}", wait(&Download::start(place.model(), dir.path(), || {})).unwrap_err());
        assert!(error.contains("the download was interrupted") && error.contains("404"), "{error}");
        assert_eq!(files(dir.path()), ["model.bin.part"], "what has arrived is kept for a better day");
        assert_eq!(std::fs::metadata(dir.path().join("model.bin.part")).unwrap().len(), 300_000);

        // No folder to put the model into: a file stands in its place.
        let blocked = dir.path().join("model.bin.part").join("models");
        let error = format!("{:#}", wait(&Download::start(place.model(), &blocked, || {})).unwrap_err());
        assert!(error.contains("cannot create"), "{error}");
    }

    #[test]
    fn stopping_keeps_what_has_arrived_and_the_next_try_goes_on_from_there() {
        let place = Place::with(&content());
        place.behave(Manner::Slow);
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("model.bin.part");
        let size = || std::fs::metadata(&part).map_or(0, |file| file.len());
        let (woken, wake) = mpsc::channel();
        let download = Download::start(place.model(), dir.path(), move || woken.send(()).unwrap());
        let start = Instant::now();
        while download.received() < 8192 {
            assert!(download.finished().is_none(), "a megabyte takes this place five seconds");
            assert!(start.elapsed() < Duration::from_secs(120), "nothing arrives");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(download.fraction() > 0.0 && download.fraction() < 1.0);

        // The user stops it, or closes Echo. From that moment on nobody writes to the file, and whoever waits for
        // the end has been told.
        drop(download);
        let kept = size();
        wake.try_recv().expect("the end is known when the download is gone");
        assert!((8192..place.content.len() as u64).contains(&kept), "{kept}");

        // The next try may begin at once. Two that wrote into one file would leave a model that is none.
        place.behave(Manner::Good);
        wait(&Download::start(place.model(), dir.path(), || {})).unwrap();
        assert_eq!(std::fs::read(dir.path().join("model.bin")).unwrap(), *place.content);
        assert_eq!(place.requests(), [None, Some(kept)]);
    }
    #[test]
    fn the_model_comes_from_a_state_of_its_place_that_never_changes() {
        let revision = LARGE_TURBO.source.split("/resolve/").nth(1).and_then(|rest| rest.split('/').next()).unwrap();
        assert!(revision.len() == 40 && revision.bytes().all(|sign| sign.is_ascii_hexdigit()), "{revision}");
        assert!(LARGE_TURBO.source.starts_with("https://") && LARGE_TURBO.source.ends_with(LARGE_TURBO.file));
        assert_eq!(LARGE_TURBO.sha256.len(), 64);
    }

    /// `cargo test -p echo-core --lib the_real_model -- --ignored` before a release: nothing is downloaded, the
    /// server is only asked how long the file is.
    #[test]
    #[ignore = "needs the network"]
    fn the_real_model_is_where_echo_looks_for_it() {
        let curl = find_program("curl").expect("curl is part of the system");
        let mut ask = command(&curl);
        ask.args(["--silent", "--show-error", "--head", "--location", "--max-time", "60", LARGE_TURBO.source]);
        let answer = ask.output().unwrap();
        let head = String::from_utf8_lossy(&answer.stdout).to_lowercase();
        assert!(answer.status.success(), "{}", String::from_utf8_lossy(&answer.stderr));
        assert!(head.contains(&format!("content-length: {}", LARGE_TURBO.bytes)), "{head}");
        assert!(head.contains("accept-ranges: bytes"), "a download must be able to go on where it stopped: {head}");
    }
    /// The whole way with the real file, and with a break in the middle, as on a new computer whose owner closes Echo
    /// before the download is over. Before a release:
    /// `cargo test -p echo-core --lib the_real_model_arrives -- --ignored --nocapture`
    #[test]
    #[ignore = "downloads 1.6 GB"]
    fn the_real_model_arrives_whole_also_after_a_break() {
        let dir = tempfile::tempdir().unwrap();
        let started = Instant::now();
        let first = Download::start(&LARGE_TURBO, dir.path(), || {});
        while first.received() < 100 << 20 {
            if let Some(result) = first.finished() {
                panic!("the download ended after {} bytes: {result:?}", first.received());
            }
            assert!(started.elapsed() < Duration::from_secs(600), "only {} bytes in ten minutes", first.received());
            std::thread::sleep(Duration::from_millis(100));
        }
        drop(first);
        let partial = dir.path().join(format!("{}.part", LARGE_TURBO.file));
        let kept = std::fs::metadata(&partial).unwrap().len();
        assert!(kept >= 100 << 20, "what has arrived is kept: {kept}");
        println!("{kept} bytes after {:?}, and now the rest", started.elapsed());

        let second = Download::start(&LARGE_TURBO, dir.path(), || {});
        let result = loop {
            if let Some(result) = second.finished() {
                break result;
            }
            assert!(started.elapsed() < Duration::from_secs(3600), "{} bytes in an hour", second.received());
            std::thread::sleep(Duration::from_millis(200));
        };
        result.unwrap();
        let model = dir.path().join(LARGE_TURBO.file);
        assert_eq!(std::fs::metadata(&model).unwrap().len(), LARGE_TURBO.bytes);
        assert!(!partial.exists());
        println!("the whole model after {:?}", started.elapsed());
    }
}
