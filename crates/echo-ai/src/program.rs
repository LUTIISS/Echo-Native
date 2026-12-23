//! Runs the official programs of the subscriptions and talks to them line by line.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write as _};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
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

/// A program that has not stopped an answer after this long is not going to.
pub(crate) const STOPPING: Duration = Duration::from_secs(5);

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

/// Writes lines to a program on a thread of its own. A program takes what it is sent only as fast as it reads, and
/// one that has stopped reading would hold up whoever writes to it for good, together with every later question.
fn write_lines(mut input: ChildStdin) -> Sender<String> {
    let (sender, lines) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in lines {
            // In one piece, so that a line is never cut by a crash.
            if let Err(error) = input.write_all(line.as_bytes()).and_then(|()| input.flush()) {
                log::warn!("the program does not listen: {error}");
                return;
            }
        }
    });
    sender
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
    // On Windows an installer leaves an `.exe`, and npm a `.cmd` that starts the real program.
    let endings: &[&str] = if cfg!(windows) { &[".exe", ".cmd"] } else { &[""] };
    match STAND_INS.get() {
        Some(dir) => find_in(std::slice::from_ref(dir), name, endings),
        None => find_in(&std::env::split_paths(&*SEARCH_PATH).collect::<Vec<_>>(), name, endings),
    }
}

/// The first of the folders that has the program, under the first of the endings that it has there.
fn find_in(dirs: &[PathBuf], name: &str, endings: &[&str]) -> Option<PathBuf> {
    let files = dirs.iter().flat_map(|dir| endings.iter().map(move |ending| dir.join(format!("{name}{ending}"))));
    files.into_iter().find(|path| path.is_file())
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
    // Someone's start-up script may wait for an answer that never comes.
    ask_shell(std::env::var_os("SHELL")?.as_ref(), Duration::from_secs(5))
}

/// The search path that a shell has after all its start-up scripts.
#[cfg(unix)]
fn ask_shell(shell: &std::path::Path, patience: Duration) -> Option<OsString> {
    const MARK: &str = "echo-path:";
    let mut run = command(shell);
    run.args(["-ilc", &format!("printf '\\n{MARK}%s\\n' \"$PATH\"")]);
    let program = Program::start(run).ok()?;
    let limit = Instant::now() + patience;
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
    /// What is sent to the program, on its way to the thread that writes it.
    input: Option<Sender<String>>,
    lines: Lines,
    /// The last lines of the error output, to explain a sudden end.
    errors: Arc<Mutex<VecDeque<String>>>,
    /// Closed by the other side once the error output has been read to its end.
    errors_read: Receiver<()>,
}

impl Program {
    pub fn start(mut run: Command) -> Result<Self> {
        let mut child = run.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let output = child.stdout.take().context("no output")?;
        let errors = Arc::new(Mutex::new(VecDeque::new()));
        let (reading, errors_read) = mpsc::channel();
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
                });
                drop(reading);
            });
        }
        let lines = Lines::read(BufReader::new(output));
        let input = child.stdin.take().map(write_lines);
        Ok(Self { input, child, lines, errors, errors_read })
    }

    /// Never waits for the program: one that has stopped listening is noticed by its silence, like any other.
    pub fn send(&mut self, message: &Value) -> Result<()> {
        let Some(input) = &self.input else { bail!(Problem::Ended) };
        input.send(format!("{message}\n")).map_err(|_| self.why_it_ended().into())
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
        // The error output may arrive a moment later than the end of the other one. A program that has ended closes
        // it, and one that has only fallen silent gets a second.
        let _ = self.errors_read.recv_timeout(Duration::from_secs(1));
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

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read};
    use std::net::{TcpListener, TcpStream};

    use super::*;

    fn lines_of(source: impl BufRead) -> Vec<String> {
        let mut lines = Vec::new();
        read_lines(source, |line| {
            lines.push(line);
            true
        });
        lines
    }

    /// Hands out one byte at a time, the way a slow pipe may.
    struct Dripping(Cursor<Vec<u8>>);

    impl Read for Dripping {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let end = buffer.len().min(1);
            self.0.read(&mut buffer[..end])
        }
    }

    #[test]
    fn lines_arrive_whole_however_they_end_and_however_they_are_cut() {
        let printed = b"one\r\ntwo\n\n\xff\xfethree  \nlast".to_vec();
        assert_eq!(lines_of(Cursor::new(printed)), ["one", "two", "", "\u{fffd}\u{fffd}three", "last"]);
        let dripping = BufReader::with_capacity(1, Dripping(Cursor::new("Привет\r\nмир 日本\n".into())));
        assert_eq!(lines_of(dripping), ["Привет", "мир 日本"]);
    }

    #[test]
    fn reading_ends_when_nobody_listens_any_more() {
        let mut taken = 0;
        read_lines(Cursor::new(b"one\ntwo\nthree\n".to_vec()), |_| {
            taken += 1;
            taken < 2
        });
        assert_eq!(taken, 2);
    }

    #[test]
    fn waiting_for_a_line_can_be_given_up_and_the_end_is_not_an_error() {
        // A connection that stays open and silent stands for a program that says nothing.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let silent = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let _other_end = listener.accept().unwrap();
        let lines = Lines::read(BufReader::new(silent));
        let start = Instant::now();
        let error = lines.next(&Cancel::default(), Duration::from_millis(100)).unwrap_err();
        assert!(!error.is::<Cancelled>() && start.elapsed() < Duration::from_secs(10), "{error:#}");
        let cancel = Cancel::default();
        cancel.cancel();
        assert!(lines.next(&cancel, SILENCE).unwrap_err().is::<Cancelled>());

        let lines = Lines::read(Cursor::new(b"one\ntwo".to_vec()));
        let next = || lines.next(&Cancel::default(), SILENCE).unwrap();
        assert_eq!([next(), next(), next(), next()], [Some("one".into()), Some("two".into()), None, None]);
    }

    #[test]
    fn a_program_is_looked_for_in_the_order_of_the_folders() {
        let dir = tempfile::tempdir().unwrap();
        let (first, second) = (dir.path().join("first"), dir.path().join("второй каталог"));
        std::fs::create_dir(&first).unwrap();
        std::fs::create_dir(&second).unwrap();
        let dirs = [dir.path().join("missing"), first.clone(), second.clone()];
        let find = |name: &str| find_in(&dirs, name, &[""]);
        assert_eq!(find("tool"), None);
        std::fs::write(second.join("tool"), "").unwrap();
        assert_eq!(find("tool"), Some(second.join("tool")));
        // A folder with the name of the program is not the program.
        std::fs::create_dir(first.join("tool")).unwrap();
        assert_eq!(find("tool"), Some(second.join("tool")));
        std::fs::remove_dir(first.join("tool")).unwrap();
        std::fs::write(first.join("tool"), "").unwrap();
        assert_eq!(find("tool"), Some(first.join("tool")));
        assert_eq!(find("too"), None);
    }

    /// npm installs the programs as `.cmd` files, next to a script without an ending that is meant for other shells.
    /// An `.exe` in the same folder is the program itself, and the order of the folders counts for more than both.
    #[test]
    fn on_windows_a_program_is_an_exe_or_a_cmd_file() {
        let dir = tempfile::tempdir().unwrap();
        let (first, second) = (dir.path().join("first"), dir.path().join("second"));
        std::fs::create_dir(&first).unwrap();
        std::fs::create_dir(&second).unwrap();
        let dirs = [first.clone(), second.clone()];
        let find = || find_in(&dirs, "tool", &[".exe", ".cmd"]);
        std::fs::write(second.join("tool"), "").unwrap();
        assert_eq!(find(), None);
        std::fs::write(second.join("tool.cmd"), "").unwrap();
        assert_eq!(find(), Some(second.join("tool.cmd")));
        std::fs::write(second.join("tool.exe"), "").unwrap();
        assert_eq!(find(), Some(second.join("tool.exe")));
        std::fs::write(first.join("tool.cmd"), "").unwrap();
        assert_eq!(find(), Some(first.join("tool.cmd")));
    }

    /// Something that looks like Claude Code, so that nothing here finds the real one.
    fn use_stand_ins() {
        STAND_INS.get_or_init(|| {
            let dir = tempfile::tempdir().unwrap().keep();
            std::fs::write(dir.join(format!("claude{}", std::env::consts::EXE_SUFFIX)), "").unwrap();
            echo_core::settings::DATA_DIR.get_or_init(|| dir.join("data"));
            dir
        });
    }

    /// With a key in its environment the program of a subscription sends the bill to that key.
    #[test]
    fn a_program_of_a_subscription_gets_no_keys_and_a_folder_of_our_own() {
        use_stand_ins();
        let run = prepare("claude").unwrap();
        let removed: Vec<String> = run
            .get_envs()
            .filter(|(_, value)| value.is_none())
            .map(|(name, _)| name.to_string_lossy().into_owned())
            .collect();
        for key in ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "OPENAI_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY"] {
            assert!(removed.iter().any(|name| name == key), "{key} stays in the environment");
        }
        assert_eq!(run.get_current_dir(), Some(data_dir().join("ai").as_path()));
        assert!(run.get_envs().any(|(name, value)| name == "PATH" && value.is_some()));
        assert_eq!(Problem::of(&prepare("codex").unwrap_err()), Problem::NotInstalled);
    }

    /// Only a Mac and Linux need this: there the terminal knows folders that an app opened from the Finder does not.
    #[cfg(unix)]
    #[test]
    fn the_shell_is_asked_where_the_programs_are_but_not_for_ever() {
        use std::path::Path;

        let path = ask_shell(Path::new("/bin/sh"), Duration::from_secs(30)).expect("a shell knows its search path");
        assert!(std::env::split_paths(&path).any(|dir| dir == Path::new("/usr/bin")), "{path:?}");
        // `grep -ilc <text>` waits for input that never comes, like a start-up script that asks the user something.
        let start = Instant::now();
        assert_eq!(ask_shell(Path::new("/usr/bin/grep"), Duration::from_millis(300)), None);
        assert!(start.elapsed() < Duration::from_secs(10));
        assert_eq!(ask_shell(Path::new("/no/such/shell"), Duration::from_secs(30)), None);
    }
}
