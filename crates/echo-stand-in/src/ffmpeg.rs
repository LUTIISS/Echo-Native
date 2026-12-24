//! ffmpeg as Echo uses it: every file behind `-i` is read, and the last argument is the file to make.
//!
//! Every run is written down in `ffmpeg-runs`, one line with the arguments between tabs. A file to read that is
//! missing, empty, or a WAV without the beginning of one ends the run the way the real program ends it. Otherwise the
//! file is made: three loud seconds in the format Whisper wants when its name ends in `.wav`, a few letters for any
//! other name. Files next to the program change that:
//!
//! - `full-disk`: a track cannot be packed (`mic.part.m4a`, `system.part.m4a`), "No space left on device".
//! - `no-space`: nothing can be written at all, with the same words.
//! - `no-picture`: a picture (`*.jpg`) cannot be made.
//! - `quiet`: the WAV holds silence.
//! - `ffmpeg-waits`: the program goes on working for as long as this file is there.
//!
//! Asked to write to its standard output (`pipe:1`), as for the picture of a video, it writes nothing and ends well.

use std::io::Read as _;
use std::time::Duration;

use crate::{has, note};

pub fn run(arguments: &[String]) -> i32 {
    note("ffmpeg-runs", &arguments.join("\t"));
    while has("ffmpeg-waits") {
        std::thread::sleep(Duration::from_millis(10));
    }
    let Some(output) = arguments.last() else {
        eprintln!("At least one output file must be specified");
        return 1;
    };
    let inputs = arguments.windows(2).filter(|pair| pair[0] == "-i").map(|pair| pair[1].as_str());
    for input in inputs {
        if let Some(problem) = problem_with(input) {
            eprintln!("{input}: {problem}");
            return 1;
        }
    }
    let is_track = ["mic.part.m4a", "system.part.m4a"].iter().any(|track| output.ends_with(track));
    let no_room = has("no-space") || (has("full-disk") && is_track);
    if no_room || (has("no-picture") && output.ends_with(".jpg")) {
        eprintln!("{output}: No space left on device");
        return 1;
    }
    // Echo reads the picture of a video and the sound of its player straight from the program. This one has neither
    // to show, and above all it must not make a file with such a name wherever it was started.
    if output == "-" || output.starts_with("pipe:") {
        return 0;
    }
    let content = if output.ends_with(".wav") { wav(if has("quiet") { 0 } else { 0x2020 }) } else { b"sound".to_vec() };
    match std::fs::write(output, content) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("{output}: {error}");
            1
        }
    }
}

/// What the real program says about a file it cannot read. Only the beginning is looked at: a recording may be
/// larger than the memory.
fn problem_with(input: &str) -> Option<&'static str> {
    let Ok(mut file) = std::fs::File::open(input) else { return Some("No such file or directory") };
    let mut start = [0u8; 4];
    let count = file.read(&mut start).unwrap_or(0);
    let is_wav = input.to_lowercase().ends_with(".wav");
    (count == 0 || (is_wav && &start[..count] != b"RIFF")).then_some("Invalid data found when processing input")
}

/// Three seconds for Whisper: 16 kHz, one channel, 16 bits. Like the real program, this one signs its files, so the
/// sound begins at byte 78 and not at byte 44.
fn wav(sample: i16) -> Vec<u8> {
    const RATE: u32 = 16_000;
    const SIGNATURE: &[u8] = b"INFOISFT\x0d\0\0\0Lavf60.3.100\0\0";
    let sound = 3 * RATE * 2;
    let mut file = Vec::new();
    file.extend(b"RIFF");
    file.extend((70 + sound).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16u32.to_le_bytes());
    // Plain numbers, one channel.
    file.extend([1, 0, 1, 0]);
    file.extend(RATE.to_le_bytes());
    file.extend((RATE * 2).to_le_bytes());
    // Two bytes for each moment, sixteen bits for each number.
    file.extend([2, 0, 16, 0]);
    file.extend(b"LIST");
    file.extend((SIGNATURE.len() as u32).to_le_bytes());
    file.extend(SIGNATURE);
    file.extend(b"data");
    file.extend(sound.to_le_bytes());
    file.extend(std::iter::repeat_n(sample.to_le_bytes(), (sound / 2) as usize).flatten());
    file
}
