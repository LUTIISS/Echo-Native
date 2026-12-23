//! Runs the official programs of the subscriptions and talks to them line by line.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write as _};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use echo_core::settings::{data_dir, home_dir};
use echo_core::tools::command;
use echo_core::transcribe::{Cancel, Cancelled};
use serde_json::Value;

use crate::Problem;

/// A model that says nothing for this long is not coming back.
pub(crate) const SILENCE: Duration = Duration::from_secs(180);

/// Lines that arrive on another thread, so that waiting for them can be given up at any moment.
pub(crate) struct Lines(Receiver<String>);

impl Lines {
    pub fn read(source: impl BufRead + Send + 'static) -> Self {
        let (sender, lines) = mpsc::channel();
        std::thread::spawn(move || read_lines(source, |line| sender.send(line).is_ok()));
        Self(lines)
    }

    /// The next line. `None` at the end.
    pub fn next(&self, cancel: &Cancel, limit: Duration) -> Result<Option<String>> {
        const LOOK_UP: Duration = Duration::from_millis(30);
        let start = Instant::now();
        loop {
            if cancel.is_cancelled() {
                return Err(Cancelled.into());
            }
            match self.0.recv_timeout(LOOK_UP) {
                Ok(line) => return Ok(Some(line)),
                Err(RecvTimeoutError::Disconnected) => return Ok(None),
                Err(RecvTimeoutError::Timeout) if start.elapsed() > limit => bail!("no answer for {limit:?}"),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

fn read_lines(mut source: impl BufRead, mut take: impl FnMut(String) -> bool) {
    let mut line = Vec::new();
    while source.read_until(b'\n', &mut line).is_ok_and(|count| count > 0) {
        if !take(String::from_utf8_lossy(&line).trim_end().to_owned()) {
            return;
        }
        line.clear();
    }
}

/// Tests put stand-ins in the place of the real programs.
#[doc(hidden)]
pub static STAND_INS: OnceLock<PathBuf> = OnceLock::new();

/// Finds a program the way a terminal would.
pub(crate) fn find(name: &str) -> Option<PathBuf> {
    let files: &[String] =
        if cfg!(windows) { &[format!("{name}.exe"), format!("{name}.cmd")] } else { &[name.to_owned()] };
    let dirs = match STAND_INS.get() {
        Some(dir) => vec![dir.clone()],
        None => std::env::split_paths(&*SEARCH_PATH).collect(),
    };
    dirs.iter().flat_map(|dir| files.iter().map(move |file| dir.join(file))).find(|path| path.is_file())
}

/// An app opened from the Finder gets a bare PATH, so the user's shell is asked for the real one. That can take a
/// second, and it happens once.
static SEARCH_PATH: LazyLock<OsString> = LazyLock::new(|| {
    let home = home_dir();
    let mut dirs: Vec<PathBuf> = shell_path().map(|path| std::env::split_paths(&path).collect()).unwrap_or_default();
    dirs.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()));
    dirs.extend(
        [".local/bin", ".npm-global/bin", ".bun/bin", ".volta/bin", "AppData/Roaming/npm"].map(|dir| home.join(dir)),
    );
    dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    let mut unique: Vec<PathBuf> = Vec::new();
    for dir in dirs {
        if !unique.contains(&dir) {
            unique.push(dir);
        }
    }
    std::env::join_paths(unique).unwrap_or_default()
});

#[cfg(unix)]
fn shell_path() -> Option<OsString> {
    const MARK: &str = "echo-path:";
    let shell = std::env::var_os("SHELL")?;
    let mut run = command(shell.as_ref());
    run.args(["-ilc", &format!("printf '\\n{MARK}%s\\n' \"$PATH\"")]);
    let program = Program::start(run).ok()?;
    // Someone's start-up script may wait for an answer that never comes.
    let limit = Instant::now() + Duration::from_secs(5);
    while let Some(line) = program.line(&Cancel::default(), limit.saturating_duration_since(Instant::now())).ok()? {
        if let Some(path) = line.strip_prefix(MARK) {
            return Some(path.into());
        }
    }
    None
}

#[cfg(not(unix))]
fn shell_path() -> Option<OsString> {
    None
}

/// A command for the program of a subscription, in an empty folder of our own so that it picks up nobody's project.
pub(crate) fn prepare(name: &str) -> Result<Command> {
    let program = find(name).ok_or(Problem::NotInstalled)?;
    let dir = data_dir().join("ai");
    std::fs::create_dir_all(&dir)?;
    let mut run = command(&program);
    run.current_dir(dir).env("PATH", &*SEARCH_PATH);
    // With a key in the environment the program would bill that instead of using the subscription.
    for key in ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "OPENAI_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY"] {
        run.env_remove(key);
    }
    Ok(run)
}

/// A running program that reads and writes one line at a time. Dropping it ends it.
pub(crate) struct Program {
    child: Child,
    input: Option<ChildStdin>,
    lines: Lines,
    /// The last lines of the error output, to explain a sudden end.
    errors: Arc<Mutex<VecDeque<String>>>,
}

impl Program {
    pub fn start(mut run: Command) -> Result<Self> {
        let mut child = run.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let output = child.stdout.take().context("no output")?;
        let errors = Arc::new(Mutex::new(VecDeque::new()));
        if let Some(output) = child.stderr.take() {
            let errors = errors.clone();
            std::thread::spawn(move || {
                read_lines(BufReader::new(output), |line| {
                    let mut errors = errors.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    errors.push_back(line);
                    if errors.len() > 8 {
                        errors.pop_front();
                    }
                    true
                })
            });
        }
        Ok(Self { input: child.stdin.take(), child, lines: Lines::read(BufReader::new(output)), errors })
    }

    pub fn send(&mut self, message: &Value) -> Result<()> {
        let Some(input) = &mut self.input else { bail!(Problem::Ended) };
        // In one piece, so that a line is never cut by a crash.
        let sent = input.write_all(format!("{message}\n").as_bytes()).and_then(|()| input.flush());
        sent.map_err(|error| {
            log::warn!("the program does not listen: {error}");
            self.why_it_ended().into()
        })
    }

    /// The next line. `None` when the program has ended.
    pub fn line(&self, cancel: &Cancel, limit: Duration) -> Result<Option<String>> {
        self.lines.next(cancel, limit)
    }

    /// The next message. Lines that are not JSON are notes for people and are skipped.
    pub fn message(&self, cancel: &Cancel) -> Result<Value> {
        while let Some(line) = self.line(cancel, SILENCE)? {
            match serde_json::from_str(&line) {
                Ok(message) => return Ok(message),
                Err(_) if line.trim().is_empty() => {}
                Err(_) => log::debug!("not a message: {line}"),
            }
        }
        bail!(self.why_it_ended())
    }

    fn why_it_ended(&self) -> Problem {
        // The error output may arrive a moment later than the end of the other one.
        std::thread::sleep(Duration::from_millis(50));
        let errors = self.errors.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let said: Vec<&str> = errors.iter().map(String::as_str).filter(|line| !line.trim().is_empty()).collect();
        if said.is_empty() { Problem::Ended } else { Problem::Said(said.join("\n")) }
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        // Most programs end by themselves once nobody talks to them. The rest are told to.
        self.input = None;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
