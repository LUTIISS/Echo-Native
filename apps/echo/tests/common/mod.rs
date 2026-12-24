//! The real window without a screen, on a made-up library (`fixtures/make-library.mjs`). Shared by the tests of the app.
#![allow(dead_code, reason = "every test file uses its own part")]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::ThreadId;
use std::time::Duration;

use echo::EchoApp;
use echo::ai::State;
use echo::app::{Action, Call};
use echo::bar::Hiding;
use echo::microphone::{Input, MuteControl, SoundSystem};
use echo::record::Live;
use echo::talk::Talk;
use echo_ai::chat::Model;
use echo_capture::{App, TrackStatus};
use echo_core::Summary;
use echo_core::documents::Project;
use echo_core::live::Text;
use echo_core::settings::{Navigation, Settings};
use echo_core::tools::Tools;
use echo_keys::screen::{Desktop, Display};
use eframe::egui_wgpu::{RendererOptions, WgpuSetup, WgpuSetupExisting};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};

/// What the closed project chooser is called, whatever it has chosen.
pub const CHOOSER: &str = "Выбрать проект";

/// What the stand-in for Claude Code answers to everything.
pub const ANSWER: &str = "## Кратко\nВсё решили. [00:01]\n- [ ] Сделать макеты";

/// What draws the pictures of a test. All tests of a file share one graphics device, which is never given back.
///
/// Each test used to make one of its own and to throw it away while others were drawing. On the Windows runner, where
/// a program does the work of a graphics card, a test program once went down in the middle of that.
fn renderer() -> WgpuTestRenderer {
    static DEVICE: OnceLock<WgpuSetup> = OnceLock::new();
    let device = DEVICE.get_or_init(|| {
        let state = create_render_state(default_wgpu_setup(), RendererOptions::PREDICTABLE);
        let instance = eframe::wgpu::Instance::default();
        let (adapter, device, queue) = (state.adapter, state.device, state.queue);
        WgpuSetup::Existing(WgpuSetupExisting { instance, adapter, device, queue })
    });
    WgpuTestRenderer::from_setup(device.clone())
}

pub struct Screen {
    pub harness: Harness<'static, EchoApp>,
    _library: Option<tempfile::TempDir>,
    /// Which corner of a window stays where it is when the window is told another size. Windows keeps the upper
    /// left one. What a Mac does is not written down anywhere, so a test can have it either way.
    pub keeps: Corner,
    /// How many pictures the system takes before a window is where it was told to go. None, as far as the
    /// sources of the window library say.
    pub lag: usize,
    /// What the window was told and has not done yet, with the pictures that are left to wait.
    waiting: Vec<(usize, egui::ViewportCommand)>,
    /// The sound settings of the made-up computer. Echo reaches no others.
    pub sound: Arc<Sound>,
}

/// The sound settings of a made-up computer: its microphones, which of them every program gets, and which are
/// switched off. A test changes them as a user or the system would, and looks at what Echo has made of them.
#[derive(Default)]
pub struct Sound {
    state: Mutex<SoundState>,
    released: Condvar,
}

#[derive(Clone, Debug, Default)]
pub struct SoundState {
    pub inputs: Vec<Input>,
    /// The ids of the microphones that nobody hears.
    pub off: Vec<String>,
    /// The ones among them that Echo has switched off, as its note on disk would say.
    pub noted: Vec<String>,
    /// Whatever is asked to change fails with these words.
    pub fails: Option<String>,
    /// The sound service hangs: whoever asks waits until it is released.
    pub is_held: bool,
    /// The threads that have asked something.
    pub asked_from: Vec<ThreadId>,
    /// What was changed, in the order in which it was: "off", "on", "use" with an id.
    pub changes: Vec<String>,
    /// How many times the system still says "on" after it was told to switch the microphone off: both real
    /// systems carry a change out a moment after they have answered.
    pub late: usize,
    /// Who is waiting for an answer, in the order in which they asked.
    waiting: Vec<u64>,
    asked: u64,
}

impl SoundState {
    /// Nobody hears this microphone any more, and Echo notes that it was Echo who switched it off.
    fn switch_off(&mut self, id: &str) {
        for list in [&mut self.off, &mut self.noted] {
            list.retain(|known| known != id);
            list.push(id.to_owned());
        }
    }
}

/// A microphone of the made-up computer, with a switch.
pub fn input(id: &str, name: &str) -> Input {
    Input { id: id.into(), name: name.into(), is_default: false, mute: MuteControl::Switch }
}

impl Sound {
    /// One microphone with a switch, which every program gets.
    fn with_one_microphone() -> Self {
        let sound = Self::default();
        sound.change(|state| {
            state.inputs = vec![Input { is_default: true, ..input("built-in", "MacBook Pro Microphone") }]
        });
        sound
    }

    fn lock(&self) -> MutexGuard<'_, SoundState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the settings are right now.
    pub fn state(&self) -> SoundState {
        self.lock().clone()
    }

    /// Changes them behind the back of Echo, as the user does in the settings of the system, or the system itself
    /// when a headset connects.
    pub fn change(&self, change: impl FnOnce(&mut SoundState)) {
        change(&mut self.lock());
        self.released.notify_all();
    }

    /// Every program gets this microphone from now on, and it is on: what a system does when a headset connects.
    pub fn connect(&self, id: &str, name: &str) {
        self.change(|state| {
            state.inputs.iter_mut().for_each(|input| input.is_default = false);
            state.inputs.push(Input { is_default: true, ..input(id, name) });
        });
    }

    pub fn is_held(&self) -> bool {
        self.lock().is_held
    }

    /// Whether nobody hears the microphone that every program gets.
    pub fn is_off(&self) -> bool {
        let state = self.lock();
        state.inputs.iter().any(|input| input.is_default && state.off.contains(&input.id))
    }

    /// Somebody asks: the thread is noted, and waits for as long as the service hangs. Like the real one, it gives
    /// up after three seconds, so a question from the wrong thread costs a test its time and not its end.
    ///
    /// Of those who wait, the last to ask is answered first. Nothing promises an order to two threads that ask a
    /// real system at once, and this is the order that shows whoever relies on one.
    fn asked(&self) -> anyhow::Result<MutexGuard<'_, SoundState>> {
        let mut state = self.lock();
        state.asked_from.push(std::thread::current().id());
        state.asked += 1;
        let ticket = state.asked;
        state.waiting.push(ticket);
        let patience = Duration::from_secs(3);
        let is_waiting = |state: &mut SoundState| state.is_held || state.waiting.last() != Some(&ticket);
        let waited = self.released.wait_timeout_while(state, patience, is_waiting);
        let (mut state, _) = waited.unwrap_or_else(PoisonError::into_inner);
        state.waiting.retain(|waiting| *waiting != ticket);
        self.released.notify_all();
        if state.is_held {
            anyhow::bail!("the sound system does not answer");
        }
        Ok(state)
    }
}

impl SoundSystem for Sound {
    fn inputs(&self) -> anyhow::Result<Vec<Input>> {
        Ok(self.asked()?.inputs.clone())
    }

    fn is_muted(&self) -> anyhow::Result<bool> {
        let mut state = self.asked()?;
        let is_off = state.inputs.iter().any(|input| input.is_default && state.off.contains(&input.id));
        if is_off && state.late > 0 {
            // Told to switch it off, and not there yet.
            state.late -= 1;
            return Ok(false);
        }
        Ok(is_off)
    }

    fn set_muted(&self, muted: bool, _: &Path) -> anyhow::Result<()> {
        let mut state = self.asked()?;
        if let Some(why) = &state.fails {
            anyhow::bail!("{why}");
        }
        let Some(default) = state.inputs.iter().find(|input| input.is_default).cloned() else {
            anyhow::bail!("no microphone is connected");
        };
        if muted {
            if default.mute == MuteControl::Missing {
                anyhow::bail!("this microphone has neither a switch nor a volume");
            }
            state.switch_off(&default.id);
            state.changes.push("off".into());
        } else {
            // Switching on brings back every microphone that Echo has switched off, and the default one.
            let noted = std::mem::take(&mut state.noted);
            state.off.retain(|id| *id != default.id && !noted.contains(id));
            state.changes.push("on".into());
        }
        Ok(())
    }

    fn use_input(&self, id: &str, _: &Path) -> anyhow::Result<()> {
        let mut state = self.asked()?;
        if let Some(why) = &state.fails {
            anyhow::bail!("{why}");
        }
        if state.inputs.iter().all(|input| input.id != id) {
            anyhow::bail!("this microphone is not connected");
        }
        // A microphone that is switched off stays off, and the new one is switched off before it takes over.
        let was_off = state.inputs.iter().any(|input| input.is_default && state.off.contains(&input.id));
        if was_off {
            state.switch_off(id);
        }
        state.inputs.iter_mut().for_each(|input| input.is_default = input.id == id);
        state.changes.push(format!("use {id}"));
        Ok(())
    }

    fn left_muted(&self, _: &Path) -> anyhow::Result<bool> {
        let state = self.asked()?;
        let is_connected = |id: &String| state.inputs.iter().any(|input| input.id == *id);
        Ok(state.noted.iter().any(|id| state.off.contains(id) && is_connected(id)))
    }
}

/// A corner of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corner {
    UpperLeft,
    LowerLeft,
}

/// Pretends that everything is installed. None of it can be started, so a job that is begun by mistake fails at
/// once and no real program is ever run.
pub fn installed() -> Tools {
    let nowhere = |name: &str| Some(Path::new("no such folder").join(name));
    Tools {
        ffmpeg: nowhere("ffmpeg"),
        whisper: nowhere("whisper-cli"),
        live: nowhere("whisper-live"),
        model: nowhere("ggml-large-v3-turbo.bin"),
        vad: nowhere("silero.bin"),
    }
}

/// The made-up library, with an empty file where the sound of the first recording would be: enough for the player to
/// show up. It is never played here.
pub fn fill_library(dir: &Path) {
    copy(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/library"), dir);
    let media = dir.join(".echo/media");
    std::fs::create_dir_all(&media).unwrap();
    std::fs::write(media.join(format!("{}.m4a", id(1))), "").unwrap();
}

static REAL_TOOLS: std::sync::OnceLock<Tools> = std::sync::OnceLock::new();

/// What is really installed on this computer, for the few tests that are ignored unless somebody asks for them.
pub fn real_tools() -> Tools {
    use_stand_ins();
    REAL_TOOLS.get().cloned().expect("looked for before anything else")
}

/// Every test begins with this, or it would talk to the real programs of somebody's subscription.
pub fn use_stand_ins() {
    echo_ai::program::STAND_INS.get_or_init(|| {
        // Looked for before Echo's own folder is moved away below: the real model is in the real one.
        REAL_TOOLS.get_or_init(Tools::find);
        // One folder per test file, made anew every time, so that nothing piles up in the temporary folder.
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stand-ins").join(env!("CARGO_CRATE_NAME"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        echo_stand_in::place(&dir, "claude");
        std::fs::write(dir.join("claude-answer"), ANSWER).unwrap();
        // Whatever Echo keeps in its own folder stays here as well: no test writes where the real Echo works.
        echo_core::settings::DATA_DIR.get_or_init(|| dir.join("data"));
        dir
    });
}

pub fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for item in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(item.file_name());
        if item.path().is_dir() {
            copy(&item.path(), &target);
        } else {
            std::fs::copy(item.path(), target).unwrap();
        }
    }
}

impl Screen {
    pub fn new(dark: bool) -> Self {
        Self::with_tools(dark, installed())
    }

    pub fn with_tools(dark: bool, tools: Tools) -> Self {
        Self::with_navigation(dark, tools, Navigation::Left)
    }

    /// The window with its modes in a bar across the top, as the settings can have it.
    pub fn top(dark: bool) -> Self {
        Self::with_navigation(dark, installed(), Navigation::Top)
    }

    pub fn with_navigation(dark: bool, tools: Tools, navigation: Navigation) -> Self {
        let library = tempfile::tempdir().unwrap();
        fill_library(library.path());
        let settings = Settings {
            ui_language: Some("ru".into()),
            dark: Some(dark),
            library_dir: Some(library.path().to_owned()),
            // Echo has been used here before. The first steps have tests of their own.
            setup_done: true,
            navigation,
            ..Settings::default()
        };
        Self::build(settings, None, tools, Some(library))
    }

    /// A computer on which Echo is opened for the very first time.
    pub fn first_start(dark: bool, tools: Tools) -> Self {
        let library = tempfile::tempdir().unwrap();
        fill_library(library.path());
        let settings = Settings {
            ui_language: Some("ru".into()),
            dark: Some(dark),
            library_dir: Some(library.path().to_owned()),
            ..Settings::default()
        };
        Self::build(settings, None, tools, Some(library))
    }

    /// Starts Echo the way `ECHO_SANDBOX` does: the settings and the library are in `home` and stay there, so a
    /// second start finds what the first one has left. Never the real settings, and never the real library.
    /// Without settings that say `setupDone`, the window shows the first steps and nothing else.
    pub fn start(home: &Path) -> Self {
        Self::start_on(home, Hiding::Kept)
    }

    /// The same on a computer of a kind that the test names: one that keeps a window out of a shared screen when
    /// it is asked to, or one that shows it anyway. Echo knows which it is before its first picture.
    pub fn start_on(home: &Path, hiding: Hiding) -> Self {
        let library = home.join("library");
        if !library.exists() {
            fill_library(&library);
        }
        let path = home.join("settings.json");
        let settings = Settings { library_dir: Some(library), ..Settings::load(&path) };
        Self::build_on(hiding, settings, Some(path), installed(), None)
    }

    fn build(settings: Settings, path: Option<PathBuf>, tools: Tools, library: Option<tempfile::TempDir>) -> Self {
        Self::build_on(Hiding::Kept, settings, path, tools, library)
    }

    fn build_on(
        hiding: Hiding,
        settings: Settings,
        path: Option<PathBuf>,
        tools: Tools,
        library: Option<tempfile::TempDir>,
    ) -> Self {
        Self::build_with(Arc::new(Sound::with_one_microphone()), hiding, settings, path, tools, library)
    }

    /// The same on a computer whose sound settings the test has prepared: what Echo finds when it starts.
    pub fn start_with(home: &Path, sound: Arc<Sound>) -> Self {
        let library = home.join("library");
        if !library.exists() {
            fill_library(&library);
        }
        let path = home.join("settings.json");
        let settings = Settings { library_dir: Some(library), ..Settings::load(&path) };
        Self::build_with(sound, Hiding::Kept, settings, Some(path), installed(), None)
    }

    fn build_with(
        sound: Arc<Sound>,
        hiding: Hiding,
        settings: Settings,
        path: Option<PathBuf>,
        tools: Tools,
        library: Option<tempfile::TempDir>,
    ) -> Self {
        use_stand_ins();
        let theme = if settings.dark == Some(false) { egui::Theme::Light } else { egui::Theme::Dark };
        let mut builder = Harness::builder().with_size([1300.0, 750.0]).with_pixels_per_point(2.0).with_theme(theme);
        if path.is_some() {
            // As in the real window: a letter that the fonts of Echo lack is drawn as a box, or by a font of the
            // system. The other tests stay strict, so that no text of Echo itself ever needs that.
            builder = builder.allow_missing_glyphs();
        }
        let made_up_sound = sound.clone();
        let harness = builder.with_step_dt(0.25).renderer(renderer()).build_eframe(move |cc| {
            let mut app = EchoApp::with_settings(&cc.egui_ctx, settings, path, tools);
            app.today = Some("2026-12-22".parse().unwrap());
            app.user = "Matvey".into();
            // The same on every computer that runs the tests: a system that keeps a window out of a shared
            // screen when it is asked to, unless the test names the other kind.
            app.hiding = hiding;
            // And one that counts its screens in points. What Windows does with pixels has tests of its own.
            app.units = echo::bar::Units::Points;
            // No test looks at the displays of the computer it runs on. Until one makes some up with
            // `on_displays`, the system cannot be asked, and egui is all there is to go by.
            app.displays = Box::new(|| Err(anyhow::anyhow!("the tests have no displays but the ones they make up")));
            // Nor at its microphone, and none ever switches it off: the sound settings are made up as well.
            app.microphone.system = made_up_sound;
            app.sources.frozen = true;
            app.sources.apps = [("Google Chrome", true), ("zoom.us", false), ("Telegram", false)]
                .map(|(name, is_playing)| App {
                    id: format!("/Applications/{name}.app"),
                    name: name.into(),
                    is_playing,
                })
                .to_vec();
            app.sources.microphones = vec!["MacBook Pro Microphone".into()];
            // No test opens the save dialog of the system. Here the user backs out of it, until `save_into` answers.
            app.save_dialog = Box::new(|_, _| None);
            // Nor does any test open the dialog for a folder. Until one answers with `picks`, the user gives up.
            app.folder_dialog = Box::new(|| None);
            app
        });
        let (keeps, waiting) = (Corner::UpperLeft, Vec::new());
        let mut screen = Self { harness, _library: library, keeps, lag: 0, waiting, sound };
        screen.settle();
        screen
    }

    pub fn app(&mut self) -> &mut EchoApp {
        self.harness.state_mut()
    }

    /// Lets animations finish. Screens with a clock or a spinner never stop on their own.
    pub fn settle(&mut self) {
        self.steps(6);
        let start = std::time::Instant::now();
        // The library works on a thread of its own, and so does every question to the sound system. One that
        // hangs on purpose is not waited for.
        while self.app().is_busy() || (self.app().microphone.is_asking() && !self.sound.is_held()) {
            assert!(start.elapsed() < Duration::from_secs(20), "the library or the sound system never finished");
            std::thread::sleep(Duration::from_millis(1));
        }
        self.steps(6);
    }

    /// One picture, and then the system does with the window what Echo has told it in that picture.
    ///
    /// With several events waiting, the harness draws a picture for each, and only what the last one tells the
    /// window is obeyed and can be asked for with `commands`. Where the others matter, give it one event at a time.
    pub fn step(&mut self) {
        let size = self.harness.input().screen_rect.map_or(self.size(), |window| window.size());
        self.harness.step();
        self.obey(size);
    }

    fn steps(&mut self, count: usize) {
        for _ in 0..count {
            self.step();
        }
    }

    /// Plays the system: the window is as big as it is told, and one whose place a test has named goes where it
    /// is told. `before` is how big the window was in the picture that has just been drawn. The harness makes the
    /// window as big as it was told at once. A system that takes its time is played by taking that back.
    fn obey(&mut self, before: egui::Vec2) {
        let (lag, keeps) = (self.lag, self.keeps);
        let told = self.commands();
        if lag > 0 && told.iter().any(|command| matches!(command, egui::ViewportCommand::InnerSize(_))) {
            self.harness.set_size(before);
        }
        self.waiting.extend(told.into_iter().map(|command| (lag, command)));
        let (due, later): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.waiting).into_iter().partition(|(wait, _)| *wait == 0);
        self.waiting = later.into_iter().map(|(wait, command)| (wait - 1, command)).collect();
        for (_, command) in due {
            match command {
                egui::ViewportCommand::OuterPosition(corner) => {
                    if let Some(window) = &mut self.window().outer_rect {
                        *window = egui::Rect::from_min_size(corner, window.size());
                    }
                }
                egui::ViewportCommand::InnerSize(size) => {
                    if lag > 0 {
                        self.harness.set_size(size);
                    }
                    if let Some(window) = &mut self.window().outer_rect {
                        let corner = match keeps {
                            Corner::UpperLeft => window.min,
                            Corner::LowerLeft => egui::pos2(window.left(), window.bottom() - size.y),
                        };
                        *window = egui::Rect::from_min_size(corner, size);
                    }
                }
                _ => {}
            }
        }
    }

    pub fn act(&mut self, action: Action) {
        self.app().act(action);
        self.settle();
    }

    pub fn click(&mut self, label: &str) {
        self.harness.get_by_label(label).click();
        self.settle();
    }

    pub fn right_click(&mut self, label: &str) {
        self.harness.get_by_label(label).click_secondary();
        self.settle();
    }

    pub fn press(&mut self, key: egui::Key) {
        self.harness.key_press(key);
        self.settle();
    }

    /// Goes on drawing until something has happened on another thread.
    pub fn wait(&mut self, what: &str, mut happened: impl FnMut(&mut EchoApp) -> bool) {
        let start = std::time::Instant::now();
        while !happened(self.app()) {
            assert!(start.elapsed() < Duration::from_secs(20), "still waiting: {what}");
            std::thread::sleep(Duration::from_millis(5));
            self.step();
        }
        self.settle();
    }

    /// Goes on drawing until the screen shows something that is made on another thread.
    pub fn wait_for(&mut self, what: &str, mut shown: impl FnMut(&mut Self) -> bool) {
        let start = std::time::Instant::now();
        while !shown(self) {
            assert!(start.elapsed() < Duration::from_secs(20), "still waiting: {what}");
            std::thread::sleep(Duration::from_millis(5));
            self.step();
        }
        self.settle();
    }

    /// Whether these words can be read somewhere on the screen, also as a part of a longer text.
    pub fn shows(&mut self, words: &str) -> bool {
        self.harness.query_all_by_label_contains(words).next().is_some()
    }

    /// Whether there is something with exactly this name: a button, an entry, a field.
    pub fn has(&mut self, label: &str) -> bool {
        self.harness.query_all_by_label(label).next().is_some()
    }

    /// For a name that is on the screen more than once. Windows above the others, such as a question, come last.
    pub fn click_last(&mut self, label: &str) {
        self.harness.get_all_by_label(label).last().expect("nothing with this name").click();
        self.settle();
    }

    pub fn click_first(&mut self, label: &str) {
        self.harness.get_all_by_label(label).next().expect("nothing with this name").click();
        self.settle();
    }

    pub fn click_with(&mut self, label: &str, modifiers: egui::Modifiers) {
        self.harness.get_by_label(label).click_modifiers(modifiers);
        self.settle();
    }

    pub fn type_text(&mut self, text: &str) {
        self.harness.event(egui::Event::Text(text.into()));
        self.settle();
    }

    /// Answers the save dialog from now on: into this folder, under the name that Echo suggests.
    pub fn save_into(&mut self, folder: &Path) {
        let folder = folder.to_owned();
        self.app().save_dialog = Box::new(move |name, _| Some(folder.join(name)));
    }

    /// Chooses a kind of file in the menu of "Export", and waits until that file is written or is known not to be.
    /// The menu comes last on the screen, so its "Текст" is not taken for the tab of that name.
    pub fn export(&mut self, kind: &str) {
        self.click("Экспорт");
        self.click_last(kind);
        self.wait("the file", |app| !app.is_exporting());
    }

    /// Looks for words in the open recording: the key that every program has for it, and then the words.
    pub fn find(&mut self, words: &str) {
        self.harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::F);
        self.settle();
        self.type_text(words);
    }

    /// Begins a call the way a user does: the mode of the call, and the button of its form. Waits until the devices
    /// are open. A test that does not want real ones sets `recorder` first.
    pub fn begin_call(&mut self) {
        self.click("Эфир");
        self.click("Начать запись");
        self.wait("the recorder", |app| matches!(app.call, Some(Call::Running(..))) && app.live.is_some());
    }

    /// Answers the next questions for a folder with documents in the place of the system's dialog: with these
    /// folders, or by giving up when there are none.
    pub fn picks(&mut self, folders: &[&Path]) {
        let folders: Vec<PathBuf> = folders.iter().map(|folder| folder.to_path_buf()).collect();
        self.app().folder_dialog = Box::new(move || (!folders.is_empty()).then(|| folders.clone()));
    }

    /// Opens the list of folders under the project chooser.
    pub fn open_chooser(&mut self) {
        self.click(CHOOSER);
    }

    /// Chooses a folder in the project chooser, or everything with "Все записи".
    pub fn choose(&mut self, folder: &str) {
        self.open_chooser();
        self.click(folder);
    }

    /// Opens what can be done with a folder: the project chooser, and in it the commands of that folder.
    pub fn folder_commands(&mut self, folder: &str) {
        self.open_chooser();
        self.right_click(folder);
    }

    /// What is said after the name of something on the screen, to whoever listens to it: what is only painted
    /// next to a name, such as the numbers of a folder.
    pub fn said_of(&self, label: &str) -> String {
        self.harness.get_by_label(label).accesskit_node().description().unwrap_or_default()
    }

    /// Takes a recording with the mouse and lets it go on a folder. The project chooser opens when the recording
    /// is held over it, and the folder is in there.
    pub fn drag_to_folder(&mut self, recording: &str, folder: &str) {
        let (from, chooser) = (self.place_of(recording), self.place_of(CHOOSER));
        self.harness.hover_at(from);
        self.harness.drag_at(from);
        // A hand never moves in one jump, and a short twitch is not a drag yet.
        for step in 1..=4 {
            self.harness.hover_at(from + (chooser - from) * (step as f32 / 4.0));
        }
        // The list opens, and takes one picture to find its size.
        self.harness.run_steps(4);
        let to = self.place_of(folder);
        for step in 1..=4 {
            self.harness.hover_at(chooser + (to - chooser) * (step as f32 / 4.0));
        }
        self.harness.run_steps(2);
        self.harness.drop_at(to);
        self.settle();
    }

    /// Files arrive from the Finder or the Explorer, in whichever mode the window is. Those that are taken open
    /// "Медиа", with the progress of the first one.
    pub fn drop_files(&mut self, files: &[PathBuf]) {
        #[derive(Debug)]
        struct Dropped(PathBuf);
        impl egui::DroppedFile for Dropped {
            fn path(&self) -> &Path {
                &self.0
            }

            fn bytes(&self) -> Result<Vec<u8>, String> {
                std::fs::read(&self.0).map_err(|error| error.to_string())
            }
        }
        let dropped = files.iter().map(|file| std::sync::Arc::new(Dropped(file.clone())) as egui::DroppedFileHandle);
        self.harness.input_mut().dropped_files = dropped.collect();
        self.settle();
    }

    fn window(&mut self) -> &mut egui::ViewportInfo {
        self.harness.input_mut().viewports.get_mut(&egui::ViewportId::ROOT).expect("there is a window")
    }

    /// What the system knows about the window: whether it is in front, fills the screen, and so on.
    pub fn set_window(&mut self, change: impl FnOnce(&mut egui::ViewportInfo)) {
        change(self.window());
    }

    /// What the window has been told to do in the last frame.
    pub fn commands(&self) -> Vec<egui::ViewportCommand> {
        let window = self.harness.output().viewport_output.get(&egui::ViewportId::ROOT);
        window.map(|window| window.commands.clone()).unwrap_or_default()
    }

    /// Somebody closes the window, or the system asks it to close. Returns what the window answers.
    pub fn close(&mut self) -> Vec<egui::ViewportCommand> {
        self.window().events.push(egui::ViewportEvent::Close);
        self.step();
        let commands = self.commands();
        self.settle();
        commands
    }

    /// Does something and returns what the window was told in the frame in which it happened.
    pub fn commands_after(&mut self, action: impl FnOnce(&mut Self)) -> Vec<egui::ViewportCommand> {
        action(self);
        self.step();
        let commands = self.commands();
        self.settle();
        commands
    }

    /// Does something and returns everything the window was told until the screen has come to rest: what is said
    /// at once, and what follows when the next picture shows how much room is needed.
    pub fn told_after(&mut self, action: impl FnOnce(&mut Self)) -> Vec<egui::ViewportCommand> {
        action(self);
        let mut told = Vec::new();
        for _ in 0..12 {
            self.step();
            told.extend(self.commands());
        }
        self.settle();
        told
    }

    /// The displays of the computer from here on, as the system would name them: counted in what the window has
    /// been told the system counts in, points or pixels.
    pub fn on_displays(&mut self, displays: Vec<Display>) {
        let units = match self.app().units {
            echo::bar::Units::Points => echo_keys::screen::Units::Points,
            echo::bar::Units::Pixels => echo_keys::screen::Units::Pixels,
        };
        let desktop = Desktop { displays, pointer: (0.0, 0.0), units };
        self.app().displays = Box::new(move || Ok(desktop.clone()));
    }

    /// How big the window is right now.
    pub fn size(&self) -> egui::Vec2 {
        self.harness.ctx.content_rect().size()
    }

    /// Where the upper left corner of the window is, for a window whose place a test has named.
    pub fn corner(&mut self) -> egui::Pos2 {
        self.window().outer_rect.expect("the test has said where the window is").min
    }

    /// Does something and returns what it has put on the clipboard.
    pub fn copied_after(&mut self, action: impl FnOnce(&mut Self)) -> Option<String> {
        action(self);
        self.step();
        let commands = &self.harness.output().platform_output.commands;
        let copied = commands.iter().find_map(|command| match command {
            egui::OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        });
        self.settle();
        copied
    }

    /// The middle of something on the screen, to drag it or to drop something on it.
    pub fn place_of(&mut self, label: &str) -> egui::Pos2 {
        self.harness.get_by_label(label).rect().center()
    }

    /// Takes one thing with the mouse and lets it go above another.
    pub fn drag(&mut self, from: &str, to: &str) {
        let (from, to) = (self.place_of(from), self.place_of(to));
        self.harness.hover_at(from);
        self.harness.drag_at(from);
        // A hand never moves in one jump, and a short twitch is not a drag yet.
        for step in 1..=4 {
            self.harness.hover_at(from + (to - from) * (step as f32 / 4.0));
        }
        self.harness.run_steps(2);
        self.harness.drop_at(to);
        self.settle();
    }

    /// Takes whatever is at one point with the mouse and lets it go at another: an edge that can be moved.
    pub fn pull(&mut self, from: egui::Pos2, to: egui::Pos2) {
        self.harness.hover_at(from);
        self.harness.drag_at(from);
        for step in 1..=4 {
            self.harness.hover_at(from + (to - from) * (step as f32 / 4.0));
        }
        self.harness.run_steps(2);
        self.harness.drop_at(to);
        self.settle();
    }

    /// The names of the recordings that can be seen in the list on the left, from the top.
    pub fn listed(&mut self) -> Vec<String> {
        let today = self.app().today();
        let app = self.app();
        app.sidebar.visible(&app.entries, &app.meta, today).iter().map(|entry| entry.file_name.clone()).collect()
    }

    pub fn names(&mut self) -> Vec<String> {
        self.app().entries.iter().map(|entry| entry.file_name.clone()).collect()
    }

    /// What is on the screen right now, to look at its colors.
    pub fn picture(&mut self) -> Picture {
        Picture(self.render())
    }

    /// The same, and kept under this name where pictures are kept, for whoever looks at them afterwards.
    pub fn picture_named(&mut self, name: &str) -> Picture {
        Picture(self.save_any(name))
    }

    /// Draws the screen, one picture at a time for all the tests of a file. A build machine draws in software on two
    /// slow cores. With several tests drawing side by side, one picture took longer there than the ten seconds that
    /// the renderer waits, and the test failed although nothing was wrong with the screen.
    fn render(&mut self) -> image::RgbaImage {
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let mut tries = 0;
        loop {
            match self.harness.render() {
                Ok(picture) => return picture,
                // The work that was too slow is done by the next try. Anything else is a real failure.
                Err(error) if tries < 2 && error.contains("timed out") => tries += 1,
                Err(error) => panic!("the screen cannot be drawn: {error}"),
            }
        }
    }

    pub fn save(&mut self, name: &str) {
        let picture = self.save_any(name);
        assert_eq!((picture.width(), picture.height()), (2600, 1500));
    }

    /// Also for windows of another size.
    pub fn save_any(&mut self, name: &str) -> image::RgbaImage {
        let picture = self.render();
        if let Some(dir) = std::env::var_os("ECHO_SCREENS").map(PathBuf::from) {
            std::fs::create_dir_all(&dir).unwrap();
            picture.save(dir.join(format!("{name}.png"))).unwrap();
        }
        picture
    }
}

/// The screen as a picture. Whatever is only painted, such as the ground under a found word, has no name that a test
/// could ask for, so it has to be looked at.
pub struct Picture(image::RgbaImage);

impl Picture {
    /// How many dots inside `place` have a wanted color. `place` is in points of the window, like everything else
    /// that a test measures.
    pub fn dots(&self, place: egui::Rect, is_wanted: impl Fn([u8; 3]) -> bool) -> usize {
        // Two dots of the picture for every point of the window.
        let dot = |point: f32, most: u32| ((point * 2.0).round().max(0.0) as u32).min(most);
        let (left, right) = (dot(place.left(), self.0.width()), dot(place.right(), self.0.width()));
        let (top, bottom) = (dot(place.top(), self.0.height()), dot(place.bottom(), self.0.height()));
        let inside = (top..bottom).flat_map(|y| (left..right).map(move |x| (x, y)));
        inside.filter(|(x, y)| is_wanted([0, 1, 2].map(|part| self.0.get_pixel(*x, *y)[part]))).count()
    }

    /// How light `place` is as a whole, from 0 to 255: the mean of its dots.
    pub fn light(&self, place: egui::Rect) -> f32 {
        let dot = |point: f32, most: u32| ((point * 2.0).round().max(0.0) as u32).min(most);
        let (left, right) = (dot(place.left(), self.0.width()), dot(place.right(), self.0.width()));
        let (top, bottom) = (dot(place.top(), self.0.height()), dot(place.bottom(), self.0.height()));
        let inside = (top..bottom).flat_map(|y| (left..right).map(move |x| (x, y)));
        let lights: Vec<f32> = inside
            .map(|(x, y)| self.0.get_pixel(x, y).0[..3].iter().map(|part| f32::from(*part)).sum::<f32>() / 3.0)
            .collect();
        if lights.is_empty() { 0.0 } else { lights.iter().sum::<f32>() / lights.len() as f32 }
    }

    /// Whether `place` looks the same in both pictures, dot for dot: nothing there was moved, cut or painted over.
    pub fn is_same(&self, other: &Self, place: egui::Rect) -> bool {
        let dot = |point: f32, most: u32| ((point * 2.0).round().max(0.0) as u32).min(most);
        let (width, height) = (self.0.width().min(other.0.width()), self.0.height().min(other.0.height()));
        let mut dots = (dot(place.top(), height)..dot(place.bottom(), height))
            .flat_map(|y| (dot(place.left(), width)..dot(place.right(), width)).map(move |x| (x, y)));
        dots.all(|(x, y)| self.0.get_pixel(x, y) == other.0.get_pixel(x, y))
    }
}

/// A color as designers write it, for [`Picture::dots`]: `is(0xf5d90a)`.
pub fn is(color: u32) -> impl Fn([u8; 3]) -> bool {
    let wanted = [color >> 16, color >> 8 & 0xff, color & 0xff];
    // Graphics cards do not agree on the last bit.
    move |seen| seen.iter().zip(wanted).all(|(seen, wanted)| u32::from(*seen).abs_diff(wanted) <= 2)
}

pub fn id(number: u32) -> String {
    format!("00000000-0000-4000-8000-{number:012}")
}

pub fn talking(elapsed: u64) -> Live {
    let mut live = Live {
        elapsed: Duration::from_secs(elapsed),
        call: Some(TrackStatus { level: 0.4, heard: true, ..TrackStatus::default() }),
        microphone: Some(TrackStatus { level: 0.1, heard: true, ..TrackStatus::default() }),
        ..Live::default()
    };
    for bar in 0..64 {
        let wave = |speed: f32, shift: f32| {
            ((bar as f32 * speed + shift).sin().abs() * (bar as f32 * 0.31).cos().abs()).max(0.004)
        };
        live.history[0].push_back(if bar % 23 < 15 { wave(0.9, 0.0) } else { 0.003 });
        live.history[1].push_back(if bar % 23 < 15 { 0.002 } else { wave(1.3, 2.0) * 0.5 });
    }
    live
}

pub fn connected(screen: &mut Screen) {
    let models = [("opus", "Opus"), ("sonnet", "Sonnet"), ("haiku", "Haiku")];
    let app = screen.app();
    app.settings.ai.service = Some("claude".into());
    app.ai.state = State::Ready(models.map(|(id, name)| Model { id: id.into(), name: name.into() }).to_vec());
}

/// Makes folders of the made-up library projects: a few words about each are enough for that.
pub fn projects(screen: &mut Screen, folders: &[u32]) {
    let library = screen.app().library.clone();
    for folder in folders {
        library
            .set_project(&id(*folder), "Редизайн карточки товара. Решения принимает Марина.".into(), Vec::new())
            .unwrap();
    }
    screen.act(Action::OpenLibrary);
}

/// Gives recordings of the made-up library what a model would have written about them.
pub fn sum_up(screen: &mut Screen, entries: &[u32]) {
    let library = screen.app().library.clone();
    for entry in entries {
        let text = format!("## Кратко\nИтоги записи {entry}: берём первый вариант. [00:01]");
        let summary = Summary { text, model: "Claude Opus".into(), created_at: "2026-12-22T17:05:00Z".into() };
        library.set_summary(&id(*entry), summary).unwrap();
    }
    screen.act(Action::OpenLibrary);
}

/// What a call into this folder knows from its first moment, found out the way Echo does when a call begins: the
/// project of the folder with its documents read, and the notes of the earlier calls that are remembered there.
/// A call without a recorder has not begun, so it has to be given them.
pub fn knowing(screen: &mut Screen, talk: Talk, folder: &str) -> Talk {
    let app = screen.app();
    let earlier = echo::talk::earlier(&app.meta, app.entries.iter().map(|entry| entry.as_ref()), Some(folder));
    let project = app.meta.project_of(Some(folder)).map(|project| {
        let project = Project::open(&app.library, project, |_, _| {}).expect("the documents of the project");
        std::sync::Arc::new(project)
    });
    talk.knowing_for_test(project, earlier)
}

/// Connects the call to the model of the settings, which is the stand-in for Claude Code, and waits until that
/// model has been told what the call knows.
pub fn tell_the_model(screen: &mut Screen) {
    screen.act(Action::SaveSettings);
    screen.wait("what the model is told", |app| app.talk.as_ref().is_some_and(|talk| talk.known().is_some()));
}

pub fn call_text(screen: &mut Screen) -> Text {
    let mut phrases = screen.app().entry(&id(1)).unwrap().segments[..8].to_vec();
    for (index, phrase) in phrases.iter_mut().enumerate() {
        phrase.start_time = 690.0 + index as f64 * 8.0;
    }
    let drafts = [String::new(), "Тогда берём первый вариант, а второй давайте".to_owned()];
    Text { is_ready: true, phrases, drafts, ..Text::default() }
}
