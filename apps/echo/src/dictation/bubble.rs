//! The bubble above the Dock: the sign that Echo listens.
//!
//! It is a process of its own, the same program started with `--bubble`. A window of the main process is not drawn
//! while Echo's window is covered, which is where it is during a dictation, and a window of Echo could take the
//! keyboard away from the program that the text is meant for.
//!
//! The main process tells it what to show: one line of JSON for every [`Picture`], through its standard input.
//! When that closes, the bubble ends, so it never outlives Echo. [`Helper`] starts it when there is something to
//! show for the first time, and again when it has died.
//!
//! # Its window
//!
//! Most of it is asked of winit through egui. What winit has no word for is asked of the system itself by
//! `echo_keys::floating`, in every step of the window. What the two give, as the sources of eframe 0.38,
//! egui-winit 0.38 and winit 0.30 say:
//!
//! - **It does not take the keyboard.** On a Mac the process is an accessory (`ActivationPolicy::Accessory`) that
//!   never activates itself, so its window is ordered to the front of a program that is not in front. On Windows
//!   a window that was made inactive is shown with `SW_SHOWNOACTIVATE` every time, and `floating` makes it one
//!   that is never the active window.
//! - **It is not in the Dock, not in the taskbar and not in Alt+Tab**: the accessory has no Dock icon, Windows is
//!   asked to leave the window out of the taskbar (`with_taskbar`), and `floating` makes it a tool window. On a
//!   Mac winit says "accessory" when the process has launched, so an icon may flash in the Dock before that.
//! - **It is where the user works.** winit puts it above other windows of the same Space and sets no collection
//!   behaviour. `floating` lets it join every Space and stand beside a window in full screen, at the level of
//!   status items. The system allows that only to an accessory, which this process is.
//! - **Windows forgets, so it is asked again.** winit writes every style of its window anew from what it knows,
//!   each time the window is shown, hidden or changed (`window_state.rs`, `apply_diff`). A tool window that is
//!   asked for once is an ordinary one again with the next dictation. So `floating` is asked in every step, and
//!   changes something only when a style is missing: for one step after the bubble has appeared it is an
//!   ordinary window that nothing activates.
//! - **Clicks go through it** (`with_mouse_passthrough`), so it can never be activated by one either.
//! - **It is transparent where the system allows it.** A Mac does. On Windows the surface of wgpu is usually
//!   opaque. So the window is exactly as large as the pill and its ground has the colour of the pill: without
//!   transparency the bubble has square corners and is otherwise the same.
//!
//! Nobody has seen it on a real screen yet. The drawing is tested as pictures (`tests/dictation.rs`), what the
//! window is told to do as a list of orders ([`Stage`]), and the process with a stand-in in its place.

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use echo_core::tools::command;
use echo_keys::watch::{Gesture, Modifier, Trigger};
use egui::{Align2, Context, Pos2, Rect, Stroke, StrokeKind, Ui, Vec2, ViewportCommand, pos2, vec2};
use serde::{Deserialize, Serialize};

use super::Phase;
use crate::i18n::{Language, Strings};
use crate::theme::{self, IconStyle, Weight, colors, font, icons, mono, radius};
use crate::widgets;

/// What the program is started with to be the bubble.
pub const ARGUMENT: &str = "--bubble";
/// The bubble while a dictation goes on, and for its result.
pub const PILL: Vec2 = vec2(232.0, 40.0);
/// The thin strip that waits.
pub const STRIP: Vec2 = vec2(48.0, 10.0);
/// Between the bubble and the Dock.
pub const ABOVE: f32 = 12.0;

/// What is left and right of the content of the pill, and between its parts.
const LEFT: f32 = 12.0;
const RIGHT: f32 = 10.0;
const BETWEEN: f32 = 8.0;
const ICON: f32 = 16.0;
/// The sign of a result and the size of its words. A little smaller than the microphone and than the mockup's
/// words: "Скопировано. Вставьте Ctrl+V" has to fit.
const RESULT_ICON: f32 = 14.0;
const WORDS: f32 = 12.0;
/// The wave: so many bars, each this wide and this far from the next, from the smallest height to the largest.
const BARS: usize = 14;
const BAR: f32 = 2.0;
const HEIGHTS: std::ops::RangeInclusive<f32> = 4.0..=18.0;

/// Everything that the bubble shows at one moment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Picture {
    pub phase: Phase,
    /// Between dictations the thin strip stays. Without it there is nothing to see then.
    pub strip: bool,
    /// How loud the microphone is, from 0 to 1.
    pub level: f32,
    pub seconds: u32,
    pub sign: Sign,
    /// The language of the words, by its code.
    pub language: String,
    pub dark: bool,
}

impl Picture {
    /// Whether there is anything to see.
    pub fn is_seen(&self) -> bool {
        self.size().is_some()
    }

    /// How large the bubble is. `None` when there is nothing to see.
    pub fn size(&self) -> Option<Vec2> {
        match self.phase {
            Phase::Idle if self.strip => Some(STRIP),
            Phase::Idle => None,
            _ => Some(PILL),
        }
    }

    /// The picture as the line that goes to the helper process.
    pub fn line(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// The picture that a line stands for. `None` for a line that is none.
    pub fn read(line: &str) -> Option<Self> {
        serde_json::from_str(line).ok()
    }

    /// Before anybody has said what to show.
    fn nothing() -> Self {
        Self {
            phase: Phase::Idle,
            strip: false,
            level: 0.0,
            seconds: 0,
            sign: Sign::None,
            language: "en".into(),
            dark: true,
        }
    }
}

/// The key that ends the dictation, at the right end of the bubble.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sign {
    None,
    /// A modifier key, as often as it is pressed: twice for a double tap.
    Key {
        key: Key,
        times: u8,
    },
    /// A key combination in words, such as "Ctrl+Option+D".
    Words(String),
}

/// A modifier key, by what it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Key {
    Option,
    Control,
    Shift,
    Command,
    Globe,
}

impl Sign {
    /// The sign of a gesture.
    pub fn of(trigger: Trigger) -> Self {
        let key = match trigger.modifier {
            Modifier::Option => Key::Option,
            Modifier::Control => Key::Control,
            Modifier::Shift => Key::Shift,
            Modifier::Command => Key::Command,
            Modifier::Globe => Key::Globe,
        };
        Self::Key { key, times: if trigger.gesture == Gesture::DoubleTap { 2 } else { 1 } }
    }
}

// The drawing

/// Draws the bubble into `place`: the pill or the strip, as large as [`Picture::size`] says. In its own window that
/// is all the room there is. `mac` chooses how the keys are called.
pub fn draw(ui: &Ui, place: Rect, picture: &Picture, mac: bool) {
    let palette = colors(ui);
    let t = Language::from_code(&picture.language).unwrap_or(Language::English).strings();
    let edge = Stroke::new(1.0, palette.border_strong);
    ui.painter().rect(place, place.height() / 2.0, palette.background, edge, StrokeKind::Inside);
    match picture.phase {
        Phase::Idle => drop(widgets::read_aloud(ui, place, "bubble", &t.dictation_waiting)),
        Phase::Opening | Phase::Listening => listening(ui, place, picture, t, mac),
        phase => result(ui, place, phase, t, mac),
    }
}

/// The microphone, a wave that moves with the voice, the time and the key.
fn listening(ui: &Ui, place: Rect, picture: &Picture, t: &Strings, mac: bool) {
    let palette = colors(ui);
    let is_open = picture.phase == Phase::Listening;
    let middle = place.center().y;
    let ink = if is_open { palette.foreground } else { palette.secondary };
    let mut left = place.left() + LEFT;
    widgets::icon(ui.painter(), pos2(left + ICON / 2.0, middle), icons::MICROPHONE, ICON, IconStyle::Bold, ink);
    left += ICON + BETWEEN;
    // From the right: the key, and the time before it.
    let mut right = sign(ui, pos2(place.right() - RIGHT, middle), &picture.sign, mac);
    let clock = format!("{}:{:02}", picture.seconds / 60, picture.seconds % 60);
    let said = if is_open {
        let time = widgets::line(ui, &clock, mono(12.0, Weight::Regular), palette.secondary, 60.0);
        right = widgets::paint(ui.painter(), time, Align2::RIGHT_CENTER, pos2(right - BETWEEN, middle)).left();
        widgets::keep_moving(ui);
        format!("{} {clock}", t.dictation_listening)
    } else {
        t.dictation_opening.clone()
    };
    // The level arrives twenty times a second. Between two arrivals the wave glides.
    let level =
        ui.ctx().animate_value_with_time(ui.scope_id().with("level"), if is_open { picture.level } else { 0.0 }, 0.1);
    let time = ui.input(|input| input.time);
    for bar in 0..bars_in(right - BETWEEN - left) {
        let center = pos2(left + BAR / 2.0 + bar as f32 * BAR * 2.0, middle);
        let shape = Rect::from_center_size(center, vec2(BAR, bar_height(bar, level, time)));
        ui.painter().rect_filled(shape, BAR / 2.0, ink);
    }
    widgets::read_aloud(ui, place, "bubble", &said);
}

/// How many bars of the wave fit into so much room. A key combination with a long name leaves less of it: the
/// wave gives way, and the time and the name stay whole.
pub fn bars_in(room: f32) -> usize {
    (((room + BAR) / (2.0 * BAR)).floor().max(0.0) as usize).min(BARS)
}

/// How high a bar of the wave is. Silence leaves every bar at its smallest, so that the wave is still there, and
/// a voice makes them rise and fall one after another.
pub fn bar_height(bar: usize, level: f32, time: f64) -> f32 {
    let along = bar as f64;
    let quick = 0.5 + 0.5 * (time * 8.0 + along * 1.1).sin();
    let slow = 0.5 + 0.5 * (time * 5.3 - along * 0.6).sin();
    let share = 0.3 + 0.7 * quick * (0.5 + 0.5 * slow);
    HEIGHTS.start() + (HEIGHTS.end() - HEIGHTS.start()) * level.clamp(0.0, 1.0) * share as f32
}

/// The key in its small box, with its right edge at `right`. Returns where the box begins.
fn sign(ui: &Ui, right: Pos2, sign: &Sign, mac: bool) -> f32 {
    sign_between(ui, right.y, None, right.x, sign, mac).map_or(right.x, |cap| cap.left())
}

/// The same box with its left edge at `left`, for a screen that shows which key dictation listens to. Returns the
/// place of the box, or nothing for no key.
pub fn sign_at(ui: &Ui, left: Pos2, sign: &Sign, mac: bool) -> Option<Rect> {
    sign_between(ui, left.y, Some(left.x), left.x, sign, mac)
}

/// Draws the box of a key on the line `middle`: from `left` on, or up to `right` when no left edge is given.
fn sign_between(ui: &Ui, middle: f32, left: Option<f32>, right: f32, sign: &Sign, mac: bool) -> Option<Rect> {
    const HEIGHT: f32 = 22.0;
    const PADDING: f32 = 6.0;
    const GLYPH: f32 = 12.0;
    const APART: f32 = 3.0;
    /// A name that is longer is cut short. With one of this width the wave still has a few of its bars next to an
    /// hour on the clock.
    const WIDEST: f32 = 100.0;
    let palette = colors(ui);
    let (glyphs, words): (Vec<&str>, String) = match sign {
        Sign::None => return None,
        Sign::Words(words) => (Vec::new(), words.clone()),
        Sign::Key { key, times } => {
            let times = usize::from(*times).max(1);
            match (mac, key) {
                (true, Key::Option) => (vec![icons::OPTION; times], String::new()),
                (true, Key::Control) => (vec![icons::CONTROL; times], String::new()),
                (true, Key::Shift) => (vec![icons::ARROW_FAT_UP; times], String::new()),
                (true, Key::Command) => (vec![icons::COMMAND; times], String::new()),
                (_, Key::Globe) => (vec![icons::GLOBE; times], String::new()),
                (false, Key::Command) => (vec![icons::WINDOWS_LOGO; times], String::new()),
                (false, Key::Option) => (Vec::new(), vec!["Alt"; times].join(" ")),
                (false, Key::Control) => (Vec::new(), vec!["Ctrl"; times].join(" ")),
                (false, Key::Shift) => (Vec::new(), vec!["Shift"; times].join(" ")),
            }
        }
    };
    let words = widgets::line(ui, &words, mono(11.0, Weight::Regular), palette.secondary, WIDEST);
    let count = glyphs.len() as f32;
    let inside = if glyphs.is_empty() { words.size().x } else { count * GLYPH + (count - 1.0) * APART };
    let width = inside + 2.0 * PADDING;
    let from = left.unwrap_or(right - width);
    let cap = Rect::from_min_max(pos2(from, middle - HEIGHT / 2.0), pos2(from + width, middle + HEIGHT / 2.0));
    ui.painter().rect_stroke(cap, radius::MD, Stroke::new(1.0, palette.border_strong), StrokeKind::Inside);
    for (index, glyph) in glyphs.iter().enumerate() {
        let center = pos2(cap.left() + PADDING + GLYPH / 2.0 + index as f32 * (GLYPH + APART), middle);
        widgets::icon(ui.painter(), center, glyph, GLYPH, IconStyle::Bold, palette.secondary);
    }
    if glyphs.is_empty() {
        widgets::paint(ui.painter(), words, Align2::LEFT_CENTER, pos2(cap.left() + PADDING, middle));
    }
    Some(cap)
}

/// A sign and a few words: the text is being written down, it has arrived, or it has not and why.
fn result(ui: &Ui, place: Rect, phase: Phase, t: &Strings, mac: bool) {
    let palette = colors(ui);
    let middle = place.center().y;
    let center = pos2(place.left() + LEFT + RESULT_ICON / 2.0, middle);
    let sign = |glyph: &str, color| widgets::icon(ui.painter(), center, glyph, RESULT_ICON, IconStyle::Bold, color);
    let ink = match phase {
        // A quiet sign of work: writing down takes a moment, and nothing has gone wrong.
        Phase::Writing => {
            widgets::spinner(ui, center, RESULT_ICON, palette.secondary);
            palette.secondary
        }
        Phase::Inserted | Phase::Copied => {
            sign(icons::CHECK, palette.success);
            palette.foreground
        }
        _ => {
            // The yellow of the theme, which can be seen on the ground of either one.
            sign(icons::WARNING, palette.found_mark_current);
            palette.foreground
        }
    };
    let said = phase.words(t, mac).unwrap_or_default();
    let words = widgets::line(ui, &said, words_font(), ink, room_for_words());
    widgets::paint(ui.painter(), words, Align2::LEFT_CENTER, pos2(place.left() + LEFT + RESULT_ICON + BETWEEN, middle));
    widgets::read_aloud(ui, place, "bubble", &said);
}

/// How wide the words of a result may be. A test holds every text in every language against it.
pub fn room_for_words() -> f32 {
    PILL.x - LEFT - RESULT_ICON - BETWEEN - RIGHT
}

/// What the words of a result are set in.
pub fn words_font() -> egui::FontId {
    font(WORDS, Weight::Regular)
}

// The helper process, seen from Echo

/// The bubble as Echo starts it. Showing a picture never waits: a thread of its own starts the process and writes
/// to it, so a bubble that hangs holds up nothing but that thread. Nothing is started before the first picture,
/// and when the helper goes, so does the bubble.
#[derive(Default)]
pub struct Helper {
    /// The program that is the bubble when it is started with [`ARGUMENT`]. `None` is Echo itself.
    program: Option<PathBuf>,
    pictures: Option<Sender<Picture>>,
}

impl Helper {
    /// With another program in the place of Echo. Tests bring one that only writes down what it is told.
    #[doc(hidden)]
    pub fn of(program: PathBuf) -> Self {
        Self { program: Some(program), pictures: None }
    }

    pub fn show(&mut self, picture: &Picture) {
        let pictures = self.pictures.get_or_insert_with(|| {
            let (sender, pictures) = mpsc::channel();
            let program = self.program.clone();
            std::thread::spawn(move || match program.map_or_else(std::env::current_exe, Ok) {
                Ok(program) => feed(&program, &pictures),
                Err(error) => log::error!("Echo does not know where its program is: {error}"),
            });
            sender
        });
        let _ = pictures.send(picture.clone());
    }
}

/// A bubble that is running.
struct Running {
    child: Child,
    /// `None` once it has been closed.
    input: Option<ChildStdin>,
}

impl Running {
    fn show(&mut self, line: &str) -> std::io::Result<()> {
        let input = self.input.as_mut().ok_or_else(|| std::io::Error::other("closed"))?;
        input.write_all(line.as_bytes())?;
        input.flush()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        /// How long a bubble gets to end by itself.
        const PATIENCE: Duration = Duration::from_millis(500);
        // A bubble ends when its input closes: that is also how it ends when Echo is gone without a word.
        self.input = None;
        let closed = Instant::now();
        while closed.elapsed() < PATIENCE {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        // One that does not listen any more is ended by force.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Passes pictures on until Echo has no more of them.
fn feed(program: &Path, pictures: &Receiver<Picture>) {
    /// A program that cannot be started is not tried again for every picture.
    const AGAIN: Duration = Duration::from_secs(5);
    let mut running: Option<Running> = None;
    let mut failed: Option<Instant> = None;
    while let Ok(mut picture) = pictures.recv() {
        // Only the newest one is worth showing.
        while let Ok(newer) = pictures.try_recv() {
            picture = newer;
        }
        let line = picture.line() + "\n";
        // Twice: a bubble that has died is found out by writing to it, and then a new one gets the picture.
        for _ in 0..2 {
            if running.is_none() && failed.is_none_or(|at| at.elapsed() >= AGAIN) {
                running = start(program).inspect_err(|error| log::error!("the bubble did not start: {error}")).ok();
                failed = running.is_none().then(Instant::now);
            }
            let Some(bubble) = &mut running else { break };
            if bubble.show(&line).is_ok() {
                break;
            }
            log::warn!("the bubble has ended, a new one is started");
            running = None;
        }
    }
}

fn start(program: &Path) -> std::io::Result<Running> {
    let mut run = command(program);
    run.arg(ARGUMENT).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
    let mut child = run.spawn()?;
    let input = child.stdin.take().ok_or_else(|| std::io::Error::other("no input"))?;
    if let Some(errors) = child.stderr.take() {
        // The bubble has no log of its own. What it complains about lands in Echo's.
        std::thread::spawn(move || {
            BufReader::new(errors).lines().map_while(Result::ok).for_each(|line| log::warn!("the bubble: {line}"));
        });
    }
    Ok(Running { child, input: Some(input) })
}

// The helper process itself

/// `echo --bubble`: shows what arrives on the standard input until that closes.
pub fn run() -> eframe::Result {
    /// Out of sight until Echo says where the bubble goes: eframe shows every window after its first picture.
    const NOWHERE: Pos2 = pos2(-20_000.0, -20_000.0);
    let viewport = egui::ViewportBuilder::default()
        .with_title("Echo")
        .with_inner_size(STRIP)
        .with_position(NOWHERE)
        .with_decorations(false)
        .with_resizable(false)
        .with_transparent(true)
        // A Mac draws the shadow of a transparent window after its first picture, and keeps it when the picture
        // changes. Without one there is nothing to be left behind.
        .with_has_shadow(false)
        .with_active(false)
        .with_always_on_top()
        .with_mouse_passthrough(true)
        .with_taskbar(false)
        .with_drag_and_drop(false);
    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions { viewport, persist_window: false, ..Default::default() };
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS as _};
        options.event_loop_builder = Some(Box::new(|builder| {
            // No Dock icon, no menu bar, and never in front of the program that the user types into.
            builder
                .with_activation_policy(ActivationPolicy::Accessory)
                .with_activate_ignoring_other_apps(false)
                .with_default_menu(false);
        }));
    }
    eframe::run_native(
        "Echo",
        options,
        Box::new(|cc| {
            prepare(&cc.egui_ctx);
            Ok(Box::new(Window::new(&cc.egui_ctx)))
        }),
    )
}

/// Gives a window the fonts and the colours that [`draw`] counts on. The helper process does it once, and so does
/// a test that draws the bubble.
pub fn prepare(ctx: &Context) {
    theme::install(ctx);
}

/// What the window of the bubble has to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Order {
    Hide,
    /// Become as large as this.
    Size(Vec2),
    /// Go above the Dock of the display with the pointer, as a window of this size.
    Place(Vec2),
    Show,
}

/// Decides what the window does for a picture. It knows no window, so a test can ask it.
#[derive(Default)]
pub struct Stage {
    /// The size that the window was last given.
    size: Option<Vec2>,
    was_opening: bool,
    is_on_screen: bool,
}

impl Stage {
    /// eframe shows every window after its first picture, whether there is anything to see or not.
    pub fn was_shown_by_the_system(&mut self) {
        self.is_on_screen = true;
    }

    /// What has to happen to the window so that it shows this picture.
    pub fn orders(&mut self, picture: &Picture) -> Vec<Order> {
        let is_opening = picture.phase == Phase::Opening;
        let begins = is_opening && !std::mem::replace(&mut self.was_opening, is_opening);
        self.was_opening = is_opening;
        let Some(size) = picture.size() else {
            self.size = None;
            return if std::mem::take(&mut self.is_on_screen) { vec![Order::Hide] } else { Vec::new() };
        };
        let mut orders = Vec::new();
        // A new dictation appears where the user looks now, which may be another display than last time.
        if self.size != Some(size) || !self.is_on_screen || begins {
            orders.extend([Order::Size(size), Order::Place(size)]);
            self.size = Some(size);
        }
        if !std::mem::replace(&mut self.is_on_screen, true) {
            orders.push(Order::Show);
        }
        orders
    }
}

struct Window {
    /// The newest picture that Echo has sent.
    picture: Arc<Mutex<Picture>>,
    stage: Stage,
    has_painted: bool,
    /// The colour of the pill in the theme of the last picture.
    ground: egui::Color32,
    /// What the system said when it did not let the window float. Kept so that it is said once, not in every step.
    refused: Option<String>,
}

impl Window {
    fn new(ctx: &Context) -> Self {
        let picture = Arc::new(Mutex::new(Picture::nothing()));
        std::thread::spawn({
            let (picture, ctx) = (picture.clone(), ctx.clone());
            move || {
                for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                    match Picture::read(&line) {
                        Some(new) => {
                            *picture.lock().unwrap_or_else(PoisonError::into_inner) = new;
                            ctx.request_repaint();
                        }
                        None => eprintln!("this is no picture: {line}"),
                    }
                }
                // Echo has closed the pipe or has ended. Either way nobody is left to show anything to.
                std::process::exit(0);
            }
        });
        Self { picture, stage: Stage::default(), has_painted: false, ground: egui::Color32::TRANSPARENT, refused: None }
    }

    /// Asks the system to keep the window where the user works and out of the way. In every step: the window may
    /// not be there in the first one, and winit takes it back on Windows whenever it shows or hides the window.
    fn float(&mut self, frame: &eframe::Frame) {
        let refused = echo_keys::floating::float(frame).err().map(|error| format!("{error:#}"));
        if let Some(why) = refused.as_ref().filter(|why| self.refused.as_ref() != Some(why)) {
            eprintln!("the bubble does not float: {why}");
        }
        self.refused = refused;
    }

    fn picture(&self) -> Picture {
        self.picture.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl eframe::App for Window {
    /// Moves, sizes, shows and hides the window. This also runs while it is hidden.
    fn logic(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        self.float(frame);
        let picture = self.picture();
        ctx.set_theme(if picture.dark { egui::Theme::Dark } else { egui::Theme::Light });
        for order in self.stage.orders(&picture) {
            match order {
                Order::Hide => ctx.send_viewport_cmd(ViewportCommand::Visible(false)),
                Order::Size(size) => ctx.send_viewport_cmd(ViewportCommand::InnerSize(size)),
                Order::Place(size) => {
                    if let Some(place) = place(ctx, size) {
                        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(place));
                    }
                }
                Order::Show => {
                    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                    // winit shows the window after this step and, on Windows, writes its styles anew. One more
                    // step follows at once, so that the window floats again before anybody could look for it.
                    ctx.request_repaint();
                }
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        if !std::mem::replace(&mut self.has_painted, true) {
            // The next step hides the window again if there is nothing to see.
            self.stage.was_shown_by_the_system();
            ui.ctx().request_repaint();
        }
        self.ground = colors(ui).background;
        let picture = self.picture();
        if picture.is_seen() {
            draw(ui, ui.max_rect(), &picture, cfg!(target_os = "macos"));
        }
    }

    /// The ground has the colour of the pill and no cover at all: where the system knows transparency, the corners
    /// of the pill are round, and where it does not, the bubble is a bar of the same colour.
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        let [red, green, blue, _] = self.ground.to_normalized_gamma_f32();
        [red, green, blue, 0.0]
    }

    fn persist_egui_memory(&self) -> bool {
        false
    }
}

/// Where a bubble of this size goes: above the Dock of the display with the pointer.
fn place(ctx: &Context, size: Vec2) -> Option<Pos2> {
    let desktop = echo_keys::screen::desktop().inspect_err(|error| eprintln!("the displays are not known: {error:#}"));
    let zoom = ctx.zoom_factor();
    let bubble = (f64::from(size.x * zoom), f64::from(size.y * zoom));
    let place = desktop.ok()?.above_the_dock(bubble, f64::from(ABOVE * zoom))?;
    let scale = ctx.input(|input| input.viewport().native_pixels_per_point).unwrap_or(1.0);
    Some(place.for_egui(zoom, scale).into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dictation::Problem;

    fn picture(phase: Phase) -> Picture {
        Picture { phase, ..Picture::nothing() }
    }

    #[test]
    fn a_picture_survives_the_way_to_the_bubble_as_one_line() {
        let pictures = [
            Picture::nothing(),
            Picture {
                phase: Phase::Listening,
                strip: true,
                level: 0.40625,
                seconds: 187,
                sign: Sign::Key { key: Key::Option, times: 2 },
                language: "ru".into(),
                dark: false,
            },
            Picture { sign: Sign::Words("Ctrl+Option+D \"x\"\n".into()), ..picture(Phase::Refused(Problem::Memory)) },
        ];
        for picture in pictures {
            let line = picture.line();
            assert!(!line.contains('\n') && !line.is_empty(), "{line:?}");
            assert_eq!(Picture::read(&line), Some(picture));
        }
        // A line that is no picture is not shown, and ends nothing.
        for rubbish in ["", "{}", "{\"phase\":\"Dancing\"}", "not json"] {
            assert_eq!(Picture::read(rubbish), None, "{rubbish:?}");
        }
    }

    #[test]
    fn the_bubble_is_a_pill_while_something_goes_on_and_a_strip_or_nothing_between_dictations() {
        assert_eq!(picture(Phase::Idle).size(), None);
        assert!(!picture(Phase::Idle).is_seen());
        assert_eq!(Picture { strip: true, ..picture(Phase::Idle) }.size(), Some(STRIP));
        let busy = [
            Phase::Opening,
            Phase::Listening,
            Phase::Writing,
            Phase::Inserted,
            Phase::Copied,
            Phase::Refused(Problem::Call),
        ];
        for phase in busy {
            for strip in [false, true] {
                assert_eq!(Picture { strip, ..picture(phase) }.size(), Some(PILL), "{phase:?}");
            }
        }
    }

    #[test]
    fn the_wave_lies_still_in_silence_and_moves_with_a_voice() {
        let moments = || (0..120).map(|step| f64::from(step) / 30.0);
        for time in moments() {
            for bar in 0..BARS {
                assert_eq!(bar_height(bar, 0.0, time), *HEIGHTS.start(), "silence leaves the wave where it is");
                let loud = bar_height(bar, 1.0, time);
                assert!(HEIGHTS.contains(&loud), "{loud} does not fit into the pill");
                assert!(bar_height(bar, 0.5, time) <= loud, "a louder voice never makes a bar smaller");
            }
        }
        // A voice makes the bars different from each other and from themselves a moment later.
        let at = |time: f64| (0..BARS).map(|bar| bar_height(bar, 1.0, time)).collect::<Vec<_>>();
        let (now, later) = (at(1.0), at(1.1));
        let spread = |bars: &[f32]| {
            bars.iter().fold(0.0f32, |most, bar| most.max(*bar))
                - bars.iter().fold(99.0f32, |least, bar| least.min(*bar))
        };
        assert!(spread(&now) > 5.0, "{now:?}");
        assert!(now.iter().zip(&later).any(|(now, later)| (now - later).abs() > 1.0), "{now:?} and {later:?}");
        let highest = moments().flat_map(at).fold(0.0f32, f32::max);
        assert!(highest > 17.0, "a loud voice reaches the top of the wave: {highest}");
    }

    #[test]
    fn the_window_of_the_bubble_is_out_of_sight_until_there_is_something_to_show_and_goes_to_the_pointer() {
        let mut stage = Stage::default();
        // Echo has not said anything yet, or says that there is nothing to see.
        assert_eq!(stage.orders(&Picture::nothing()), []);
        // eframe has shown the window after its first picture all the same.
        stage.was_shown_by_the_system();
        assert_eq!(stage.orders(&Picture::nothing()), [Order::Hide]);
        assert_eq!(stage.orders(&Picture::nothing()), [], "once is enough");

        // A dictation begins: the pill appears above the Dock of the display with the pointer.
        assert_eq!(stage.orders(&picture(Phase::Opening)), [Order::Size(PILL), Order::Place(PILL), Order::Show]);
        for phase in [Phase::Opening, Phase::Listening, Phase::Listening, Phase::Writing, Phase::Inserted] {
            assert_eq!(stage.orders(&picture(phase)), [], "{phase:?}: the window stays where it is");
        }
        // The next one begins while the result of this one is still there, maybe on another display.
        assert_eq!(stage.orders(&picture(Phase::Opening)), [Order::Size(PILL), Order::Place(PILL)]);
        assert_eq!(stage.orders(&picture(Phase::Refused(Problem::Nothing))), []);
        assert_eq!(stage.orders(&picture(Phase::Idle)), [Order::Hide], "it goes away by itself after a result");
        assert_eq!(
            stage.orders(&picture(Phase::Refused(Problem::Call))),
            [Order::Size(PILL), Order::Place(PILL), Order::Show]
        );

        // With the strip the window never goes: it only changes its size and stays in the middle.
        let waiting = Picture { strip: true, ..picture(Phase::Idle) };
        assert_eq!(stage.orders(&waiting), [Order::Size(STRIP), Order::Place(STRIP)]);
        assert_eq!(stage.orders(&waiting), []);
        let listening = Picture { strip: true, ..picture(Phase::Opening) };
        assert_eq!(stage.orders(&listening), [Order::Size(PILL), Order::Place(PILL)]);
        assert_eq!(stage.orders(&waiting), [Order::Size(STRIP), Order::Place(STRIP)]);
        assert_eq!(stage.orders(&picture(Phase::Idle)), [Order::Hide], "the strip was switched off");
    }

    #[test]
    fn the_wave_gives_way_to_a_long_name_of_the_keys_and_never_runs_into_the_time() {
        assert_eq!(bars_in(1000.0), BARS, "never more than the whole wave");
        assert_eq!(bars_in(54.0), BARS, "fourteen bars of two points with two between them");
        assert_eq!(bars_in(53.9), BARS - 1);
        assert_eq!(bars_in(42.0), 11);
        assert_eq!((bars_in(2.0), bars_in(1.9), bars_in(-30.0)), (1, 0, 0));
        // The pill with the usual sign of two keys has room for all of it: the microphone, the wave, an hour on
        // the clock and a box of 48 points.
        let room = PILL.x - LEFT - ICON - BETWEEN - BETWEEN - 44.0 - BETWEEN - 48.0 - RIGHT;
        assert_eq!(bars_in(room), BARS, "{room}");
    }

    #[test]
    fn the_sign_of_a_gesture_is_its_key_once_for_a_hold_and_twice_for_a_double_tap() {
        assert_eq!(Sign::of(Trigger::default()), Sign::Key { key: Key::Option, times: 2 });
        assert_eq!(Sign::of(Trigger::hold(Modifier::Globe)), Sign::Key { key: Key::Globe, times: 1 });
        assert_eq!(Sign::of(Trigger::double_tap(Modifier::Control)), Sign::Key { key: Key::Control, times: 2 });
        assert_eq!(Sign::of(Trigger::hold(Modifier::Command)), Sign::Key { key: Key::Command, times: 1 });
        assert_eq!(Sign::of(Trigger::double_tap(Modifier::Shift)), Sign::Key { key: Key::Shift, times: 2 });
    }
}
