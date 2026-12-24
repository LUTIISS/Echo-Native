//! The sound of other apps on a Mac, through Core Audio process taps (macOS 14.4 and newer).
//!
//! A tap copies what a process sends to the speakers. It cannot be read directly: a private aggregate device is built
//! around it, and that device behaves like a microphone. The user is asked for permission when it starts. Without
//! permission the tap works but delivers only zeros, and there is no public way to ask about it in advance.
//!
//! The end of the file is the Mac's side of `system_wide.rs`: the microphone that every program gets, through the
//! properties of Core Audio's devices.

use std::ffi::{CStr, c_void};
use std::path::{Component, Path, PathBuf};
use std::ptr::NonNull;

use anyhow::{Context as _, Result, bail};
use objc2::AnyThread as _;
use objc2::rc::Retained;
use objc2_core_audio::*;
use objc2_core_audio_types::{AudioBufferList, AudioStreamBasicDescription, AudioTimeStamp, kAudioFormatFlagIsFloat};
use objc2_core_foundation::{CFDictionary, CFRetained, CFString};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSObject, NSString};

use crate::system_wide::SoundSettings;
use crate::track::Sink;
use crate::{App, CallSource, Opened, Stream};

type OSStatus = i32;

fn check(status: OSStatus, what: &str) -> Result<()> {
    if status == 0 {
        return Ok(());
    }
    // Core Audio codes are usually four letters, such as `who?` for an object that is gone.
    let letters = status.to_be_bytes();
    if letters.iter().all(u8::is_ascii_graphic) {
        bail!("{what}: '{}'", String::from_utf8_lossy(&letters));
    }
    bail!("{what}: error {status}")
}

// Properties

fn address(selector: AudioObjectPropertySelector) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    }
}

/// Reads a property that is a plain number or struct.
///
/// # Safety
/// `T` must be the type Core Audio documents for `selector`.
unsafe fn get<T: Copy + Default>(object: AudioObjectID, selector: AudioObjectPropertySelector) -> Result<T> {
    // SAFETY: the caller vouches for the type.
    unsafe { get_at(object, address(selector)) }
}

/// Like [`get`], for a property on one side of a device or on one of its channels.
///
/// # Safety
/// `T` must be the type Core Audio documents for the property.
unsafe fn get_at<T: Copy + Default>(object: AudioObjectID, property: AudioObjectPropertyAddress) -> Result<T> {
    let mut value = T::default();
    let mut size = size_of::<T>() as u32;
    // SAFETY: `value` has room for `size` bytes, and the caller vouches for its type.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&property),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast(),
        )
    };
    check(status, "cannot read an audio property")?;
    Ok(value)
}

/// Reads a property that is a list of audio objects.
fn objects(owner: AudioObjectID, list: AudioObjectPropertyAddress, what: &str) -> Result<Vec<AudioObjectID>> {
    let mut size = 0u32;
    // SAFETY: none of the lists has a qualifier, and `size` is a valid place for the length.
    let status = unsafe {
        AudioObjectGetPropertyDataSize(owner, NonNull::from(&list), 0, std::ptr::null(), NonNull::from(&mut size))
    };
    check(status, what)?;
    let mut objects = vec![0 as AudioObjectID; size as usize / size_of::<AudioObjectID>()];
    let Some(first) = NonNull::new(objects.as_mut_ptr()) else { return Ok(Vec::new()) };
    // SAFETY: `objects` holds `size` bytes. If the list has shrunk since, Core Audio writes less and updates `size`.
    let status = unsafe {
        AudioObjectGetPropertyData(
            owner,
            NonNull::from(&list),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
            first.cast(),
        )
    };
    check(status, what)?;
    objects.truncate(size as usize / size_of::<AudioObjectID>());
    Ok(objects)
}

fn process_objects() -> Result<Vec<AudioObjectID>> {
    let system = kAudioObjectSystemObject as AudioObjectID;
    objects(system, address(kAudioHardwarePropertyProcessObjectList), "cannot list audio processes")
}

// Which app does a process belong to?

struct Process {
    object: AudioObjectID,
    app: PathBuf,
    is_playing: bool,
}

/// Processes that use sound and belong to an app. System services are left out.
fn processes() -> Result<Vec<Process>> {
    let me = std::process::id() as i32;
    let list = process_objects()?.into_iter().filter_map(|object| {
        // SAFETY: a process ID is a `pid_t`, and "is running" is a `UInt32`. A process may quit in the meantime;
        // then the read fails and the process is skipped.
        let (pid, playing) = unsafe {
            let pid: i32 = get(object, kAudioProcessPropertyPID).ok()?;
            (pid, get::<u32>(object, kAudioProcessPropertyIsRunningOutput).unwrap_or(0))
        };
        if pid == me {
            return None;
        }
        Some(Process { object, app: app_of(pid)?, is_playing: playing != 0 })
    });
    Ok(list.collect())
}

/// The app the user knows. Chrome plays sound from a helper deep inside its bundle, and Safari from a system service
/// that merely works on Safari's behalf.
fn app_of(pid: i32) -> Option<PathBuf> {
    outer_app(&path_of(pid)?).or_else(|| outer_app(&path_of(responsible(pid)?)?))
}

/// `/Applications/Chrome.app/Contents/…/Helper.app/…` becomes `/Applications/Chrome.app`.
fn outer_app(path: &Path) -> Option<PathBuf> {
    let mut app = PathBuf::new();
    for part in path.components() {
        app.push(part);
        if matches!(part, Component::Normal(name) if name.to_string_lossy().ends_with(".app")) {
            return Some(app);
        }
    }
    None
}

fn path_of(pid: i32) -> Option<PathBuf> {
    let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the buffer has the size the function asks for.
    let length = unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    (length > 0).then(|| PathBuf::from(String::from_utf8_lossy(&buffer[..length as usize]).into_owned()))
}

/// The process on whose behalf `pid` works. macOS itself uses this function to name an app in permission dialogs, but
/// does not document it, so it is looked up at run time and may be absent.
fn responsible(pid: i32) -> Option<i32> {
    // SAFETY: the name is a valid C string.
    let symbol = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"responsibility_get_pid_responsible_for_pid".as_ptr()) };
    if symbol.is_null() {
        return None;
    }
    // SAFETY: the function has had this signature since macOS 10.14.
    let function: extern "C" fn(i32) -> i32 = unsafe { std::mem::transmute(symbol) };
    let owner = function(pid);
    (owner > 0 && owner != pid).then_some(owner)
}

/// Apps that use sound right now: the ones that are playing first, then by name.
pub fn apps() -> Result<Vec<App>> {
    Ok(list(processes()?.into_iter().map(|process| (process.app, process.is_playing))))
}

/// One entry for every app, however many of its processes use sound.
fn list(processes: impl Iterator<Item = (PathBuf, bool)>) -> Vec<App> {
    let mut apps: Vec<App> = Vec::new();
    for (path, is_playing) in processes {
        let id = path.to_string_lossy().into_owned();
        match apps.iter_mut().find(|app| app.id == id) {
            Some(app) => app.is_playing |= is_playing,
            None => {
                let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                apps.push(App { id, name, is_playing });
            }
        }
    }
    apps.sort_by_key(|app| (!app.is_playing, app.name.to_lowercase()));
    apps
}

fn objects_of(app: &Path) -> Result<Vec<AudioObjectID>> {
    Ok(processes()?.into_iter().filter(|process| process.app == app).map(|process| process.object).collect())
}

fn numbers(objects: &[AudioObjectID]) -> Retained<NSArray<NSNumber>> {
    NSArray::from_retained_slice(&objects.iter().map(|object| NSNumber::new_u32(*object)).collect::<Vec<_>>())
}

// The tap

/// Released in the order in which Core Audio allows it, also when a later step of the setup fails.
struct Tap {
    description: Retained<CATapDescription>,
    /// The app being followed and its processes. `None` records the whole system.
    app: Option<(PathBuf, Vec<AudioObjectID>)>,
    tap: AudioObjectID,
    device: AudioObjectID,
    io: AudioDeviceIOProcID,
    /// Owned by the tap, used by the real-time thread while `io` exists.
    sink: *mut Sink,
}

pub(crate) fn open(source: &CallSource, sink: Sink) -> Result<Opened> {
    let started = std::time::Instant::now();
    let app = match source {
        CallSource::System => None,
        CallSource::App(id) => {
            let path = PathBuf::from(id);
            let objects = objects_of(&path)?;
            Some((path, objects))
        }
    };
    let description = CATapDescription::alloc();
    // SAFETY: the arrays hold audio object IDs, as both initializers expect.
    let description = unsafe {
        match &app {
            Some((_, objects)) => CATapDescription::initMonoMixdownOfProcesses(description, &numbers(objects)),
            // Echo itself is left out, or playing an old call would end up in the new one.
            None => CATapDescription::initMonoGlobalTapButExcludeProcesses(description, &numbers(&own_object())),
        }
    };
    // SAFETY: plain setters on a valid object.
    unsafe {
        description.setName(&NSString::from_str("Echo"));
        description.setPrivate(true);
        description.setMuteBehavior(CATapMuteBehavior::Unmuted);
    }

    let mut tap = Tap { description, app, tap: 0, device: 0, io: None, sink: std::ptr::null_mut() };
    // SAFETY: the description is complete, and `tap.tap` outlives the call.
    check(unsafe { AudioHardwareCreateProcessTap(Some(&tap.description), &mut tap.tap) }, "cannot tap the sound")?;
    log::info!("tap created after {:?}", started.elapsed());
    // SAFETY: this property is an `AudioStreamBasicDescription`.
    let format: Format = unsafe { get(tap.tap, kAudioTapPropertyFormat) }.context("cannot read the tap's format")?;
    let AudioStreamBasicDescription { mSampleRate: rate, mFormatFlags: flags, mBitsPerChannel: bits, .. } = format.0;
    if flags & kAudioFormatFlagIsFloat == 0 || bits != 32 {
        bail!("the system delivers sound in an unexpected format");
    }

    // SAFETY: the UUID belongs to the description, which is alive.
    let uid = unsafe { tap.description.UUID() }.UUIDString();
    let settings = aggregate_device(&uid);
    // SAFETY: the dictionary has the keys and types that Core Audio documents, and `NSDictionary` is a `CFDictionary`.
    let status = unsafe {
        let settings: &CFDictionary = &*Retained::as_ptr(&settings).cast();
        AudioHardwareCreateAggregateDevice(settings, NonNull::from(&mut tap.device))
    };
    check(status, "cannot create the recording device")?;
    log::info!("recording device created after {:?}", started.elapsed());

    tap.sink = Box::into_raw(Box::new(sink));
    // SAFETY: `on_sound` has the right signature, and `sink` stays valid until the procedure is destroyed in `drop`.
    let status =
        unsafe { AudioDeviceCreateIOProcID(tap.device, Some(on_sound), tap.sink.cast(), NonNull::from(&mut tap.io)) };
    check(status, "cannot listen to the recording device")?;
    // SAFETY: both values were just created.
    check(unsafe { AudioDeviceStart(tap.device, tap.io) }, "cannot start the recording device")?;
    log::info!("recording device started after {:?}", started.elapsed());
    Ok(Opened { stream: Box::new(tap), rate: rate as u32 })
}

/// Lets the generic reader create an empty format.
#[derive(Clone, Copy)]
#[repr(transparent)]
struct Format(AudioStreamBasicDescription);

impl Default for Format {
    fn default() -> Self {
        // SAFETY: the struct holds only numbers, for which zero is a valid value.
        Self(unsafe { std::mem::zeroed() })
    }
}

fn own_object() -> Vec<AudioObjectID> {
    let me = std::process::id() as i32;
    // Echo has no audio object before it plays or records something for the first time.
    // SAFETY: a process ID is a `pid_t`.
    let is_me =
        |object: &AudioObjectID| unsafe { get::<i32>(*object, kAudioProcessPropertyPID) }.is_ok_and(|p| p == me);
    process_objects().unwrap_or_default().into_iter().filter(is_me).collect()
}

fn aggregate_device(tap_uid: &NSString) -> Retained<NSDictionary<NSString, NSObject>> {
    let key = |key: &CStr| NSString::from_str(&key.to_string_lossy());
    let yes = || Retained::into_super(Retained::into_super(NSNumber::new_bool(true)));
    let text = |text: &NSString| Retained::into_super(NSString::from_str(&text.to_string()));
    let tap: Retained<NSDictionary<NSString, NSObject>> = NSDictionary::from_retained_objects(
        &[&*key(kAudioSubTapUIDKey), &*key(kAudioSubTapDriftCompensationKey)],
        &[text(tap_uid), yes()],
    );
    let taps: Retained<NSArray<NSDictionary<NSString, NSObject>>> = NSArray::from_retained_slice(&[tap]);
    NSDictionary::from_retained_objects(
        &[
            &*key(kAudioAggregateDeviceNameKey),
            &*key(kAudioAggregateDeviceUIDKey),
            &*key(kAudioAggregateDeviceTapListKey),
            &*key(kAudioAggregateDeviceTapAutoStartKey),
            // Private: other apps do not see the device, and it disappears together with Echo.
            &*key(kAudioAggregateDeviceIsPrivateKey),
        ],
        &[
            text(&NSString::from_str("Echo")),
            text(&NSString::from_str(&format!("{OWN_DEVICE}{tap_uid}"))),
            Retained::into_super(taps),
            yes(),
            yes(),
        ],
    )
}

/// Runs on Core Audio's real-time thread.
unsafe extern "C-unwind" fn on_sound(
    _device: AudioObjectID,
    _now: NonNull<AudioTimeStamp>,
    input: NonNull<AudioBufferList>,
    _input_time: NonNull<AudioTimeStamp>,
    _output: NonNull<AudioBufferList>,
    _output_time: NonNull<AudioTimeStamp>,
    sink: *mut c_void,
) -> OSStatus {
    // SAFETY: `sink` is the box created in `open`. Core Audio never runs this function twice at the same time.
    let sink = unsafe { &mut *sink.cast::<Sink>() };
    // SAFETY: the list is valid during the call. A mono tap has one buffer, which the struct declares inline.
    let list = unsafe { input.as_ref() };
    let buffer = &list.mBuffers[0];
    if list.mNumberBuffers > 0 && !buffer.mData.is_null() {
        let count = buffer.mDataByteSize as usize / size_of::<f32>();
        // SAFETY: the format was checked to be 32-bit float, and the size comes from Core Audio.
        let samples = unsafe { std::slice::from_raw_parts(buffer.mData.cast::<f32>(), count) };
        sink.push(samples.iter().copied(), buffer.mNumberChannels as usize);
    }
    0
}

impl Stream for Tap {
    /// A tap is silent, without even zeros, until something plays.
    fn expects_data(&self) -> bool {
        processes()
            .unwrap_or_default()
            .iter()
            .any(|process| process.is_playing && self.app.as_ref().is_none_or(|(app, _)| process.app == *app))
    }

    /// Browsers start and stop their sound process during a call. The tap follows the app, not one process.
    fn refresh(&mut self) -> Result<()> {
        let Some((app, known)) = &mut self.app else { return Ok(()) };
        let objects = objects_of(app)?;
        if objects == *known {
            return Ok(());
        }
        // SAFETY: the setter takes audio object IDs. The property is documented as a `CATapDescription` reference.
        let status = unsafe {
            self.description.setProcesses(&numbers(&objects));
            let description: *const CATapDescription = &*self.description;
            AudioObjectSetPropertyData(
                self.tap,
                NonNull::from(&address(kAudioTapPropertyDescription)),
                0,
                std::ptr::null(),
                size_of_val(&description) as u32,
                NonNull::from(&description).cast(),
            )
        };
        check(status, "cannot follow the app")?;
        *known = objects;
        Ok(())
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        // SAFETY: everything is released once and in reverse order. `AudioDeviceStop` waits for a running callback,
        // so nothing uses the sink when the box is freed.
        unsafe {
            if self.io.is_some() {
                AudioDeviceStop(self.device, self.io);
                AudioDeviceDestroyIOProcID(self.device, self.io);
            }
            if self.device != 0 {
                AudioHardwareDestroyAggregateDevice(self.device);
            }
            if self.tap != 0 {
                AudioHardwareDestroyProcessTap(self.tap);
            }
            if !self.sink.is_null() {
                drop(Box::from_raw(self.sink));
            }
        }
    }
}

// The microphone of the whole system

/// Echo's own recording device looks like a microphone to Core Audio, and only Echo can see it.
const OWN_DEVICE: &str = "com.echo.recording.";

/// The device as a whole. Its channels are counted from 1.
const WHOLE: AudioObjectPropertyElement = kAudioObjectPropertyElementMain;

/// The address of a property on the side of a device where sound comes in.
fn input(selector: AudioObjectPropertySelector, element: AudioObjectPropertyElement) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress { mSelector: selector, mScope: kAudioObjectPropertyScopeInput, mElement: element }
}

/// Reads a property that is a text.
///
/// # Safety
/// Core Audio must document `selector` as a `CFString` that the caller has to release.
unsafe fn get_text(object: AudioObjectID, selector: AudioObjectPropertySelector) -> Result<String> {
    let mut value: *mut CFString = std::ptr::null_mut();
    let mut size = size_of_val(&value) as u32;
    // SAFETY: `value` has room for the one pointer that the caller says the property is.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&address(selector)),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast(),
        )
    };
    check(status, "cannot read an audio property")?;
    let value = NonNull::new(value).context("an audio property is empty")?;
    // SAFETY: Core Audio has handed the text over to the caller, and here it is released after it was copied.
    Ok(unsafe { CFRetained::from_raw(value) }.to_string())
}

/// Changes a property that is a plain number.
///
/// # Safety
/// `T` must be the type Core Audio documents for the property.
unsafe fn set<T: Copy>(
    object: AudioObjectID,
    property: AudioObjectPropertyAddress,
    value: T,
    what: &str,
) -> Result<()> {
    // SAFETY: `value` holds the `size_of::<T>()` bytes that are announced, and the caller vouches for its type.
    let status = unsafe {
        AudioObjectSetPropertyData(
            object,
            NonNull::from(&property),
            0,
            std::ptr::null(),
            size_of::<T>() as u32,
            NonNull::from(&value).cast(),
        )
    };
    check(status, what)
}

/// Whether a device is one that the user could make the microphone of the system.
fn is_offered(uid: &str, can_be_default: bool) -> bool {
    can_be_default && !uid.starts_with(OWN_DEVICE)
}

/// Devices that sound comes in on, each with the UID that stays the same when it is plugged in again.
fn input_devices() -> Result<Vec<(AudioObjectID, String)>> {
    let system = kAudioObjectSystemObject as AudioObjectID;
    let devices = objects(system, address(kAudioHardwarePropertyDevices), "cannot list the microphones")?;
    let list = devices.into_iter().filter_map(|device| {
        // Loudspeakers are devices too, with no stream on this side. A device may also be unplugged in the meantime;
        // then it cannot be asked and is left out.
        if objects(device, input(kAudioDevicePropertyStreams, WHOLE), "cannot list the streams").ok()?.is_empty() {
            return None;
        }
        // SAFETY: "can be the default" is a `UInt32`, and the UID of a device a `CFString`.
        let (can_be_default, uid) = unsafe {
            let can_be_default = get_at::<u32>(device, input(kAudioDevicePropertyDeviceCanBeDefaultDevice, WHOLE));
            (can_be_default.unwrap_or(1) != 0, get_text(device, kAudioDevicePropertyDeviceUID).ok()?)
        };
        is_offered(&uid, can_be_default).then_some((device, uid))
    });
    Ok(list.collect())
}

fn device_of(id: &str) -> Result<AudioObjectID> {
    let found = input_devices()?.into_iter().find(|(_, uid)| uid == id);
    Ok(found.context("this microphone is not connected")?.0)
}

/// The numbers of the channels that sound comes in on.
fn channels(device: AudioObjectID) -> Vec<AudioObjectPropertyElement> {
    let streams = objects(device, input(kAudioDevicePropertyStreams, WHOLE), "cannot list the streams");
    let of_a_stream = |stream: AudioObjectID| {
        // SAFETY: the first channel of a stream is a `UInt32`, and its format an `AudioStreamBasicDescription`.
        let (first, format) = unsafe {
            (
                get::<u32>(stream, kAudioStreamPropertyStartingChannel),
                get::<Format>(stream, kAudioStreamPropertyVirtualFormat),
            )
        };
        match (first, format) {
            (Ok(first), Ok(format)) => first..first.saturating_add(format.0.mChannelsPerFrame),
            _ => 0..0,
        }
    };
    streams.unwrap_or_default().into_iter().flat_map(of_a_stream).collect()
}

/// Where a device has a control of this kind that can be moved: on the device as a whole, or else on each channel.
fn controls(device: AudioObjectID, selector: AudioObjectPropertySelector) -> Vec<AudioObjectPropertyElement> {
    let can_be_set = |element: &AudioObjectPropertyElement| {
        let property = input(selector, *element);
        let mut settable = 0u8;
        // SAFETY: the address and the `Boolean` for the answer are valid during both calls.
        unsafe {
            AudioObjectHasProperty(device, NonNull::from(&property))
                && AudioObjectIsPropertySettable(device, NonNull::from(&property), NonNull::from(&mut settable)) == 0
                && settable != 0
        }
    };
    if can_be_set(&WHOLE) {
        return vec![WHOLE];
    }
    channels(device).into_iter().filter(can_be_set).collect()
}

/// The sound settings of a Mac. Core Audio may be asked from any thread.
pub(crate) struct CoreAudio;

pub(crate) fn sound_settings() -> Result<CoreAudio> {
    Ok(CoreAudio)
}

impl SoundSettings for CoreAudio {
    fn inputs(&self) -> Result<Vec<(String, String)>> {
        let named = |(device, uid): (AudioObjectID, String)| {
            // SAFETY: the name of an audio object is a `CFString`.
            let name = unsafe { get_text(device, kAudioObjectPropertyName) }.unwrap_or_else(|_| uid.clone());
            (uid, name)
        };
        Ok(input_devices()?.into_iter().map(named).collect())
    }

    fn defaults(&self) -> Result<Vec<String>> {
        let system = kAudioObjectSystemObject as AudioObjectID;
        // SAFETY: the default input device is an `AudioObjectID`.
        let device: AudioObjectID = unsafe { get(system, kAudioHardwarePropertyDefaultInputDevice) }?;
        if device == kAudioObjectUnknown {
            return Ok(Vec::new());
        }
        // SAFETY: the UID of a device is a `CFString`.
        Ok(vec![unsafe { get_text(device, kAudioDevicePropertyDeviceUID) }?])
    }

    fn set_default(&self, id: &str) -> Result<()> {
        let system = kAudioObjectSystemObject as AudioObjectID;
        let (device, default) = (device_of(id)?, address(kAudioHardwarePropertyDefaultInputDevice));
        // SAFETY: the default input device is an `AudioObjectID`.
        unsafe { set(system, default, device, "cannot change the microphone of the system") }
    }

    fn mute(&self, id: &str) -> Result<Option<bool>> {
        let device = device_of(id)?;
        let switches = controls(device, kAudioDevicePropertyMute);
        if switches.is_empty() {
            return Ok(None);
        }
        for channel in switches {
            // SAFETY: a mute switch is a `UInt32`.
            if unsafe { get_at::<u32>(device, input(kAudioDevicePropertyMute, channel)) }? == 0 {
                return Ok(Some(false));
            }
        }
        Ok(Some(true))
    }

    fn set_mute(&self, id: &str, muted: bool) -> Result<()> {
        let device = device_of(id)?;
        for channel in controls(device, kAudioDevicePropertyMute) {
            let switch = input(kAudioDevicePropertyMute, channel);
            // SAFETY: a mute switch is a `UInt32`.
            unsafe { set(device, switch, u32::from(muted), "cannot switch the microphone") }?;
        }
        Ok(())
    }

    fn volume(&self, id: &str) -> Result<Vec<f32>> {
        let device = device_of(id)?;
        // SAFETY: a volume from 0 to 1 is a `Float32`.
        let level = |channel| unsafe { get_at::<f32>(device, input(kAudioDevicePropertyVolumeScalar, channel)) };
        controls(device, kAudioDevicePropertyVolumeScalar).into_iter().map(level).collect()
    }

    fn set_volume(&self, id: &str, volume: &[f32]) -> Result<()> {
        let device = device_of(id)?;
        let channels = controls(device, kAudioDevicePropertyVolumeScalar);
        if channels.len() != volume.len() {
            bail!("the microphone has other channels than before");
        }
        for (channel, level) in channels.into_iter().zip(volume) {
            let control = input(kAudioDevicePropertyVolumeScalar, channel);
            // SAFETY: a volume from 0 to 1 is a `Float32`.
            unsafe { set(device, control, *level, "cannot change the volume of the microphone") }?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers_belong_to_the_app_around_them() {
        let helper = "/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/\
                      Helpers/Google Chrome Helper.app/Contents/MacOS/Google Chrome Helper";
        assert_eq!(outer_app(Path::new(helper)), Some("/Applications/Google Chrome.app".into()));
        assert_eq!(outer_app(Path::new("/usr/sbin/coreaudiod")), None);
    }

    #[test]
    fn error_codes_are_readable() {
        assert_eq!(check(0x77686f3f, "tap").unwrap_err().to_string(), "tap: 'who?'");
        assert_eq!(check(-50, "tap").unwrap_err().to_string(), "tap: error -50");
        assert!(check(0, "tap").is_ok());
        // A number that only happens to hold a letter or two is shown as a number.
        assert_eq!(check(0x41, "tap").unwrap_err().to_string(), "tap: error 65");
    }

    #[test]
    fn only_what_lives_in_an_app_is_an_app() {
        let app = |path: &str| outer_app(Path::new(path)).map(|app| app.to_string_lossy().into_owned());
        // Safari plays through a service of the system, and command line tools belong to nobody.
        assert_eq!(app("/System/Library/Frameworks/WebKit.framework/XPCServices/com.apple.WebKit.GPU.xpc/GPU"), None);
        assert_eq!(app("/opt/homebrew/bin/ffplay"), None);
        assert_eq!(app(""), None);
        // Names with spaces, dots and other alphabets, in any folder.
        assert_eq!(
            app("/Applications/zoom.us.app/Contents/MacOS/zoom.us").as_deref(),
            Some("/Applications/zoom.us.app")
        );
        assert_eq!(
            app("/Users/matvey/Программы/Яндекс Музыка.app/Contents/MacOS/Яндекс Музыка").as_deref(),
            Some("/Users/matvey/Программы/Яндекс Музыка.app")
        );
        // An app inside an app belongs to the outer one, also when a folder on the way looks like an app's name.
        assert_eq!(
            app("/Applications/Xcode.app/Contents/Developer/Applications/Simulator.app/Contents/MacOS/Simulator")
                .as_deref(),
            Some("/Applications/Xcode.app")
        );
        assert_eq!(
            app("/Users/me/old.apps/Player.app/Contents/MacOS/Player").as_deref(),
            Some("/Users/me/old.apps/Player.app")
        );
    }

    #[test]
    fn an_app_is_listed_once_and_those_that_play_come_first() {
        let process = |path: &str, is_playing| (PathBuf::from(path), is_playing);
        let apps = list(
            [
                process("/Applications/zoom.us.app", false),
                process("/Applications/Google Chrome.app", false),
                process("/Applications/Яндекс Музыка.app", true),
                // The second helper of Chrome is the one with the call in it, and the third is quiet again.
                process("/Applications/Google Chrome.app", true),
                process("/Applications/Google Chrome.app", false),
                process("/Applications/google Earth.app", true),
                process("/Applications/Telegram.app", false),
            ]
            .into_iter(),
        );
        let shown: Vec<(&str, bool)> = apps.iter().map(|app| (app.name.as_str(), app.is_playing)).collect();
        assert_eq!(
            shown,
            [
                ("Google Chrome", true),
                ("google Earth", true),
                ("Яндекс Музыка", true),
                ("Telegram", false),
                ("zoom.us", false)
            ]
        );
        // What the settings remember is the path, which is the same after a restart of the app.
        assert_eq!(apps[0].id, "/Applications/Google Chrome.app");
        assert!(list(std::iter::empty()).is_empty());
    }

    #[test]
    fn only_real_microphones_are_offered_and_never_echo_s_own_recording_device() {
        assert!(is_offered("BuiltInMicrophoneDevice", true));
        assert!(is_offered("AppleUSBAudioEngine:Vendor:Микрофон:14100000:2", true));
        // While a call is recorded, the device that brings the sound of the call to Echo is on the list of Core Audio.
        assert!(!is_offered("com.echo.recording.6F9619FF-8B86-D011-B42D-00C04FC964FF", true));
        // What the system itself would not let anybody choose.
        assert!(!is_offered("BuiltInMicrophoneDevice", false));
    }

    #[test]
    fn the_microphone_is_looked_for_where_sound_comes_in() {
        let switch = input(kAudioDevicePropertyMute, WHOLE);
        assert_eq!((switch.mSelector, switch.mScope, switch.mElement), (0x6d75_7465, 0x696e_7074, 0));
        // The second channel of a device that has a volume for each.
        let volume = input(kAudioDevicePropertyVolumeScalar, 2);
        assert_eq!((volume.mSelector, volume.mScope, volume.mElement), (0x766f_6c6d, 0x696e_7074, 2));
    }
}
