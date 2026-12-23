//! The left side of the window: recent work, folders and all transcripts.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};

use echo_core::model::Folder;
use echo_core::{Entry, text};
use egui::{
    Align2, Color32, ColorImage, CursorIcon, Id, Key, Rect, ScrollArea, Sense, Stroke, StrokeKind, TextEdit,
    TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2,
};

use crate::app::{Access, Action, Dialog, EchoApp, Session, Status, View, strip};
use crate::i18n::{Language, Strings};
use crate::theme::{FAST, IconStyle, Weight, colors, font, icons, mono, radius};
use crate::widgets::{self, Button, ButtonKind, MenuItem, clickable, icon, icon_button, line, paint, row_icon_button};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DateFilter {
    #[default]
    All,
    Today,
    Yesterday,
    Week,
    Month,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortField {
    Date,
    Name,
    Duration,
    Language,
}

/// What a text field in the list is renaming or naming.
#[derive(Clone, Debug, PartialEq)]
enum Naming {
    Entry(String),
    Folder(String),
    NewFolder(Option<String>),
}

/// Pages of an entry's context menu.
#[derive(Clone, Copy, Default, PartialEq)]
enum MenuPage {
    #[default]
    Main,
    Tags,
    Folders,
}

pub struct Sidebar {
    pub collapsed: bool,
    width: f32,
    pub search: String,
    pub filter: DateFilter,
    pub sort: SortField,
    pub descending: bool,
    pub folder: Option<String>,
    pub expanded: HashSet<String>,
    pub tag: Option<String>,
    /// Entries picked with Shift or Cmd.
    pub selected: BTreeSet<String>,
    anchor: Option<String>,
    naming: Option<(Naming, String)>,
    menu_page: MenuPage,
    new_tag: String,
    folders_open: bool,
    folders_height: f32,
    sessions_open: bool,
    thumbnails: HashMap<String, Thumbnail>,
}

/// Pictures are read on other threads: a file that iCloud has moved away takes a while.
enum Thumbnail {
    Loading(Receiver<Option<ColorImage>>),
    Ready(TextureHandle),
    Missing,
}

impl Default for Sidebar {
    fn default() -> Self {
        Self {
            collapsed: false,
            width: Self::MIN_WIDTH,
            search: String::new(),
            filter: DateFilter::All,
            sort: SortField::Date,
            descending: true,
            folder: None,
            expanded: HashSet::new(),
            tag: None,
            selected: BTreeSet::new(),
            anchor: None,
            naming: None,
            menu_page: MenuPage::Main,
            new_tag: String::new(),
            folders_open: true,
            folders_height: 220.0,
            sessions_open: true,
            thumbnails: HashMap::new(),
        }
    }
}

impl Sidebar {
    const MIN_WIDTH: f32 = 260.0;
    const MAX_WIDTH: f32 = 300.0;
    const COMPACT: f32 = 56.0;

    pub fn animated_width(&self, ctx: &egui::Context) -> f32 {
        let open = ctx.animate_bool_with_time(Id::unique("sidebar open"), !self.collapsed, 0.2);
        egui::lerp(Self::COMPACT..=self.width, open)
    }

    pub fn resize_handle(&mut self, ui: &Ui, top: egui::Pos2, height: f32) {
        if self.collapsed {
            return;
        }
        let rect = Rect::from_min_size(top, vec2(5.0, height));
        let response =
            ui.interact(rect, Id::unique("sidebar edge"), Sense::drag()).on_hover_cursor(CursorIcon::ResizeColumn);
        if let Some(pointer) = response.interact_pointer_pos() {
            self.width = (pointer.x - ui.max_rect().left()).clamp(Self::MIN_WIDTH, Self::MAX_WIDTH);
        }
    }

    /// Entries that pass every filter, in the chosen order.
    pub fn visible(&self, entries: &[Arc<Entry>], today: jiff::civil::Date) -> Vec<Arc<Entry>> {
        // Pasted from a file name of a Mac, a word may have its letters in pieces. The names in the library are whole.
        let search = text::composed(self.search.trim()).to_lowercase();
        let mut visible: Vec<Arc<Entry>> = entries
            .iter()
            .filter(|entry| self.folder.is_none() || entry.folder_id == self.folder)
            .filter(|entry| self.tag.as_ref().is_none_or(|tag| entry.tag_ids.contains(tag)))
            .filter(|entry| search.is_empty() || entry.file_name.to_lowercase().contains(&search))
            .filter(|entry| {
                self.filter == DateFilter::All || date(entry).is_some_and(|date| self.in_range(date, today))
            })
            .cloned()
            .collect();
        visible.sort_by(|a, b| {
            let order = match self.sort {
                SortField::Date => a.created_at.cmp(&b.created_at),
                SortField::Name => a.file_name.to_lowercase().cmp(&b.file_name.to_lowercase()),
                SortField::Duration => a.audio_duration.unwrap_or(0.0).total_cmp(&b.audio_duration.unwrap_or(0.0)),
                SortField::Language => a.detected_language.cmp(&b.detected_language),
            };
            if self.descending { order.reverse() } else { order }
        });
        visible
    }

    fn in_range(&self, date: jiff::civil::Date, today: jiff::civil::Date) -> bool {
        let days = (today - date).get_days();
        match self.filter {
            DateFilter::All => true,
            DateFilter::Today => days <= 0,
            DateFilter::Yesterday => days == 1,
            DateFilter::Week => days <= 7,
            DateFilter::Month => days <= 30,
        }
    }

    fn rename(&mut self, target: Naming, text: &str) {
        self.naming = Some((target, text.to_owned()));
    }
}

/// The local day on which an entry was made.
/// The second line of an entry in the list: how long it is and when it was made, in the words of the language.
/// The header of an open recording says the length the same way.
fn details(language: Language, entry: &Entry) -> String {
    let created = date(entry).map(|date| language.date(date)).unwrap_or_default();
    match entry.audio_duration {
        Some(seconds) if seconds > 0.0 => format!("{} · {created}", language.length(seconds)),
        _ => created,
    }
}

pub fn date(entry: &Entry) -> Option<jiff::civil::Date> {
    let time: jiff::Timestamp = entry.created_at.parse().ok()?;
    Some(time.to_zoned_datetime(jiff::tz::TimeZone::system()).date())
}

const PAD: f32 = 16.0;

pub fn show(app: &mut EchoApp, ui: &mut Ui) {
    if app.sidebar.collapsed {
        return compact(app, ui);
    }
    ui.set_width(app.sidebar.width);
    header(app, ui);
    sessions(app, ui);
    search(app, ui);
    filters(app, ui);
    folders(app, ui);
    batch_bar(app, ui);
    const FOOTER: f32 = 51.0;
    let list_height = (ui.available_height() - FOOTER).max(0.0);
    history(app, ui, list_height);
    footer(app, ui, FOOTER);
}

fn header(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let palette = colors(ui);
    let row = strip(ui, 58.0);
    let tile = Rect::from_min_size(row.min + vec2(PAD, PAD), Vec2::splat(32.0));
    logo_tile(ui, tile);
    let name = line(ui, &t.app_name, font(20.0, Weight::Bold), palette.foreground, 120.0);
    let name = paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(tile.right() + 8.0, tile.center().y));
    if clickable(ui, tile.union(name), "home", &t.app_name).clicked() {
        app.sidebar.selected.clear();
        app.act(Action::Show(View::Drop));
    }
    let hide = Rect::from_center_size(pos2(row.right() - PAD - 14.0, tile.center().y), Vec2::splat(28.0));
    if icon_button(ui, hide, icons::SIDEBAR_SIMPLE, 18.0, &t.hide_sidebar).clicked() {
        app.sidebar.collapsed = true;
    }

    let button = strip(ui, 34.0).shrink2(vec2(PAD, 0.0));
    if Button::new(&t.new_transcription, ButtonKind::Raised).icon(icons::PLUS).show_in(ui, button).clicked() {
        app.act(Action::PickFiles);
    }
    ui.add_space(8.0);
    let button = strip(ui, 34.0).shrink2(vec2(PAD, 0.0));
    let label = match &app.live {
        Some(live) => format!("{} {}", t.recording, text::timestamp(live.elapsed.as_secs_f64())),
        None => t.record_call.clone(),
    };
    let dot = if app.live.is_some() { pulse(ui, RECORDING) } else { RECORDING };
    if Button::new(&label, ButtonKind::Raised).record_dot(dot).show_in(ui, button).clicked() {
        app.act(Action::Show(View::Record));
    }
    ui.add_space(10.0);
}

/// Brighter than the destructive color, so that a small dot is visible on black.
pub const RECORDING: Color32 = Color32::from_rgb(0xef, 0x44, 0x44);

/// Fades in and out while something is being recorded.
pub fn pulse(ui: &Ui, color: Color32) -> Color32 {
    let phase = (ui.input(|i| i.time) * std::f64::consts::PI).sin() as f32;
    color.gamma_multiply(0.7 + 0.3 * phase)
}

fn logo_tile(ui: &Ui, tile: Rect) {
    ui.painter().rect_filled(tile, radius::MD, Color32::from_gray(0x0a));
    widgets::logo(ui.painter(), tile.center(), 18.0, Color32::WHITE);
}

// Sessions

fn sessions(app: &mut EchoApp, ui: &mut Ui) {
    if app.sessions.is_empty() {
        return;
    }
    let t = app.t();
    let palette = colors(ui);
    ui.add_space(4.0);
    let title = format!("{} ({})", t.sessions, app.sessions.len());
    let row = strip(ui, 32.0);
    if widgets::section_title(ui, pos2(row.left() + PAD, row.center().y), &title, app.sidebar.sessions_open).clicked() {
        app.sidebar.sessions_open = !app.sidebar.sessions_open;
    }
    if app.sidebar.sessions_open {
        let mut actions = Vec::new();
        ScrollArea::vertical().id_salt("sessions").max_height(160.0).auto_shrink([false, true]).show(ui, |ui| {
            for session in &app.sessions {
                let focused = app.view == View::Session(session.id.clone());
                actions.extend(session_row(ui, session, focused, t));
            }
        });
        app.actions.append(&mut actions);
    }
    ui.add_space(4.0);
    let line = strip(ui, 1.0);
    ui.painter().rect_filled(line, 0, palette.border);
    ui.add_space(8.0);
}

fn session_row(ui: &mut Ui, session: &Session, focused: bool, t: &Strings) -> Option<Action> {
    let palette = colors(ui);
    let row = strip(ui, if session.status == Status::Processing { 38.0 } else { 44.0 });
    let response = clickable(ui, row, ("session", &session.id), &session.name);
    if focused || response.hovered() {
        ui.painter().rect_filled(row, 0, if focused { palette.highlight } else { palette.surface });
    }
    let tile = Rect::from_center_size(pos2(row.left() + PAD + 12.0, row.center().y), Vec2::splat(24.0));
    ui.painter().rect_filled(tile, radius::SM, palette.surface_raised);
    session_sign(ui, session, tile.center(), 14.0);

    let close = Rect::from_center_size(pos2(row.right() - PAD - 9.0, row.center().y), Vec2::splat(20.0));
    let left = tile.right() + 10.0;
    let width = close.left() - 6.0 - left;
    let name = line(ui, &session.name, font(13.0, Weight::Medium), palette.foreground, width);
    match &session.status {
        Status::Processing => {
            paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(left, row.center().y - 3.0));
            let bar = Rect::from_min_size(pos2(left, row.center().y + 8.0), vec2(width, 2.0));
            widgets::progress(ui, bar, (session.fraction > 0.0).then_some(session.fraction));
        }
        status => {
            paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(left, row.center().y - 7.0));
            let (note, color) = match status {
                Status::Failed(_) => (&t.failed, palette.destructive_text),
                _ => (&t.queued, palette.secondary),
            };
            let note = line(ui, note, font(10.0, Weight::Regular), color, width);
            paint(ui.painter(), note, Align2::LEFT_CENTER, pos2(left, row.center().y + 9.0));
        }
    }
    if row_icon_button(ui, close, &session.id, icons::X, 10.0, &t.cancel).clicked() {
        return Some(Action::Ask(Dialog::CancelSession(session.id.clone())));
    }
    response.clicked().then(|| Action::Show(View::Session(session.id.clone())))
}

fn session_sign(ui: &Ui, session: &Session, center: egui::Pos2, size: f32) {
    let palette = colors(ui);
    match session.status {
        Status::Processing => widgets::spinner(ui, center, size, palette.foreground),
        Status::Queued => icon(ui.painter(), center, icons::HOURGLASS, size - 2.0, IconStyle::Bold, palette.secondary),
        Status::Failed(_) => icon(ui.painter(), center, icons::WARNING_CIRCLE, size, IconStyle::Fill, RECORDING),
    }
}

// Search and filters

fn search(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let palette = colors(ui);
    let field = strip(ui, 28.0).shrink2(vec2(PAD, 0.0));
    ui.painter().rect(field, radius::MD, palette.surface_raised, Stroke::new(1.0, palette.border), StrokeKind::Inside);
    let glass = pos2(field.left() + 16.0, field.center().y);
    let faded = palette.foreground.gamma_multiply(0.4);
    icon(ui.painter(), glass, icons::MAGNIFYING_GLASS, 14.0, IconStyle::Bold, faded);
    let input = field.with_min_x(field.left() + 29.0).with_max_x(field.right() - 26.0);
    let edit = text_field(&mut app.sidebar.search, 12.0, Weight::Regular).hint_text(t.search_placeholder.as_str());
    ui.put(input, edit.id(search_id()));
    if !app.sidebar.search.is_empty() {
        let clear = Rect::from_center_size(pos2(field.right() - 14.0, field.center().y), Vec2::splat(18.0));
        if icon_button(ui, clear, icons::X, 10.0, &t.clear_search).clicked() {
            app.sidebar.search.clear();
        }
    }
    ui.add_space(8.0);
}

fn search_id() -> Id {
    Id::unique("search field")
}

/// A text field without a box of its own.
pub fn text_field(text: &mut String, size: f32, weight: Weight) -> TextEdit<'_> {
    TextEdit::singleline(text)
        .font(font(size, weight))
        .frame(egui::Frame::NONE)
        .margin(egui::Margin::ZERO)
        .align(egui::Align2::LEFT_CENTER)
}

fn filters(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let palette = colors(ui);
    let row = strip(ui, 30.0);
    let sort = Rect::from_center_size(pos2(row.right() - 25.0, row.center().y - 2.0), vec2(30.0, 22.0));
    let chips = Rect::from_min_max(pos2(row.left() + PAD, row.top() + 2.0), pos2(sort.left() - 4.0, row.top() + 24.0));
    widgets::inside(ui, chips, "chips", |ui| {
        widgets::chip_row(ui, palette.chrome, |ui| {
            for (filter, label) in [
                (DateFilter::All, &t.filter_all),
                (DateFilter::Today, &t.filter_today),
                (DateFilter::Yesterday, &t.filter_yesterday),
                (DateFilter::Week, &t.filter7d),
                (DateFilter::Month, &t.filter30d),
            ] {
                let active = app.sidebar.filter == filter;
                let weight = if active { Weight::Semibold } else { Weight::Regular };
                let color = if active { palette.background } else { palette.secondary };
                let label_galley = line(ui, label, font(12.0, weight), color, 200.0);
                let size = vec2(label_galley.size().x + 20.0, 22.0);
                let (chip, _) = ui.allocate_exact_size(size, Sense::hover());
                let response = clickable(ui, chip, ("filter", label), label);
                let hover = widgets::feedback(ui, &response).hover;
                let fill = if active {
                    palette.foreground
                } else {
                    widgets::blend(palette.surface_raised, palette.highlight, hover)
                };
                ui.painter().rect_filled(chip, 11.0, fill);
                paint(ui.painter(), label_galley, Align2::CENTER_CENTER, chip.center());
                if response.clicked() {
                    app.sidebar.filter = filter;
                }
            }
        });
    });
    let response = icon_button(ui, sort, icons::SORT_ASCENDING, 14.0, &t.sort_by);
    widgets::dropdown(&response, 180.0, |ui| {
        widgets::menu_title(ui, &t.sort_by);
        for (field, label) in [
            (SortField::Date, &t.sort_by_date),
            (SortField::Name, &t.sort_by_name),
            (SortField::Duration, &t.sort_by_duration),
            (SortField::Language, &t.sort_by_language),
        ] {
            let active = app.sidebar.sort == field;
            let arrow = if app.sidebar.descending { icons::ARROW_DOWN } else { icons::ARROW_UP };
            let item = MenuItem { selected: active, trailing: active.then_some(arrow), ..MenuItem::new(label) };
            if item.show(ui) {
                // Choosing the same field again turns the order around.
                app.sidebar.descending = if active { !app.sidebar.descending } else { field == SortField::Date };
                app.sidebar.sort = field;
            }
        }
    });
    tag_chips(app, ui);
}

fn tag_chips(app: &mut EchoApp, ui: &mut Ui) {
    if app.meta.tags.is_empty() {
        return;
    }
    let t = app.t();
    let palette = colors(ui);
    let row = strip(ui, 28.0).shrink2(vec2(PAD, 0.0));
    let mut actions = Vec::new();
    widgets::inside(ui, row.with_max_y(row.top() + 20.0), "tags", |ui| {
        widgets::chip_row(ui, palette.chrome, |ui| {
            for tag in &app.meta.tags {
                let active = app.sidebar.tag.as_ref() == Some(&tag.id);
                let color = tag_color(&tag.color);
                let weight = if active { Weight::Semibold } else { Weight::Regular };
                let name =
                    line(ui, &tag.name, font(10.0, weight), if active { color } else { palette.secondary }, 120.0);
                let (chip, _) = ui.allocate_exact_size(vec2(name.size().x + 25.0, 18.0), Sense::hover());
                let response = clickable(ui, chip, ("tag", &tag.id), &tag.name);
                let (fill, border) = if active {
                    (color.gamma_multiply(0.19), color.gamma_multiply(0.38))
                } else {
                    (Color32::TRANSPARENT, palette.border)
                };
                ui.painter().rect(chip, 9.0, fill, Stroke::new(1.0, border), StrokeKind::Inside);
                ui.painter().circle_filled(pos2(chip.left() + 11.0, chip.center().y), 3.0, color);
                paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(chip.left() + 17.0, chip.center().y));
                widgets::context_menu(&response, 160.0, |ui| {
                    if (MenuItem { destructive: true, ..MenuItem::new(&t.remove_tag) }).show(ui) {
                        actions.push(Action::Ask(Dialog::DeleteTag(tag.id.clone())));
                        ui.close();
                    }
                });
                if response.clicked() {
                    app.sidebar.tag = (!active).then(|| tag.id.clone());
                }
            }
        });
    });
    app.actions.append(&mut actions);
}

pub fn tag_color(hex: &str) -> Color32 {
    Color32::from_hex(hex).unwrap_or(Color32::GRAY)
}

// Folders

fn folders(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let palette = colors(ui);
    let border = strip(ui, 1.0);
    ui.painter().rect_filled(border, 0, palette.border);
    let row = strip(ui, 39.0);
    let title = pos2(row.left() + PAD, row.center().y);
    if widgets::section_title(ui, title, &t.folders, app.sidebar.folders_open).clicked() {
        app.sidebar.folders_open = !app.sidebar.folders_open;
    }
    let add = Rect::from_center_size(pos2(row.right() - PAD - 12.0, row.center().y), Vec2::splat(24.0));
    if icon_button(ui, add, icons::PLUS, 14.0, &t.new_folder).clicked() {
        app.sidebar.folders_open = true;
        app.sidebar.rename(Naming::NewFolder(None), "");
    }
    if app.sidebar.folders_open {
        let height = app.sidebar.folders_height - 40.0;
        ScrollArea::vertical().id_salt("folders").max_height(height).auto_shrink([false, true]).show(ui, |ui| {
            ui.add_space(4.0);
            if is_naming(app, &Naming::NewFolder(None)) {
                new_folder_row(app, ui, 0);
            }
            folder_row(app, ui, None, 0);
            let roots: Vec<Folder> = app.meta.children(None).into_iter().cloned().collect();
            for folder in &roots {
                folder_branch(app, ui, folder, 0);
            }
            ui.add_space(4.0);
        });
    }
    // The line below the folders can be dragged to give them more or less room.
    let handle = strip(ui, 7.0);
    let response =
        ui.interact(handle, Id::unique("folders edge"), Sense::drag()).on_hover_cursor(CursorIcon::ResizeRow);
    let color = if response.dragged() { palette.border_strong } else { palette.border };
    ui.painter().hline(handle.x_range(), handle.top() + 0.5, Stroke::new(1.0, color));
    if response.dragged() {
        app.sidebar.folders_height = (app.sidebar.folders_height + response.drag_delta().y).clamp(100.0, 400.0);
    }
}

fn is_naming(app: &EchoApp, target: &Naming) -> bool {
    app.sidebar.naming.as_ref().is_some_and(|(naming, _)| naming == target)
}

fn folder_branch(app: &mut EchoApp, ui: &mut Ui, folder: &Folder, depth: usize) {
    folder_row(app, ui, Some(folder), depth);
    if !app.sidebar.expanded.contains(&folder.id) {
        return;
    }
    let children: Vec<Folder> = app.meta.children(Some(&folder.id)).into_iter().cloned().collect();
    for child in &children {
        folder_branch(app, ui, child, depth + 1);
    }
    if is_naming(app, &Naming::NewFolder(Some(folder.id.clone()))) {
        new_folder_row(app, ui, depth + 1);
    }
}

/// A folder, or "all records" when `folder` is `None`.
fn folder_row(app: &mut EchoApp, ui: &mut Ui, folder: Option<&Folder>, depth: usize) {
    let t = app.t();
    let palette = colors(ui);
    let row = strip(ui, 33.0);
    let id = folder.map(|folder| folder.id.clone());
    let name = folder.map_or(t.all_records.as_str(), |folder| folder.name.as_str());
    let active = app.sidebar.folder == id;
    let response = clickable(ui, row, ("folder", &id), name);
    if active || response.hovered() {
        ui.painter().rect_filled(row, 0, if active { palette.highlight } else { palette.surface });
    }
    if response.dnd_hover_payload::<Vec<String>>().is_some() {
        let outline = Stroke::new(2.0, palette.border_strong);
        ui.painter().rect(row.shrink(1.0), radius::MD, palette.highlight, outline, StrokeKind::Inside);
    }
    if let Some(ids) = response.dnd_release_payload::<Vec<String>>() {
        app.act(Action::Move(ids.to_vec(), id.clone()));
    }

    let mut left = row.left() + PAD + depth as f32 * 20.0;
    let mut right = row.right() - PAD;
    let count = match folder {
        None => app.entries.len(),
        Some(folder) => app.entries.iter().filter(|entry| entry.folder_id.as_ref() == Some(&folder.id)).count(),
    };
    if let Some(folder) = folder {
        let has_children = app.meta.folders.iter().any(|child| child.parent_id.as_ref() == Some(&folder.id));
        if has_children {
            let open = app.sidebar.expanded.contains(&folder.id);
            let arrow = Rect::from_center_size(pos2(left + 8.0, row.center().y), Vec2::splat(20.0));
            let glyph = if open { icons::CARET_DOWN } else { icons::CARET_RIGHT };
            let label = format!("{}: {name}", if open { &t.collapse } else { &t.expand });
            if row_icon_button(ui, arrow, &folder.id, glyph, 12.0, &label).clicked() {
                if open {
                    app.sidebar.expanded.remove(&folder.id);
                } else {
                    app.sidebar.expanded.insert(folder.id.clone());
                }
            }
        }
        left += 26.0;
        let add = Rect::from_center_size(pos2(right - 10.0, row.center().y), Vec2::splat(20.0));
        // Shown under the pointer only. The context menu has the same command.
        let add_label = &t.create_subfolder;
        if response.contains_pointer() && row_icon_button(ui, add, &folder.id, icons::PLUS, 12.0, add_label).clicked() {
            app.sidebar.expanded.insert(folder.id.clone());
            app.sidebar.rename(Naming::NewFolder(Some(folder.id.clone())), "");
        }
        right -= 30.0;
    }
    let (glyph, color) = match folder {
        None => (icons::BOOKS, palette.foreground),
        Some(folder) if folder.is_project() => (icons::BRIEFCASE, palette.secondary),
        Some(_) => (icons::FOLDER, palette.secondary),
    };
    icon(ui.painter(), pos2(left + 9.0, row.center().y), glyph, 18.0, IconStyle::Fill, color);
    left += 28.0;

    if let Some(folder) = folder
        && is_naming(app, &Naming::Folder(folder.id.clone()))
    {
        let field = Rect::from_min_max(pos2(left, row.top() + 3.0), pos2(row.right() - PAD, row.bottom() - 3.0));
        naming_field(app, ui, field, 14.0);
        return;
    }
    if count > 0 {
        let count = line(ui, &format!("({count})"), font(13.0, Weight::Regular), palette.secondary, 60.0);
        right = paint(ui.painter(), count, Align2::RIGHT_CENTER, pos2(right, row.center().y)).left() - 8.0;
    }
    let weight = if active { Weight::Semibold } else { Weight::Medium };
    let label = line(ui, name, font(14.0, weight), palette.foreground, right - left);
    paint(ui.painter(), label, Align2::LEFT_CENTER, pos2(left, row.center().y));

    if response.clicked() {
        app.sidebar.folder = id.clone();
    }
    widgets::context_menu(&response, 220.0, |ui| {
        let Some(folder) = folder else {
            if MenuItem::new(&t.new_folder).show(ui) {
                app.sidebar.rename(Naming::NewFolder(None), "");
                ui.close();
            }
            return;
        };
        if MenuItem::new(&t.rename).show(ui) {
            app.sidebar.rename(Naming::Folder(folder.id.clone()), &folder.name);
            ui.close();
        }
        if MenuItem::new(&t.create_subfolder).show(ui) {
            app.sidebar.expanded.insert(folder.id.clone());
            app.sidebar.rename(Naming::NewFolder(Some(folder.id.clone())), "");
            ui.close();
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
    });
}

fn new_folder_row(app: &mut EchoApp, ui: &mut Ui, depth: usize) {
    let palette = colors(ui);
    let row = strip(ui, 33.0);
    let left = row.left() + PAD + depth as f32 * 20.0 + if depth > 0 { 26.0 } else { 0.0 };
    icon(ui.painter(), pos2(left + 9.0, row.center().y), icons::FOLDER, 18.0, IconStyle::Fill, palette.secondary);
    let field = Rect::from_min_max(pos2(left + 28.0, row.top() + 3.0), pos2(row.right() - PAD, row.bottom() - 3.0));
    naming_field(app, ui, field, 14.0);
}

/// The field for a new name. Enter and a click elsewhere save it, Escape gives up.
fn naming_field(app: &mut EchoApp, ui: &mut Ui, rect: Rect, size: f32) {
    let palette = colors(ui);
    let hint = app.t().new_folder.as_str();
    let Some((target, name)) = &mut app.sidebar.naming else { return };
    let border = Stroke::new(1.0, palette.border_strong);
    ui.painter().rect(rect, radius::SM, palette.surface_raised, border, StrokeKind::Inside);
    let id = Id::unique("naming field");
    let is_new = ui.data(|data| data.get_temp::<Naming>(id)).as_ref() != Some(target);
    let mut edit = text_field(name, size, Weight::Medium).id(id);
    if matches!(target, Naming::NewFolder(_)) {
        edit = edit.hint_text(hint);
    }
    let response = ui.put(rect.shrink2(vec2(6.0, 0.0)), edit);
    if is_new {
        response.request_focus();
        // The name without its extension is selected: that is the part people change.
        let end = echo_core::model::base_name(name).chars().count();
        let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        let range = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(end));
        state.cursor.set_char_range(Some(range));
        state.store(ui.ctx(), id);
        let target = target.clone();
        ui.data_mut(|data| data.insert_temp(id, target));
        return;
    }
    if !response.lost_focus() {
        return;
    }
    ui.data_mut(|data| data.remove::<Naming>(id));
    let Some((target, name)) = app.sidebar.naming.take() else { return };
    if ui.input(|input| input.key_pressed(Key::Escape)) || name.trim().is_empty() {
        return;
    }
    app.act(match target {
        Naming::Entry(id) => Action::Rename(id, name),
        Naming::Folder(id) => Action::RenameFolder(id, name),
        Naming::NewFolder(parent) => Action::CreateFolder { parent, name },
    });
}

// Entries

fn batch_bar(app: &mut EchoApp, ui: &mut Ui) {
    let shown = ui.ctx().animate_bool_with_time(Id::unique("batch"), !app.sidebar.selected.is_empty(), FAST);
    if app.sidebar.selected.is_empty() || shown == 0.0 {
        return;
    }
    let t = app.t();
    let palette = colors(ui);
    let row = strip(ui, 40.0 * shown);
    ui.painter().rect_filled(row, 0, palette.highlight);
    let count = format!("{} {}", app.sidebar.selected.len(), t.selected);
    let count = line(ui, &count, font(12.0, Weight::Semibold), palette.foreground, 90.0);
    paint(ui.painter(), count, Align2::LEFT_CENTER, pos2(row.left() + 12.0, row.center().y));
    let area = row.shrink2(vec2(12.0, 0.0));
    widgets::inside(ui, area, "batch", |ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if Button::new(&t.cancel, ButtonKind::Outline).small().show(ui).clicked() {
                app.sidebar.selected.clear();
            }
            if Button::new(&t.delete, ButtonKind::Destructive).small().show(ui).clicked() {
                app.act(Action::Ask(Dialog::DeleteEntries(app.sidebar.selected.iter().cloned().collect())));
            }
        });
    });
}

fn history(app: &mut EchoApp, ui: &mut Ui, height: f32) {
    let t = app.t();
    let today = app.today();
    if app.access != Access::Open {
        let area = strip(ui, height);
        return no_library(app, ui, area);
    }
    let visible = app.sidebar.visible(&app.entries, today);
    if visible.is_empty() {
        let area = strip(ui, height);
        return empty_list(app, ui, area);
    }
    let area = ScrollArea::vertical().id_salt("history").auto_shrink(false).max_height(height);
    area.show(ui, |ui| {
        ui.add_space(6.0);
        for (index, entry) in visible.iter().enumerate() {
            history_row(app, ui, entry, index, &visible);
        }
        ui.add_space(6.0);
    });
    // The badge that travels with the pointer while entries are dragged to a folder.
    if let Some(ids) = egui::DragAndDrop::payload::<Vec<String>>(ui.ctx())
        && let Some(pointer) = ui.ctx().pointer_interact_pos()
    {
        let palette = colors(ui);
        let label = match &ids[..] {
            [id] => app.entry(id).map_or_else(String::new, |entry| entry.file_name.clone()),
            many => format!("{} {}", many.len(), t.selected),
        };
        let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::unique("dragged")));
        let galley = line(ui, &label, font(12.0, Weight::Semibold), palette.background, 180.0);
        let badge = Rect::from_min_size(pointer + vec2(12.0, 8.0), galley.size() + vec2(20.0, 10.0));
        painter.rect_filled(badge, radius::MD, palette.foreground);
        paint(&painter, galley, Align2::CENTER_CENTER, badge.center());
    }
}

/// The library is not there yet, or cannot be opened at all.
fn no_library(app: &mut EchoApp, ui: &Ui, area: Rect) {
    let t = app.t();
    let palette = colors(ui);
    let center = area.center_top() + vec2(0.0, 48.0);
    let width = area.width() - 2.0 * PAD;
    let small = font(12.0, Weight::Regular);
    if let Access::Closed(reason) = &app.access {
        let title =
            widgets::centered(ui, &t.library_closed, font(14.0, Weight::Semibold), palette.foreground, width, 19.0);
        let title = paint(ui.painter(), title, Align2::CENTER_TOP, center - vec2(0.0, 24.0));
        let reason = widgets::centered(ui, reason, small, palette.secondary, width, 17.0);
        let reason = paint(ui.painter(), reason, Align2::CENTER_TOP, title.center_bottom() + vec2(0.0, 8.0));
        let button = Rect::from_center_size(reason.center_bottom() + vec2(0.0, 32.0), vec2(150.0, 28.0));
        if Button::new(&t.try_again, ButtonKind::Raised).small().show_in(ui, button).clicked() {
            app.act(Action::OpenLibrary);
        }
        return;
    }
    let Access::Opening(Some(since)) = app.access else { return };
    let waiting = ui.input(|input| input.time) - since;
    // Usually this takes a few milliseconds, and a spinner that flashes by would only disturb.
    if waiting < 0.3 {
        return ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    }
    widgets::spinner(ui, center, 20.0, palette.secondary);
    let title = line(ui, &t.opening_library, font(13.0, Weight::Medium), palette.secondary, width);
    let title = paint(ui.painter(), title, Align2::CENTER_TOP, center + vec2(0.0, 22.0));
    if waiting > 1.5 {
        let hint = widgets::centered(ui, &t.opening_hint, small, palette.secondary, width, 17.0);
        paint(ui.painter(), hint, Align2::CENTER_TOP, title.center_bottom() + vec2(0.0, 8.0));
    }
}

fn empty_list(app: &EchoApp, ui: &Ui, area: Rect) {
    let t = app.t();
    let palette = colors(ui);
    let mut painter = ui.painter().clone();
    painter.multiply_opacity(0.6);
    let center = area.center_top() + vec2(0.0, 64.0);
    if !app.entries.is_empty() {
        let text = line(ui, &t.no_results, font(15.0, Weight::Medium), palette.secondary, area.width() - 32.0);
        paint(&painter, text, Align2::CENTER_CENTER, center);
        return;
    }
    widgets::logo(&painter, center, 32.0, palette.foreground);
    let title = line(ui, &t.no_transcriptions, font(15.0, Weight::Medium), palette.secondary, area.width() - 32.0);
    let title = paint(&painter, title, Align2::CENTER_TOP, center + vec2(0.0, 28.0));
    let hint = widgets::centered(
        ui,
        &t.drop_or_click,
        font(12.0, Weight::Regular),
        palette.secondary,
        area.width() - 48.0,
        17.0,
    );
    paint(&painter, hint, Align2::CENTER_TOP, pos2(center.x, title.bottom() + 8.0));
}

fn history_row(app: &mut EchoApp, ui: &mut Ui, entry: &Entry, index: usize, visible: &[Arc<Entry>]) {
    let palette = colors(ui);
    let folder = entry.folder_id.as_deref().and_then(|id| app.meta.folder(id)).map(|folder| folder.name.clone());
    let tags: Vec<(Color32, String)> = (app.meta.tags.iter())
        .filter(|tag| entry.tag_ids.contains(&tag.id))
        .map(|tag| (tag_color(&tag.color), tag.name.clone()))
        .collect();
    let extra = if folder.is_some() {
        17.0
    } else if tags.is_empty() {
        0.0
    } else {
        10.0
    };
    let row = strip(ui, 56.0 + extra);
    if !ui.is_rect_visible(row) {
        return;
    }
    let selecting = !app.sidebar.selected.is_empty();
    let selected = app.sidebar.selected.contains(&entry.id);
    let viewing = app.view == View::Entry(entry.id.clone()) && !selecting;
    let response = ui
        .interact(row, ui.scope_id().with(("entry", &entry.id)), Sense::click_and_drag())
        .on_hover_cursor(CursorIcon::PointingHand);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, viewing || selected, &entry.file_name)
    });
    if viewing || selected || response.hovered() || response.has_focus() {
        let fill = if viewing || selected { palette.highlight } else { palette.surface };
        ui.painter().rect_filled(row, 0, fill);
    }

    let mut left = row.left() + PAD;
    if selecting {
        check_box(ui, pos2(left + 9.0, row.center().y), selected);
        left += 28.0;
    }
    let tile = Rect::from_center_size(pos2(left + 18.0, row.center().y), Vec2::splat(36.0));
    ui.painter().rect_filled(tile, radius::MD, palette.surface_raised);
    match thumbnail(app, ui, entry) {
        Some(texture) => {
            let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            let image = egui::epaint::RectShape::filled(tile, radius::MD, Color32::WHITE).with_texture(texture, whole);
            ui.painter().add(image);
        }
        None => {
            let glyph = if entry.is_meeting() {
                icons::PHONE_CALL
            } else if entry.is_video() {
                icons::PLAY
            } else {
                icons::MUSIC_NOTE
            };
            icon(ui.painter(), tile.center(), glyph, 14.0, IconStyle::Fill, palette.foreground);
        }
    }
    left = tile.right() + 10.0;
    let width = row.right() - PAD - left;
    let top = row.center().y - (34.0 + extra) / 2.0;
    if is_naming(app, &Naming::Entry(entry.id.clone())) {
        let field = Rect::from_min_size(pos2(left - 6.0, top - 4.0), vec2(width + 6.0, 24.0));
        naming_field(app, ui, field, 14.0);
    } else {
        let name = line(ui, &entry.file_name, font(14.0, Weight::Semibold), palette.foreground, width);
        paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(left, top + 8.5));
    }
    let details = details(app.language, entry);
    let details = line(ui, &details, font(12.0, Weight::Regular), palette.secondary, width);
    let details = paint(ui.painter(), details, Align2::LEFT_CENTER, pos2(left, top + 26.5));
    if app.meta.remembers(entry).is_some() {
        memory_mark(ui, details, left + width, &app.t().in_memory, &entry.id);
    }
    labels(ui, pos2(left, top + 34.0 + extra / 2.0 + 1.0), folder.as_deref(), &tags);

    on_row_click(app, ui, &response, entry, index, visible);
    entry_menu(app, &response, entry);
}

/// How a recording says that it is remembered: by its project, or by its folder where there is no project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    /// " · в памяти", after the date.
    Words,
    /// A small sign in their place, for a line in which the words do not fit.
    Sign,
}

impl Mark {
    /// How large the sign is. A dot parts it from the date, as it parts the words.
    const SIGN: f32 = 13.0;

    /// The date is never pushed or cut for the mark. In the room that the date leaves the words stand if they fit,
    /// or else the sign, and where not even that fits the line says nothing about the memory.
    fn fitting(room: f32, words: f32, sign: f32) -> Option<Self> {
        [(Self::Words, words), (Self::Sign, sign)].into_iter().find(|(_, width)| *width <= room).map(|(mark, _)| mark)
    }
}

/// Says at the end of the second line of a recording that it is remembered. `details` is where the length and the
/// date stand, and `right` where the line ends.
fn memory_mark(ui: &Ui, details: Rect, right: f32, words: &str, row: &str) {
    let palette = colors(ui);
    let small = |text: &str| line(ui, text, font(12.0, Weight::Regular), palette.secondary, f32::INFINITY);
    let (dot, said) = (small(" · "), small(&format!(" · {words}")));
    let sign = dot.size().x + Mark::SIGN;
    let Some(mark) = Mark::fitting(right - details.right(), said.size().x, sign) else { return };
    let at = details.right_center();
    let place = match mark {
        Mark::Words => paint(ui.painter(), said, Align2::LEFT_CENTER, at),
        Mark::Sign => {
            let dot = paint(ui.painter(), dot, Align2::LEFT_CENTER, at);
            let center = pos2(dot.right() + Mark::SIGN / 2.0, at.y);
            icon(ui.painter(), center, icons::BRAIN, Mark::SIGN, IconStyle::Bold, palette.secondary);
            dot.with_max_x(dot.right() + Mark::SIGN)
        }
    };
    // The sign has the name of the words, for a screen reader and for whoever lets the pointer rest on it.
    let response = widgets::read_aloud(ui, place, ("in memory", row), words);
    if mark == Mark::Sign {
        response.on_hover_text(words);
    }
}

fn labels(ui: &Ui, at: egui::Pos2, folder: Option<&str>, tags: &[(Color32, String)]) {
    let palette = colors(ui);
    let mut left = at.x;
    if let Some(folder) = folder {
        let name = line(ui, folder, font(10.0, Weight::Medium), palette.secondary, 96.0);
        let badge = Rect::from_min_size(pos2(left, at.y - 8.0), vec2(name.size().x + 23.0, 16.0));
        ui.painter().rect_filled(badge, radius::SM, palette.surface_raised);
        let sign = pos2(badge.left() + 10.0, badge.center().y);
        icon(ui.painter(), sign, icons::FOLDER, 10.0, IconStyle::Fill, palette.secondary);
        paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(badge.left() + 18.0, badge.center().y));
        left = badge.right() + 4.0;
    }
    for (color, name) in tags {
        let dot = Rect::from_center_size(pos2(left + 3.5, at.y), Vec2::splat(7.0));
        ui.painter().circle_filled(dot.center(), 3.5, *color);
        ui.interact(dot.expand(2.0), ui.scope_id().with(("dot", name, left as i32, at.y as i32)), Sense::hover())
            .on_hover_text(name);
        left += 11.0;
    }
}

fn check_box(ui: &Ui, center: egui::Pos2, checked: bool) {
    let palette = colors(ui);
    let rect = Rect::from_center_size(center, Vec2::splat(18.0));
    if checked {
        ui.painter().rect_filled(rect, radius::SM, palette.foreground);
        icon(ui.painter(), center, icons::CHECK, 11.0, IconStyle::Bold, palette.background);
    } else {
        ui.painter().rect_stroke(rect, radius::SM, Stroke::new(2.0, palette.border_strong), StrokeKind::Inside);
    }
}

fn on_row_click(
    app: &mut EchoApp,
    ui: &Ui,
    response: &egui::Response,
    entry: &Entry,
    index: usize,
    visible: &[Arc<Entry>],
) {
    if response.drag_started() {
        let picked = &app.sidebar.selected;
        let ids = if picked.contains(&entry.id) { picked.iter().cloned().collect() } else { vec![entry.id.clone()] };
        response.dnd_set_drag_payload::<Vec<String>>(ids);
    }
    if response.double_clicked() {
        app.sidebar.rename(Naming::Entry(entry.id.clone()), &entry.file_name);
        return;
    }
    if !response.clicked() {
        return;
    }
    let modifiers = ui.input(|input| input.modifiers);
    if modifiers.shift {
        let anchor =
            (app.sidebar.anchor.as_ref()).and_then(|id| visible.iter().position(|e| e.id == *id)).unwrap_or(index);
        let range = anchor.min(index)..=anchor.max(index);
        app.sidebar.selected.extend(visible[range].iter().map(|entry| entry.id.clone()));
        return;
    }
    app.sidebar.anchor = Some(entry.id.clone());
    if modifiers.command || !app.sidebar.selected.is_empty() {
        if !app.sidebar.selected.remove(&entry.id) {
            app.sidebar.selected.insert(entry.id.clone());
        }
        return;
    }
    app.act(Action::Show(View::Entry(entry.id.clone())));
}

fn entry_menu(app: &mut EchoApp, response: &egui::Response, entry: &Entry) {
    if response.secondary_clicked() {
        app.sidebar.menu_page = MenuPage::Main;
        app.sidebar.new_tag.clear();
    }
    let t = app.t();
    widgets::context_menu(response, 200.0, |ui| match app.sidebar.menu_page {
        MenuPage::Main => {
            if MenuItem::new(&t.select).show(ui) {
                app.sidebar.selected.insert(entry.id.clone());
                ui.close();
            }
            widgets::menu_divider(ui);
            if MenuItem::new(&t.rename).show(ui) {
                app.sidebar.rename(Naming::Entry(entry.id.clone()), &entry.file_name);
                ui.close();
            }
            let next = Some(icons::CARET_RIGHT);
            if (MenuItem { trailing: next, ..MenuItem::new(&t.tags) }).show(ui) {
                app.sidebar.menu_page = MenuPage::Tags;
            }
            if (MenuItem { trailing: next, ..MenuItem::new(&t.move_to_folder) }).show(ui) {
                app.sidebar.menu_page = MenuPage::Folders;
            }
            if let Some(media) = app.library.media_path(entry)
                && MenuItem::new(&t.show_in_finder).show(ui)
            {
                app.act(Action::Reveal(media));
                ui.close();
            }
            widgets::menu_divider(ui);
            if (MenuItem { destructive: true, ..MenuItem::new(&t.delete) }).show(ui) {
                app.act(Action::Ask(Dialog::DeleteEntries(vec![entry.id.clone()])));
                ui.close();
            }
        }
        MenuPage::Tags => {
            widgets::menu_title(ui, &t.tags);
            for tag in app.meta.tags.clone() {
                let set = entry.tag_ids.contains(&tag.id);
                let item = MenuItem {
                    icon: Some((icons::CIRCLE, tag_color(&tag.color))),
                    trailing: set.then_some(icons::CHECK),
                    ..MenuItem::new(&tag.name)
                };
                if item.show(ui) {
                    app.act(Action::ToggleTag { entry: entry.id.clone(), tag: tag.id });
                }
            }
            let field = strip(ui, 32.0).shrink2(vec2(4.0, 3.0));
            let palette = colors(ui);
            ui.painter().rect_stroke(field, radius::SM, Stroke::new(1.0, palette.border_strong), StrokeKind::Inside);
            let edit = text_field(&mut app.sidebar.new_tag, 12.0, Weight::Regular).hint_text(t.new_tag.as_str());
            let response = ui.put(field.shrink2(vec2(8.0, 0.0)), edit);
            if response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
                let name = std::mem::take(&mut app.sidebar.new_tag);
                if !name.trim().is_empty() {
                    app.act(Action::CreateTag { entry: entry.id.clone(), name });
                }
            }
        }
        MenuPage::Folders => {
            widgets::menu_title(ui, &t.move_to_folder);
            let mut target = None;
            let root = MenuItem {
                icon: Some((icons::BOOKS, colors(ui).foreground)),
                selected: entry.folder_id.is_none(),
                ..MenuItem::new(&t.all_records)
            };
            if root.show(ui) {
                target = Some(None);
            }
            ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                for (folder, depth) in tree(app) {
                    let item = MenuItem {
                        icon: Some((icons::FOLDER, colors(ui).secondary)),
                        selected: entry.folder_id.as_ref() == Some(&folder.id),
                        indent: depth as f32 * 14.0,
                        ..MenuItem::new(&folder.name)
                    };
                    if item.show(ui) {
                        target = Some(Some(folder.id.clone()));
                    }
                }
            });
            if let Some(folder) = target {
                app.act(Action::Move(vec![entry.id.clone()], folder));
                ui.close();
            }
        }
    });
}

/// All folders in display order with their depth.
pub fn tree(app: &EchoApp) -> Vec<(Folder, usize)> {
    fn add(app: &EchoApp, parent: Option<&str>, depth: usize, list: &mut Vec<(Folder, usize)>) {
        for folder in app.meta.children(parent) {
            list.push((folder.clone(), depth));
            add(app, Some(&folder.id), depth + 1, list);
        }
    }
    let mut list = Vec::new();
    add(app, None, 0, &mut list);
    list
}

fn thumbnail(app: &mut EchoApp, ui: &Ui, entry: &Entry) -> Option<egui::TextureId> {
    if !entry.is_video() {
        return None;
    }
    let path = app.library.thumbnail_path(&entry.id);
    let picture = app.sidebar.thumbnails.entry(entry.id.clone()).or_insert_with(|| {
        let (sender, receiver) = mpsc::channel();
        let ctx = ui.ctx().clone();
        std::thread::spawn(move || {
            let _ = sender.send(read_thumbnail(&path));
            ctx.request_repaint();
        });
        Thumbnail::Loading(receiver)
    });
    if let Thumbnail::Loading(receiver) = picture
        && let Ok(image) = receiver.try_recv()
    {
        *picture = image.map_or(Thumbnail::Missing, |image| {
            Thumbnail::Ready(ui.ctx().load_texture(format!("thumbnail {}", entry.id), image, TextureOptions::LINEAR))
        });
    }
    if let Thumbnail::Ready(texture) = picture { Some(texture.id()) } else { None }
}

fn read_thumbnail(path: &Path) -> Option<ColorImage> {
    let picture = image::open(path).ok()?.thumbnail(144, 144).to_rgba8();
    let size = [picture.width() as usize, picture.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, picture.as_raw()))
}

// Footer and the narrow form

fn footer(app: &mut EchoApp, ui: &mut Ui, height: f32) {
    let palette = colors(ui);
    let row = strip(ui, height);
    ui.painter().hline(row.x_range(), row.top() + 0.5, Stroke::new(1.0, palette.border));
    let avatar = Rect::from_center_size(pos2(row.left() + PAD + 13.0, row.center().y), Vec2::splat(26.0));
    let user = if app.user.is_empty() { app.t().user.clone() } else { app.user.clone() };
    initials(ui, avatar, &user);
    let buttons = row.right() - PAD - 88.0;
    let name = line(ui, &user, font(12.0, Weight::Medium), palette.foreground, buttons - avatar.right() - 12.0);
    paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(avatar.right() + 8.0, row.center().y));
    let places = (0..3).map(|i| {
        let x = buttons + 14.0 + i as f32 * 30.0;
        Rect::from_center_size(pos2(x, row.center().y), Vec2::splat(28.0))
    });
    footer_buttons(app, ui, places);
}

fn initials(ui: &Ui, tile: Rect, user: &str) {
    let palette = colors(ui);
    ui.painter().rect_filled(tile, radius::SM, palette.surface_raised);
    let letters: String = user.chars().take(2).flat_map(char::to_uppercase).collect();
    let letters = line(ui, &letters, font(10.0, Weight::Bold), palette.secondary, tile.width());
    paint(ui.painter(), letters, Align2::CENTER_CENTER, tile.center());
}

fn footer_buttons(app: &mut EchoApp, ui: &Ui, mut places: impl Iterator<Item = Rect>) {
    let t = app.t();
    let dark = ui.visuals().dark_mode;
    let (sun, theme) = if dark { (icons::SUN, &t.light_mode) } else { (icons::MOON, &t.dark_mode) };
    let mut button =
        |glyph, label| places.next().is_some_and(|rect| icon_button(ui, rect, glyph, 16.0, label).clicked());
    let (open, toggle, settings) =
        (button(icons::FOLDER_OPEN, &t.open_library), button(sun, theme), button(icons::GEAR_SIX, &t.settings));
    if open {
        app.act(Action::Reveal(app.library.root().to_owned()));
    }
    if toggle {
        app.act(Action::SetDark(!dark));
    }
    if settings {
        app.act(Action::OpenSettings(Some(crate::settings_window::Section::General)));
    }
}

fn compact(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let palette = colors(ui);
    let area = ui.max_rect().with_max_x(ui.max_rect().left() + Sidebar::COMPACT);
    let x = area.center().x;
    let square = |y: f32, size: f32| Rect::from_center_size(pos2(x, y), Vec2::splat(size));

    let tile = square(area.top() + 32.0, 32.0);
    logo_tile(ui, tile);
    if clickable(ui, tile, "home", &t.app_name).clicked() {
        app.act(Action::Show(View::Drop));
    }
    let mut y = tile.bottom() + 30.0;
    if icon_button(ui, square(y, 36.0), icons::PLUS, 18.0, &t.new_transcription).clicked() {
        app.act(Action::PickFiles);
    }
    y += 40.0;
    let record = square(y, 36.0);
    if icon_button(ui, record, "", 18.0, &t.record_call).clicked() {
        app.act(Action::Show(View::Record));
    }
    let dot = if app.live.is_some() { pulse(ui, RECORDING) } else { RECORDING };
    ui.painter().circle_filled(record.center(), 6.5, dot);
    y += 40.0;
    if icon_button(ui, square(y, 36.0), icons::MAGNIFYING_GLASS, 18.0, &t.search_placeholder).clicked() {
        app.sidebar.collapsed = false;
        ui.memory_mut(|memory| memory.request_focus(search_id()));
    }
    y += 40.0;
    if icon_button(ui, square(y, 36.0), icons::SIDEBAR_SIMPLE, 18.0, &t.show_sidebar).clicked() {
        app.sidebar.collapsed = false;
    }

    if !app.sessions.is_empty() {
        y += 32.0;
        ui.painter().hline((x - 16.0)..=(x + 16.0), y, Stroke::new(1.0, palette.border));
        y += 26.0;
    }
    let mut actions = Vec::new();
    for session in &app.sessions {
        let place = square(y, 36.0);
        let response = clickable(ui, place, ("compact", &session.id), &session.name);
        if app.view == View::Session(session.id.clone()) || response.hovered() {
            ui.painter().circle_filled(place.center(), 18.0, palette.highlight);
        }
        if session.status == Status::Processing && session.fraction > 0.0 {
            ring(ui, place.center(), 14.0, session.fraction);
            let percent = format!("{:.0}", session.fraction * 100.0);
            let percent = line(ui, &percent, mono(9.0, Weight::Bold), palette.foreground, 30.0);
            paint(ui.painter(), percent, Align2::CENTER_CENTER, place.center());
        } else {
            session_sign(ui, session, place.center(), 16.0);
        }
        if response.on_hover_text(&session.name).clicked() {
            actions.push(Action::Show(View::Session(session.id.clone())));
        }
        y += 40.0;
    }
    app.actions.append(&mut actions);

    let bottom = area.bottom() - 12.0;
    let places = (0..3).map(|i| square(bottom - 98.0 + i as f32 * 40.0, 36.0)).collect::<Vec<_>>();
    let user = app.user.clone();
    initials(ui, square(bottom - 139.0, 30.0), &user);
    footer_buttons(app, ui, places.into_iter());
}

/// A circle that closes as the work gets done.
fn ring(ui: &Ui, center: egui::Pos2, radius: f32, fraction: f32) {
    let palette = colors(ui);
    ui.painter().circle_stroke(center, radius, Stroke::new(2.0, palette.border));
    let steps = (48.0 * fraction).ceil() as usize;
    let points = (0..=steps).map(|step| {
        let angle = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * fraction * step as f32 / steps.max(1) as f32;
        center + Vec2::angled(angle) * radius
    });
    ui.painter().line(points.collect(), Stroke::new(2.0, palette.foreground));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, name: &str, created: &str, seconds: f64) -> Entry {
        let json = format!(
            r#"{{"id":"{id}","fileName":"{name}","createdAt":"{created}T12:00:00.000Z","audioDuration":{seconds}}}"#
        );
        serde_json::from_str(&json).unwrap()
    }

    /// The list said "31m 32s" in every language while the open recording said "31 мин 32 с".
    #[test]
    fn the_list_says_the_length_in_the_words_of_the_language() {
        let call = entry("a", "Созвон.m4a", "2026-12-22", 1892.0);
        assert_eq!(details(Language::Russian, &call), "31 мин 32 с · 22.12.2026");
        assert_eq!(details(Language::English, &call), "31 min 32 s · 12/22/2026");
        let silent = entry("b", "Пусто.m4a", "2026-12-22", 0.0);
        assert_eq!(details(Language::Russian, &silent), "22.12.2026");
    }

    /// The second line of a recording says that it is remembered only in the room that the date leaves. Here that
    /// room is measured with the fonts and the words of Echo, in the narrowest list.
    #[test]
    fn in_a_narrow_list_the_mark_of_the_memory_gives_way_to_the_date() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        // One frame, so that the fonts are loaded. Its pictures are of no use to anybody here.
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
        let width = |text: &str| {
            let text = text.to_owned();
            ctx.fonts_mut(|fonts| fonts.layout_no_wrap(text, font(12.0, Weight::Regular), Color32::WHITE).size().x)
        };
        // The line begins after the picture of the recording and ends at the edge, as `history_row` draws it.
        let line = |sidebar: f32| sidebar - PAD - 36.0 - 10.0 - PAD;
        let (narrowest, widest, picking) = (line(Sidebar::MIN_WIDTH), line(Sidebar::MAX_WIDTH), 28.0);
        let call = entry("a", "Созвон.m4a", "2026-12-22", 1892.0);
        let note = entry("b", "Заметка.m4a", "2026-12-22", 12.0);
        let mark = |language: Language, entry: &Entry, line: f32| {
            let words = width(&format!(" · {}", language.strings().in_memory));
            let room = line - width(&details(language, entry));
            assert!(room >= 0.0, "{language:?}: the date itself has room in a line of {line}");
            Mark::fitting(room, words, width(" · ") + Mark::SIGN)
        };
        // "31 мин 32 с · 22.12.2026" fills the narrowest line: the words would cut the date, so the sign stands for
        // them. A wider list, or a shorter line, has room for the words.
        assert_eq!(mark(Language::Russian, &call, narrowest), Some(Mark::Sign));
        assert_eq!(mark(Language::Russian, &call, widest), Some(Mark::Words));
        assert_eq!(mark(Language::Russian, &note, narrowest), Some(Mark::Words));
        for (language, code, _) in Language::ALL {
            // Other languages have longer words, and all of them say it one way or the other.
            assert_eq!(mark(language, &call, narrowest), Some(Mark::Sign), "{code}");
            assert!(mark(language, &call, widest).is_some() && mark(language, &note, narrowest).is_some(), "{code}");
            // While several recordings are picked, every line gives room to a box.
            assert_eq!(mark(language, &call, narrowest - picking), None, "{code}: rather nothing than a cut date");
        }
        // The rule itself: the words, or else the sign, or else nothing, each only where it fits as a whole.
        assert_eq!(Mark::fitting(60.0, 60.0, 20.0), Some(Mark::Words));
        assert_eq!(Mark::fitting(59.9, 60.0, 20.0), Some(Mark::Sign));
        assert_eq!(Mark::fitting(20.0, 60.0, 20.0), Some(Mark::Sign));
        assert_eq!(Mark::fitting(19.9, 60.0, 20.0), None);
        assert_eq!(Mark::fitting(-5.0, 60.0, 20.0), None);
    }

    #[test]
    fn filters_and_sorting_match_the_current_app() {
        let today: jiff::civil::Date = "2026-12-22".parse().unwrap();
        let mut entries = vec![
            entry("a", "Созвон.m4a", "2026-12-22", 60.0),
            entry("b", "Интервью.m4a", "2026-12-21", 600.0),
            entry("c", "лекция.mov", "2026-12-14", 30.0),
            entry("d", "Старое.mp3", "2026-10-01", 5.0),
        ];
        entries[1].folder_id = Some("work".into());
        let entries: Vec<Arc<Entry>> = entries.into_iter().map(Arc::new).collect();
        let ids = |sidebar: &Sidebar| {
            sidebar.visible(&entries, today).iter().map(|entry| entry.id.as_str()).collect::<String>()
        };
        let mut sidebar = Sidebar::default();
        assert_eq!(ids(&sidebar), "abcd");
        let by_date = [
            (DateFilter::Today, "a"),
            (DateFilter::Yesterday, "b"),
            (DateFilter::Week, "ab"),
            (DateFilter::Month, "abc"),
        ];
        for (filter, expected) in by_date {
            sidebar.filter = filter;
            assert_eq!(ids(&sidebar), expected, "{filter:?}");
        }
        sidebar.filter = DateFilter::All;
        (sidebar.sort, sidebar.descending) = (SortField::Name, false);
        assert_eq!(ids(&sidebar), "bcad", "letter case does not matter");
        (sidebar.sort, sidebar.descending) = (SortField::Duration, true);
        assert_eq!(ids(&sidebar), "bacd");
        sidebar.search = "ЛЕК".into();
        assert_eq!(ids(&sidebar), "c");
        sidebar.search.clear();
        sidebar.folder = Some("work".into());
        assert_eq!(ids(&sidebar), "b");
    }
}
