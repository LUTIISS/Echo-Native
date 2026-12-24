//! One program that stands in for every program Echo starts. Its own file name says which one it is.

use std::io::{BufRead as _, Write as _};
use std::path::PathBuf;

mod agy;
mod claude;
mod codex;
mod echo;
mod ffmpeg;
mod whisper_cli;
mod whisper_live;

fn main() {
    let arguments: Vec<String> =
        std::env::args_os().skip(1).map(|argument| argument.to_string_lossy().into_owned()).collect();
    let name =
        std::env::current_exe().ok().and_then(|program| Some(program.file_stem()?.to_string_lossy().into_owned()));
    let code = match name.as_deref().unwrap_or_default() {
        "agy" => agy::run(&arguments),
        "claude" => claude::run(&arguments),
        "codex" => codex::run(&arguments),
        "echo" => echo::run(&arguments),
        "ffmpeg" => ffmpeg::run(&arguments),
        "whisper-cli" => whisper_cli::run(&arguments),
        "whisper-live" => whisper_live::run(&arguments),
        other => {
            eprintln!("stand-in: nobody has taught me to be {other}");
            64
        }
    };
    std::process::exit(code);
}

/// The folder this program is in. Tests put files there to steer it, and read what it has written down.
fn home() -> PathBuf {
    let program = std::env::current_exe().expect("a program knows where it is");
    program.parent().expect("a program is in a folder").to_owned()
}

/// Whether the test has put a file with this name next to the program.
fn has(file: &str) -> bool {
    home().join(file).exists()
}

/// What the test has written into a file next to the program.
fn read(file: &str) -> Option<String> {
    std::fs::read_to_string(home().join(file)).ok()
}

/// Adds a line to a file next to the program, for the test to read.
fn note(file: &str, line: &str) {
    let file = std::fs::File::options().create(true).append(true).open(home().join(file));
    writeln!(file.expect("the folder of the stand-in can be written"), "{line}").expect("the note can be written");
}

/// Says a line and makes sure that it leaves at once, also into a pipe.
fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    // The reader may be gone already. A real program ends quietly then.
    if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
        std::process::exit(0);
    }
}

/// What arrives on the standard input, line by line, until the other side closes it.
fn lines() -> impl Iterator<Item = String> {
    std::io::stdin().lock().lines().map_while(Result::ok)
}

/// The argument that follows `flag`, as in `-of output`.
fn after<'a>(arguments: &'a [String], flag: &str) -> Option<&'a str> {
    let at = arguments.iter().position(|argument| argument == flag)?;
    arguments.get(at + 1).map(String::as_str)
}

/// A text as it stands inside a JSON string.
fn json(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for letter in text.chars() {
        match letter {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            letter => escaped.push(letter),
        }
    }
    escaped
}

/// The number that follows `key` in a line of JSON, such as the `7` in `"id":7`.
fn number(line: &str, key: &str) -> Option<u64> {
    let rest = line.split_once(key)?.1.trim_start();
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}
