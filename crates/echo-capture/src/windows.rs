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
        && processes.get(&process.parent).is_some_and(|parent| parent.file == process.file)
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
    std::thread::spawn(|| {
        let processes = processes()?;
        let mut apps: Vec<App> = Vec::new();
        for (pid, is_playing) in sessions()? {
            // The system's own sounds belong to process 0.
            let Some(process) = processes.get(&pid).filter(|_| pid != 0 && pid != std::process::id()) else { continue };
            let id = process.file.to_lowercase();
            match apps.iter_mut().find(|app| app.id == id) {
                Some(app) => app.is_playing |= is_playing,
                None => {
                    let name = process.file.trim_end_matches(".exe").trim_end_matches(".EXE").to_owned();
                    apps.push(App { id, name, is_playing });
                }
            }
        }
        apps.sort_by_key(|app| (!app.is_playing, app.name.to_lowercase()));
        Ok(apps)
    })
    .join()
    .unwrap_or_else(|_| bail!("cannot list apps"))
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
            let pid = processes
                .iter()
                .find(|(_, process)| process.file.eq_ignore_ascii_case(id))
                .map(|(pid, _)| root(*pid, &processes))
                .context("the app is not running")?;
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
        let process = |parent, file: &str| Process { parent, file: file.into() };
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
    }
}
