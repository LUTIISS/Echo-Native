//! Records what the computer really plays. Only for a build machine with a virtual sound card, where whatever is played
//! also comes out of the microphone: see `.github/workflows/sound.yml`. Never run this on somebody's own computer.
#![cfg(windows)]

use std::f64::consts::TAU;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use echo_capture::{CallSource, Config, Denied, Heard, Microphone, Recorder, Side};

const RATE: u32 = 48_000;
/// Two seconds of this tone, then one second of silence, over and over.
const TONE: f64 = 440.0;

/// A player in a process of its own. It must not be a child of this one, because a recording of the whole computer
/// leaves out Echo with everything that Echo has started. Dropping it ends the sound.
struct Player {
    process: String,
}

impl Player {
    fn start(dir: &Path) -> Self {
        let file = dir.join("tone.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: RATE,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut wav = hound::WavWriter::create(&file, spec).unwrap();
        for index in 0..3 * RATE {
            let time = f64::from(index) / f64::from(RATE);
            let level = if time < 2.0 { 0.5 } else { 0.0 };
            wav.write_sample((level * (time * TONE * TAU).sin() * f64::from(i16::MAX)) as i16).unwrap();
        }
        wav.finalize().unwrap();
        let play = format!(
            "powershell -NoProfile -Command \"(New-Object Media.SoundPlayer '{}').PlayLooping(); Start-Sleep 60\"",
            file.display()
        );
        let start = format!(
            "(Invoke-CimMethod Win32_Process -MethodName Create -Arguments @{{ CommandLine = '{}' }}).ProcessId",
            play.replace('\'', "''")
        );
        let started = Command::new("powershell").args(["-NoProfile", "-Command", &start]).output().unwrap();
        let player = Self { process: String::from_utf8_lossy(&started.stdout).trim().to_owned() };
        assert!(player.process.parse::<u32>().is_ok(), "{}", String::from_utf8_lossy(&started.stderr));
        let start = Instant::now();
        while !echo_capture::apps().unwrap().iter().any(|app| app.id == "powershell.exe" && app.is_playing) {
            assert!(start.elapsed() < Duration::from_secs(30), "nothing plays: {:?}", echo_capture::apps());
            std::thread::sleep(Duration::from_millis(200));
        }
        player
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = Command::new("taskkill").args(["/F", "/T", "/PID", &self.process]).output();
    }
}

/// How loud the tone is in every tenth of a second.
fn tone(file: &Path) -> Vec<f64> {
    let mut wav = hound::WavReader::open(file).unwrap();
    let spec = wav.spec();
    let samples: Vec<f64> = match spec.sample_format {
        hound::SampleFormat::Float => wav.samples::<f32>().map(|sample| f64::from(sample.unwrap())).collect(),
        hound::SampleFormat::Int => {
            let full = f64::from(1u32 << (spec.bits_per_sample - 1));
            wav.samples::<i32>().map(|sample| f64::from(sample.unwrap()) / full).collect()
        }
    };
    let window = spec.sample_rate as usize / 10 * spec.channels as usize;
    let step = TONE * TAU / f64::from(spec.sample_rate) / f64::from(spec.channels);
    let level = |window: &[f64]| {
        let part = |wave: fn(f64) -> f64| -> f64 {
            window.iter().enumerate().map(|(index, sample)| sample * wave(index as f64 * step)).sum()
        };
        part(f64::sin).hypot(part(f64::cos)) * 2.0 / window.len() as f64
    };
    samples.chunks_exact(window).map(level).collect()
}

fn record(source: CallSource) {
    let dir = tempfile::tempdir().unwrap();
    let _player = Player::start(dir.path());
    let heard: Arc<Mutex<[usize; 2]>> = Arc::default();
    let listener = {
        let heard = heard.clone();
        Arc::new(move |piece: Heard<'_>| {
            heard.lock().unwrap()[usize::from(piece.side == Side::Call)] += piece.samples.len();
        })
    };
    println!("microphones: {:?}", echo_capture::microphones());
    let recorder = Recorder::start(Config {
        dir: dir.path().to_owned(),
        call: Some(source),
        microphone: Microphone::Default,
        listener: Some(listener),
    })
    .unwrap();
    std::thread::sleep(Duration::from_secs(9));
    let (call, microphone) = (recorder.call().unwrap(), recorder.microphone().unwrap());
    let seconds = recorder.stop().unwrap().duration.as_secs_f64();
    println!("{seconds:.2} s, call {call:?}, microphone {microphone:?}, heard {:?}", heard.lock().unwrap());
    assert!(call.heard && microphone.heard);

    for file in ["system.wav", "mic.wav"] {
        let levels = tone(&dir.path().join(file));
        let line: String = levels.iter().map(|level| if *level > 0.1 { '#' } else { '.' }).collect();
        println!("{file:10} {line}");
        assert!((levels.len() as f64 / 10.0 - seconds).abs() < 0.3, "{file} is as long as the call");
        let share = line.matches('#').count() as f64 / line.len() as f64;
        assert!((0.55..0.8).contains(&share), "{file}: two seconds of three are loud, not {share:.2}");
        // The silence is where it belongs, and nothing is torn apart: four or fewer stretches of sound.
        assert!(line.split('.').filter(|part| !part.is_empty()).count() <= 4, "{file}");
    }
    assert!(heard.lock().unwrap().iter().all(|samples| *samples > 0), "the live text hears both sides");
}

/// Runs before the microphone is allowed.
#[test]
#[ignore = "only for a build machine"]
fn a_forbidden_microphone_is_told_apart() {
    let dir = tempfile::tempdir().unwrap();
    let config = Config { dir: dir.path().to_owned(), call: None, microphone: Microphone::Default, listener: None };
    let error = Recorder::start(config).err().expect("nobody has allowed it");
    println!("{error:#}");
    assert!(error.is::<Denied>());
}

#[test]
#[ignore = "records whatever this computer plays, only for a build machine"]
fn one_app_and_the_microphone() {
    record(CallSource::App("powershell.exe".into()));
}

#[test]
#[ignore = "records whatever this computer plays, only for a build machine"]
fn the_whole_system_and_the_microphone() {
    record(CallSource::System);
}
