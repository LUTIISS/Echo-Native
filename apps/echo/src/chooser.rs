//! The project chooser: the folder whose recordings the list shows. Closed, it is one button that names the folder
//! and says how much lies in it. Open, it lists every folder, and everything that can be done with folders is here.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use echo_core::documents::Project;
use echo_core::model::{Folder, Metadata};
use echo_core::{Entry, Library, text};
use egui::{Align2, Id, Key, Rect, RectAlign, Response, ScrollArea, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

use crate::app::{Access, Action, Dialog, EchoApp, strip};
use crate::i18n::{Strings, fill};
use crate::sidebar::{self, Naming};
use crate::talk;
use crate::theme::{IconStyle, Weight, colors, font, frame as size, icons, mono, radius};
use crate::tour;
use crate::widgets::{self, MenuItem, clickable, icon, icon_button, line, paint, row_icon_button};

/// What the open list remembers while it is open.
#[derive(Default)]
pub struct Chooser {
    /// What is typed into its search.
    query: String,
    /// The folder whose commands it shows in the place of the folders.
    page: Option<String>,
    /// Opened by recordings that are being dragged to a folder. It closes when they are let go.
    sprung: bool,
    /// When it was drawn last, counted in pictures. A list that was not there a picture ago has just been opened.
    drawn: u64,
    /// A folder that was just made or connected. The open list moves to it once: in a long list its place may be
    /// out of sight, and then nothing would show that it is there.
    pub reveal: Option<String>,
    pub documents: Documents,
}

/// How many documents of a project a model can be told about. Finding that out opens the project, which looks at
/// every file and reads the new ones. So it happens on a thread of its own, and the number is there when it is known.
#[derive(Default)]
pub struct Documents {
    /// By folder, together with the documents that were counted.
    known: HashMap<String, (Vec<PathBuf>, usize)>,
    /// Asked for, and not answered yet.
    asked: HashMap<String, Vec<PathBuf>>,
    counter: Option<Counter>,
}

struct Counter {
    projects: Sender<(Library, Folder)>,
    counted: Receiver<(String, Vec<PathBuf>, usize)>,
}

impl Counter {
    /// One project after the other: reading the documents of several at once would only make all of them slow.
    fn start(ctx: &egui::Context) -> Self {
        let (projects, waiting) = mpsc::channel::<(Library, Folder)>();
        let (sender, counted) = mpsc::channel();
        let ctx = ctx.clone();
        let count = move || {
            for (library, folder) in waiting {
                // The number that a call of this project works with: only what was read can be told to a model.
                let documents = match Project::open(&library, &folder, |_, _| {}) {
                    Ok(project) => talk::known(Some(&project), &[], 0).documents,
                    Err(error) => {
                        log::warn!("cannot count the documents of {}: {error:#}", folder.name);
                        continue;
                    }
                };
                if sender.send((folder.id, folder.documents, documents)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        };
        std::thread::Builder::new().name("documents".into()).spawn(count).expect("the system allows one more thread");
        Self { projects, counted }
    }
}

impl Documents {
    /// The number for a project, if it is known by now. Otherwise it is asked for, once.
    pub fn count(&mut self, folder: &Folder, library: &Library, ctx: &egui::Context) -> Option<usize> {
        if folder.documents.is_empty() {
            return Some(0);
        }
        while let Some(counter) = &self.counter
            && let Ok((id, documents, count)) = counter.counted.try_recv()
        {
            if self.asked.get(&id) == Some(&documents) {
                self.asked.remove(&id);
            }
            self.known.insert(id, (documents, count));
        }
        match self.known.get(&folder.id) {
            Some((documents, count)) if *documents == folder.documents => return Some(*count),
            _ => {}
        }
        if self.asked.get(&folder.id) != Some(&folder.documents) {
            let counter = self.counter.get_or_insert_with(|| Counter::start(ctx));
            self.asked.insert(folder.id.clone(), folder.documents.clone());
            let _ = counter.projects.send((library.clone(), folder.clone()));
        }
        None
    }

    /// The documents of a project may have changed, or another library was opened: `None` forgets all numbers.
    pub fn forget(&mut self, folder: Option<&str>) {
        match folder {
            Some(id) => {
                self.known.remove(id);
                self.asked.remove(id);
            }
            None => (self.known, self.asked) = (HashMap::new(), HashMap::new()),
        }
    }
}

/// How many recordings lie in every folder, counted once for all rows of the open list.
struct Census {
    /// In the folder and in the folders inside it: what the list shows when the folder is chosen.
    inside: HashMap<String, usize>,
    /// What each project, or each folder outside every project, remembers.
    remembered: HashMap<String, usize>,
}

impl Census {
    fn of(meta: &Metadata, entries: &[Arc<Entry>]) -> Self {
        let (mut inside, mut remembered) = (HashMap::new(), HashMap::new());
        for entry in entries {
            for folder in around(meta, entry.folder_id.as_deref()) {
                *inside.entry(folder.id.clone()).or_default() += 1;
            }
            if let Some(keeper) = meta.remembers(entry) {
                *remembered.entry(keeper.id.clone()).or_default() += 1;
            }
        }
        Self { inside, remembered }
    }

    fn inside(&self, folder: &str) -> usize {
        self.inside.get(folder).copied().unwrap_or(0)
    }
}

/// A folder and every folder around it, from the inside out.
fn around<'a>(meta: &'a Metadata, folder: Option<&str>) -> Vec<&'a Folder> {
    let mut found: Vec<&Folder> = Vec::new();
    let mut next = folder.and_then(|id| meta.folder(id));
    while let Some(folder) = next {
        // A damaged file could make a folder its own ancestor.
        if found.iter().any(|known| known.id == folder.id) {
            break;
        }
        found.push(folder);
        next = folder.parent_id.as_deref().and_then(|id| meta.folder(id));
    }
    found
}

/// How many recordings the list shows when this folder is chosen: its own and those of the folders inside it.
pub fn recordings_in(meta: &Metadata, entries: &[Arc<Entry>], folder: &str) -> usize {
    let scope = meta.subtree(folder);
    entries.iter().filter(|entry| entry.folder_id.as_ref().is_some_and(|id| scope.contains(id))).count()
}

/// What lies in a folder, in words: "12 документов · 8 записей, 6 в памяти". The documents are named once they
/// are counted, and the memory where there is something in it.
fn words(t: &Strings, documents: Option<usize>, recordings: usize, remembered: usize) -> String {
    let number = |text: &str, n: usize| fill(text, &[("n", &n.to_string())]);
    let documents = documents.map(|documents| match documents {
        0 => t.no_documents.clone(),
        n => number(&t.documents_count, n),
    });
    let mut recorded = match recordings {
        0 => t.no_recordings.clone(),
        n => number(&t.recordings_count, n),
    };
    if remembered > 0 {
        let memory =
            if remembered == recordings { t.all_in_memory.clone() } else { number(&t.in_memory_count, remembered) };
        recorded += &format!(", {memory}");
    }
    documents.into_iter().chain([recorded]).collect::<Vec<_>>().join(" · ")
}

/// The chosen folder as the closed chooser shows it.
struct Chosen {
    name: String,
    glyph: &'static str,
    words: String,
}

fn chosen(app: &mut EchoApp, ctx: &egui::Context) -> Chosen {
    let t = app.t();
    let folder = app.sidebar.folder.as_deref().and_then(|id| app.meta.folder(id)).cloned();
    let Some(folder) = folder else {
        // A library that is not open yet has not said what is in it, and "no recordings yet" would be a guess.
        let words = if app.access == Access::Open { words(t, None, app.entries.len(), 0) } else { String::new() };
        return Chosen { name: t.all_records.clone(), glyph: icons::STACK, words };
    };
    let recordings = recordings_in(&app.meta, &app.entries, &folder.id);
    let is_project = folder.is_project();
    let documents = if is_project { app.chooser.documents.count(&folder, &app.library, ctx) } else { None };
    let glyph = if is_project { icons::BRIEFCASE } else { icons::FOLDER };
    Chosen { name: folder.name, glyph, words: words(t, documents, recordings, 0) }
}

const PAD: f32 = 10.0;

/// The chooser at the head of the list of recordings: the name of the folder, and under it what lies there.
pub fn in_list(app: &mut EchoApp, ui: &mut Ui) {
    let palette = colors(ui);
    let row = strip(ui, 16.0 + 54.0 + 10.0);
    let rect = Rect::from_min_size(row.min + vec2(sidebar::PAD, 16.0), vec2(row.width() - 2.0 * sidebar::PAD, 54.0));
    tour::mark(app, tour::Spot::Chooser, rect);
    let chosen = chosen(app, ui.ctx());
    let response = button(app, ui, rect, radius::LG, &chosen);
    let top = if chosen.words.is_empty() { rect.center().y } else { rect.top() + 18.0 };
    icon(ui.painter(), pos2(rect.left() + PAD + 8.0, top), chosen.glyph, 16.0, IconStyle::Bold, palette.foreground);
    let arrows = pos2(rect.right() - PAD - 7.0, top);
    icon(ui.painter(), arrows, icons::CARET_UP_DOWN, 14.0, IconStyle::Bold, palette.secondary);
    let left = rect.left() + PAD + 16.0 + 8.0;
    let name = line(ui, &chosen.name, font(13.5, Weight::Semibold), palette.foreground, arrows.x - 7.0 - 8.0 - left);
    paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(left, top));
    let words = line(ui, &chosen.words, font(12.0, Weight::Regular), palette.secondary, rect.width() - 2.0 * PAD);
    paint(ui.painter(), words, Align2::LEFT_CENTER, pos2(rect.left() + PAD, rect.top() + 38.0));
    open(app, ui, &response, RectAlign::BOTTOM_START);
}

/// The chooser in the bar with the modes: one line, at the right end of `room`. What lies in the folder stands
/// after its name while there is room for it.
pub fn in_bar(app: &mut EchoApp, ui: &Ui, room: Rect) {
    const GAP: f32 = 8.0;
    let palette = colors(ui);
    let chosen = chosen(app, ui.ctx());
    let name = line(ui, &chosen.name, font(13.0, Weight::Medium), palette.foreground, 220.0);
    let words = line(ui, &chosen.words, font(12.0, Weight::Regular), palette.secondary, f32::INFINITY);
    let fixed = PAD + 16.0 + GAP + GAP + 14.0 + PAD;
    let with_words = fixed + name.size().x + GAP + words.size().x;
    let words = (!chosen.words.is_empty() && with_words <= room.width()).then_some(words);
    let width = if words.is_some() { with_words } else { (fixed + name.size().x).min(room.width()).max(0.0) };
    let rect = Rect::from_min_max(pos2(room.right() - width, room.top()), room.max);
    // A chooser without room for its sign and its arrows is nothing to point at.
    if width >= fixed {
        tour::mark(app, tour::Spot::Chooser, rect);
    }
    let response = button(app, ui, rect, radius::MD, &chosen);
    let y = rect.center().y;
    icon(ui.painter(), pos2(rect.left() + PAD + 8.0, y), chosen.glyph, 16.0, IconStyle::Bold, palette.foreground);
    let arrows = pos2(rect.right() - PAD - 7.0, y);
    icon(ui.painter(), arrows, icons::CARET_UP_DOWN, 14.0, IconStyle::Bold, palette.secondary);
    let left = rect.left() + PAD + 16.0 + GAP;
    // In a window that leaves less than the name needs, the name is cut and nothing else.
    let name = line(ui, &chosen.name, font(13.0, Weight::Medium), palette.foreground, arrows.x - 7.0 - GAP - left);
    let name = paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(left, y));
    if let Some(words) = words {
        paint(ui.painter(), words, Align2::LEFT_CENTER, pos2(name.right() + GAP, y));
    }
    open(app, ui, &response, RectAlign::BOTTOM_END);
}

/// The ground of the closed chooser. It is called by what it does, and says what is chosen: a screen reader hears
/// "Выбрать проект, Работа, 2 записи".
fn button(app: &EchoApp, ui: &Ui, rect: Rect, corners: u8, chosen: &Chosen) -> Response {
    let palette = colors(ui);
    let response = clickable(ui, rect, "chooser", &app.t().choose_project);
    let said = if chosen.words.is_empty() { chosen.name.clone() } else { format!("{}, {}", chosen.name, chosen.words) };
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(said));
    let hover = widgets::feedback(ui, &response).hover;
    let fill = widgets::blend(palette.surface_raised, palette.highlight, 0.6 * hover);
    ui.painter().rect(rect, corners, fill, Stroke::new(1.0, palette.border_strong), StrokeKind::Inside);
    response
}

/// Shows the list under the closed chooser while it is open. Recordings that are dragged onto the chooser open it,
/// so that they can be dropped on a folder.
fn open(app: &mut EchoApp, ui: &Ui, button: &Response, align: RectAlign) {
    let list = widgets::popover_id(button);
    let is_dragging = egui::DragAndDrop::payload::<Vec<String>>(ui.ctx()).is_some();
    if button.dnd_hover_payload::<Vec<String>>().is_some() && !egui::Popup::is_id_open(ui.ctx(), list) {
        egui::Popup::open_id(ui.ctx(), list);
        app.chooser.sprung = true;
    }
    if app.chooser.sprung && !is_dragging {
        // Whatever was dragged here has been let go, on a folder or beside one.
        egui::Popup::close_id(ui.ctx(), list);
        app.chooser.sprung = false;
    }
    widgets::popover(button, size::CHOOSER, align, |ui| self::list(app, ui));
}

/// The folders can take this much of the open list before they scroll.
const FOLDERS: f32 = 264.0;

fn list(app: &mut EchoApp, ui: &mut Ui) {
    let now = ui.ctx().cumulative_pass_nr();
    let is_fresh = std::mem::replace(&mut app.chooser.drawn, now) + 1 < now;
    if is_fresh {
        // Opened anew, the list begins with all folders, and a name that was being typed when it closed is gone.
        (app.chooser.query, app.chooser.page) = (String::new(), None);
        if matches!(app.sidebar.naming, Some((Naming::Folder(_) | Naming::NewFolder(_), _))) {
            app.sidebar.naming = None;
        }
    }
    if let Some(folder) = app.chooser.page.as_deref().and_then(|id| app.meta.folder(id)).cloned() {
        return commands(app, ui, &folder);
    }
    app.chooser.page = None;
    let t = app.t();
    let palette = colors(ui);

    let field = strip(ui, 36.0);
    ui.painter().rect(field, radius::MD, palette.canvas, Stroke::new(1.0, palette.border_strong), StrokeKind::Inside);
    let glass = pos2(field.left() + 17.0, field.center().y);
    icon(ui.painter(), glass, icons::MAGNIFYING_GLASS, 14.0, IconStyle::Bold, palette.secondary);
    let edit = sidebar::text_field(&mut app.chooser.query, 13.0, Weight::Regular).hint_text(t.find_project.as_str());
    let typed = field.with_min_x(field.left() + 32.0).with_max_x(field.right() - 10.0);
    let search = ui.put(typed, edit.id(Id::unique("project search")));
    if is_fresh {
        search.request_focus();
    }
    ui.add_space(8.0);

    let census = Census::of(&app.meta, &app.entries);
    all_recordings(app, ui);
    // Pasted from a file name of a Mac, a word may have its letters in pieces. The names of folders are whole.
    let wanted = text::composed(app.chooser.query.trim()).to_lowercase();
    let is_found = |folder: &Folder| wanted.is_empty() || folder.name.to_lowercase().contains(&wanted);
    let folders: Vec<(Folder, usize)> = sidebar::tree(app).into_iter().filter(|(folder, _)| is_found(folder)).collect();
    let is_new = sidebar::is_naming(app, &Naming::NewFolder(None));
    if !folders.is_empty() || is_new {
        let head = strip(ui, 28.0);
        let title = line(ui, &t.folders, font(12.0, Weight::Semibold), palette.secondary, head.width() - 16.0);
        let title = paint(ui.painter(), title, Align2::LEFT_CENTER, pos2(head.left() + 8.0, head.center().y + 2.0));
        widgets::read_aloud(ui, title, "folders", &t.folders);
        ScrollArea::vertical().id_salt("folders").max_height(FOLDERS).auto_shrink([false, true]).show(ui, |ui| {
            if is_new {
                new_folder(app, ui, 0);
            }
            for (folder, depth) in &folders {
                // What a search has found stands in one column: the folders around it may not be among it.
                let depth = if wanted.is_empty() { *depth } else { 0 };
                self::folder(app, ui, folder, depth, &census);
                if sidebar::is_naming(app, &Naming::NewFolder(Some(folder.id.clone()))) {
                    new_folder(app, ui, depth + 1);
                }
            }
        });
    } else if !wanted.is_empty() {
        let row = strip(ui, 44.0);
        let nothing = line(ui, &t.no_results, font(13.0, Weight::Regular), palette.secondary, row.width() - 16.0);
        let place = paint(ui.painter(), nothing, Align2::LEFT_CENTER, pos2(row.left() + 8.0, row.center().y));
        widgets::read_aloud(ui, place, "nothing", &t.no_results);
    }
    // Enter takes the first folder that the search has found.
    let is_entered = search.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
    if let Some((first, _)) = folders.first().filter(|_| is_entered && !wanted.is_empty()) {
        app.act(Action::Choose(Some(first.id.clone())));
        ui.close();
    }

    let divider = strip(ui, 9.0);
    let between = Stroke::new(1.0, palette.card_divider);
    ui.painter().hline(divider.shrink2(vec2(6.0, 0.0)).x_range(), divider.center().y, between);
    if command(ui, icons::PLUS, &t.new_folder, None) {
        app.chooser.query.clear();
        app.sidebar.rename(Naming::NewFolder(None), "");
    }
    // Asks for a folder on the disk at once. Its documents go to the folder that is chosen, and with all recordings
    // chosen a project is made for them: nobody has to know that there are two steps.
    if command(ui, icons::FOLDER_PLUS, &t.connect_documents, None) {
        app.act(Action::ConnectDocuments);
        ui.close();
    }
}

/// A command at the foot of the open list. With a reason why it cannot be used now, it is dimmed and says so.
fn command(ui: &mut Ui, glyph: &str, label: &str, missing: Option<&str>) -> bool {
    let palette = colors(ui);
    let row = strip(ui, 36.0);
    let enabled = missing.is_none();
    let response = ui.add_enabled_ui(enabled, |ui| clickable(ui, row, ("command", label), label)).inner;
    let response = match missing {
        Some(reason) => response.on_disabled_hover_text(reason),
        None => response,
    };
    if enabled && (response.hovered() || response.has_focus()) {
        ui.painter().rect_filled(row, radius::MD, palette.highlight);
    }
    let color = if enabled { palette.foreground } else { palette.secondary.gamma_multiply(0.6) };
    icon(ui.painter(), pos2(row.left() + 8.0 + 9.0, row.center().y), glyph, 18.0, IconStyle::Bold, color);
    let text = line(ui, label, font(14.0, Weight::Regular), color, row.width() - 34.0 - 8.0);
    paint(ui.painter(), text, Align2::LEFT_CENTER, pos2(row.left() + 34.0, row.center().y));
    enabled && response.clicked()
}

/// The ground of a row that can be chosen and that takes recordings which are dropped on it. Returns the
/// recordings that have just been dropped.
fn ground(ui: &Ui, row: Rect, response: &Response, is_chosen: bool) -> Option<Vec<String>> {
    let palette = colors(ui);
    if is_chosen {
        ui.painter().rect_filled(row, radius::MD, palette.highlight);
    } else if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(row, radius::MD, palette.highlight.gamma_multiply(0.5));
    }
    if response.dnd_hover_payload::<Vec<String>>().is_some() {
        let outline = Stroke::new(2.0, palette.secondary);
        ui.painter().rect(row.shrink(1.0), radius::MD, palette.highlight, outline, StrokeKind::Inside);
    }
    response.dnd_release_payload::<Vec<String>>().map(|ids| ids.to_vec())
}

/// The row above the folders: everything that is in the library.
fn all_recordings(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let palette = colors(ui);
    let row = strip(ui, 40.0);
    let is_chosen = app.sidebar.folder.is_none();
    let response = clickable(ui, row, "all", &t.all_records);
    // The number of a library that is open. Before that there is none to give.
    let is_open = app.access == Access::Open;
    if is_open {
        let said = words(t, None, app.entries.len(), 0);
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(said));
    }
    if let Some(ids) = ground(ui, row, &response, is_chosen) {
        app.act(Action::Move(ids, None));
    }
    let sign = pos2(row.left() + 8.0 + 9.0, row.center().y);
    icon(ui.painter(), sign, icons::STACK, 18.0, IconStyle::Bold, palette.foreground);
    let mut right = row.right() - 8.0;
    if is_open {
        let count = line(ui, &app.entries.len().to_string(), mono(12.0, Weight::Regular), palette.secondary, 60.0);
        right = paint(ui.painter(), count, Align2::RIGHT_CENTER, pos2(right, row.center().y)).left() - 8.0;
    }
    let left = row.left() + 34.0;
    let name = line(ui, &t.all_records, font(14.0, Weight::Semibold), palette.foreground, right - left);
    paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(left, row.center().y));
    if response.clicked() {
        app.act(Action::Choose(None));
        ui.close();
    }
}

/// A folder in the open list: its name, and under it what lies in it. A project has its own sign, and it also
/// says how many documents it has and how many of its recordings it remembers.
fn folder(app: &mut EchoApp, ui: &mut Ui, folder: &Folder, depth: usize, census: &Census) {
    let t = app.t();
    let palette = colors(ui);
    let row = strip(ui, 52.0);
    let is_project = folder.is_project();
    let documents = if is_project { app.chooser.documents.count(folder, &app.library, ui.ctx()) } else { None };
    let remembered = if is_project { census.remembered.get(&folder.id).copied().unwrap_or(0) } else { 0 };
    let said = words(t, documents, census.inside(&folder.id), remembered);
    let response = clickable(ui, row, ("folder", &folder.id), &folder.name);
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(said.clone()));
    let is_chosen = app.sidebar.folder.as_deref() == Some(&folder.id);
    if let Some(ids) = ground(ui, row, &response, is_chosen) {
        app.act(Action::Move(ids, Some(folder.id.clone())));
    }
    if app.chooser.reveal.as_deref() == Some(&folder.id) {
        response.scroll_to_me(Some(egui::Align::Center));
        app.chooser.reveal = None;
    }

    let left = row.left() + 8.0 + depth as f32 * 16.0;
    let glyph = if is_project { icons::BRIEFCASE } else { icons::FOLDER };
    icon(ui.painter(), pos2(left + 9.0, row.center().y), glyph, 18.0, IconStyle::Bold, palette.foreground);
    let left = left + 18.0 + 8.0;
    if sidebar::is_naming(app, &Naming::Folder(folder.id.clone())) {
        let field =
            Rect::from_min_max(pos2(left - 6.0, row.top() + 10.0), pos2(row.right() - 8.0, row.bottom() - 10.0));
        return named(app, ui, field);
    }
    // The way to the commands of the folder, for whoever does not think of the right button of the mouse. It
    // stays while the pointer or the keys are on it, or it would be gone before it is pressed.
    let more = Rect::from_center_size(pos2(row.right() - 18.0, row.center().y), Vec2::splat(24.0));
    let more_id = ui.scope_id().with(("icon", folder.id.as_str(), t.folder_actions.as_str()));
    let is_reached =
        response.contains_pointer() || response.has_focus() || ui.memory(|memory| memory.has_focus(more_id));
    let mut right = row.right() - 8.0;
    if is_reached {
        right = more.left() - 6.0;
        if row_icon_button(ui, more, &folder.id, icons::DOTS_THREE, 16.0, &t.folder_actions).clicked() {
            app.chooser.page = Some(folder.id.clone());
        }
    }
    let name = line(ui, &folder.name, font(14.0, Weight::Semibold), palette.foreground, right - left);
    paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(left, row.center().y - 9.0));
    let said = line(ui, &said, font(12.0, Weight::Regular), palette.secondary, right - left);
    paint(ui.painter(), said, Align2::LEFT_CENTER, pos2(left, row.center().y + 10.0));

    if response.secondary_clicked() {
        app.chooser.page = Some(folder.id.clone());
    }
    if response.clicked() {
        app.act(Action::Choose(Some(folder.id.clone())));
        ui.close();
    }
}

/// The place of a folder that is being made, with the field for its name.
fn new_folder(app: &mut EchoApp, ui: &mut Ui, depth: usize) {
    let palette = colors(ui);
    let row = strip(ui, 40.0);
    let left = row.left() + 8.0 + depth as f32 * 16.0;
    icon(ui.painter(), pos2(left + 9.0, row.center().y), icons::FOLDER, 18.0, IconStyle::Bold, palette.secondary);
    let field = Rect::from_min_max(pos2(left + 20.0, row.top() + 6.0), pos2(row.right() - 8.0, row.bottom() - 6.0));
    named(app, ui, field);
}

/// The field for the name of a folder with a sign at its end that takes the name. Enter takes it as well, but
/// whoever works with the mouse looks for something to click.
fn named(app: &mut EchoApp, ui: &mut Ui, place: Rect) {
    const SIGN: f32 = 28.0;
    let (field, sign) = place.split_left_right_at_x(place.right() - SIGN - 4.0);
    let done = app.t().done.clone();
    sidebar::naming_field(app, ui, field, 14.0);
    let sign = Rect::from_center_size(sign.center() + vec2(2.0, 0.0), Vec2::splat(SIGN));
    // A click on the sign takes the keys away from the field, and a field that loses them saves its name. So the
    // sign has nothing to do but to be there and be clicked.
    row_icon_button(ui, sign, "name", icons::CHECK, 14.0, &done);
}

/// What can be done with one folder, in the place of the list of folders.
fn commands(app: &mut EchoApp, ui: &mut Ui, folder: &Folder) {
    let t = app.t();
    let palette = colors(ui);
    let head = strip(ui, 36.0);
    let back = Rect::from_center_size(pos2(head.left() + 16.0, head.center().y), Vec2::splat(24.0));
    if icon_button(ui, back, icons::CARET_LEFT, 14.0, &t.back).clicked() {
        app.chooser.page = None;
    }
    let name =
        line(ui, &folder.name, font(14.0, Weight::Semibold), palette.foreground, head.right() - back.right() - 16.0);
    let place = paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(back.right() + 8.0, head.center().y));
    widgets::read_aloud(ui, place, "folder", &folder.name);
    ui.add_space(4.0);

    if MenuItem::new(&t.rename).show(ui) {
        (app.chooser.query, app.chooser.page) = (String::new(), None);
        app.sidebar.rename(Naming::Folder(folder.id.clone()), &folder.name);
    }
    if MenuItem::new(&t.create_subfolder).show(ui) {
        (app.chooser.query, app.chooser.page) = (String::new(), None);
        app.sidebar.rename(Naming::NewFolder(Some(folder.id.clone())), "");
    }
    if MenuItem::new(&t.project_menu).show(ui) {
        app.act(Action::OpenProject(folder.id.clone()));
        ui.close();
    }
    if MenuItem::new(&t.open_in_file_manager).show(ui) {
        if let Some(dir) = app.library.folder_dir(&folder.id, &app.meta) {
            app.act(Action::Reveal(dir));
        }
        ui.close();
    }
    widgets::menu_divider(ui);
    if (MenuItem { destructive: true, ..MenuItem::new(&t.delete) }).show(ui) {
        app.act(Action::Ask(Dialog::DeleteFolder(folder.id.clone())));
        ui.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Language;

    fn folder(id: &str, parent: Option<&str>, about: &str) -> Folder {
        let parent = parent.map_or("null".to_owned(), |parent| format!("\"{parent}\""));
        let json =
            format!(r#"{{"id": "{id}", "name": "{id}", "createdAt": "", "parentId": {parent}, "about": "{about}"}}"#);
        serde_json::from_str(&json).unwrap()
    }

    fn recording(id: &str, folder: Option<&str>, has_summary: bool, in_memory: bool) -> Arc<Entry> {
        let folder = folder.map_or("null".to_owned(), |folder| format!("\"{folder}\""));
        let summary =
            if has_summary { r#", "summary": {"text": "Итоги", "model": "", "createdAt": ""}"# } else { "" };
        let json = format!(
            r#"{{"id": "{id}", "fileName": "{id}.m4a", "createdAt": "2026-12-22T09:30:00.000Z", "folderId": {folder},
                "inProjectMemory": {in_memory}{summary}}}"#
        );
        Arc::new(serde_json::from_str(&json).unwrap())
    }

    /// The project "shop" with a folder and another project inside it, and a folder that belongs to no project.
    fn library() -> (Metadata, Vec<Arc<Entry>>) {
        let folders = vec![
            folder("shop", None, "Редизайн магазина"),
            folder("calls", Some("shop"), ""),
            folder("blog", Some("shop"), "Блог магазина"),
            folder("private", None, ""),
            folder("diary", Some("private"), ""),
        ];
        let entries = vec![
            recording("a", Some("shop"), true, true),
            recording("b", Some("calls"), true, true),
            recording("c", Some("calls"), true, false),
            recording("d", Some("calls"), false, true),
            recording("e", Some("blog"), true, true),
            recording("f", Some("private"), true, true),
            recording("g", Some("diary"), true, true),
            recording("h", None, true, true),
        ];
        (Metadata { folders, ..Metadata::default() }, entries)
    }

    /// The number under a folder is the number of recordings that the list shows when the folder is chosen, and
    /// the number in the memory is the number of recordings that the next call there is told about.
    #[test]
    fn a_folder_counts_what_lies_in_it_and_in_the_folders_inside_it() {
        let (meta, entries) = library();
        let census = Census::of(&meta, &entries);
        let inside = ["shop", "calls", "blog", "private", "diary"].map(|folder| census.inside(folder));
        assert_eq!(inside, [5, 3, 1, 2, 1]);
        for folder in ["shop", "calls", "blog", "private", "diary", "no such folder"] {
            assert_eq!(census.inside(folder), recordings_in(&meta, &entries, folder), "{folder}");
        }
        // Taken out of the memory, without a summary, or kept by the project inside: not told to a call of "shop".
        let told = |folder: &str| talk::earlier(&meta, entries.iter().map(Arc::as_ref), Some(folder)).len();
        for keeper in ["shop", "blog", "private", "diary"] {
            assert_eq!(census.remembered.get(keeper).copied().unwrap_or(0), told(keeper), "{keeper}");
        }
        assert_eq!((told("shop"), told("blog"), told("private")), (2, 1, 1));
        assert!(!census.remembered.contains_key("calls"), "a folder of a project keeps no memory of its own");

        // Each the parent of the other: the count still ends, and counts each recording once.
        let circle =
            Metadata { folders: vec![folder("a", Some("b"), ""), folder("b", Some("a"), "")], ..Metadata::default() };
        let census = Census::of(&circle, &[recording("x", Some("a"), false, true)]);
        assert_eq!((census.inside("a"), census.inside("b")), (1, 1));
    }

    #[test]
    fn what_lies_in_a_folder_is_said_in_the_words_of_the_language() {
        let t = Language::Russian.strings();
        assert_eq!(words(t, Some(12), 8, 6), "12 документов · 8 записей, 6 в памяти");
        assert_eq!(words(t, Some(4), 6, 6), "4 документа · 6 записей, все в памяти");
        assert_eq!(words(t, Some(248), 0, 0), "248 документов · записей пока нет");
        assert_eq!(words(t, Some(0), 3, 0), "без документов · 3 записи");
        // Not counted yet, or a folder that is no project: the documents are not named at all.
        assert_eq!(words(t, None, 1, 0), "1 запись");
        assert_eq!(words(t, None, 21, 1), "21 запись, 1 в памяти");
        assert_eq!(words(Language::English.strings(), Some(1), 2, 1), "1 document · 2 recordings, 1 in memory");
        assert_eq!(words(Language::German.strings(), Some(2), 1, 1), "2 Dokumente · 1 Aufnahme, alle im Gedächtnis");
        assert_eq!(words(Language::French.strings(), Some(0), 0, 0), "aucun document · aucun enregistrement");
    }

    /// Nothing is read on the thread of the window: the number comes later, and is asked for once.
    #[test]
    fn the_documents_of_a_project_are_counted_in_the_background_and_again_when_they_change() {
        let dir = tempfile::tempdir().unwrap();
        let files = dir.path().join("Документы");
        std::fs::create_dir_all(&files).unwrap();
        for (name, text) in [("Бриф.txt", "Срок 12 дней"), ("Смета.md", "Цена 180 000"), ("Скан.pdf", "not a pdf")]
        {
            std::fs::write(files.join(name), text).unwrap();
        }
        let library = Library::open(dir.path().join("library")).unwrap();
        let project =
            Folder { documents: vec![files.clone()], ..library.create_folder("Пекарня", None).unwrap() };
        let ctx = egui::Context::default();
        let mut documents = Documents::default();
        let counted = |documents: &mut Documents, folder: &Folder| {
            let start = std::time::Instant::now();
            loop {
                if let Some(count) = documents.count(folder, &library, &ctx) {
                    return count;
                }
                assert!(start.elapsed() < std::time::Duration::from_secs(20), "the documents were never counted");
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };

        assert_eq!(documents.count(&project, &library, &ctx), None, "the first answer does not wait for the disk");
        assert_eq!(counted(&mut documents, &project), 2, "the two that could be read, as a call would be told");
        assert_eq!(documents.asked.len(), 0);
        // A project without documents needs no look at the disk at all.
        let empty = Folder { documents: Vec::new(), ..project.clone() };
        assert_eq!(Documents::default().count(&empty, &library, &ctx), Some(0));
        // Another document is added in the window of the project: the old number is not shown for the new list.
        let more = Folder { documents: vec![files.clone(), files.join("Бриф.txt")], ..project.clone() };
        assert_eq!(documents.count(&more, &library, &ctx), None);
        assert_eq!(counted(&mut documents, &more), 2, "the same file chosen twice is one document");
        // Forgotten, it is counted anew: a file may have been written since.
        std::fs::write(files.join("Письмо.txt"), "Добрый день").unwrap();
        documents.forget(Some(&project.id));
        assert_eq!(documents.count(&more, &library, &ctx), None);
        assert_eq!(counted(&mut documents, &more), 3);
    }
}
