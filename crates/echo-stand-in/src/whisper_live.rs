//! whisper-live as Echo uses it: `whisper-live speech` and `whisper-live text [cpu]`, each with one model in memory and
//! with commands on its standard input. What the real one understands is written down at the top of
//! `helpers/whisper-live/main.cpp`, and this one is just as strict about it: the first line is the path of the model
//! and gets the answer `ready`, then come lines with raw samples behind them (32-bit floats, 16 kHz, one channel).
//!
//! The model has to be a file that exists, whatever is in it. Without it the stand-in ends like the real program
//! with a model that it cannot load.
//!
//! `speech` hears speech wherever there is sound: 512 samples that reach half of the full loudness are speech for
//! sure, and silence is none.
//!
//! `text` gives every phrase the next line of the file `whisper-live-says`. When that file is missing or used up,
//! the text is the length of the sound, such as `1.5 seconds`. A draft, which is a request with a window, never takes
//! a line: it always gets the length. Silence has no words and takes no line either. The language is the one that
//! was asked for, and `ru` when the model was to find it out itself.
//!
//! Files next to the program:
//!
//! - `whisper-live-says`, from the test: what is said, one phrase per line. A line may begin with a language and a
//!   tab, such as `en<tab>Hello there`. An empty line is a phrase with nothing in it.
//! - `whisper-live-speech-fails` and `whisper-live-text-fails`, from the test: how that mode goes wrong.
//!   `leaves` ends at once and says nothing. `mute` takes the model and never says `ready`. `rubbish` answers every
//!   request with something that is no answer. `stops after 3` answers three requests and ends when the fourth
//!   arrives. For `text` these are phrases: drafts and names are neither counted nor refused, and `stops after 0`
//!   ends at the silence that Echo sends to wake the model. `no gpu`, for `text` only, ends at once unless the
//!   program was started with `cpu`.
//! - `whisper-live-takes`, from the test: how many milliseconds every text takes.
//! - `whisper-live-heard`, for the test: a line for every start (`speech ready <model>`, `text gpu ready <model>` or
//!   `text cpu ready <model>`), for every request for text (`text <language> <window> <samples>`) and for every list
//!   of names (`prompt <names>`).

use std::io::{BufRead, Read, Write as _};
use std::path::Path;
use std::time::Duration;

use crate::{home, read, say};

/// Speech is judged in steps of this many samples.
const WINDOW: usize = 512;
const RATE: f64 = 16_000.0;
/// Nobody sends more than half a minute at once. Ten minutes are a sign of a broken command.
const MOST: usize = 16_000 * 600;

pub fn run(arguments: &[String]) -> i32 {
    let mode = match arguments.first().map(String::as_str) {
        Some(mode @ ("speech" | "text")) => mode,
        _ => return fail("usage: whisper-live speech|text [cpu]"),
    };
    let uses_gpu = mode == "text" && arguments.get(1).is_none_or(|second| second != "cpu");
    let fails = read(&format!("whisper-live-{mode}-fails")).unwrap_or_default();
    let fails = fails.trim();
    if fails == "leaves" || (fails == "no gpu" && uses_gpu) {
        return 1;
    }
    let mut input = std::io::stdin().lock();
    let Some(model) = line(&mut input) else { return fail("usage: whisper-live speech|text [cpu]") };
    if !Path::new(&model).is_file() {
        return fail(if mode == "speech" { "cannot load the speech model" } else { "cannot load the Whisper model" });
    }
    if fails == "mute" {
        // Like a model that never finishes loading. It still ends together with whoever started it.
        let _ = std::io::copy(&mut input, &mut std::io::sink());
        return 0;
    }
    let most = fails.strip_prefix("stops after ").and_then(|count| count.trim().parse::<usize>().ok());
    let is_rubbish = fails == "rubbish";
    let name = match (mode, uses_gpu) {
        ("speech", _) => "speech",
        (_, true) => "text gpu",
        (_, false) => "text cpu",
    };
    heard(&format!("{name} ready {model}"));
    say("ready");

    let takes = read("whisper-live-takes").and_then(|time| time.trim().parse().ok()).map(Duration::from_millis);
    let mut answered = 0;
    let mut said = 0;
    while let Some(command) = line(&mut input) {
        let words: Vec<&str> = command.split_whitespace().collect();
        let answer = match (mode, words.as_slice()) {
            ("text", ["prompt", bytes]) => {
                let Some(names) = bytes.parse().ok().and_then(|bytes| take(&mut input, bytes)) else {
                    return fail("not a command");
                };
                heard(&format!("prompt {}", String::from_utf8_lossy(&names)));
                continue;
            }
            ("speech", [track, count]) => {
                let (Ok(_), Some(samples)) = (track.parse::<i32>(), samples(&mut input, count)) else {
                    return fail("not a command");
                };
                if most.is_some_and(|most| answered >= most) {
                    return fail("the speech model failed");
                }
                answered += 1;
                let windows = samples.as_chunks::<WINDOW>().0;
                let odds: Vec<String> = windows.iter().map(|window| format!("{:.3}", odds(window))).collect();
                odds.join(" ")
            }
            ("text", [language, window, count]) if language.len() <= 15 => {
                let Ok(window) = window.parse::<i32>() else { return fail("not a command") };
                heard(&format!("text {language} {window} {count}"));
                let is_phrase = window == 0;
                // Before the samples are taken, so that whoever sends them finds nobody there.
                if is_phrase && most.is_some_and(|most| answered >= most) {
                    return fail("the Whisper model failed");
                }
                let Some(samples) = samples(&mut input, count) else { return fail("not a command") };
                let is_silence = samples.iter().all(|sample| sample.abs() < 0.0001);
                let length = format!("{:.1} seconds", samples.len() as f64 / RATE);
                let mut language = if *language == "auto" { "ru".to_owned() } else { (*language).to_owned() };
                let text = if is_silence {
                    String::new()
                } else if !is_phrase {
                    length
                } else {
                    answered += 1;
                    if let Some(takes) = takes {
                        std::thread::sleep(takes);
                    }
                    let lines = read("whisper-live-says").unwrap_or_default();
                    let next = lines.lines().nth(said).map(str::to_owned);
                    said += usize::from(next.is_some());
                    match next.as_deref().map(|line| line.split_once('\t')) {
                        Some(Some((spoken, text))) => {
                            language = spoken.to_owned();
                            text.to_owned()
                        }
                        Some(None) => next.unwrap_or_default(),
                        None => length,
                    }
                };
                format!("{language}\t{}", text.replace(['\n', '\r', '\t'], " "))
            }
            _ => return fail("not a command"),
        };
        say(if is_rubbish { "rubbish" } else { &answer });
    }
    0
}

/// What the real program says before it gives up.
fn fail(what: &str) -> i32 {
    eprintln!("{what}");
    1
}

/// The next line without its end, or nothing when the input has closed.
fn line(input: &mut impl BufRead) -> Option<String> {
    let mut line = Vec::new();
    input.read_until(b'\n', &mut line).ok()?;
    (line.pop() == Some(b'\n')).then(|| String::from_utf8_lossy(&line).into_owned())
}

fn take(input: &mut impl Read, bytes: usize) -> Option<Vec<u8>> {
    if bytes > MOST * size_of::<f32>() {
        return None;
    }
    let mut data = vec![0; bytes];
    input.read_exact(&mut data).ok()?;
    Some(data)
}

/// The samples behind a command that says how many there are.
fn samples(input: &mut impl Read, count: &str) -> Option<Vec<f32>> {
    let bytes = take(input, count.parse::<usize>().ok()?.checked_mul(size_of::<f32>())?)?;
    Some(bytes.as_chunks::<4>().0.iter().map(|bytes| f32::from_le_bytes(*bytes)).collect())
}

/// The probability of speech: as much as the loudest moment, and certain from half of the full loudness.
fn odds(window: &[f32]) -> f32 {
    (window.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs())) * 2.0).min(1.0)
}

/// Adds a line to `whisper-live-heard` in one piece, because both modes write there at the same time.
fn heard(line: &str) {
    let file = std::fs::File::options().create(true).append(true).open(home().join("whisper-live-heard"));
    let written = file.and_then(|mut file| file.write_all(format!("{line}\n").as_bytes()));
    written.expect("the folder of the stand-in can be written");
}
