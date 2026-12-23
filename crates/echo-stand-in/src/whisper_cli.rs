//! whisper-cli as Echo uses it: `-f` names the sound, and the result goes into the file that `-of` names, with
//! `.json` at its end.
//!
//! Every run is written down in `whisper-runs` when it begins, one line with the arguments between tabs, and in
//! `whisper-ends` when it has come to its end by itself. The program tells the language, half of its way and one phrase
//! the way the real one does, and hears "Точный текст" in the first second. Files next to the program change that:
//!
//! - `whisper-says`: what goes into the result instead, one line for each run. The last line serves every later run.
//! - `no-graphics`: without `-ng` it prints half a phrase, loses the graphics card and ends with the code 3.
//! - `whisper-fails`: a hundred numbered lines of errors, an empty one, and the code 7.
//! - `no-result`: it ends well and leaves no result.
//! - `whisper-waits`: the program goes on working for as long as this file is there.

use std::time::Duration;

use crate::{after, has, home, note, say};

const HEARD: &str = r#"{"result": {"language": "ru"}, "transcription": [{"offsets": {"from": 0, "to": 1000}, "text": " Точный текст"}]}"#;

pub fn run(arguments: &[String]) -> i32 {
    let earlier_runs = std::fs::read(home().join("whisper-runs")).map_or(0, |notes| lines(&notes).count());
    note("whisper-runs", &arguments.join("\t"));
    if has("no-graphics") && !arguments.iter().any(|argument| argument == "-ng") {
        say("[00:00:00.000 --> 00:00:01.000]  Половина");
        eprintln!("ggml_vulkan: device lost");
        return 3;
    }
    if has("whisper-fails") {
        for line in 1..=100 {
            eprintln!("{line}");
        }
        eprintln!();
        return 7;
    }
    if after(arguments, "-l") == Some("auto") {
        eprintln!("whisper_full_with_state: auto-detected language: ru (p = 0.99)");
    }
    eprintln!("whisper_print_progress_callback: progress =  50%");
    say("[00:00:00.000 --> 00:00:01.000]   Точный текст");
    while has("whisper-waits") {
        std::thread::sleep(Duration::from_millis(10));
    }
    note("whisper-ends", "");
    if has("no-result") {
        return 0;
    }
    let Some(result) = after(arguments, "-of") else {
        eprintln!("error: no output file");
        return 1;
    };
    // Bytes and not text: the real program may cut a letter in half.
    let said = std::fs::read(home().join("whisper-says")).unwrap_or_default();
    let said: Vec<&[u8]> = lines(&said).collect();
    let content = said.get(earlier_runs).or(said.last()).copied().unwrap_or(HEARD.as_bytes());
    match std::fs::write(format!("{result}.json"), content) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("{result}.json: {error}");
            1
        }
    }
}

/// The lines of a file that need not be text.
fn lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes
        .split(|byte| *byte == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line))
        .filter(|line| !line.is_empty())
}
