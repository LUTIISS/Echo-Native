//! What a Mac is asked: the keys through an event tap, typing through key events of Quartz, the clipboard through
//! `NSPasteboard`, the displays through `NSScreen`, a window that floats through its `NSWindow`, the permissions
//! through the three checks that the system has, and the memory through the counts of the kernel.
//!
//! Everything that decides something is in the files next to this one, and is told there what the system has said.

use std::cell::{OnceCell, RefCell};
use std::ffi::{CStr, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::process::Command;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use dispatch2::DispatchQueue;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{NSObjectProtocol as _, ProtocolObject};
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::{
    NSEvent, NSPasteboard, NSPasteboardItem, NSPasteboardTypeString, NSPasteboardWriting, NSScreen,
    NSStatusWindowLevel, NSView, NSWindowCollectionBehavior,
};
use objc2_application_services::{AXIsProcessTrusted, AXIsProcessTrustedWithOptions, kAXTrustedCheckOptionPrompt};
use objc2_core_foundation::{
    CFBoolean, CFDictionary, CFMachPort, CFRetained, CFRunLoop, CFRunLoopMode, kCFRunLoopDefaultMode,
};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventMask, CGEventSource, CGEventSourceStateID, CGEventTapLocation,
    CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy, CGEventType, CGKeyCode, CGMouseButton,
    CGPreflightListenEventAccess, CGPreflightPostEventAccess, CGRequestListenEventAccess,
};
use objc2_foundation::{NSArray, NSData, NSRect, NSString};
use raw_window_handle::RawWindowHandle;

use crate::insert::{Clipboard, LineBreak, Lost, Pace, Stroke};
use crate::memory::{self, Memory, Pages};
use crate::permission::{self, Permission, State};
use crate::screen::{self, Desktop, Rect};
use crate::watch::{Feed, Key, Motion};

// The keys

/// How long the system gets to set up the tap. It needs milliseconds.
const PATIENCE: Duration = Duration::from_secs(3);
/// The first number of a mouse button among the keys that are no modifiers. Key codes end far below it.
const BUTTONS: u32 = 0x1_0000;

/// A thread that listens to the keys. Dropping it ends the thread.
pub(crate) struct Watching {
    stop: Arc<AtomicBool>,
    run_loop: RunLoop,
    ended: Receiver<()>,
    thread: Option<JoinHandle<()>>,
}

/// The run loop of the listening thread, in the hands of whoever ends it.
struct RunLoop(CFRetained<CFRunLoop>);

// SAFETY: the only thing that is done with it on another thread is `CFRunLoopStop`. Apple's Threading Programming
// Guide says in "Thread Safety and Run Loop Objects": "The functions in Core Foundation are generally thread-safe and
// can be called from any thread."
unsafe impl Send for RunLoop {}

impl Drop for Watching {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // The loop may be between two rounds, where a stop is forgotten. So it is told until the thread has gone.
        loop {
            self.run_loop.0.stop();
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
    let stop = Arc::new(AtomicBool::new(false));
    let (started, starting) = mpsc::channel();
    let (ending, ended) = mpsc::channel();
    let thread = std::thread::Builder::new().name("gestures".into()).spawn({
        let stop = stop.clone();
        move || {
            listen(feed, &stop, &started);
            drop(ending);
        }
    })?;
    let run_loop = starting.recv_timeout(PATIENCE).unwrap_or_else(|_| bail!("the system does not answer"))?;
    Ok(Watching { stop, run_loop, ended, thread: Some(thread) })
}

/// What the tap is given to call back with. It lives on the listening thread and is only touched there.
struct Heard {
    feed: RefCell<Feed>,
    /// The tap itself, for when the system has switched it off.
    tap: OnceCell<CFRetained<CFMachPort>>,
    /// This program, to tell the keys that Echo presses from the keys of the user.
    me: i64,
}

fn listen(feed: Feed, stop: &AtomicBool, started: &Sender<Result<RunLoop>>) {
    let heard = Heard { feed: RefCell::new(feed), tap: OnceCell::new(), me: i64::from(std::process::id()) };
    let kinds = [
        CGEventType::FlagsChanged,
        CGEventType::KeyDown,
        CGEventType::KeyUp,
        CGEventType::LeftMouseDown,
        CGEventType::LeftMouseUp,
        CGEventType::RightMouseDown,
        CGEventType::RightMouseUp,
        CGEventType::OtherMouseDown,
        CGEventType::OtherMouseUp,
    ];
    let mask = kinds.iter().fold(0, |mask: CGEventMask, kind| mask | (1 << kind.0));
    // A tap that only listens: a passive listener in the words of `CGEvent.h`, which cannot change an event or hold
    // it back, as an active filter can.
    // SAFETY: `told` is the function below, of the type that a tap calls. `heard` outlives the tap: the tap is ended
    // before this function returns, and the system calls back on this thread only, from the run loop further down.
    let tap = unsafe {
        CGEvent::tap_create(
            CGEventTapLocation::SessionEventTap,
            CGEventTapPlacement::TailAppendEventTap,
            CGEventTapOptions::ListenOnly,
            mask,
            Some(told),
            (&raw const heard).cast_mut().cast(),
        )
    };
    let Some(tap) = tap else {
        let _ = started.send(Err(anyhow!("the system does not let Echo listen to the keys")));
        return;
    };
    let (Some(source), Some(run_loop)) = (CFMachPort::new_run_loop_source(None, Some(&tap), 0), CFRunLoop::current())
    else {
        tap.invalidate();
        let _ = started.send(Err(anyhow!("the keys cannot be listened to on this thread")));
        return;
    };
    let _ = heard.tap.set(tap.clone());
    let mode = default_mode();
    run_loop.add_source(Some(&source), mode);
    CGEvent::tap_enable(&tap, true);
    // Whoever asked may have given up waiting. Then there is nobody to end this thread later, so it ends now.
    let is_wanted = started.send(Ok(RunLoop(run_loop.clone()))).is_ok();
    while is_wanted && !stop.load(Ordering::Relaxed) && !heard.feed.borrow().is_closed() {
        // Until a key comes, or until the moment that the recognizer has named. Nothing wakes this thread otherwise.
        let nap = heard.feed.borrow().nap(Instant::now());
        CFRunLoop::run_in_mode(mode, nap.map_or(FOREVER, |nap| nap.as_secs_f64()), true);
        heard.feed.borrow_mut().woke(Instant::now());
    }
    CGEvent::tap_enable(&tap, false);
    run_loop.remove_source(Some(&source), mode);
    tap.invalidate();
}

/// As long as `CFRunLoopRun` itself waits.
const FOREVER: f64 = 1.0e10;

fn default_mode() -> Option<&'static CFRunLoopMode> {
    // SAFETY: a constant of Core Foundation, which is there from the start of the program to its end.
    unsafe { kCFRunLoopDefaultMode }
}

/// Called by the system for every event of the kinds that the tap has asked for, on the listening thread.
///
/// # Safety
/// `heard` must be the `Heard` that the tap was made with, and still alive.
unsafe extern "C-unwind" fn told(
    _: CGEventTapProxy,
    kind: CGEventType,
    event: NonNull<CGEvent>,
    heard: *mut c_void,
) -> *mut CGEvent {
    // SAFETY: the caller vouches for `heard`.
    let heard = unsafe { &*heard.cast_const().cast::<Heard>() };
    // Nothing of this may fall back into the system's own code. A key that cannot be told is left out.
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if kind == CGEventType::TapDisabledByTimeout || kind == CGEventType::TapDisabledByUserInput {
            // No key at all: the system says that it has switched the tap off. The event is not looked at.
            heard.switched_off();
        } else {
            // SAFETY: for every kind that the tap has asked for, the system hands over an event that is alive
            // during this call.
            heard.take(kind, unsafe { event.as_ref() });
        }
    }));
    // A tap that only listens changes nothing, and what it returns is not looked at.
    event.as_ptr()
}

impl Heard {
    /// The system has stopped telling the keys, and nobody knows which ones went by since.
    fn switched_off(&self) {
        if let Some(tap) = self.tap.get() {
            CGEvent::tap_enable(tap, true);
        }
        self.feed.borrow_mut().lost(Instant::now());
    }

    fn take(&self, kind: CGEventType, event: &CGEvent) {
        let now = Instant::now();
        let mut feed = self.feed.borrow_mut();
        let number = |field: CGEventField| CGEvent::integer_value_field(Some(event), field);
        if number(CGEventField::EventSourceUnixProcessID) == self.me {
            // A key that Echo has pressed itself, while typing.
            return;
        }
        // "Roughly, nanoseconds since startup", says `CGEventTypes.h`. Only the spans between two of them are used.
        let at = Duration::from_nanos(CGEvent::timestamp(Some(event)));
        let key = Key::Other(number(CGEventField::KeyboardEventKeycode) as u32);
        let button = Key::Other(BUTTONS + number(CGEventField::MouseEventButtonNumber) as u32);
        match kind {
            CGEventType::FlagsChanged => {
                // Before a modifier counts as pressed alone, every other key that should be down is looked at. One
                // that came up inside a password field was never told.
                for key in feed.held() {
                    if !is_down(key) {
                        feed.is_up(key);
                    }
                }
                let key_code = number(CGEventField::KeyboardEventKeycode) as u16;
                feed.flags_changed(key_code, CGEvent::flags(Some(event)).0, at, now);
            }
            CGEventType::KeyDown => feed.key(key, Motion::Down, at, now),
            CGEventType::KeyUp => feed.key(key, Motion::Up, at, now),
            CGEventType::LeftMouseDown | CGEventType::RightMouseDown | CGEventType::OtherMouseDown => {
                feed.key(button, Motion::Down, at, now);
            }
            CGEventType::LeftMouseUp | CGEventType::RightMouseUp | CGEventType::OtherMouseUp => {
                feed.key(button, Motion::Up, at, now);
            }
            _ => {}
        }
    }
}

/// Whether the system has a key or a button as down. Modifiers are not asked about: every change of one of them
/// says which of them are down.
fn is_down(key: Key) -> bool {
    let everything = CGEventSourceStateID::CombinedSessionState;
    match key {
        Key::Modifier(..) => true,
        Key::Other(button) if button >= BUTTONS => {
            CGEventSource::button_state(everything, CGMouseButton(button - BUTTONS))
        }
        Key::Other(key_code) => CGEventSource::key_state(everything, key_code as CGKeyCode),
    }
}

// SAFETY: the function is declared as `CarbonEventsCore.h` has it: it takes nothing and returns a `Boolean`, which
// is one byte.
#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    /// `CarbonEventsCore.h`: "Indicates whether secure event input is currently enabled", in this program or any
    /// other.
    fn IsSecureEventInputEnabled() -> u8;
}

pub(crate) fn keys_are_hidden() -> bool {
    // SAFETY: the function takes nothing and returns a `Boolean`. Its header calls it not thread safe, which is why
    // the caller is told to ask on the main thread.
    unsafe { IsSecureEventInputEnabled() != 0 }
}

// Typing

/// How many units of UTF-16 Echo gives one key. The `enigo` crate found that a key loses whatever goes beyond 20
/// (its issue 68). A key of macOS 27 keeps thousands, as far as the key itself can be asked. What arrives in a
/// program nobody has measured, and pieces of 20 cost nothing.
pub(crate) const UNITS_AT_ONCE: usize = 20;
/// `kVK_Return` and `kVK_ANSI_V` of `Events.h`.
const RETURN: CGKeyCode = 36;
const V: CGKeyCode = 9;

pub(crate) fn type_out(strokes: &[Stroke], line_break: LineBreak, pause: Duration) -> Result<()> {
    let source = source()?;
    for stroke in strokes {
        match (stroke, line_break) {
            // The key code is of no meaning next to the letters. Zero is what `enigo` and others send.
            (Stroke::Text(units), _) => press(&source, 0, CGEventFlags::empty(), units)?,
            (Stroke::LineBreak, LineBreak::Enter) => press(&source, RETURN, CGEventFlags::empty(), &[])?,
            (Stroke::LineBreak, LineBreak::ShiftEnter) => press(&source, RETURN, CGEventFlags::MaskShift, &[])?,
        }
        std::thread::sleep(pause);
    }
    Ok(())
}

/// Where Echo's keys come from. Its state is its own: `CGEventSource.h` has it for programs that "generate and
/// track event source state independent of other processes", so a modifier that the user holds is not mixed into
/// the keys, and the keys do not change what the system believes about the keyboard.
fn source() -> Result<CFRetained<CGEventSource>> {
    CGEventSource::new(CGEventSourceStateID::Private).context("the system gives Echo no source for keys")
}

/// A key going down or up, with the modifiers that it says are held and the letters that it carries.
fn key_event(
    source: &CGEventSource,
    key: CGKeyCode,
    is_down: bool,
    flags: CGEventFlags,
    letters: &[u16],
) -> Result<CFRetained<CGEvent>> {
    let event = CGEvent::new_keyboard_event(Some(source), key, is_down).context("the system makes no key for Echo")?;
    CGEvent::set_flags(Some(&event), flags);
    if !letters.is_empty() {
        // SAFETY: `letters` are that many units of UTF-16, and the event copies them.
        unsafe { CGEvent::keyboard_set_unicode_string(Some(&event), letters.len() as _, letters.as_ptr()) };
    }
    Ok(event)
}

/// Presses a key and lets it go, where the keys of a keyboard enter the system.
fn press(source: &CGEventSource, key: CGKeyCode, flags: CGEventFlags, letters: &[u16]) -> Result<()> {
    for is_down in [true, false] {
        let event = key_event(source, key, is_down, flags, letters)?;
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
    }
    Ok(())
}

// The clipboard

/// What nspasteboard.org asks programs to put next to content that stays for a moment only, and next to content
/// that the user did not copy. Programs that keep a history of the clipboard leave both out.
const PASSING: &str = "org.nspasteboard.TransientType";
const NOT_COPIED: &str = "org.nspasteboard.AutoGeneratedType";

/// How long the programs that own what is on the clipboard get to hand it over. One that does not answer costs
/// two and a half seconds for every kind of data that it has promised.
const PATIENCE_WITH_OWNERS: Duration = Duration::from_secs(1);

/// What became of the look at the clipboard before a paste.
enum Earlier {
    /// Everything that was on it. Nothing, if it was empty.
    Copied(Vec<Retained<NSPasteboardItem>>),
    /// The system would have asked the user.
    NotAllowed,
    /// Its owner took too long.
    Unreadable,
}

thread_local! {
    /// What was on the clipboard before the paste that is going on. Only the main thread has one.
    static EARLIER: RefCell<Option<Earlier>> = const { RefCell::new(None) };
}

pub(crate) fn paste(text: &str, pace: &Pace) -> Result<Clipboard> {
    let source = source()?;
    let text = text.to_owned();
    let taken = move || {
        autoreleasepool(|_| {
            let board = NSPasteboard::generalPasteboard();
            let earlier = look(&board);
            let ours = put(&board, &text)?;
            EARLIER.set(Some(earlier));
            Ok(ours)
        })
    };
    let ours: Result<isize> = on_main(PATIENCE_WITH_THE_WINDOW, taken)
        .context("the window of Echo is busy, so the clipboard was left alone")?;
    let ours = ours?;
    std::thread::sleep(pace.before_paste);
    let pressed = press(&source, V, CGEventFlags::MaskCommand, &[]);
    if pressed.is_ok() {
        std::thread::sleep(pace.after_paste);
    }
    let given_back = move || {
        autoreleasepool(|_| {
            let earlier = EARLIER.take().unwrap_or(Earlier::Unreadable);
            give_back(&NSPasteboard::generalPasteboard(), ours, earlier)
        })
    };
    // A window that is busy for this long leaves the text on the clipboard.
    let clipboard = on_main(PATIENCE_WITH_THE_WINDOW, given_back).unwrap_or(Clipboard::Lost(Lost::Unreadable));
    // Keys that could not be pressed are an error, and the clipboard has what it had all the same.
    pressed.map(|()| clipboard)
}

pub(crate) fn copy(text: &str) -> Result<()> {
    let text = text.to_owned();
    let copied = move || autoreleasepool(|_| keep(&NSPasteboard::generalPasteboard(), &text));
    on_main(PATIENCE_WITH_THE_WINDOW, copied).context("the window of Echo is busy, so the clipboard was left alone")?
}

/// How long the main thread gets to take up a piece of work with the clipboard.
const PATIENCE_WITH_THE_WINDOW: Duration = Duration::from_secs(2);

/// Does a piece of work on the main thread and waits for it. `None` when the main thread does not get to it in
/// time: then the work is never done.
///
/// The clipboard of AppKit is no place for two threads at once. Two tests that used clipboards of their own side by
/// side crashed inside AppKit, in its table of conversions between kinds of data. And the main thread of Echo uses
/// the clipboard whenever the user copies or pastes in the window.
fn on_main<T: Send + 'static>(patience: Duration, work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    const WAITING: u8 = 0;
    const BEGUN: u8 = 1;
    const GIVEN_UP: u8 = 2;
    if MainThreadMarker::new().is_some() {
        return Some(work());
    }
    let state = Arc::new(AtomicU8::new(WAITING));
    let (answer, answered) = mpsc::channel();
    DispatchQueue::main().exec_async({
        let state = state.clone();
        move || {
            // Whoever asked may have gone on without an answer. Then the work would come at a moment that nobody
            // expects it.
            if state.compare_exchange(WAITING, BEGUN, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
                let _ = answer.send(work());
            }
        }
    });
    if let Ok(done) = answered.recv_timeout(patience) {
        return Some(done);
    }
    match state.compare_exchange(WAITING, GIVEN_UP, Ordering::SeqCst, Ordering::SeqCst) {
        Ok(_) => None,
        // It has begun in this very moment, and its end is near.
        Err(_) => answered.recv().ok(),
    }
}

/// Copies what is on the clipboard, if that takes no question to the user.
fn look(board: &NSPasteboard) -> Earlier {
    match may_read(board).then(|| contents(board)) {
        None => Earlier::NotAllowed,
        Some(None) => Earlier::Unreadable,
        // A first look can make the system ask the user. Whatever the user says, the system answers "ask" from
        // then on. So an empty clipboard is only believed when the system still says that Echo may read.
        Some(Some(items)) if items.is_empty() && !may_read(board) => Earlier::NotAllowed,
        Some(Some(items)) => Earlier::Copied(items),
    }
}

/// What the clipboard says about itself, in the numbers of `NSPasteboardAccessBehavior`. `None` before macOS 15.4.
fn behavior(board: &NSPasteboard) -> Option<isize> {
    board.respondsToSelector(sel!(accessBehavior)).then(|| board.accessBehavior().0)
}

fn may_read(board: &NSPasteboard) -> bool {
    permission::clipboard(behavior(board)) == State::Allowed
}

/// What Echo has written when it last gave a clipboard its content back.
///
/// As long as the count stands, those items are still there and Echo is their owner. AppKit then lists more kinds
/// than were written: conversions that it offers in Echo's name, such as plain text for formatted text. They are
/// left out of the next copy. Copied, they would be written as kinds of their own, and pile up with every paste.
/// They come back by themselves when the item is written again.
struct GivenBack {
    /// The name of the clipboard.
    board: String,
    /// Its count from then on.
    count: isize,
    /// For every item the kinds of data that it got.
    kinds: Vec<Vec<String>>,
}

static GIVEN_BACK: Mutex<Option<GivenBack>> = Mutex::new(None);

fn given_back(board: &NSPasteboard) -> Option<Vec<Vec<String>>> {
    let known = GIVEN_BACK.lock().unwrap_or_else(PoisonError::into_inner);
    let known = known.as_ref()?;
    (known.board == board.name().to_string() && known.count == board.changeCount()).then(|| known.kinds.clone())
}

/// A copy of everything on the clipboard: every item with every kind of data that it has. What a program has only
/// promised is fetched here, from that program. `None` when that takes too long.
fn contents(board: &NSPasteboard) -> Option<Vec<Retained<NSPasteboardItem>>> {
    let started = Instant::now();
    let written = given_back(board);
    let mut copies = Vec::new();
    for (number, item) in board.pasteboardItems().iter().flatten().enumerate() {
        let copy = NSPasteboardItem::new();
        let mut has_data = false;
        for kind in item.types() {
            let is_offered_by_appkit = written
                .as_ref()
                .is_some_and(|items| !items.get(number).is_some_and(|kinds| kinds.contains(&kind.to_string())));
            if is_offered_by_appkit {
                continue;
            }
            if let Some(data) = item.dataForType(&kind) {
                has_data |= copy.setData_forType(&data, &kind);
            }
            if started.elapsed() > PATIENCE_WITH_OWNERS {
                return None;
            }
        }
        if has_data {
            copies.push(copy);
        }
    }
    Some(copies)
}

/// Puts a text on the clipboard, in the place of everything that was there.
fn keep(board: &NSPasteboard, text: &str) -> Result<()> {
    board.clearContents();
    // SAFETY: a constant of AppKit, which is there from the start of the program to its end.
    let plain = unsafe { NSPasteboardTypeString };
    if !board.setString_forType(&NSString::from_str(text), plain) {
        bail!("the system does not take the text on the clipboard");
    }
    Ok(())
}

/// Puts a text on the clipboard, marked as passing. Returns the count that the clipboard has from then on, by
/// which a later change is seen.
fn put(board: &NSPasteboard, text: &str) -> Result<isize> {
    keep(board, text)?;
    board.setData_forType(Some(&NSData::new()), &NSString::from_str(PASSING));
    Ok(board.changeCount())
}

/// Puts back what [`contents`] has copied, unless somebody has put something newer there since [`put`].
fn give_back(board: &NSPasteboard, ours: isize, earlier: Earlier) -> Clipboard {
    if board.changeCount() != ours {
        return Clipboard::Newer;
    }
    let items = match earlier {
        Earlier::Copied(items) => items,
        Earlier::NotAllowed => return Clipboard::Lost(Lost::NotAllowed),
        Earlier::Unreadable => return Clipboard::Lost(Lost::Unreadable),
    };
    board.clearContents();
    let Some(first) = items.first() else { return Clipboard::Empty };
    first.setData_forType(&NSData::new(), &NSString::from_str(NOT_COPIED));
    let kinds: Vec<Vec<String>> =
        items.iter().map(|item| item.types().iter().map(|kind| kind.to_string()).collect()).collect();
    let written: Vec<_> = items.into_iter().map(ProtocolObject::<dyn NSPasteboardWriting>::from_retained).collect();
    if !board.writeObjects(&NSArray::from_retained_slice(&written)) {
        return Clipboard::Lost(Lost::Unreadable);
    }
    let given_back = GivenBack { board: board.name().to_string(), count: board.changeCount(), kinds };
    *GIVEN_BACK.lock().unwrap_or_else(PoisonError::into_inner) = Some(given_back);
    Clipboard::Restored
}

// The displays

pub(crate) fn desktop() -> Result<Desktop> {
    let main = MainThreadMarker::new().context("on a Mac the displays are asked about on the main thread")?;
    let rect =
        |rect: NSRect| Rect { x: rect.origin.x, y: rect.origin.y, width: rect.size.width, height: rect.size.height };
    autoreleasepool(|_| {
        let screens = NSScreen::screens(main);
        let told = |screen: Retained<NSScreen>| {
            (rect(screen.frame()), rect(screen.visibleFrame()), screen.backingScaleFactor())
        };
        let screens: Vec<(Rect, Rect, f64)> = screens.iter().map(told).collect();
        let pointer = NSEvent::mouseLocation();
        Ok(screen::from_cocoa(&screens, (pointer.x, pointer.y)))
    })
}

// A window that floats

/// Where a floating window is: on every Space, also beside a window in full screen, and where it was put when
/// Mission Control moves the others. `NSWindow.h` allows one of each of its groups, and these are of three.
const EVERYWHERE: NSWindowCollectionBehavior = NSWindowCollectionBehavior::CanJoinAllSpaces
    .union(NSWindowCollectionBehavior::FullScreenAuxiliary)
    .union(NSWindowCollectionBehavior::Stationary);

pub(crate) fn float(window: RawWindowHandle) -> Result<()> {
    let RawWindowHandle::AppKit(handle) = window else { bail!("this is no window of a Mac") };
    MainThreadMarker::new().context("on a Mac a window is only touched on the main thread")?;
    // SAFETY: the handle is lent by whoever owns the window, for as long as this call lasts, and what it holds is
    // the address of the view of that window, an `NSView` that is alive. Views may only be used on the main
    // thread, and the line above has made sure that this is it.
    let view: &NSView = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    autoreleasepool(|_| {
        let window = view.window().context("the view is in no window yet")?;
        // Only what differs is written, so that asking in every step does nothing.
        if window.collectionBehavior() != EVERYWHERE {
            window.setCollectionBehavior(EVERYWHERE);
        }
        // Above the Dock (20) and the menu bar (24), below a menu that is open (101).
        if window.level() != NSStatusWindowLevel {
            window.setLevel(NSStatusWindowLevel);
        }
        Ok(())
    })
}

// The permissions

pub(crate) fn permission(permission: Permission) -> State {
    // SAFETY: the function takes nothing, returns a `Boolean` and shows nothing.
    let is_trusted = || unsafe { AXIsProcessTrusted() };
    match permission {
        Permission::Typing => permission::typing(is_trusted(), CGPreflightPostEventAccess()),
        Permission::Watching => permission::watching(is_trusted(), CGPreflightListenEventAccess()),
        Permission::Clipboard => {
            let asked = || autoreleasepool(|_| permission::clipboard(behavior(&NSPasteboard::generalPasteboard())));
            // A main thread that is busy cannot say. The careful answer is the one that reads nothing.
            on_main(PATIENCE_WITH_A_QUESTION, asked).unwrap_or(State::Asks)
        }
    }
}

/// How long the main thread gets for a question that has to be answered at once.
const PATIENCE_WITH_A_QUESTION: Duration = Duration::from_millis(300);

pub(crate) fn ask(permission: Permission) {
    match permission {
        Permission::Typing => {
            // SAFETY: a constant of the system, which is there from the start of the program to its end.
            let prompt = unsafe { kAXTrustedCheckOptionPrompt };
            let options = CFDictionary::from_slices(&[prompt], &[CFBoolean::new(true)]);
            // SAFETY: the options are the one key that `AXUIElement.h` names, with the boolean that it asks for.
            unsafe { AXIsProcessTrustedWithOptions(Some(options.as_ref())) };
        }
        Permission::Watching => {
            CGRequestListenEventAccess();
        }
        Permission::Clipboard => {
            let looked = || {
                autoreleasepool(|_| {
                    // SAFETY: a constant of AppKit, which is there from the start of the program to its end.
                    let plain = unsafe { NSPasteboardTypeString };
                    // The look is the question: a system that guards the clipboard asks the user now. What is there
                    // is not kept.
                    let _ = NSPasteboard::generalPasteboard().stringForType(plain);
                });
            };
            let _ = on_main(PATIENCE_WITH_THE_WINDOW, looked);
        }
    }
}

pub(crate) fn open_settings(permission: Permission) -> Result<()> {
    let address = permission::settings_address(permission);
    let opened = Command::new("/usr/bin/open").arg(&address).status().context("cannot start `open`")?;
    if !opened.success() {
        bail!("the system does not open its settings at {address}");
    }
    Ok(())
}

// The memory

pub(crate) fn memory() -> Result<Memory> {
    let total = setting(c"hw.memsize")?;
    let level = setting(c"kern.memorystatus_vm_pressure_level").ok().and_then(|level| i32::try_from(level).ok());
    Ok(memory::mac(total, &pages()?, level))
}

/// What the kernel counts, as the tool `vm_stat` prints it.
fn pages() -> Result<Pages> {
    // The pages of the kernel, which are the ones that it counts in. A program under Rosetta has smaller ones.
    let size = setting(c"vm.pagesize")?;
    // SAFETY: zeroes are a valid `vm_statistics64`, which is nothing but numbers.
    let mut counted: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
    let mut length = libc::HOST_VM_INFO64_COUNT;
    // SAFETY: `counted` has room for `length` numbers of 32 bits, which is what the kernel is told. A kernel that
    // counts less fills less and says so in `length`, and one that counts more stops at `length`. The port of the
    // host is given back after the call, as every name that `mach_host_self` hands out has to be.
    let status = unsafe {
        let host = mach2::mach_init::mach_host_self();
        let status = libc::host_statistics64(host, libc::HOST_VM_INFO64, (&raw mut counted).cast(), &raw mut length);
        mach2::mach_port::mach_port_deallocate(mach2::traps::mach_task_self(), host);
        status
    };
    if status != libc::KERN_SUCCESS {
        bail!("the system does not tell how its memory is used: error {status}");
    }
    Ok(Pages {
        size,
        free: counted.free_count.into(),
        active: counted.active_count.into(),
        inactive: counted.inactive_count.into(),
        file_backed: counted.external_page_count.into(),
        purgeable: counted.purgeable_count.into(),
        compressor: counted.compressor_page_count.into(),
    })
}

/// A number that the kernel keeps under a name, of 32 or 64 bits.
fn setting(name: &CStr) -> Result<u64> {
    let mut number = [0u8; 8];
    let mut size = number.len();
    // SAFETY: `name` ends with a zero, and `number` has room for `size` bytes. The kernel writes no more than that
    // and says in `size` how many it wrote. Nothing is set.
    let status = unsafe {
        libc::sysctlbyname(name.as_ptr(), number.as_mut_ptr().cast(), &raw mut size, std::ptr::null_mut(), 0)
    };
    match (status, size) {
        (0, 8) => Ok(u64::from_ne_bytes(number)),
        (0, 4) => Ok(u64::from(u32::from_ne_bytes([number[0], number[1], number[2], number[3]]))),
        _ => bail!("the system does not tell {}", name.to_string_lossy()),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::MutexGuard;

    use super::*;

    /// The letters that a key carries, read back from it.
    fn letters(event: &CGEvent) -> Vec<u16> {
        let mut read = [0u16; 64];
        let mut length = 0;
        // SAFETY: `read` has room for the 64 units that are asked for, and `length` is a place for their number.
        unsafe {
            CGEvent::keyboard_get_unicode_string(Some(event), read.len() as _, &raw mut length, read.as_mut_ptr())
        };
        read[..length as usize].to_vec()
    }

    #[test]
    fn a_key_takes_as_many_letters_as_echo_gives_it_at_once_in_any_language() {
        let source = source().unwrap();
        // Twenty units: ten letters and five emoji of two units each. Nothing here is sent anywhere.
        let text = "Привет, Жё\u{1F600}\u{1F44D}\u{1F3FD}\u{1F1F7}\u{1F1FA}";
        let units: Vec<u16> = text.encode_utf16().collect();
        assert_eq!(units.len(), UNITS_AT_ONCE);
        for is_down in [true, false] {
            let event = key_event(&source, 0, is_down, CGEventFlags::empty(), &units).unwrap();
            assert_eq!(String::from_utf16(&letters(&event)).unwrap(), text);
            assert_eq!(CGEvent::flags(Some(&event)), CGEventFlags::empty(), "no modifier is said to be held");
        }
        // What the system does with more than that is its own business, and the reason for the pieces: it says here
        // how many it kept.
        let longer: Vec<u16> = "a".repeat(40).encode_utf16().collect();
        let event = key_event(&source, 0, true, CGEventFlags::empty(), &longer).unwrap();
        println!("of 40 units a key of this system keeps {}", letters(&event).len());
    }

    #[test]
    fn the_keys_for_a_line_break_and_for_paste_are_the_ones_of_a_keyboard_with_their_modifier() {
        let source = source().unwrap();
        let read = |event: &CGEvent| {
            let key = CGEvent::integer_value_field(Some(event), CGEventField::KeyboardEventKeycode);
            (key, CGEvent::flags(Some(event)))
        };
        let enter = key_event(&source, RETURN, true, CGEventFlags::empty(), &[]).unwrap();
        assert_eq!(read(&enter), (36, CGEventFlags::empty()));
        let soft = key_event(&source, RETURN, true, CGEventFlags::MaskShift, &[]).unwrap();
        assert_eq!(read(&soft), (36, CGEventFlags::MaskShift));
        let paste = key_event(&source, V, false, CGEventFlags::MaskCommand, &[]).unwrap();
        assert_eq!(read(&paste), (9, CGEventFlags::MaskCommand));
        // Echo's keys name Echo, which is how the listening thread leaves them out.
        let from = CGEvent::integer_value_field(Some(&paste), CGEventField::EventSourceUnixProcessID);
        assert_eq!(from, i64::from(std::process::id()));
    }

    /// A clipboard that no program looks at, for a test of its own. The real one is never touched.
    ///
    /// One test at a time has one: AppKit does not bear two threads at its clipboards, which is why Echo goes to
    /// the main thread for the real one.
    struct Private(
        Retained<NSPasteboard>,
        #[expect(dead_code, reason = "keeps other tests waiting")] MutexGuard<'static, ()>,
    );

    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    impl Private {
        fn new() -> Self {
            let alone = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
            Self(NSPasteboard::pasteboardWithUniqueName(), alone)
        }
    }

    impl Drop for Private {
        fn drop(&mut self) {
            // SAFETY: `releaseGlobally` is a method of `NSPasteboard` that takes nothing and returns nothing. It
            // gives up what the system keeps for a clipboard with a name of its own.
            let _: () = unsafe { objc2::msg_send![&*self.0, releaseGlobally] };
        }
    }

    fn plain() -> &'static NSString {
        // SAFETY: a constant of AppKit, which is there from the start of the program to its end.
        unsafe { NSPasteboardTypeString }
    }

    fn kinds(item: &NSPasteboardItem) -> Vec<String> {
        item.types().iter().map(|kind| kind.to_string()).collect()
    }

    const RICH: &str = "public.rtf";
    const OWN: &str = "com.example.cells";

    /// Two rows that were copied from a table: text, its formatting, and a kind of the program's own.
    fn rows() -> [(&'static str, &'static [u8], Vec<u8>); 2] {
        [("Первая строка", b"{\\rtf1 one}", vec![0, 255, 7]), ("Вторая", b"{\\rtf1 two}", Vec::new())]
    }

    fn copied_rows() -> Vec<Retained<NSPasteboardItem>> {
        let item = |(text, formatted, cells): (&str, &[u8], Vec<u8>)| {
            let item = NSPasteboardItem::new();
            item.setString_forType(&NSString::from_str(text), plain());
            item.setData_forType(&NSData::with_bytes(formatted), &NSString::from_str(RICH));
            item.setData_forType(&NSData::with_bytes(&cells), &NSString::from_str(OWN));
            item
        };
        rows().into_iter().map(item).collect()
    }

    fn has_the_rows(board: &NSPasteboard) {
        let items = board.pasteboardItems().unwrap();
        assert_eq!(items.len(), 2);
        for (item, (text, formatted, cells)) in items.iter().zip(rows()) {
            assert_eq!(item.stringForType(plain()).unwrap().to_string(), text);
            assert_eq!(item.dataForType(&NSString::from_str(RICH)).unwrap().to_vec(), formatted);
            assert_eq!(item.dataForType(&NSString::from_str(OWN)).unwrap().to_vec(), cells);
        }
    }

    #[test]
    fn a_clipboard_gets_back_every_item_with_every_kind_of_data_it_had() {
        autoreleasepool(|_| {
            let board = Private::new();
            let board = &*board.0;
            let Ok(ours) = put(board, "надиктованный текст") else {
                // A computer without a session of a user has no clipboards at all.
                return println!("no clipboard here");
            };
            // What the program in front would paste, and what a clipboard manager is asked to leave alone.
            assert_eq!(board.stringForType(plain()).unwrap().to_string(), "надиктованный текст");
            let passing = NSString::from_str(PASSING);
            assert!(board.types().unwrap().containsObject(&passing));

            assert_eq!(give_back(board, ours, Earlier::Copied(copied_rows())), Clipboard::Restored);
            has_the_rows(board);
            assert!(!board.types().unwrap().containsObject(&passing));

            // The next paste finds what Echo itself has put back. It is copied again: every kind that was written,
            // and none of the conversions that AppKit offers on top, which would only pile up.
            let earlier = contents(board).unwrap();
            let written = [
                vec![plain().to_string(), RICH.to_owned(), OWN.to_owned(), NOT_COPIED.to_owned()],
                vec![plain().to_string(), RICH.to_owned(), OWN.to_owned()],
            ];
            assert_eq!(earlier.iter().map(|item| kinds(item)).collect::<Vec<_>>(), written);
            let ours = put(board, "ещё текст").unwrap();
            assert_eq!(give_back(board, ours, Earlier::Copied(earlier)), Clipboard::Restored);
            has_the_rows(board);
        });
    }

    #[test]
    fn a_clipboard_that_was_empty_is_empty_again_and_one_that_was_not_read_keeps_the_text() {
        autoreleasepool(|_| {
            let board = Private::new();
            let board = &*board.0;
            board.clearContents();
            let earlier = contents(board).unwrap();
            assert!(earlier.is_empty());
            let Ok(ours) = put(board, "текст") else { return println!("no clipboard here") };
            assert_eq!(give_back(board, ours, Earlier::Copied(earlier)), Clipboard::Empty);
            assert_eq!(board.stringForType(plain()), None);
            assert!(contents(board).unwrap().is_empty());

            // The system would have asked the user, or the owner of the content did not answer: nothing was
            // copied, and the text stays where it is.
            for (earlier, lost) in [(Earlier::NotAllowed, Lost::NotAllowed), (Earlier::Unreadable, Lost::Unreadable)] {
                let ours = put(board, "текст").unwrap();
                assert_eq!(give_back(board, ours, earlier), Clipboard::Lost(lost));
                assert_eq!(board.stringForType(plain()).unwrap().to_string(), "текст");
            }

            // The user copies something while the program in front is still pasting. That is theirs and stays.
            let ours = put(board, "текст").unwrap();
            board.clearContents();
            board.setString_forType(&NSString::from_str("новое"), plain());
            assert_eq!(give_back(board, ours, Earlier::Copied(copied_rows())), Clipboard::Newer);
            assert_eq!(board.stringForType(plain()).unwrap().to_string(), "новое");
        });
    }

    #[test]
    fn a_text_that_is_only_copied_stays_on_the_clipboard_like_anything_the_user_copies() {
        autoreleasepool(|_| {
            let board = Private::new();
            let board = &*board.0;
            board.clearContents();
            let rows: Vec<_> =
                copied_rows().into_iter().map(ProtocolObject::<dyn NSPasteboardWriting>::from_retained).collect();
            board.writeObjects(&NSArray::from_retained_slice(&rows));
            if keep(board, "надиктованный текст ").is_err() {
                return println!("no clipboard here");
            }
            assert_eq!(board.stringForType(plain()).unwrap().to_string(), "надиктованный текст ");
            // Nothing asks a clipboard manager to look away: the user will want to find the text there.
            let kinds: Vec<String> = board.types().unwrap().iter().map(|kind| kind.to_string()).collect();
            assert!(!kinds.iter().any(|kind| kind == PASSING || kind == NOT_COPIED), "{kinds:?}");
            assert_eq!(board.pasteboardItems().unwrap().len(), 1, "what was there before is gone, as after a copy");
        });
    }

    #[test]
    fn the_pages_of_the_kernel_are_read_as_the_tool_of_the_system_prints_them() {
        let Ok(printed) = Command::new("/usr/bin/vm_stat").output() else { return println!("no vm_stat here") };
        let counted = pages().unwrap();
        let printed = String::from_utf8_lossy(&printed.stdout).into_owned();
        // "Pages active:    284656." and its like, and the size of a page in the first line.
        let number =
            |words: &str| -> u64 { words.chars().filter(char::is_ascii_digit).collect::<String>().parse().unwrap() };
        let line = |name: &str| number(printed.lines().find_map(|line| line.strip_prefix(name)).unwrap_or(name));
        assert_eq!(counted.size, number(printed.lines().next().unwrap()), "{printed}");
        let said = [
            ("free", counted.free, line("Pages free:") + line("Pages speculative:")),
            ("active", counted.active, line("Pages active:")),
            ("inactive", counted.inactive, line("Pages inactive:")),
            ("with files", counted.file_backed, line("File-backed pages:")),
            ("given up", counted.purgeable, line("Pages purgeable:")),
            ("in the compressor", counted.compressor, line("Pages occupied by compressor:")),
        ];
        // The two looks are a moment apart, memory moves, and the kernel answers whoever asks often with what it
        // said a moment ago. A number of another kind is further off than a fiftieth of all memory.
        let near = setting(c"hw.memsize").unwrap() / counted.size / 50;
        for (what, counted, printed) in said {
            assert!(counted.abs_diff(printed) <= near, "{what}: {counted} pages here, {printed} in vm_stat");
        }
    }

    #[test]
    fn the_kernel_tells_its_numbers_by_name_and_says_so_when_it_has_none() {
        let total = setting(c"hw.memsize").unwrap();
        assert!(total >= 1 << 30, "{total} bytes of memory");
        let page = setting(c"vm.pagesize").unwrap();
        assert!(page == 4_096 || page == 16_384, "a page of {page} bytes");
        let error = setting(c"echo.no.such.number").unwrap_err();
        assert_eq!(error.to_string(), "the system does not tell echo.no.such.number");
    }
}
