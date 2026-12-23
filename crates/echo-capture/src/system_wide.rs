//! The microphone of the whole system during a call: which one every program gets, and whether it is switched on.
//!
//! Everything here reaches beyond Echo. A microphone that is switched off here is silent in the meeting as well, and
//! the one chosen here is the one that every program gets which follows the system. `macos.rs` and `windows.rs` do
//! the work. This file holds what is the same on both: what counts as switched off, what is put back afterwards, and
//! the note that outlives Echo.
//!
//! `cargo run -p echo-capture --example system_wide` shows what the system says, and changes it only when told to.
//!
//! # What the caller has to know
//!
//! - **Ask on a thread of your own**, like everything that touches devices. An answer takes milliseconds. A sound
//!   service that hangs costs three seconds and an error, never more.
//! - **A change arrives a moment later.** Both systems apply it after the call has returned, so ask again instead of
//!   assuming.
//! - **The system changes the default by itself**, for example when a headset connects in the middle of a call. The
//!   new microphone is on, whatever the old one was. Whoever shows "off" asks [`is_muted`] again and again, and calls
//!   [`set_muted`] once more while the user wants silence.
//! - **Off stays off when Echo ends, also when it crashes.** A Mac hardly shows that: its Sound settings have a
//!   volume for a microphone but no switch. So every microphone that Echo switches off is noted in a file, in a folder
//!   that the caller names, before the microphone is touched, and the note goes when the microphone is back.
//!   [`left_muted`] reads it at the next start, so that the app can offer to switch the microphone on, which
//!   [`set_muted`] then does. Switch it on when a call ends all the same.
//! - **A microphone without a switch** is turned all the way down instead and gets its old volume back later, from
//!   the same note: see [`MuteControl::Volume`] for what that is worth.
//! - **Windows switches a microphone off in its sound system** when the device has no switch of its own. A program
//!   that has taken the device for itself alone, in what Windows calls exclusive mode, goes on hearing it then.
//! - **The recorder keeps the microphone it has opened.** A recording that follows the system goes on with the old
//!   one after [`use_input`], until its stream is opened again.
//!
//! # For whoever builds the window that floats above a call
//!
//! Keeping that window out of a shared screen needs nothing from this crate. eframe does it: send
//! `egui::ViewportCommand::ContentProtected(true)` to the viewport, and winit sets `NSWindowSharingNone` on a Mac and
//! `WDA_EXCLUDEFROMCAPTURE` on Windows. What the systems make of it:
//!
//! - **Windows** leaves the window out of whatever captures the screen, from Windows 10 version 2004 on, the oldest
//!   that Echo runs on.
//! - **macOS 15.4 and later** is expected to show the window all the same when the whole screen is shared. In
//!   Apple's forum thread 792152 (developer.apple.com/forums/thread/792152) an engineer of Apple answers that there
//!   is no public way to keep a window out of a capture, and Apple's documentation of `NSWindow.SharingType.none`
//!   (developer.apple.com/documentation/appkit/nswindow/sharingtype-swift.enum/none) calls it a legacy constant that
//!   is not to be used for hiding content from a capture. So the interface must not tell the user that nobody can
//!   see the window.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError, mpsc};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};

use crate::system;

/// A microphone as the system lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Input {
    /// The same after a restart and after the device was plugged in again: its UID on a Mac, its endpoint ID on
    /// Windows. Windows gives a new one when the driver is installed again, so this is for a choice made now, not
    /// for settings that should last. Not for a log either: the UID of a Bluetooth device holds its address.
    pub id: String,
    /// What the sound settings of the system call it.
    pub name: String,
    /// Programs that do not ask for a particular microphone get this one.
    pub is_default: bool,
    /// How [`set_muted`] would switch it off.
    pub mute: MuteControl,
}

/// What the system can do to make a microphone silent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MuteControl {
    /// It has a switch, and off is silence.
    Switch,
    /// It only has a volume, which is turned all the way down. On some devices the lowest volume is quiet rather than
    /// silent, and nothing tells them apart. A program that sets the volume itself, as meeting apps do when they
    /// adjust it automatically, can turn it up again.
    Volume,
    /// Neither. [`set_muted`] fails for it.
    Missing,
}

/// The microphones of the system, in the order of the system.
pub fn inputs() -> Result<Vec<Input>> {
    ask(list)
}

/// Makes another microphone the default one for every program. Takes an [`Input::id`], and the folder that
/// [`set_muted`] takes. On Windows it becomes the default for calls as well, which the user may have set apart.
///
/// Whether the user is heard stays as it was. When the microphone is switched off, the new one is switched off before
/// it takes over. The old one stays off as well, because a program may have asked for it by name and still listen to
/// it: it comes back when the user switches the microphone on again.
pub fn use_input(id: &str, folder: &Path) -> Result<()> {
    let (id, folder) = (id.to_owned(), folder.to_owned());
    ask(move |system| choose(system, &mut Notes::read(&folder)?, &id))
}

/// Whether nobody can hear the default microphone.
pub fn is_muted() -> Result<bool> {
    ask(is_off)
}

/// Switches the default microphone off or on for every program. Asking for what is already so changes nothing.
///
/// `folder` is one of Echo's own, such as the one with its settings. Which microphones Echo has switched off is noted
/// there, so that [`left_muted`] can tell after a crash. A microphone that cannot be noted is not switched off.
///
/// Switching on also brings back every other microphone that Echo has switched off before, in this run or an
/// earlier one.
pub fn set_muted(muted: bool, folder: &Path) -> Result<()> {
    let folder = folder.to_owned();
    ask(move |system| {
        let mut notes = Notes::read(&folder)?;
        if muted { switch_off(system, &mut notes) } else { switch_on(system, &mut notes) }
    })
}

/// Whether Echo has switched a microphone off, has not switched it on again, and it is still off: what a crash in the
/// middle of a call leaves behind. For the start of the app, which can then offer to switch the microphone on with
/// [`set_muted`]. Takes the folder that [`set_muted`] takes.
///
/// A microphone that is not connected right now does not count. Its note waits until it is switched on.
pub fn left_muted(folder: &Path) -> Result<bool> {
    // Almost every start finds no note, and then the sound system is not even asked.
    if Notes::read(folder)?.off.is_empty() {
        return Ok(false);
    }
    let folder = folder.to_owned();
    ask(move |system| was_left_off(system, &Notes::read(&folder)?))
}

/// The sound settings of a system. The real ones are in `macos.rs` and `windows.rs`, and the tests have a made-up one.
pub(crate) trait SoundSettings {
    /// Every microphone that could be the default one: its id, and the name the system shows.
    fn inputs(&self) -> Result<Vec<(String, String)>>;

    /// Ids of the microphones that programs get when they do not ask for a particular one, the main one first. A Mac
    /// has one. Windows has another one for calls, which is the same device unless the user has set them apart.
    /// Empty when no microphone is connected.
    fn defaults(&self) -> Result<Vec<String>>;

    /// Makes one microphone the default for everything.
    fn set_default(&self, id: &str) -> Result<()>;

    /// Whether the switch of a microphone is off. `None` when it has no switch that the system could move.
    fn mute(&self, id: &str) -> Result<Option<bool>>;

    fn set_mute(&self, id: &str, muted: bool) -> Result<()>;

    /// The volume of every channel that has one, from 0 to 1. Empty when there is nothing to turn down, and on a
    /// system where every microphone has a switch.
    fn volume(&self, _id: &str) -> Result<Vec<f32>> {
        Ok(Vec::new())
    }

    /// Takes as many values as [`SoundSettings::volume`] gives.
    fn set_volume(&self, _id: &str, _volume: &[f32]) -> Result<()> {
        bail!("this microphone has no volume")
    }
}

/// How long the system gets for an answer. It needs milliseconds when it is well.
const PATIENCE: Duration = Duration::from_secs(3);
/// Questions that may wait for an answer at the same time. An answer takes so little that this many never wait
/// unless the sound service hangs, and then more would only pile up behind it.
const AT_ONCE: usize = 16;
/// The volume of a microphone that is silent, when nobody knows what it was: the middle of the scale.
const UNKNOWN_VOLUME: f32 = 0.5;
/// The file in the caller's folder that says which microphones Echo has switched off.
const NOTES: &str = "microphones-switched-off.txt";

const NO_MICROPHONE: &str = "no microphone is connected";
const NO_ANSWER: &str = "the sound system does not answer";
const NO_CONTROL: &str = "this microphone has neither a switch nor a volume, so the system cannot switch it off";

/// Asks the real system, one question at a time: switching off and choosing must not get in each other's way.
fn ask<T: Send + 'static>(work: impl FnOnce(&dyn SoundSettings) -> Result<T> + Send + 'static) -> Result<T> {
    static UNANSWERED: AtomicUsize = AtomicUsize::new(0);
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    within(&UNANSWERED, PATIENCE, move || {
        let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        work(&system::sound_settings()?)
    })
}

/// Runs `work` on a short-lived thread and stops waiting for it after `patience`.
///
/// Windows needs the thread: its sound settings want COM set up in a way that the interface thread must not have. The
/// limit is for a sound service that hangs. Then the question stays behind with its thread and the caller goes on.
/// `unanswered` counts the threads that are still asking, so that a caller who asks twice a second cannot pile them up.
fn within<T: Send + 'static>(
    unanswered: &'static AtomicUsize,
    patience: Duration,
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    struct Asking(&'static AtomicUsize);

    impl Drop for Asking {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::Relaxed);
        }
    }

    if unanswered.fetch_add(1, Ordering::Relaxed) >= AT_ONCE {
        unanswered.fetch_sub(1, Ordering::Relaxed);
        bail!(NO_ANSWER);
    }
    // Counted until the system has answered, however late, and also when the thread cannot be started.
    let asking = Asking(unanswered);
    let (answer, answered) = mpsc::channel();
    std::thread::Builder::new().name("sound settings".into()).spawn(move || {
        let _asking = asking;
        let _ = answer.send(work());
    })?;
    answered.recv_timeout(patience).unwrap_or_else(|_| bail!(NO_ANSWER))
}

/// Microphones that Echo has switched off and not yet on again, one to a line of a file, so that the note outlives
/// Echo. One that was only turned down has the volume it had, channel by channel.
///
/// A note is a hint and not the truth: it may name a microphone that somebody has switched on since, or one that is
/// not connected. Whoever reads it asks the system as well.
struct Notes {
    file: PathBuf,
    off: Vec<(String, Option<Vec<f32>>)>,
}

impl Notes {
    /// No file means that nothing is switched off. Of a damaged file, the lines that make sense are kept.
    fn read(folder: &Path) -> Result<Self> {
        let file = folder.join(NOTES);
        let text = match std::fs::read(&file) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error).with_context(|| format!("cannot read {}", file.display())),
        };
        let noted = |line: &str| {
            let mut fields = line.split('\t');
            // A line that is no text, or no id, was not written by Echo.
            let is_text =
                |id: &&str| id.chars().all(|letter| !letter.is_control() && letter != char::REPLACEMENT_CHARACTER);
            let id = fields.next().filter(|id| !id.is_empty()).filter(is_text)?;
            // Whatever a damaged file holds, only a volume that a device can have may reach a device.
            let volume: Vec<f32> =
                fields.filter_map(|level| level.parse().ok()).filter(|level| (0.0..=1.0).contains(level)).collect();
            Some((id.to_owned(), (!volume.is_empty()).then_some(volume)))
        };
        Ok(Self { off: text.lines().filter_map(noted).collect(), file })
    }

    fn keep(&mut self, id: &str, volume: Option<Vec<f32>>) -> Result<()> {
        self.off.retain(|(known, _)| known != id);
        self.off.push((id.to_owned(), volume));
        self.write()
    }

    fn forget(&mut self, id: &str) -> Result<()> {
        let noted = self.off.len();
        self.off.retain(|(known, _)| known != id);
        if self.off.len() == noted { Ok(()) } else { self.write() }
    }

    fn volume(&self, id: &str) -> Option<&[f32]> {
        self.off.iter().find(|(known, _)| known == id)?.1.as_deref()
    }

    /// The whole file at once and under another name first, so that a crash in the middle leaves the old note and not
    /// half of a new one. When nothing is switched off, there is no file.
    fn write(&self) -> Result<()> {
        let failed = || format!("cannot note in {} which microphone is off", self.file.display());
        if self.off.is_empty() {
            return match std::fs::remove_file(&self.file) {
                Err(error) if error.kind() != ErrorKind::NotFound => Err(error).with_context(failed),
                _ => Ok(()),
            };
        }
        let mut text = String::new();
        for (id, volume) in &self.off {
            text.push_str(id);
            for level in volume.iter().flatten() {
                text.push_str(&format!("\t{level}"));
            }
            text.push('\n');
        }
        if let Some(folder) = self.file.parent() {
            std::fs::create_dir_all(folder).with_context(failed)?;
        }
        let unfinished = self.file.with_extension("new");
        std::fs::write(&unfinished, text).with_context(failed)?;
        std::fs::rename(&unfinished, &self.file).with_context(failed)
    }
}

fn list(system: &dyn SoundSettings) -> Result<Vec<Input>> {
    let defaults = system.defaults()?;
    let inputs = system.inputs()?.into_iter().map(|(id, name)| Input {
        is_default: defaults.first() == Some(&id),
        mute: control(system, &id),
        id,
        name,
    });
    Ok(inputs.collect())
}

/// A microphone that cannot be asked, because it was unplugged a moment ago, has nothing to switch.
fn control(system: &dyn SoundSettings, id: &str) -> MuteControl {
    match system.mute(id) {
        Ok(Some(_)) => MuteControl::Switch,
        Ok(None) if system.volume(id).is_ok_and(|volume| !volume.is_empty()) => MuteControl::Volume,
        _ => MuteControl::Missing,
    }
}

fn defaults(system: &dyn SoundSettings) -> Result<Vec<String>> {
    let defaults = system.defaults()?;
    if defaults.is_empty() {
        bail!(NO_MICROPHONE);
    }
    Ok(defaults)
}

/// Whether nobody can hear this microphone: its switch is off, or it has none and its volume is all the way down.
fn is_silent(system: &dyn SoundSettings, id: &str) -> Result<bool> {
    if let Some(is_off) = system.mute(id)? {
        return Ok(is_off);
    }
    let volume = system.volume(id)?;
    Ok(!volume.is_empty() && volume.iter().all(|level| *level <= 0.0))
}

/// Off means that no program hears the user, whichever of the defaults it has taken.
fn is_off(system: &dyn SoundSettings) -> Result<bool> {
    for id in defaults(system)? {
        if !is_silent(system, &id)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// What a note is worth now: whether a microphone that it names is connected and still silent.
fn was_left_off(system: &dyn SoundSettings, notes: &Notes) -> Result<bool> {
    if notes.off.is_empty() {
        return Ok(false);
    }
    let connected = system.inputs()?;
    let is_still_off =
        |id: &String| connected.iter().any(|(known, _)| known == id) && is_silent(system, id).unwrap_or(false);
    Ok(notes.off.iter().any(|(id, _)| is_still_off(id)))
}

/// Makes one microphone silent, and says whether it was heard before.
///
/// The note is written before the microphone is touched: a crash at any moment after that leaves a note behind. If
/// the system then refuses, the note stays. It does no harm, because it is checked against the system before it is
/// believed, and it goes the next time the microphone is switched on.
fn silence(system: &dyn SoundSettings, notes: &mut Notes, id: &str) -> Result<bool> {
    if let Some(is_off) = system.mute(id)? {
        if !is_off {
            notes.keep(id, None)?;
            system.set_mute(id, true)?;
        }
        return Ok(!is_off);
    }
    let volume = system.volume(id)?;
    if volume.is_empty() {
        bail!(NO_CONTROL);
    }
    // One that is silent already keeps what is noted: zeros must never take the place of the old volume.
    let was_heard = volume.iter().any(|level| *level > 0.0);
    if was_heard {
        notes.keep(id, Some(volume.clone()))?;
        system.set_volume(id, &vec![0.0; volume.len()])?;
    }
    Ok(was_heard)
}

/// Makes one microphone heard again, the way it was made silent.
fn restore(system: &dyn SoundSettings, notes: &mut Notes, id: &str) -> Result<()> {
    match system.mute(id)? {
        Some(true) => system.set_mute(id, false)?,
        Some(false) => {}
        None => {
            let volume = system.volume(id)?;
            // A volume above zero is somebody's choice since then: the user's, or a meeting app that adjusts it.
            if !volume.is_empty() && volume.iter().all(|level| *level <= 0.0) {
                let before = notes.volume(id).filter(|before| before.len() == volume.len());
                system.set_volume(id, before.unwrap_or(&vec![UNKNOWN_VOLUME; volume.len()]))?;
            }
        }
    }
    // The microphone is on, which is what was asked for. A note that cannot be taken back is only a stale hint.
    if let Err(error) = notes.forget(id) {
        log::warn!("{error:#}");
    }
    Ok(())
}

fn switch_off(system: &dyn SoundSettings, notes: &mut Notes) -> Result<()> {
    for id in defaults(system)? {
        silence(system, notes, &id)?;
    }
    Ok(())
}

fn switch_on(system: &dyn SoundSettings, notes: &mut Notes) -> Result<()> {
    let defaults = defaults(system)?;
    for id in &defaults {
        restore(system, notes, id)?;
    }
    // The system may have changed the default while the microphone was off, and Echo may have crashed in between.
    // What Echo switched off before that would stay silent for good. One that is not connected now keeps its note
    // and is tried again the next time.
    let connected = system.inputs()?;
    let left_behind: Vec<String> = notes.off.iter().map(|(id, _)| id.clone()).collect();
    for id in left_behind {
        if connected.iter().any(|(known, _)| *known == id)
            && let Err(error) = restore(system, notes, &id)
        {
            log::warn!("a microphone that Echo switched off stays off: {error:#}");
        }
    }
    Ok(())
}

fn choose(system: &dyn SoundSettings, notes: &mut Notes, id: &str) -> Result<()> {
    if !system.inputs()?.iter().any(|(known, _)| known == id) {
        bail!("this microphone is not connected");
    }
    let before = system.defaults()?;
    // One that cannot be asked any more, because it was unplugged, was heard as far as anybody knows.
    let was_off = !before.is_empty() && before.iter().all(|old| is_silent(system, old).unwrap_or(false));
    // The new one is made ready first, so that nobody hears the user in between.
    let silenced = if was_off {
        silence(system, notes, id).context("the microphone is switched off, and the new one cannot be")?
    } else {
        restore(system, notes, id)?;
        false
    };
    // While the user is switched off, nothing is switched on: not the old one either, which a program may have asked
    // for by name. `switch_on` brings it back.
    system.set_default(id).inspect_err(|_| {
        // The new one does not take over, so it is left as it was found.
        if silenced {
            let _ = restore(system, notes, id);
        }
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::sync::atomic::AtomicBool;
    use std::time::Instant;

    use super::*;

    struct Device {
        id: &'static str,
        name: &'static str,
        switch: Option<bool>,
        volume: Vec<f32>,
    }

    /// A computer that exists only here: what its sound settings hold, and everything that was asked of them.
    #[derive(Default)]
    struct MadeUp {
        devices: RefCell<Vec<Device>>,
        defaults: RefCell<Vec<&'static str>>,
        /// Every change, in the order in which it was asked for.
        changes: RefCell<Vec<String>>,
        /// The beginning of a change that the system refuses, such as `default` or `off usb`.
        refuses: RefCell<Option<&'static str>>,
        /// A folder with notes. Every change then says whether its microphone was noted at that moment.
        noted_in: RefCell<Option<PathBuf>>,
    }

    impl MadeUp {
        /// The first microphone is the default one.
        fn with(devices: Vec<Device>) -> Self {
            let defaults = devices.first().map(|device| device.id).into_iter().collect();
            Self { devices: RefCell::new(devices), defaults: RefCell::new(defaults), ..Self::default() }
        }

        fn device<T>(&self, id: &str, look: impl FnOnce(&mut Device) -> T) -> Result<T> {
            let mut devices = self.devices.borrow_mut();
            Ok(look(devices.iter_mut().find(|device| device.id == id).context("the device is gone: 'who?'")?))
        }

        fn change(&self, change: String) -> Result<()> {
            if self.refuses.borrow().is_some_and(|refused| change.starts_with(refused)) {
                bail!("the system says no: '!dev'");
            }
            let is_noted = self.noted_in.borrow().as_ref().is_some_and(|folder| {
                let notes = Notes::read(folder).unwrap();
                notes.off.iter().any(|(id, _)| change.split(' ').any(|word| word == id))
            });
            self.changes.borrow_mut().push(if is_noted { format!("{change}, noted") } else { change });
            Ok(())
        }

        /// What was asked of the system since the last look.
        fn changes(&self) -> Vec<String> {
            self.changes.take()
        }

        fn switch(&self, id: &str) -> Option<bool> {
            self.device(id, |device| device.switch).unwrap()
        }

        fn level(&self, id: &str) -> Vec<f32> {
            self.device(id, |device| device.volume.clone()).unwrap()
        }

        fn unplug(&self, id: &str) {
            self.devices.borrow_mut().retain(|device| device.id != id);
            self.defaults.borrow_mut().retain(|default| *default != id);
        }
    }

    impl SoundSettings for MadeUp {
        fn inputs(&self) -> Result<Vec<(String, String)>> {
            Ok(self.devices.borrow().iter().map(|device| (device.id.to_owned(), device.name.to_owned())).collect())
        }

        fn defaults(&self) -> Result<Vec<String>> {
            Ok(self.defaults.borrow().iter().map(|id| (*id).to_owned()).collect())
        }

        fn set_default(&self, id: &str) -> Result<()> {
            let id = self.device(id, |device| device.id)?;
            self.change(format!("default {id}"))?;
            *self.defaults.borrow_mut() = vec![id];
            Ok(())
        }

        fn mute(&self, id: &str) -> Result<Option<bool>> {
            self.device(id, |device| device.switch)
        }

        fn set_mute(&self, id: &str, muted: bool) -> Result<()> {
            self.change(format!("{} {id}", if muted { "off" } else { "on" }))?;
            self.device(id, |device| device.switch = Some(muted))
        }

        fn volume(&self, id: &str) -> Result<Vec<f32>> {
            self.device(id, |device| device.volume.clone())
        }

        fn set_volume(&self, id: &str, volume: &[f32]) -> Result<()> {
            self.change(format!("volume {id} {volume:?}"))?;
            self.device(id, |device| device.volume = volume.to_vec())
        }
    }

    /// As most microphones are: a switch, and a volume that nobody has to touch.
    fn with_a_switch(id: &'static str, name: &'static str) -> Device {
        Device { id, name, switch: Some(false), volume: vec![0.5] }
    }

    fn with_a_volume(id: &'static str, volume: &[f32]) -> Device {
        Device { id, name: "Камера", switch: None, volume: volume.to_vec() }
    }

    fn with_nothing(id: &'static str) -> Device {
        Device { id, name: "Mixer", switch: None, volume: Vec::new() }
    }

    /// Notes in a folder of their own, which goes when the test is over.
    fn notes() -> (tempfile::TempDir, Notes) {
        let folder = tempfile::tempdir().unwrap();
        let notes = Notes::read(folder.path()).unwrap();
        (folder, notes)
    }

    #[test]
    fn every_microphone_is_listed_with_its_name_and_the_one_that_programs_get_is_marked() {
        let system = MadeUp::with(vec![
            with_a_switch("BuiltInMicrophoneDevice", "MacBook Pro Microphone"),
            with_a_switch("{0.0.1.00000000}.{6f8a4c1e}", "Микрофон (USB Audio)"),
            // Two of the same kind have one name, and only the id tells them apart.
            with_a_switch("{0.0.1.00000000}.{91b2d7a0}", "Микрофон (USB Audio)"),
            with_a_volume("camera", &[0.8]),
            with_nothing("mixer"),
        ]);
        let inputs = list(&system).unwrap();
        let shown: Vec<(&str, &str, bool, MuteControl)> =
            inputs.iter().map(|input| (input.id.as_str(), input.name.as_str(), input.is_default, input.mute)).collect();
        assert_eq!(
            shown,
            [
                ("BuiltInMicrophoneDevice", "MacBook Pro Microphone", true, MuteControl::Switch),
                ("{0.0.1.00000000}.{6f8a4c1e}", "Микрофон (USB Audio)", false, MuteControl::Switch),
                ("{0.0.1.00000000}.{91b2d7a0}", "Микрофон (USB Audio)", false, MuteControl::Switch),
                ("camera", "Камера", false, MuteControl::Volume),
                ("mixer", "Mixer", false, MuteControl::Missing),
            ]
        );
        assert!(system.changes().is_empty(), "looking changes nothing");
        // Windows has a default for calls as well. The list marks the one that its settings show.
        *system.defaults.borrow_mut() = vec!["camera", "mixer"];
        let marked: Vec<bool> = list(&system).unwrap().iter().map(|input| input.is_default).collect();
        assert_eq!(marked, [false, false, false, true, false]);
        // A computer without a microphone has an empty list, not an error.
        assert_eq!(list(&MadeUp::default()).unwrap(), []);
    }

    #[test]
    fn a_microphone_with_a_switch_is_switched_off_and_on_by_it_and_its_volume_is_left_alone() {
        let system = MadeUp::with(vec![with_a_switch("usb", "USB"), with_a_switch("other", "Other")]);
        let (_folder, mut notes) = notes();
        assert!(!is_off(&system).unwrap());
        switch_off(&system, &mut notes).unwrap();
        assert!(is_off(&system).unwrap());
        assert_eq!(system.changes(), ["off usb"]);
        // Asking again changes nothing.
        switch_off(&system, &mut notes).unwrap();
        assert!(system.changes().is_empty());
        switch_on(&system, &mut notes).unwrap();
        assert!(!is_off(&system).unwrap());
        assert_eq!(system.changes(), ["on usb"]);
        switch_on(&system, &mut notes).unwrap();
        assert!(system.changes().is_empty());
        assert_eq!((system.level("usb"), system.switch("other")), (vec![0.5], Some(false)));
        assert!(notes.off.is_empty());
    }

    #[test]
    fn a_microphone_without_a_switch_is_turned_down_and_gets_its_old_volume_back() {
        // Two channels that are not equally loud, as somebody has set them.
        let system = MadeUp::with(vec![with_a_volume("camera", &[0.62, 0.4])]);
        let (_folder, mut notes) = notes();
        assert!(!is_off(&system).unwrap());
        switch_off(&system, &mut notes).unwrap();
        assert!(is_off(&system).unwrap());
        assert_eq!(system.changes(), ["volume camera [0.0, 0.0]"]);
        // Asked again, for example because the interface wants to be sure: the zeros do not become "the old volume".
        switch_off(&system, &mut notes).unwrap();
        assert!(system.changes().is_empty());
        switch_on(&system, &mut notes).unwrap();
        assert_eq!(system.level("camera"), [0.62, 0.4]);
        assert!(!is_off(&system).unwrap());
        assert!(notes.off.is_empty());
        // One channel that is still open is not silence.
        system.device("camera", |device| device.volume = vec![0.0, 0.1]).unwrap();
        assert!(!is_off(&system).unwrap());
    }

    #[test]
    fn a_volume_that_somebody_turned_up_in_the_meantime_is_left_as_it_is() {
        let system = MadeUp::with(vec![with_a_volume("camera", &[0.8])]);
        let (_folder, mut notes) = notes();
        switch_off(&system, &mut notes).unwrap();
        // The meeting app adjusts the volume by itself, and so the user is heard again.
        system.device("camera", |device| device.volume = vec![0.3]).unwrap();
        assert!(!is_off(&system).unwrap(), "the interface is told the truth");
        system.changes();
        switch_on(&system, &mut notes).unwrap();
        assert!(system.changes().is_empty(), "no jump back to 0.8");
        assert_eq!(system.level("camera"), [0.3]);
        // And the old volume is not kept for a later time, when it would be older still.
        system.device("camera", |device| device.volume = vec![0.0]).unwrap();
        switch_on(&system, &mut notes).unwrap();
        assert_eq!(system.level("camera"), [UNKNOWN_VOLUME]);
    }

    #[test]
    fn a_silent_microphone_whose_old_volume_nobody_knows_comes_back_in_the_middle() {
        // Nobody has noted what the volume was: the user has turned it down by hand, or the note is lost.
        let system = MadeUp::with(vec![with_a_volume("camera", &[0.0, 0.0])]);
        let (_folder, mut notes) = notes();
        assert!(is_off(&system).unwrap());
        switch_on(&system, &mut notes).unwrap();
        assert_eq!(system.level("camera"), [0.5, 0.5]);
        // What is noted for a device with other channels than it has now is not used either.
        system.device("camera", |device| device.volume = vec![0.9]).unwrap();
        switch_off(&system, &mut notes).unwrap();
        system.device("camera", |device| device.volume = vec![0.0, 0.0]).unwrap();
        switch_on(&system, &mut notes).unwrap();
        assert_eq!(system.level("camera"), [0.5, 0.5]);
    }

    #[test]
    fn a_microphone_that_the_system_cannot_switch_off_says_so() {
        let system = MadeUp::with(vec![with_nothing("mixer")]);
        let (_folder, mut notes) = notes();
        assert!(!is_off(&system).unwrap(), "it is heard, and nobody is told otherwise");
        assert_eq!(
            switch_off(&system, &mut notes).unwrap_err().to_string(),
            "this microphone has neither a switch nor a volume, so the system cannot switch it off"
        );
        // Switching on what cannot be off is not an error.
        switch_on(&system, &mut notes).unwrap();
        assert!(system.changes().is_empty() && notes.off.is_empty());
    }

    #[test]
    fn without_a_microphone_there_is_nothing_to_switch() {
        let system = MadeUp::default();
        let (_folder, mut notes) = notes();
        assert_eq!(is_off(&system).unwrap_err().to_string(), "no microphone is connected");
        assert_eq!(switch_off(&system, &mut notes).unwrap_err().to_string(), "no microphone is connected");
        assert_eq!(switch_on(&system, &mut notes).unwrap_err().to_string(), "no microphone is connected");
        assert_eq!(choose(&system, &mut notes, "usb").unwrap_err().to_string(), "this microphone is not connected");
    }

    #[test]
    fn the_microphone_that_windows_keeps_for_calls_is_switched_off_as_well() {
        let system = MadeUp::with(vec![with_a_switch("desk", "Desk"), with_a_switch("headset", "Headset")]);
        *system.defaults.borrow_mut() = vec!["desk", "headset"];
        let (_folder, mut notes) = notes();
        switch_off(&system, &mut notes).unwrap();
        assert_eq!(system.changes(), ["off desk", "off headset"]);
        assert!(is_off(&system).unwrap());
        // The meeting may listen to either of them, so one that is on means that the user can be heard.
        system.device("headset", |device| device.switch = Some(false)).unwrap();
        assert!(!is_off(&system).unwrap());
        switch_on(&system, &mut notes).unwrap();
        assert_eq!(system.changes(), ["on desk"]);
        assert!(notes.off.is_empty());
    }

    #[test]
    fn another_microphone_takes_over_and_the_user_is_heard_as_before() {
        let system = MadeUp::with(vec![with_a_switch("usb", "USB"), with_a_switch("headset", "Headset")]);
        let (_folder, mut notes) = notes();
        choose(&system, &mut notes, "headset").unwrap();
        assert_eq!(system.changes(), ["default headset"]);
        assert!(!is_off(&system).unwrap());
        assert_eq!(list(&system).unwrap().iter().map(|input| input.is_default).collect::<Vec<_>>(), [false, true]);
        // The one that takes over was left switched off some other day. The user is heard now, and stays heard.
        system.device("usb", |device| device.switch = Some(true)).unwrap();
        choose(&system, &mut notes, "usb").unwrap();
        assert_eq!(system.changes(), ["on usb", "default usb"]);
        assert!(!is_off(&system).unwrap());
        // Choosing the one that is the default already asks Windows to give it every role once more.
        choose(&system, &mut notes, "usb").unwrap();
        assert_eq!(system.changes(), ["default usb"]);
    }

    #[test]
    fn a_new_microphone_is_silent_before_it_takes_over_and_the_old_one_stays_off_until_the_user_is_heard_again() {
        let system = MadeUp::with(vec![with_a_switch("usb", "USB"), with_a_volume("camera", &[0.7])]);
        let (_folder, mut notes) = notes();
        switch_off(&system, &mut notes).unwrap();
        system.changes();
        choose(&system, &mut notes, "camera").unwrap();
        // In this order: at no moment does a program get a microphone that is on.
        assert_eq!(system.changes(), ["volume camera [0.0]", "default camera"]);
        assert!(is_off(&system).unwrap());
        // The meeting may have asked for the old microphone by name. Switching it on now would let everybody hear a
        // user who believes to be switched off.
        assert_eq!(system.switch("usb"), Some(true));
        // And back, to a microphone that is off already: only the default changes.
        choose(&system, &mut notes, "usb").unwrap();
        assert_eq!(system.changes(), ["default usb"]);
        assert!(is_off(&system).unwrap());
        // The user wants to be heard again. Both come back, also the camera that is not the default any more.
        switch_on(&system, &mut notes).unwrap();
        assert_eq!(system.changes(), ["on usb", "volume camera [0.7]"]);
        assert!(notes.off.is_empty());
    }

    #[test]
    fn a_microphone_that_cannot_be_switched_off_does_not_take_over_while_the_user_is_switched_off() {
        let system = MadeUp::with(vec![with_a_switch("usb", "USB"), with_nothing("mixer")]);
        let (_folder, mut notes) = notes();
        switch_off(&system, &mut notes).unwrap();
        system.changes();
        let error = choose(&system, &mut notes, "mixer").unwrap_err();
        assert_eq!(
            format!("{error:#}"),
            "the microphone is switched off, and the new one cannot be: \
             this microphone has neither a switch nor a volume, so the system cannot switch it off"
        );
        assert!(system.changes().is_empty());
        assert!(is_off(&system).unwrap(), "still the old one, and still off");
        // Once the user is heard anyway, it may take over.
        switch_on(&system, &mut notes).unwrap();
        choose(&system, &mut notes, "mixer").unwrap();
        assert_eq!(system.changes(), ["on usb", "default mixer"]);
    }

    #[test]
    fn when_the_system_refuses_the_new_microphone_nothing_is_left_switched_off_behind_it() {
        let system = MadeUp::with(vec![with_a_switch("usb", "USB"), with_a_switch("headset", "Headset")]);
        let (_folder, mut notes) = notes();
        switch_off(&system, &mut notes).unwrap();
        system.changes();
        // What Windows does when the way to change the default is taken away one day.
        *system.refuses.borrow_mut() = Some("default");
        let error = choose(&system, &mut notes, "headset").unwrap_err();
        assert_eq!(error.to_string(), "the system says no: '!dev'", "the words of the system are kept");
        assert_eq!(system.changes(), ["off headset", "on headset"]);
        assert!(is_off(&system).unwrap(), "the old one is still the default, and still off");
        assert_eq!(system.switch("headset"), Some(false));
        // A microphone that was off before it was chosen is not switched on by the refusal.
        system.device("headset", |device| device.switch = Some(true)).unwrap();
        choose(&system, &mut notes, "headset").unwrap_err();
        assert!(system.changes().is_empty());
        assert_eq!(system.switch("headset"), Some(true));
        *system.refuses.borrow_mut() = None;
        switch_on(&system, &mut notes).unwrap();
        assert_eq!(system.changes(), ["on usb"]);
        assert!(notes.off.is_empty());
    }

    #[test]
    fn switching_on_brings_back_every_microphone_that_echo_has_switched_off() {
        let system = MadeUp::with(vec![
            with_a_switch("usb", "USB"),
            with_a_volume("camera", &[0.6]),
            with_a_switch("headset", "Headset"),
        ]);
        let (_folder, mut notes) = notes();
        switch_off(&system, &mut notes).unwrap();
        // A headset connects, and the system makes it the default by itself. Then the camera, the same way.
        *system.defaults.borrow_mut() = vec!["camera"];
        assert!(!is_off(&system).unwrap(), "the interface is told that the user can be heard");
        switch_off(&system, &mut notes).unwrap();
        *system.defaults.borrow_mut() = vec!["headset"];
        switch_off(&system, &mut notes).unwrap();
        // The camera is unplugged before the user wants to be heard again.
        let camera = system.devices.borrow_mut().remove(1);
        system.changes();
        switch_on(&system, &mut notes).unwrap();
        assert_eq!(system.changes(), ["on headset", "on usb"]);
        assert_eq!(notes.off.len(), 1, "the note about the camera waits for it");
        // It comes back, still turned down, and gets its volume at the next chance.
        system.devices.borrow_mut().push(camera);
        switch_on(&system, &mut notes).unwrap();
        assert_eq!(system.changes(), ["volume camera [0.6]"]);
        assert!(notes.off.is_empty());
    }

    #[test]
    fn a_microphone_that_was_unplugged_is_refused_and_one_that_disappears_halfway_costs_nothing() {
        let system = MadeUp::with(vec![with_a_switch("usb", "USB"), with_a_switch("headset", "Headset")]);
        let (_folder, mut notes) = notes();
        let error = choose(&system, &mut notes, "the one from yesterday").unwrap_err();
        assert_eq!(error.to_string(), "this microphone is not connected");
        assert!(system.changes().is_empty());
        // The default one is pulled out while it is off. Whatever takes its place, the user can choose again.
        switch_off(&system, &mut notes).unwrap();
        system.unplug("usb");
        *system.defaults.borrow_mut() = vec!["usb"];
        system.changes();
        choose(&system, &mut notes, "headset").unwrap();
        assert_eq!(system.changes(), ["default headset"]);
        // One that goes between two questions of the list has nothing to switch, and the list is still made.
        assert_eq!(control(&system, "usb"), MuteControl::Missing);
        assert_eq!(list(&system).unwrap().len(), 1);
    }

    #[test]
    fn what_the_system_says_reaches_the_caller_and_the_old_volume_survives_it() {
        let system = MadeUp::with(vec![with_a_volume("camera", &[0.7, 0.7])]);
        let (_folder, mut notes) = notes();
        *system.refuses.borrow_mut() = Some("volume");
        assert_eq!(switch_off(&system, &mut notes).unwrap_err().to_string(), "the system says no: '!dev'");
        assert!(!is_off(&system).unwrap());
        *system.refuses.borrow_mut() = None;
        // The driver has turned one channel down before it gave up. The volume from before is still known.
        system.device("camera", |device| device.volume = vec![0.0, 0.0]).unwrap();
        switch_on(&system, &mut notes).unwrap();
        assert_eq!(system.level("camera"), [0.7, 0.7]);

        let system = MadeUp::with(vec![with_a_switch("usb", "USB")]);
        *system.refuses.borrow_mut() = Some("off");
        assert_eq!(switch_off(&system, &mut notes).unwrap_err().to_string(), "the system says no: '!dev'");
        assert!(!is_off(&system).unwrap());
        // The note was there before the system was asked. Nobody believes it without a look at the system, and it
        // goes the next time the microphone is switched on.
        assert!(!was_left_off(&system, &notes).unwrap());
        *system.refuses.borrow_mut() = None;
        switch_on(&system, &mut notes).unwrap();
        assert!(system.changes().is_empty() && notes.off.is_empty());
    }

    #[test]
    fn a_sound_service_that_hangs_costs_a_moment_and_not_the_caller() {
        static UNANSWERED: AtomicUsize = AtomicUsize::new(0);
        static RELEASED: AtomicBool = AtomicBool::new(false);
        let hangs = || {
            while !RELEASED.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(2));
            }
            Ok(())
        };
        let moment = Duration::from_millis(30);
        for _ in 0..AT_ONCE {
            assert_eq!(within(&UNANSWERED, moment, hangs).unwrap_err().to_string(), "the sound system does not answer");
        }
        // Whoever goes on asking is told at once, and no thread is added to those that wait. Waiting a moment for
        // each of these questions would take six seconds.
        let refused = Instant::now();
        for _ in 0..200 {
            assert_eq!(within(&UNANSWERED, moment, hangs).unwrap_err().to_string(), "the sound system does not answer");
        }
        assert!(refused.elapsed() < Duration::from_secs(2), "{:?}", refused.elapsed());
        assert_eq!(UNANSWERED.load(Ordering::Relaxed), AT_ONCE);
        // The service comes back, and so do the answers.
        RELEASED.store(true, Ordering::Relaxed);
        let waiting = Instant::now();
        while UNANSWERED.load(Ordering::Relaxed) > 0 {
            assert!(waiting.elapsed() < Duration::from_secs(30), "the threads never ended");
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(within(&UNANSWERED, Duration::from_secs(30), || Ok(7)).unwrap(), 7);
    }

    #[test]
    fn an_answer_comes_from_another_thread_and_a_failure_keeps_its_words() {
        static UNANSWERED: AtomicUsize = AtomicUsize::new(0);
        let caller = std::thread::current().id();
        let patience = Duration::from_secs(30);
        let asked_on = within(&UNANSWERED, patience, || Ok(std::thread::current().id())).unwrap();
        assert_ne!(asked_on, caller, "whatever the system does to its thread, it is not the caller's");
        let error = within(&UNANSWERED, patience, || -> Result<()> { bail!("cannot switch the microphone: 'who?'") });
        assert_eq!(error.unwrap_err().to_string(), "cannot switch the microphone: 'who?'");
        // A question that falls over is over as well.
        let fallen = within(&UNANSWERED, patience, || -> Result<()> { panic!("made up") });
        assert_eq!(fallen.unwrap_err().to_string(), "the sound system does not answer");
        let waiting = Instant::now();
        while UNANSWERED.load(Ordering::Relaxed) > 0 {
            assert!(waiting.elapsed() < patience, "a thread is still counted");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn what_echo_switches_off_is_noted_before_it_is_touched_and_the_note_goes_after_it_is_back() {
        let (folder, mut notes) = notes();
        let system = MadeUp::with(vec![with_a_switch("usb", "USB"), with_a_volume("camera", &[0.62, 0.4])]);
        *system.noted_in.borrow_mut() = Some(folder.path().to_owned());
        let file = folder.path().join("microphones-switched-off.txt");
        assert!(!file.exists());
        // Whenever Echo ends after the system was asked, the note is in its place.
        switch_off(&system, &mut notes).unwrap();
        assert_eq!(system.changes(), ["off usb, noted"]);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "usb\n");
        *system.defaults.borrow_mut() = vec!["camera"];
        switch_off(&system, &mut notes).unwrap();
        assert_eq!(system.changes(), ["volume camera [0.0, 0.0], noted"]);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "usb\ncamera\t0.62\t0.4\n");
        // On the way back a note stays until its microphone is on.
        switch_on(&system, &mut notes).unwrap();
        assert_eq!(system.changes(), ["volume camera [0.62, 0.4], noted", "on usb, noted"]);
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0, "nothing is off, so there is no file");
    }

    #[test]
    fn after_a_crash_echo_knows_what_it_left_switched_off_and_brings_it_back_as_it_was() {
        let disk = tempfile::tempdir().unwrap();
        // A folder that is not there yet, with a name as the folders of real people have.
        let folder = disk.path().join("Данные Echo");
        let system = MadeUp::with(vec![with_a_volume("camera", &[0.62, 0.4]), with_a_switch("usb", "USB")]);
        assert!(!was_left_off(&system, &Notes::read(&folder).unwrap()).unwrap(), "a first start has nothing to say");
        // Every call reads the folder anew, as the calls of the app do.
        switch_off(&system, &mut Notes::read(&folder).unwrap()).unwrap();
        choose(&system, &mut Notes::read(&folder).unwrap(), "usb").unwrap();
        // Echo is gone without a word, and with it everything it knew. The next one has only the folder.
        let mut notes = Notes::read(&folder).unwrap();
        assert!(was_left_off(&system, &notes).unwrap());
        system.changes();
        switch_on(&system, &mut notes).unwrap();
        // The microphone of now and the one from before, and its volume to the digit, not the middle of the scale.
        assert_eq!(system.changes(), ["on usb", "volume camera [0.62, 0.4]"]);
        assert!(!is_off(&system).unwrap());
        assert!(!was_left_off(&system, &Notes::read(&folder).unwrap()).unwrap());
        assert!(!folder.join("microphones-switched-off.txt").exists());
    }

    #[test]
    fn a_note_about_a_microphone_that_is_on_again_or_not_connected_asks_nothing_of_the_user() {
        let (folder, mut notes) = notes();
        let system = MadeUp::with(vec![with_a_switch("usb", "USB"), with_a_switch("headset", "Headset")]);
        // What the user has switched off by other means was never Echo's, and nobody offers to switch it on.
        system.device("headset", |device| device.switch = Some(true)).unwrap();
        assert!(!was_left_off(&system, &notes).unwrap());
        switch_off(&system, &mut notes).unwrap();
        assert!(was_left_off(&system, &notes).unwrap());
        // Somebody has switched it on since, with another program.
        system.device("usb", |device| device.switch = Some(false)).unwrap();
        assert!(!was_left_off(&system, &notes).unwrap());
        // Or it is not connected when Echo starts. Its note waits, and counts again when it is back and still off.
        system.device("usb", |device| device.switch = Some(true)).unwrap();
        let usb = system.devices.borrow_mut().remove(0);
        *system.defaults.borrow_mut() = vec!["headset"];
        assert!(!was_left_off(&system, &notes).unwrap());
        system.devices.borrow_mut().push(usb);
        assert!(was_left_off(&system, &Notes::read(folder.path()).unwrap()).unwrap());
        // Looking never changes the note.
        assert_eq!(std::fs::read_to_string(folder.path().join("microphones-switched-off.txt")).unwrap(), "usb\n");
    }

    #[test]
    fn a_microphone_stays_on_when_it_cannot_be_noted_that_echo_switches_it_off() {
        let disk = tempfile::tempdir().unwrap();
        let folder = disk.path().join("Echo");
        let system = MadeUp::with(vec![with_a_switch("usb", "USB"), with_a_volume("camera", &[0.7])]);
        let mut notes = Notes::read(&folder).unwrap();
        // Nothing can be written: here a file stands where the folder should be.
        std::fs::write(&folder, "").unwrap();
        for default in ["usb", "camera"] {
            *system.defaults.borrow_mut() = vec![default];
            let error = switch_off(&system, &mut notes).unwrap_err().to_string();
            assert!(error.starts_with("cannot note in ") && error.ends_with(" which microphone is off"), "{error}");
            assert!(system.changes().is_empty(), "a microphone without a note could stay off for good");
            assert!(!is_off(&system).unwrap());
        }
        // Being heard does not depend on the note.
        system.device("usb", |device| device.switch = Some(true)).unwrap();
        *system.defaults.borrow_mut() = vec!["usb"];
        switch_on(&system, &mut notes).unwrap();
        assert_eq!(system.changes(), ["on usb"]);
    }

    #[test]
    fn a_damaged_note_is_read_as_far_as_it_makes_sense_and_never_turns_a_microphone_up_too_far() {
        let (folder, mut notes) = notes();
        let file = folder.path().join("microphones-switched-off.txt");
        let usb = "AppleUSBAudioEngine:Vendor:Микрофон 2:14100000:2";
        let damaged = format!("usb\r\n\ncamera\t0.62\tloud\t7\tNaN\t-1\t0.4\n\tno name\n\u{1}\n{usb}\t1\n");
        std::fs::write(&file, [damaged.as_bytes(), b"\xff\xfe\x00not a text\n"].concat()).unwrap();
        let read = Notes::read(folder.path()).unwrap();
        let expected = [("usb", None), ("camera", Some(vec![0.62, 0.4])), (usb, Some(vec![1.0]))];
        assert_eq!(read.off, expected.map(|(id, volume)| (id.to_owned(), volume)));
        // What is written is read back as it was, whatever letters and spaces a system puts into its ids.
        notes.keep(usb, Some(vec![0.05, 1.0, 0.333_333_34])).unwrap();
        notes.keep("{0.0.1.00000000}.{6f8a4c1e-0c2d-4b7e-9d0a-5a2f3b1c7e90}", None).unwrap();
        let read = Notes::read(folder.path()).unwrap();
        assert_eq!(read.off, notes.off);
        assert_eq!(read.volume(usb), Some(&[0.05, 1.0, 0.333_333_34][..]));
        // A microphone is noted once, with what was said last.
        notes.keep(usb, None).unwrap();
        assert_eq!(Notes::read(folder.path()).unwrap().off.len(), 2);
    }
}
