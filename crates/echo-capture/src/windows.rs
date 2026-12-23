//! The sound of other apps on Windows, through WASAPI process loopback (Windows 10 version 2004 and newer).
//!
//! Windows can record a process together with its children, or everything except one process. No permission is needed.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;

use anyhow::{Context as _, Result, anyhow, bail};
use wasapi::{AudioClient, DeviceEnumerator, Direction, SampleType, SessionState, StreamMode, WaveFormat};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};

use crate::track::Sink;
use crate::{App, CallSource, Opened, Stream};

struct Process {
    parent: u32,
    /// `chrome.exe`
    file: String,
}

fn processes() -> Result<HashMap<u32, Process>> {
    let mut list = HashMap::new();
    // SAFETY: the snapshot is closed below, and `entry` says how large it is, as the API requires.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?;
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more.is_ok() {
            let length = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
            let file = String::from_utf16_lossy(&entry.szExeFile[..length]);
            list.insert(entry.th32ProcessID, Process { parent: entry.th32ParentProcessID, file });
            more = Process32NextW(snapshot, &mut entry);
        }
        let _ = CloseHandle(snapshot);
    }
    Ok(list)
}

/// The topmost process of the same program. Browsers play sound from a child process, and only recording the whole
/// family survives a restart of that child.
fn root(pid: u32, processes: &HashMap<u32, Process>) -> u32 {
    let mut root = pid;
    let mut seen = HashSet::new();
    while let Some(process) = processes.get(&root)
        && seen.insert(root)
        // Windows does not tell upper from lower case in the names of files.
        && processes.get(&process.parent).is_some_and(|parent| parent.file.eq_ignore_ascii_case(&process.file))
    {
        root = process.parent;
    }
    root
}

/// Process IDs with a sound session, and whether each one is playing.
fn sessions() -> Result<Vec<(u32, bool)>> {
    let _ = wasapi::initialize_mta();
    let device = DeviceEnumerator::new()?.get_default_device(Direction::Render)?;
    let sessions = device.get_iaudiosessionmanager()?.get_audiosessionenumerator()?;
    let list = (0..sessions.get_count()?).filter_map(|index| {
        let session = sessions.get_session(index).ok()?;
        Some((session.get_process_id().ok()?, session.get_state().ok()? == SessionState::Active))
    });
    Ok(list.collect())
}

/// Apps that use sound right now: the ones that are playing first, then by name.
pub fn apps() -> Result<Vec<App>> {
    // COM must not be set up on the interface thread in this way, so the list is made on a short-lived one.
    std::thread::spawn(|| Ok(list(&processes()?, &sessions()?, std::process::id())))
        .join()
        .unwrap_or_else(|_| bail!("cannot list apps"))
}

/// One entry for every program, however many of its processes have asked for sound. `me` is left out.
fn list(processes: &HashMap<u32, Process>, sessions: &[(u32, bool)], me: u32) -> Vec<App> {
    let mut apps: Vec<App> = Vec::new();
    for (pid, is_playing) in sessions {
        // The system's own sounds belong to process 0.
        let Some(process) = processes.get(pid).filter(|_| *pid != 0 && *pid != me) else { continue };
        let id = process.file.to_lowercase();
        match apps.iter_mut().find(|app| app.id == id) {
            Some(app) => app.is_playing |= is_playing,
            None => {
                let name = process.file.trim_end_matches(".exe").trim_end_matches(".EXE").to_owned();
                apps.push(App { id, name, is_playing: *is_playing });
            }
        }
    }
    apps.sort_by_key(|app| (!app.is_playing, app.name.to_lowercase()));
    apps
}

/// The process to record for a program: the top of its family. Two families may have one name, such as two versions
/// of a browser, or the web views of two apps. Then it is the one that is playing, or at least has asked for sound,
/// and always the same one when nothing else tells them apart.
fn family(id: &str, processes: &HashMap<u32, Process>, sessions: &[(u32, bool)]) -> Option<u32> {
    let is_it = |pid: &u32| processes.get(pid).is_some_and(|process| process.file.eq_ignore_ascii_case(id));
    let with_sound = |playing: bool| {
        let wanted = sessions.iter().filter(|(pid, is_playing)| *is_playing == playing && is_it(pid));
        wanted.map(|(pid, _)| root(*pid, processes)).min()
    };
    let any = || processes.keys().filter(|pid| is_it(pid)).map(|pid| root(*pid, processes)).min();
    with_sound(true).or_else(|| with_sound(false)).or_else(any)
}

const RATE: u32 = 48_000;

struct Loopback {
    running: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

pub(crate) fn open(source: &CallSource, sink: Sink) -> Result<Opened> {
    let (pid, only_this) = match source {
        // Echo itself is left out, or playing an old call would end up in the new one. Windows leaves out everything
        // that Echo has started as well, so nothing that makes a sound may be started directly.
        CallSource::System => (std::process::id(), false),
        CallSource::App(id) => {
            let processes = processes()?;
            // Without an answer about who has asked for sound, the name alone decides. Asked on a thread of its
            // own, like the list of apps: whatever asking does to this thread must not reach the recording.
            let sessions = std::thread::spawn(sessions).join().ok().and_then(Result::ok).unwrap_or_default();
            let pid = family(id, &processes, &sessions).context("the app is not running")?;
            (pid, true)
        }
    };
    let running = Arc::new(AtomicBool::new(true));
    let (ready, is_ready) = mpsc::channel();
    let thread = std::thread::Builder::new().name("call sound".into()).spawn({
        let running = running.clone();
        move || {
            let failure = sink.failure();
            if let Err(error) = capture(pid, only_this, sink, &running, &ready) {
                log::warn!("the sound of the call stopped: {error:#}");
                // Before the start the error goes to the caller, later it asks for a new stream.
                let _ = ready.send(Err(error));
                failure.report();
            }
        }
    })?;
    let loopback = Loopback { running, thread: Some(thread) };
    is_ready.recv().map_err(|_| anyhow!("the recording thread ended"))??;
    Ok(Opened { stream: Box::new(loopback), rate: RATE })
}

fn capture(
    pid: u32,
    only_this: bool,
    mut sink: Sink,
    running: &AtomicBool,
    ready: &mpsc::Sender<Result<()>>,
) -> Result<()> {
    wasapi::initialize_mta().ok()?;
    let format = WaveFormat::new(32, 32, SampleType::Float, RATE as usize, 2, None);
    let mut client = AudioClient::new_application_loopback_client(pid, only_this)?;
    let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 200_000 };
    client.initialize_client(&format, Direction::Capture, mode, None)?;
    let event = client.set_get_eventhandle()?;
    let input = client.get_audiocaptureclient()?;
    client.start_stream()?;
    let _ = ready.send(Ok(()));

    let frame = format.get_blockalign() as usize;
    let mut bytes = Vec::new();
    while running.load(Ordering::Relaxed) {
        // A timeout is normal: nothing is playing.
        let _ = event.wait_for_event(100);
        while let Some(frames) = input.get_next_packet_size()?.filter(|frames| *frames > 0) {
            bytes.resize(frames as usize * frame, 0);
            let (read, _) = input.read_from_device(&mut bytes)?;
            let samples = bytes[..read as usize * frame].as_chunks::<4>().0;
            sink.push(samples.iter().map(|sample| f32::from_le_bytes(*sample)), 2);
        }
    }
    client.stop_stream()?;
    Ok(())
}

impl Stream for Loopback {
    /// Windows sends nothing while the app is quiet, and reports a broken stream by itself.
    fn expects_data(&self) -> bool {
        false
    }
}

impl Drop for Loopback {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_browser_is_recorded_with_its_whole_family() {
        let processes = HashMap::from([
            (4, process(0, "explorer.exe")),
            (10, process(4, "chrome.exe")),
            (11, process(10, "chrome.exe")),
            // Process IDs are reused, so a chain of parents may close into a ring.
            (20, process(21, "zoom.exe")),
            (21, process(20, "zoom.exe")),
        ]);
        assert_eq!(root(11, &processes), 10);
        assert_eq!(root(10, &processes), 10);
        assert!([20, 21].contains(&root(20, &processes)));
        // A process that has ended since the list was made is its own family.
        assert_eq!(root(99, &processes), 99);
    }

    fn process(parent: u32, file: &str) -> Process {
        Process { parent, file: file.into() }
    }

    #[test]
    fn of_two_programs_with_one_name_the_one_with_the_call_is_recorded() {
        let processes = HashMap::from([
            (4, process(0, "explorer.exe")),
            // A mail program and the app with the call show their pages with the same program.
            (90, process(4, "olk.exe")),
            (100, process(90, "msedgewebview2.exe")),
            (101, process(100, "msedgewebview2.exe")),
            (190, process(4, "ms-teams.exe")),
            (200, process(190, "msedgewebview2.exe")),
            (201, process(200, "msedgewebview2.exe")),
            // Windows does not care how a name is written.
            (202, process(201, "MSEdgeWebView2.exe")),
        ]);
        let record = |sessions: &[(u32, bool)]| family("msedgewebview2.exe", &processes, sessions);
        // The mail program has made a sound some time ago, and the call is playing now.
        assert_eq!(record(&[(101, false), (202, true)]), Some(200));
        assert_eq!(record(&[(101, true), (202, false)]), Some(100));
        // Nobody plays yet: the one that has asked for sound.
        assert_eq!(record(&[(201, false)]), Some(200));
        // Nobody has asked for sound, or nobody could tell: always the same one, not whichever comes first.
        for _ in 0..20 {
            assert_eq!(record(&[]), Some(100));
        }
        // Sessions of other programs and of processes that have ended say nothing about this one.
        assert_eq!(record(&[(190, true), (999, true)]), Some(100));
        assert_eq!(family("MSEDGEWEBVIEW2.EXE", &processes, &[(201, true)]), Some(200));
        assert_eq!(family("zoom.exe", &processes, &[(201, true)]), None, "an app that is not running");
    }

    #[test]
    fn programs_are_listed_once_without_echo_itself_and_those_that_play_come_first() {
        let processes = HashMap::from([
            (4, process(0, "explorer.exe")),
            (10, process(4, "chrome.exe")),
            (11, process(10, "chrome.exe")),
            (12, process(10, "chrome.exe")),
            (13, process(10, "chrome.exe")),
            (20, process(4, "Telegram.exe")),
            (30, process(4, "Echo.exe")),
            (40, process(4, "ZOOM.EXE")),
        ]);
        // Process 0 has the sounds of the system, and 999 has ended since it asked for sound.
        let sessions =
            [(0, true), (30, true), (11, false), (12, true), (13, false), (20, false), (40, true), (999, true)];
        let apps = list(&processes, &sessions, 30);
        let shown: Vec<(&str, &str, bool)> =
            apps.iter().map(|app| (app.name.as_str(), app.id.as_str(), app.is_playing)).collect();
        assert_eq!(
            shown,
            [("chrome", "chrome.exe", true), ("ZOOM", "zoom.exe", true), ("Telegram", "telegram.exe", false)]
        );
        // What the settings remember finds the program again, whatever the case.
        assert_eq!(family(&apps[1].id, &processes, &sessions), Some(40));
        assert!(list(&processes, &[], 30).is_empty());
    }
}
