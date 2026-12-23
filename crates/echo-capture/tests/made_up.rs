//! A call without devices. `Recorder::start_made_up` speaks for both sides, and everything that an app sees of a
//! recorder is the same as with real sound: the files, the listener and the numbers. No device is opened and no
//! permission is asked for, so these tests run anywhere, also on a build machine without a sound card.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use echo_capture::{CallSource, Config, Heard, Listener, Microphone, Recorder, Side};

fn read(path: &Path) -> (hound::WavSpec, Vec<i16>) {
    let mut reader = hound::WavReader::open(path).unwrap();
    (reader.spec(), reader.samples::<i16>().map(Result::unwrap).collect())
}

/// Waits for something that the recorder's threads will do, but not forever.
fn wait_until(what: &str, happened: impl Fn() -> bool) {
    let start = Instant::now();
    while !happened() {
        assert!(start.elapsed() < Duration::from_secs(30), "{what} did not happen");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Stretches of sound and of silence, in tenths of a second: `(true, 14)` is a phrase of 1.4 seconds.
fn turns((spec, samples): &(hound::WavSpec, Vec<i16>)) -> Vec<(bool, usize)> {
    let mut turns: Vec<(bool, usize)> = Vec::new();
    for tenth in samples.chunks_exact(spec.sample_rate as usize / 10) {
        let is_loud = tenth.iter().any(|sample| sample.unsigned_abs() > 10_000);
        match turns.last_mut() {
            Some((loud, length)) if *loud == is_loud => *length += 1,
            _ => turns.push((is_loud, 1)),
        }
    }
    turns
}

fn seconds((spec, samples): &(hound::WavSpec, Vec<i16>)) -> f64 {
    samples.len() as f64 / f64::from(spec.sample_rate)
}

#[test]
fn a_made_up_call_has_both_sides_in_two_files_and_for_whoever_listens() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Созвон 23 декабря");
    std::fs::create_dir(&folder).unwrap();
    // For each side: where every piece begins, how long it is, and at which rate.
    type Pieces = Arc<Mutex<[Vec<(f64, usize, u32)>; 2]>>;
    let pieces = Pieces::default();
    let listener: Listener = Arc::new({
        let pieces = pieces.clone();
        move |heard: Heard| {
            let side = usize::from(heard.side == Side::Call);
            pieces.lock().unwrap()[side].push((heard.start, heard.samples.len(), heard.rate));
        }
    });
    let config = Config {
        dir: folder.clone(),
        call: Some(CallSource::System),
        microphone: Microphone::Default,
        listener: Some(listener),
    };
    let recorder = Recorder::start_made_up(config).unwrap();
    // The others begin at once, and I answer a good second later.
    wait_until("the others", || recorder.call().unwrap().heard);
    assert!(!recorder.microphone().unwrap().heard || recorder.elapsed() > Duration::from_secs(1));
    wait_until("my answer", || recorder.microphone().unwrap().heard);
    assert!(recorder.elapsed() > Duration::from_secs(1));
    wait_until("a phrase and a pause from both", || recorder.elapsed() > Duration::from_millis(3300));
    let (call, microphone) = (recorder.call().unwrap(), recorder.microphone().unwrap());
    assert!(!call.lost && !microphone.lost && call.received > 140_000 && microphone.received > 130_000);
    assert!((0.0..=1.0).contains(&call.level) && (0.0..=1.0).contains(&microphone.level));
    let duration = recorder.stop().unwrap().duration.as_secs_f64();
    assert!(duration > 3.3);

    let (system, mic) = (read(&folder.join("system.wav")), read(&folder.join("mic.wav")));
    for (track, rate) in [(&system, 48_000), (&mic, 44_100)] {
        assert_eq!((track.0.sample_rate, track.0.channels, track.0.bits_per_sample), (rate, 1, 16));
        assert!((seconds(track) - duration).abs() < 0.13, "{} s of {duration} s", seconds(track));
    }
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2, "two files and nothing else");
    // A phrase of a second and a half and a second of silence, a little less of the first if starting took long.
    let (theirs, mine) = (turns(&system), turns(&mic));
    assert!(matches!(theirs[..2], [(true, 9..=16), (false, 9..=11)]), "{theirs:?}");
    assert!(matches!(mine[..2], [(false, 7..=13), (true, 14..=16)]), "{mine:?}");

    let pieces = pieces.lock().unwrap();
    for (side, track, rate) in [(1, &system, 48_000), (0, &mic, 44_100)] {
        let pieces = &pieces[side];
        assert!(pieces.iter().all(|(_, length, heard_at)| *length > 0 && *heard_at == rate));
        let ends = pieces.iter().map(|(start, length, _)| start + *length as f64 / f64::from(rate));
        let in_order = pieces.iter().skip(1).zip(ends).all(|((next, ..), end)| *next > end - 0.001);
        assert!(in_order, "one piece after another, as in the file");
        let heard: usize = pieces.iter().map(|(_, length, _)| length).sum();
        assert!(heard <= track.1.len() && heard as f64 > track.1.len() as f64 * 0.9, "{heard} of {}", track.1.len());
        let (start, length, _) = pieces.last().unwrap();
        assert!(start + *length as f64 / f64::from(rate) <= seconds(track) + 0.001, "nothing after the end");
    }
}

#[test]
fn only_what_was_asked_for_is_recorded() {
    let record = |call: Option<CallSource>, microphone: Microphone| {
        let dir = tempfile::tempdir().unwrap();
        let config = Config { dir: dir.path().to_owned(), call, microphone, listener: None };
        let recorder = Recorder::start_made_up(config).unwrap();
        let sides = (recorder.call().is_some(), recorder.microphone().is_some());
        wait_until("sound", || recorder.call().or(recorder.microphone()).unwrap().received > 4000);
        recorder.stop().unwrap();
        let mut files: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .collect();
        files.sort();
        (sides, files)
    };
    // A voice memo, with the microphone of the system's choice or with one by name.
    assert_eq!(record(None, Microphone::Default), ((false, true), vec!["mic.wav".to_owned()]));
    assert_eq!(record(None, Microphone::Named("Гарнитура".into())), ((false, true), vec!["mic.wav".to_owned()]));
    // Only the others, from one app.
    let app = CallSource::App("/Applications/zoom.us.app".into());
    assert_eq!(record(Some(app), Microphone::Off), ((true, false), vec!["system.wav".to_owned()]));

    let dir = tempfile::tempdir().unwrap();
    let config = Config { dir: dir.path().to_owned(), call: None, microphone: Microphone::Off, listener: None };
    assert_eq!(Recorder::start_made_up(config).err().unwrap().to_string(), "there is nothing to record");
}

/// Closing the window in the middle of a call must not cost the call.
#[test]
fn a_recorder_that_is_dropped_without_a_stop_leaves_two_whole_files() {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        dir: dir.path().to_owned(),
        call: Some(CallSource::System),
        microphone: Microphone::Default,
        listener: None,
    };
    let recorder = Recorder::start_made_up(config).unwrap();
    wait_until("sound", || {
        recorder.call().unwrap().received > 24_000 && recorder.microphone().unwrap().received > 22_050
    });
    drop(recorder);
    // A file is finished when its beginning says how long it is, to the last sample.
    let files = [dir.path().join("system.wav"), dir.path().join("mic.wav")];
    let is_whole = |path: &Path| {
        let length = std::fs::metadata(path).map_or(0, |file| file.len());
        hound::WavReader::open(path).is_ok_and(|wav| wav.len() > 0 && u64::from(wav.len()) * 2 + 44 == length)
    };
    wait_until("the end of both files", || files.iter().all(|file| is_whole(file)));
    let lengths = files.each_ref().map(|file| seconds(&read(file)));
    assert!(lengths[0] > 0.5 && (lengths[0] - lengths[1]).abs() < 0.3, "{lengths:?}");
}

/// Echo asks for this list whenever the user looks at the recording screen, on computers of every kind.
#[test]
fn listing_what_could_be_recorded_touches_nothing_and_never_fails_badly() {
    let microphones = echo_capture::microphones();
    assert!(microphones.windows(2).all(|pair| pair[0] != pair[1]), "{microphones:?}");
    assert!(microphones.iter().all(|name| !name.is_empty()), "{microphones:?}");
    match echo_capture::apps() {
        // A computer without a sound card has no apps that play, and says so in its own words.
        Err(error) => println!("no list of apps here: {error:#}"),
        Ok(apps) => {
            let playing: Vec<bool> = apps.iter().map(|app| app.is_playing).collect();
            assert!(playing.is_sorted_by(|first, second| first >= second), "those that play come first: {apps:?}");
            for (index, app) in apps.iter().enumerate() {
                assert!(!app.id.is_empty() && !app.name.is_empty(), "{app:?}");
                assert!(apps[..index].iter().all(|other| other.id != app.id), "listed twice: {app:?}");
            }
        }
    }
}

/// On a Mac this would ask the system for the sound of other apps, and the system would ask the user. On Windows a
/// look at the list of processes is enough to know.
#[cfg(windows)]
#[test]
fn an_app_that_is_not_running_cannot_be_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        dir: dir.path().to_owned(),
        call: Some(CallSource::App("no-such-program-as-this.exe".into())),
        microphone: Microphone::Off,
        listener: None,
    };
    let error = Recorder::start(config).err().expect("nothing to record from");
    let error = format!("{error:#}");
    assert!(
        error.contains("cannot record the sound of the call") && error.contains("the app is not running"),
        "{error}"
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "no empty file is left behind");
}
