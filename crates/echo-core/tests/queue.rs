//! What becomes of a recorded call when something goes wrong on the way into the library. Stand-ins take the place of
//! ffmpeg and Whisper.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use echo_core::library::new_recording_dir;
use echo_core::queue::{Event, Job, Queue, Source};
use echo_core::tools::Tools;
use echo_core::transcribe::{Cancel, Options};
use echo_core::{Library, Recording, Segment, Speaker};

/// Makes the file it is asked for, full of noise. It cannot pack a track while there is a file `full-disk`.
const FFMPEG: &str = r#"#!/bin/sh
for file; do :; done
case "$file" in *.part.m4a) [ -e "${0%/*}/full-disk" ] && { echo "No space left on device" >&2; exit 1; } ;; esac
head -c 96044 /dev/zero | tr '\0' ' ' > "$file"
"#;

/// Remembers how often it was needed.
const WHISPER: &str = r#"#!/bin/sh
echo again >> "${0%/*}/whisper-runs"
while [ "$1" != -of ]; do shift; done
echo '{"transcription": [{"offsets": {"from": 0, "to": 1000}, "text": " Точный текст"}]}' > "$2.json"
"#;

struct Desk {
    dir: tempfile::TempDir,
    library: Library,
    tools: Tools,
}

impl Desk {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, content: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, content).unwrap();
            std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
            Some(path)
        };
        let tools = Tools {
            ffmpeg: file("ffmpeg", FFMPEG),
            whisper: file("whisper-cli", WHISPER),
            model: file("model", ""),
            ..Tools::default()
        };
        let library = Library::open(dir.path().join("library")).unwrap();
        Self { dir, library, tools }
    }

    fn file(&self, name: &str) -> std::path::PathBuf {
        self.dir.path().join(name)
    }

    /// A call that has just ended, with the text that was written down on the way.
    fn call(&self) -> Recording {
        let words = Segment {
            id: "live".into(),
            start_time: 0.0,
            end_time: 1.0,
            text: "Примерный текст".into(),
            speaker: Some(Speaker::Others),
        };
        let dir = new_recording_dir(&self.library, "Созвон").unwrap();
        let call = Recording { segments: vec![words], duration: Some(3.0), ..Recording::new(dir, "Созвон") };
        std::fs::write(call.dir.join("system.wav"), "sound").unwrap();
        call.save_note().unwrap();
        call
    }

    /// Works on a call until the end, and returns how it went.
    fn finish(&self, call: Recording, cancel: Cancel) -> Event {
        let queue = Queue::new(|| {});
        queue.add(Job {
            id: "job".into(),
            source: Source::Call(call),
            options: Options::default(),
            tools: self.tools.clone(),
            library: self.library.clone(),
            cancel,
        });
        loop {
            let (_, event) = queue.events.recv_timeout(Duration::from_secs(20)).unwrap();
            if matches!(event, Event::Done(_) | Event::Failed(_) | Event::Cancelled) {
                return event;
            }
        }
    }

    fn whisper_runs(&self) -> usize {
        std::fs::read_to_string(self.file("whisper-runs")).unwrap_or_default().lines().count()
    }
}

fn has(dir: &Path, names: &[&str]) -> bool {
    names.iter().all(|name| dir.join(name).exists())
}

#[test]
fn a_full_disk_does_not_cost_the_text_and_the_rest_is_done_later() {
    let desk = Desk::new();
    let call = desk.call();
    let dir = call.dir.clone();
    std::fs::write(desk.file("full-disk"), "").unwrap();
    let Event::Done(entry) = desk.finish(call, Cancel::default()) else { panic!("the text is there") };
    assert_eq!(desk.library.entry(&entry.id).unwrap().segments[0].text, "Точный текст");
    assert!(has(&dir, &["system.wav", "recording.json"]), "the only copy of the sound stays");

    // The next start finds the call. The user has renamed it, and there is space again.
    std::fs::remove_file(desk.file("full-disk")).unwrap();
    desk.library.rename(&entry.id, "Решили всё.m4a").unwrap();
    let mut found = Recording::unfinished(&desk.library);
    assert_eq!(found.len(), 1);
    assert!(matches!(desk.finish(found.remove(0), Cancel::default()), Event::Done(_)));
    let entries = desk.library.entries();
    assert_eq!((entries.len(), entries[0].file_name.as_str()), (1, "Решили всё.m4a"));
    assert_eq!(desk.whisper_runs(), 1, "the exact text was there already");
    assert!(has(&dir, &["system.m4a", "Созвон.m4a"]) && !has(&dir, &["system.wav"]) && !has(&dir, &["recording.json"]));
    assert!(Recording::unfinished(&desk.library).is_empty());
}

#[test]
fn a_call_that_was_cancelled_while_waiting_is_not_lost() {
    let desk = Desk::new();
    let cancel = Cancel::default();
    cancel.cancel();
    assert!(matches!(desk.finish(desk.call(), cancel), Event::Cancelled));
    let entries = desk.library.entries();
    assert_eq!((entries.len(), entries[0].segments[0].text.as_str()), (1, "Примерный текст"));
    assert_eq!((entries[0].audio_duration, desk.whisper_runs()), (Some(3.0), 0));
    assert!(desk.library.media_path(&entries[0]).is_some());
    assert!(Recording::unfinished(&desk.library).is_empty());
}
