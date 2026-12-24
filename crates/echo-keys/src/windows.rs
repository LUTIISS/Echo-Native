//! What Windows is asked: the keys through Raw Input, typing through `SendInput`, the clipboard through the
//! `arboard` crate, the displays through the monitors of GDI, a window that floats through its extended styles, and
//! the memory through `GlobalMemoryStatusEx`. Windows has no permissions for any of it.
//!
//! Everything that decides something is in the files next to this one, and is told there what the system has said.
//! Nobody has run this file on a real Windows yet: see "Not there yet" in the README.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use arboard::SetExtWindows as _;
use raw_window_handle::RawWindowHandle;
use windows::Win32::Foundation::{
    ERROR_SUCCESS, GetLastError, HWND, LPARAM, POINT, RECT, SetLastError, WAIT_FAILED, WPARAM,
};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
use windows::Win32::System::DataExchange::{CountClipboardFormats, GetClipboardSequenceNumber};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{GetCurrentThreadId, INFINITE};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RETURN, VK_RWIN, VK_SHIFT, VK_V,
};
use windows::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT, RIDEV_INPUTSINK, RIDEV_REMOVE,
    RIM_TYPEKEYBOARD, RegisterRawInputDevices,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, GWL_EXSTYLE, GetCursorPos, GetWindowLongW, HWND_MESSAGE, MSG,
    MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, PostThreadMessageW, QS_ALLINPUT,
    SetWindowLongW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_INPUT, WM_QUIT, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, PCWSTR, w};

use crate::floating::{self, style};
use crate::insert::{self, Clipboard, Kept, LineBreak, Lost, Pace, Stroke};
use crate::memory::{self, Memory};
use crate::permission::{Permission, State};
use crate::screen::{Desktop, Display, Rect, Units};
use crate::watch::win::{self, Ticks};
use crate::watch::{Feed, Key, Motion};

// The keys

/// How long Windows gets to set up the listening. It needs milliseconds.
const PATIENCE: Duration = Duration::from_secs(3);

/// A thread that listens to the keys. Dropping it ends the thread.
pub(crate) struct Watching {
    /// The number that Windows has given the thread, by which a message reaches it.
    thread_number: u32,
    ended: Receiver<()>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Watching {
    fn drop(&mut self) {
        // The thread may be between two looks at its messages. So it is told until it has gone.
        loop {
            // One that has gone by itself has given its number back, and another thread may have it by now.
            if !matches!(self.ended.try_recv(), Err(TryRecvError::Empty)) {
                break;
            }
            // SAFETY: a message without content for a thread of this program. A thread that is gone makes the call
            // fail and nothing else.
            let _ = unsafe { PostThreadMessageW(self.thread_number, WM_QUIT, WPARAM(0), LPARAM(0)) };
            if !matches!(self.ended.recv_timeout(Duration::from_millis(20)), Err(RecvTimeoutError::Timeout)) {
                break;
            }
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub(crate) fn watch(feed: Feed) -> Result<Watching> {
    let (started, starting) = mpsc::channel();
    let (ending, ended) = mpsc::channel();
    let thread = std::thread::Builder::new().name("gestures".into()).spawn(move || {
        listen(feed, &started);
        drop(ending);
    })?;
    let thread_number = starting.recv_timeout(PATIENCE).unwrap_or_else(|_| bail!("Windows does not answer"))?;
    Ok(Watching { thread_number, ended, thread: Some(thread) })
}

/// Every keyboard, as Raw Input names a kind of device: page 1 of the usages of HID, usage 6.
fn keyboards(flags: windows::Win32::UI::Input::RAWINPUTDEVICE_FLAGS, target: HWND) -> [RAWINPUTDEVICE; 1] {
    [RAWINPUTDEVICE { usUsagePage: 1, usUsage: 6, dwFlags: flags, hwndTarget: target }]
}

fn listen(mut feed: Feed, started: &Sender<Result<u32>>) {
    let size = size_of::<RAWINPUTDEVICE>() as u32;
    // SAFETY: a window that is never shown and only receives messages, of a class that Windows brings along. Its
    // messages are read by this thread, which also destroys it.
    let window = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("Static"),
            PCWSTR::null(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
    };
    let window = match window {
        Ok(window) => window,
        Err(error) => {
            let _ = started.send(Err(anyhow!("Windows gives Echo no window to listen with: {error}")));
            return;
        }
    };
    // Copies of the keys, also while another program is in front. Raw Input is beside the path of a key and not on
    // it: Microsoft's page on low-level hooks says that it watches the keys of other programs asynchronously. A
    // program has one window for all keyboards, so this takes them from the main window of Echo, where winit has
    // registered them and nobody reads them.
    // SAFETY: the one device is described as the documentation of `RAWINPUTDEVICE` asks, with a window that exists.
    if let Err(error) = unsafe { RegisterRawInputDevices(&keyboards(RIDEV_INPUTSINK, window), size) } {
        // SAFETY: the window was made above, by this thread.
        let _ = unsafe { DestroyWindow(window) };
        let _ = started.send(Err(anyhow!("Windows does not let Echo listen to the keys: {error}")));
        return;
    }
    // SAFETY: the function takes nothing and returns the number of this thread.
    let is_wanted = started.send(Ok(unsafe { GetCurrentThreadId() })).is_ok();
    let mut ticks = Ticks::default();
    let mut message = MSG::default();
    'listening: while is_wanted && !feed.is_closed() {
        // Until a message comes, or until the moment that the recognizer has named.
        let nap = feed.nap(Instant::now()).map_or(INFINITE, |nap| nap.as_micros().div_ceil(1000).min(1 << 30) as u32);
        // SAFETY: no handles are waited for, only the messages of this thread and the time.
        if unsafe { MsgWaitForMultipleObjectsEx(None, nap, QS_ALLINPUT, MWMO_INPUTAVAILABLE) } == WAIT_FAILED {
            // Windows refuses to wait. Whatever the reason, this thread must not run in circles over it.
            std::thread::sleep(Duration::from_millis(20));
        }
        // SAFETY: `message` is a place for one message, and every message that is taken out is dispatched, which
        // is what frees the data of a key.
        while unsafe { PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            if message.message == WM_QUIT {
                break 'listening;
            }
            if message.message == WM_INPUT {
                told(&mut feed, &mut ticks, &message);
            }
            // SAFETY: the message was filled in by `PeekMessageW` just now.
            unsafe { DispatchMessageW(&raw const message) };
        }
        let now = Instant::now();
        if feed.nap(now).is_some_and(|nap| nap.is_zero()) {
            // A hold is about to begin. A click since the key went down makes it a click with a modifier.
            look_at_the_buttons(&mut feed, None, now);
        }
        feed.woke(now);
    }
    // SAFETY: the same description of the device as above, with the flag and the missing window that remove it, and
    // then the window that this thread has made.
    unsafe {
        let _ = RegisterRawInputDevices(&keyboards(RIDEV_REMOVE, HWND::default()), size);
        let _ = DestroyWindow(window);
    }
}

/// One key from Windows, in a message of the kind `WM_INPUT`.
fn told(feed: &mut Feed, ticks: &mut Ticks, message: &MSG) {
    let mut input = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    // SAFETY: the handle is the one of this message, which is valid until the message has been dispatched. `input`
    // has room for `size` bytes, and what a keyboard sends is never larger than a `RAWINPUT`.
    let read = unsafe {
        let handle = HRAWINPUT(message.lParam.0 as _);
        GetRawInputData(
            handle,
            RID_INPUT,
            Some((&raw mut input).cast()),
            &raw mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        )
    };
    if read == u32::MAX || input.header.dwType != RIM_TYPEKEYBOARD.0 {
        return;
    }
    // A key that a program has made up comes from no device. While Echo types, such a key is Echo's own.
    if input.header.hDevice.0.is_null() && insert::is_typing() {
        return;
    }
    // SAFETY: the header says that this is what a keyboard has sent.
    let keyboard = unsafe { input.data.keyboard };
    let Some((key, motion)) = win::key(keyboard.VKey, keyboard.MakeCode, keyboard.Flags) else { return };
    let (at, now) = (ticks.at(message.time), Instant::now());
    if motion == Motion::Down && matches!(key, Key::Modifier(..)) && !feed.held().contains(&key) {
        // Before a modifier counts as pressed alone, every other key that should be down is looked at. One that
        // came up while Windows was locked, or over a program that runs as administrator, was never told.
        for held in feed.held() {
            if !is_down(held) {
                feed.is_up(held);
            }
        }
        look_at_the_buttons(feed, Some(at), now);
    }
    feed.key(key, motion, at, now);
}

/// Tells the recognizer which buttons of the mouse are down. Raw Input for the mouse belongs to the main window, so
/// nobody tells this thread about a click.
fn look_at_the_buttons(feed: &mut Feed, at: Option<Duration>, now: Instant) {
    for button in win::BUTTONS {
        let key = Key::Other(u32::from(button));
        match (is_down(key), at) {
            (true, Some(at)) => feed.key(key, Motion::Down, at, now),
            // No key has come, so there is no time of a key. The button counts from the last one.
            (true, None) => feed.is_down(key),
            (false, _) => {}
        }
    }
}

/// Whether Windows has a key or a button as down right now.
fn is_down(key: Key) -> bool {
    // SAFETY: the function takes the number of a key and returns its state. The highest bit says "down".
    win::virtual_key(key).is_none_or(|virtual_key| unsafe { GetAsyncKeyState(i32::from(virtual_key)) } < 0)
}

/// Windows has no password field that hides the keys from a program like this one.
pub(crate) fn keys_are_hidden() -> bool {
    false
}

// Typing

/// How many units of UTF-16 go in one call. Windows sets no limit. A program in front gets a rest after this many.
pub(crate) const UNITS_AT_ONCE: usize = 64;

pub(crate) fn type_out(strokes: &[Stroke], line_break: LineBreak, pause: Duration) -> Result<()> {
    wait_for_the_modifiers()?;
    for stroke in strokes {
        let keys: Vec<INPUT> = match (stroke, line_break) {
            (Stroke::Text(units), _) => {
                units.iter().flat_map(|unit| [letter(*unit, false), letter(*unit, true)]).collect()
            }
            (Stroke::LineBreak, LineBreak::Enter) => vec![key(VK_RETURN, false), key(VK_RETURN, true)],
            (Stroke::LineBreak, LineBreak::ShiftEnter) => {
                vec![key(VK_SHIFT, false), key(VK_RETURN, false), key(VK_RETURN, true), key(VK_SHIFT, true)]
            }
        };
        send(&keys)?;
        std::thread::sleep(pause);
    }
    Ok(())
}

/// A key that carries one unit of UTF-16 and stands for no key of a keyboard: `KEYEVENTF_UNICODE`. A letter of two
/// units is two such keys, one after the other.
fn letter(unit: u16, is_up: bool) -> INPUT {
    keyboard(VIRTUAL_KEY(0), unit, if is_up { KEYEVENTF_UNICODE | KEYEVENTF_KEYUP } else { KEYEVENTF_UNICODE })
}

/// A key of a keyboard, by its virtual key, which is the same on every layout.
fn key(virtual_key: VIRTUAL_KEY, is_up: bool) -> INPUT {
    keyboard(virtual_key, 0, if is_up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) })
}

fn keyboard(virtual_key: VIRTUAL_KEY, unit: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    // The time is left to Windows.
    let key = KEYBDINPUT { wVk: virtual_key, wScan: unit, dwFlags: flags, time: 0, dwExtraInfo: 0 };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: key } }
}

fn send(keys: &[INPUT]) -> Result<()> {
    // SAFETY: every `INPUT` is a key, and the size is the one of the structure, which the function wants to be told.
    let taken = unsafe { SendInput(keys, size_of::<INPUT>() as i32) };
    if taken as usize != keys.len() {
        // The documentation of `SendInput`: a program that runs as administrator takes nothing from one that does
        // not, and nothing says that this was the reason.
        bail!(
            "Windows took {taken} of {} keys. The program in front may run as administrator, and then it takes none",
            keys.len()
        );
    }
    Ok(())
}

/// Waits until the user has let go of the modifiers. `SendInput` "does not reset the keyboard's current state", so
/// a key that is held would join every key that Echo sends: with Alt held, letters become commands of a menu.
fn wait_for_the_modifiers() -> Result<()> {
    let held =
        || [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN].iter().any(|key| is_down(Key::Other(u32::from(key.0))));
    let started = Instant::now();
    while held() {
        if started.elapsed() > Duration::from_secs(2) {
            bail!("a modifier key is held down, and Windows would add it to everything that Echo types");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

// The clipboard

/// What was on the clipboard before a paste, as far as `arboard` reads it.
enum Earlier {
    Nothing,
    Text(String),
    Html(String, Option<String>),
    Files(Vec<PathBuf>),
    Picture(arboard::ImageData<'static>),
    /// Something that is none of these.
    Unknown,
}

pub(crate) fn paste(text: &str, pace: &Pace) -> Result<Clipboard> {
    wait_for_the_modifiers()?;
    let mut board = arboard::Clipboard::new().context("Windows does not open the clipboard")?;
    let earlier = earlier(&mut board);
    // Kept out of the history of the clipboard and of the cloud: the text is only passing through.
    let put = board.set().exclude_from_monitoring().text(text);
    put.context("Windows does not take the text on the clipboard")?;
    let ours = count();
    std::thread::sleep(pace.before_paste);
    send(&[key(VK_CONTROL, false), key(VK_V, false), key(VK_V, true), key(VK_CONTROL, true)])?;
    std::thread::sleep(pace.after_paste);
    if count() != ours {
        return Ok(Clipboard::Newer);
    }
    Ok(give_back(&mut board, earlier))
}

pub(crate) fn copy(text: &str) -> Result<()> {
    let mut board = arboard::Clipboard::new().context("Windows does not open the clipboard")?;
    board.set_text(text).context("Windows does not take the text on the clipboard")
}

/// The number that Windows raises with every change of the clipboard.
fn count() -> u32 {
    // SAFETY: the function takes nothing and returns a number.
    unsafe { GetClipboardSequenceNumber() }
}

fn earlier(board: &mut arboard::Clipboard) -> Earlier {
    // SAFETY: the function takes nothing and returns a number.
    if unsafe { CountClipboardFormats() } == 0 {
        return Earlier::Nothing;
    }
    let text = board.get_text().ok();
    let html = board.get().html().ok();
    let files = board.get().file_list().unwrap_or_default();
    // A picture is taken apart to be read, so it is only looked for where it would be what is kept.
    let picture = if text.is_none() && files.is_empty() { board.get_image().ok() } else { None };
    match (insert::kept(text.is_some(), html.is_some(), !files.is_empty(), picture.is_some()), text, html, picture) {
        (Kept::Text, Some(text), ..) => Earlier::Text(text),
        (Kept::Html, text, Some(html), _) => Earlier::Html(html, text),
        (Kept::Files, ..) => Earlier::Files(files),
        (Kept::Picture, .., Some(picture)) => Earlier::Picture(picture),
        _ => Earlier::Unknown,
    }
}

/// Puts back what was there, marked like the text before it: the history of the clipboard has it from the time
/// when the user copied it.
fn give_back(board: &mut arboard::Clipboard, earlier: Earlier) -> Clipboard {
    let put = match earlier {
        Earlier::Nothing => {
            return if board.clear().is_ok() { Clipboard::Empty } else { Clipboard::Lost(Lost::Unreadable) };
        }
        Earlier::Unknown => return Clipboard::Lost(Lost::Unreadable),
        Earlier::Text(text) => board.set().exclude_from_monitoring().text(text),
        Earlier::Html(html, text) => board.set().exclude_from_monitoring().html(html, text),
        Earlier::Files(files) => board.set().exclude_from_monitoring().file_list(&files),
        Earlier::Picture(picture) => board.set().exclude_from_monitoring().image(picture),
    };
    if put.is_ok() { Clipboard::Restored } else { Clipboard::Lost(Lost::Unreadable) }
}

// The displays

/// `MONITORINFOF_PRIMARY`: the display that the coordinates are counted from.
const PRIMARY: u32 = 1;

pub(crate) fn desktop() -> Result<Desktop> {
    let _real = RealPixels::begin();
    let mut displays: Vec<(bool, Display)> = Vec::new();
    // SAFETY: `told_display` is the function below, of the type that Windows calls back. It is called on this thread
    // before the call returns, with the address of `displays`, which lives longer than that.
    let listed = unsafe { EnumDisplayMonitors(None, None, Some(told_display), LPARAM(&raw mut displays as isize)) };
    if !listed.as_bool() {
        bail!("Windows does not list its displays");
    }
    let mut pointer = POINT::default();
    // SAFETY: `pointer` is a place for the two numbers that the function writes.
    unsafe { GetCursorPos(&raw mut pointer) }.context("Windows does not tell where the pointer is")?;
    // The primary display first, as a Mac lists its main one.
    displays.sort_by_key(|(is_primary, _)| !is_primary);
    let displays = displays.into_iter().map(|(_, display)| display).collect();
    Ok(Desktop { displays, pointer: (f64::from(pointer.x), f64::from(pointer.y)), units: Units::Pixels })
}

/// Called by Windows for every display.
///
/// # Safety
/// `displays` must be the address of the list that [`desktop`] is filling.
unsafe extern "system" fn told_display(display: HMONITOR, _: HDC, _: *mut RECT, displays: LPARAM) -> BOOL {
    // SAFETY: the caller vouches for the address, and nobody else touches the list during the call.
    let displays = unsafe { &mut *(displays.0 as *mut Vec<(bool, Display)>) };
    let mut told = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // A display that does not tell its scale is taken at 100 %, which is 96 dots to the inch.
    let (mut across, mut down) = (96, 96);
    // SAFETY: `told` says how large it is, as the function asks, and the two numbers are places for the answer of
    // the other. `display` comes from Windows and is valid during this call.
    let is_told = unsafe {
        let _ = GetDpiForMonitor(display, MDT_EFFECTIVE_DPI, &raw mut across, &raw mut down);
        GetMonitorInfoW(display, &raw mut told).as_bool()
    };
    if is_told {
        let rect = |rect: RECT| Rect::from_edges(rect.left, rect.top, rect.right, rect.bottom);
        let display = Display { frame: rect(told.rcMonitor), work: rect(told.rcWork), scale: f64::from(across) / 96.0 };
        displays.push((told.dwFlags & PRIMARY != 0, display));
    }
    true.into()
}

/// While this lives, the thread is told about the displays in real pixels, whatever the program has told Windows
/// about itself. A program that has said nothing gets numbers that are scaled for it, and the example is one.
struct RealPixels(DPI_AWARENESS_CONTEXT);

impl RealPixels {
    fn begin() -> Self {
        // SAFETY: one of the constants that the function takes. It changes how this thread is answered and
        // returns how it was answered before, or nothing on a Windows that is too old to know.
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}

impl Drop for RealPixels {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: what the same function has returned for this thread before.
            unsafe { SetThreadDpiAwarenessContext(self.0) };
        }
    }
}

// A window that floats

// What `floating.rs` decides with are the numbers of the headers.
const _: () = assert!(
    style::TOOL_WINDOW == WS_EX_TOOLWINDOW.0
        && style::APP_WINDOW == WS_EX_APPWINDOW.0
        && style::NO_ACTIVATE == WS_EX_NOACTIVATE.0
);

pub(crate) fn float(window: RawWindowHandle) -> Result<()> {
    let RawWindowHandle::Win32(handle) = window else { bail!("this is no window of Windows") };
    let window = HWND(handle.hwnd.get() as *mut std::ffi::c_void);
    // SAFETY: the handle is lent by whoever owns the window, for as long as this call lasts. Reading a style
    // changes nothing, and a handle that names no window any more is answered with zero and an error. The error
    // of the thread is cleared first, because zero is also a style that a window can have.
    let (now, problem) = unsafe {
        SetLastError(ERROR_SUCCESS);
        (GetWindowLongW(window, GWL_EXSTYLE) as u32, GetLastError())
    };
    if now == 0 && problem != ERROR_SUCCESS {
        bail!("Windows does not tell the styles of the window: {problem:?}");
    }
    let Some(wanted) = floating::styled(now) else { return Ok(()) };
    // SAFETY: as above. The window gets the extended styles that it has with three bits changed, which is what
    // `SetWindowLongW` is for. This is the thread of the window, so none of its messages is handled meanwhile.
    let (before, problem) = unsafe {
        SetLastError(ERROR_SUCCESS);
        (SetWindowLongW(window, GWL_EXSTYLE, wanted as i32), GetLastError())
    };
    if before == 0 && problem != ERROR_SUCCESS {
        bail!("Windows does not take the styles of a floating window: {problem:?}");
    }
    Ok(())
}

// The permissions

/// Windows lets every program press keys and listen to them.
pub(crate) fn permission(_: Permission) -> State {
    State::Allowed
}

pub(crate) fn ask(_: Permission) {}

pub(crate) fn open_settings(_: Permission) -> Result<()> {
    bail!("Windows has no setting for what Echo may do with the keys")
}

// The memory

pub(crate) fn memory() -> Result<Memory> {
    let mut told = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: `told` says how large it is, as the function asks, and is filled in.
    unsafe { GlobalMemoryStatusEx(&raw mut told) }.context("Windows does not tell how its memory is used")?;
    Ok(memory::windows(told.ullTotalPhys, told.ullAvailPhys, told.ullAvailPageFile))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a key says: its virtual key, the unit that it carries, and its flags.
    fn said(key: &INPUT) -> (u16, u16, u32) {
        assert_eq!(key.r#type, INPUT_KEYBOARD);
        // SAFETY: the line above has made sure that this is a key.
        let key = unsafe { key.Anonymous.ki };
        assert_eq!((key.time, key.dwExtraInfo), (0, 0));
        (key.wVk.0, key.wScan, key.dwFlags.0)
    }

    #[test]
    fn a_letter_is_a_key_that_carries_it_and_a_letter_of_two_units_is_two_keys() {
        // "Ж" and an emoji, which is two units of UTF-16.
        let units: Vec<u16> = "Ж\u{1F600}".encode_utf16().collect();
        let keys: Vec<INPUT> = units.iter().flat_map(|unit| [letter(*unit, false), letter(*unit, true)]).collect();
        // Down and up for each unit, in the order of the text, with no virtual key: 4 is "the unit is a letter",
        // and 2 on top of it is "up".
        let expected = [(0, 0x416, 4), (0, 0x416, 6), (0, 0xD83D, 4), (0, 0xD83D, 6), (0, 0xDE00, 4), (0, 0xDE00, 6)];
        assert_eq!(keys.iter().map(said).collect::<Vec<_>>(), expected);
    }

    #[test]
    fn the_keys_for_a_line_break_and_for_paste_are_keys_of_a_keyboard() {
        assert_eq!(said(&key(VK_RETURN, false)), (0x0D, 0, 0));
        assert_eq!(said(&key(VK_RETURN, true)), (0x0D, 0, 2));
        assert_eq!(said(&key(VK_SHIFT, false)), (0x10, 0, 0));
        assert_eq!((said(&key(VK_CONTROL, false)), said(&key(VK_V, true))), ((0x11, 0, 0), (0x56, 0, 2)));
    }

    #[test]
    fn every_keyboard_is_asked_for_in_the_words_of_raw_input() {
        let [wanted] = keyboards(RIDEV_INPUTSINK, HWND_MESSAGE);
        assert_eq!((wanted.usUsagePage, wanted.usUsage, wanted.dwFlags.0), (1, 6, 0x100));
        // Taking it back needs the other flag and no window, or Windows refuses.
        let [gone] = keyboards(RIDEV_REMOVE, HWND::default());
        assert_eq!((gone.dwFlags.0, gone.hwndTarget), (1, HWND::default()));
    }
}
