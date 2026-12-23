//! A folder as a project: what it is about, and the documents that belong to it.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use echo_core::Library;
use echo_core::documents::Project;
use echo_core::model::Folder;
use egui::{Align2, Color32, Frame, Id, Modal, Rect, ScrollArea, Stroke, Ui, Vec2, pos2, vec2};

use crate::app::{Action, EchoApp, strip};
use crate::i18n::fill;
use crate::talk;
use crate::theme::{IconStyle, Weight, colors, font, icons, radius};
use crate::widgets::{self, Button, ButtonKind, icon, line, paint, paragraph, row_icon_button};

/// The open window. Nothing is saved before "done".
pub struct ProjectWindow {
    pub folder: Folder,
    reading: Option<Receiver<Reading>>,
    progress: Option<(usize, usize)>,
    pub project: Option<Arc<Project>>,
}

enum Reading {
    Progress(usize, usize),
    Done(Arc<Project>),
}

impl ProjectWindow {
    pub fn open(folder: Folder, library: &Library, ctx: &egui::Context) -> Self {
        let mut window = Self { folder, reading: None, progress: None, project: None };
        window.read(library, ctx);
        window
    }

    /// Reads the documents right away. So they are ready long before the next call.
    fn read(&mut self, library: &Library, ctx: &egui::Context) {
        self.project = None;
        if self.folder.documents.is_empty() {
            (self.reading, self.progress) = (None, None);
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let (library, folder, ctx) = (library.clone(), self.folder.clone(), ctx.clone());
        std::thread::spawn(move || {
            let result = Project::open(&library, &folder, |done, all| {
                let _ = sender.send(Reading::Progress(done, all));
                ctx.request_repaint();
            });
            match result {
                Ok(project) => drop(sender.send(Reading::Done(Arc::new(project)))),
                Err(error) => log::error!("cannot read the documents: {error:#}"),
            }
            ctx.request_repaint();
        });
        self.reading = Some(receiver);
    }

    fn update(&mut self) {
        while let Some(reading) = &self.reading {
            match reading.try_recv() {
                Ok(Reading::Progress(done, all)) => self.progress = Some((done, all)),
                Ok(Reading::Done(project)) => {
                    (self.project, self.progress, self.reading) = (Some(project), None, None);
                }
                Err(TryRecvError::Empty) => return,
                // It has failed, and the log says why.
                Err(TryRecvError::Disconnected) => (self.progress, self.reading) = (None, None),
            }
        }
    }

    pub fn is_reading(&self) -> bool {
        self.reading.is_some()
    }

    pub fn add(&mut self, paths: Vec<PathBuf>, library: &Library, ctx: &egui::Context) {
        for path in paths {
            if !self.folder.documents.contains(&path) {
                self.folder.documents.push(path);
            }
        }
        self.read(library, ctx);
    }
}

const SIZE: Vec2 = vec2(560.0, 540.0);

pub fn show(app: &mut EchoApp, ui: &Ui) {
    let Some(window) = &mut app.project_window else { return };
    window.update();
    let palette = colors(ui);
    let frame = Frame::new()
        .fill(palette.canvas)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(radius::XL)
        .shadow(egui::Shadow { offset: [0, 12], blur: 40, spread: 0, color: Color32::from_black_alpha(128) });
    let id = Id::unique("project");
    let area = Modal::default_area(id).anchor(Align2::CENTER_TOP, vec2(0.0, 60.0));
    let modal = Modal::new(id).area(area).frame(frame).backdrop_color(Color32::from_black_alpha(153));
    let shown = modal.show(ui.ctx(), |ui| {
        let (place, _) = ui.allocate_exact_size(SIZE, egui::Sense::hover());
        content(app, ui, place.shrink(20.0));
    });
    if shown.should_close() {
        app.act(Action::SaveProject);
    }
}

fn content(app: &mut EchoApp, ui: &mut Ui, area: Rect) {
    let t = app.t();
    let palette = colors(ui);
    let library = app.library.clone();
    let Some(window) = &mut app.project_window else { return };
    let mut actions = Vec::new();

    let title = line(ui, &window.folder.name, font(17.0, Weight::Semibold), palette.foreground, area.width() - 40.0);
    paint(ui.painter(), title, Align2::LEFT_CENTER, pos2(area.left(), area.top() + 12.0));
    let label = |ui: &Ui, text: &str, y: f32| {
        let text = line(ui, text, font(13.0, Weight::Semibold), palette.foreground, 300.0);
        paint(ui.painter(), text, Align2::LEFT_CENTER, pos2(area.left(), y));
    };
    let mut y = area.top() + 46.0;
    label(ui, &t.project_about, y);
    y += 14.0;
    let about = Rect::from_min_size(pos2(area.left(), y), vec2(area.width(), 116.0));
    widgets::text_area(ui, about, "about", &mut window.folder.about, &t.project_about_hint);

    y = about.bottom() + 26.0;
    label(ui, &t.documents, y);
    let buttons = Rect::from_min_max(pos2(area.left() + 160.0, y - 14.0), pos2(area.right(), y + 14.0));
    widgets::inside(ui, buttons, "add", |ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if Button::new(&t.add_folder, ButtonKind::Outline).small().show(ui).clicked() {
                actions.push(Action::AddDocuments { folder: true });
            }
            if Button::new(&t.add_files, ButtonKind::Outline).small().show(ui).clicked() {
                actions.push(Action::AddDocuments { folder: false });
            }
        });
    });
    y += 24.0;
    let list = Rect::from_min_max(pos2(area.left(), y), pos2(area.right(), area.bottom() - 84.0));
    ui.painter().rect_filled(list, radius::LG, palette.card);
    let mut removed = None;
    if window.folder.documents.is_empty() {
        let width = list.width() - 60.0;
        let hint =
            widgets::centered(ui, &t.documents_hint, font(13.0, Weight::Regular), palette.secondary, width, 19.0);
        paint(ui.painter(), hint, Align2::CENTER_CENTER, list.center());
    } else {
        widgets::inside(ui, list.shrink(6.0), "documents", |ui| {
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for (index, path) in window.folder.documents.iter().enumerate() {
                    if document_row(ui, path, &t.remove_document) {
                        removed = Some(index);
                    }
                }
            });
        });
    }
    if let Some(index) = removed {
        window.folder.documents.remove(index);
        window.read(&library, ui.ctx());
    }

    let state = Rect::from_min_max(pos2(area.left(), list.bottom() + 8.0), pos2(area.right(), list.bottom() + 42.0));
    reading_state(window, ui, state, t);
    let done = Rect::from_min_max(pos2(area.right() - 120.0, area.bottom() - 34.0), area.max);
    if Button::new(&t.done, ButtonKind::Primary).show_in(ui, done).clicked() {
        actions.push(Action::SaveProject);
    }
    app.actions.append(&mut actions);
}

/// Returns `true` when the document should leave the project.
fn document_row(ui: &mut Ui, path: &std::path::Path, remove: &str) -> bool {
    let palette = colors(ui);
    let row = strip(ui, 32.0);
    // Looking at the disk here could block the window, and a folder is easy to tell by its name.
    let glyph = if path.extension().is_none() { icons::FOLDER } else { icons::FILE_TEXT };
    icon(ui.painter(), pos2(row.left() + 16.0, row.center().y), glyph, 15.0, IconStyle::Bold, palette.secondary);
    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
    let name = line(ui, &name, font(13.0, Weight::Medium), palette.foreground, row.width() * 0.6);
    let name = paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(row.left() + 34.0, row.center().y));
    let close = Rect::from_center_size(pos2(row.right() - 14.0, row.center().y), Vec2::splat(22.0));
    let place = path.parent().unwrap_or(path).to_string_lossy();
    let room = close.left() - name.right() - 16.0;
    let place = line(ui, &place, font(12.0, Weight::Regular), palette.secondary, room);
    paint(ui.painter(), place, Align2::LEFT_CENTER, pos2(name.right() + 10.0, row.center().y));
    row_icon_button(ui, close, &path.to_string_lossy(), icons::X, 11.0, remove).clicked()
}

fn reading_state(window: &ProjectWindow, ui: &Ui, area: Rect, t: &crate::i18n::Strings) {
    let palette = colors(ui);
    if let Some((done, all)) = window.progress {
        let label = fill(&t.reading_documents, &[("n", &done.to_string()), ("all", &all.to_string())]);
        let label = line(ui, &label, font(12.0, Weight::Regular), palette.secondary, area.width());
        paint(ui.painter(), label, Align2::LEFT_CENTER, pos2(area.left(), area.top() + 8.0));
        let bar = Rect::from_min_size(pos2(area.left(), area.top() + 20.0), vec2(area.width(), 4.0));
        widgets::progress(ui, bar, Some(done as f32 / all.max(1) as f32));
        return;
    }
    let Some(project) = &window.project else { return };
    let text =
        paragraph(ui, &read_state(project, t), font(12.0, Weight::Regular), palette.secondary, area.width(), 17.0);
    paint(&ui.painter().with_clip_rect(area), text, Align2::LEFT_TOP, area.min);
}

/// How many documents were read, and which of them could not be.
fn read_state(project: &Project, t: &crate::i18n::Strings) -> String {
    // The number that a call of this project works with: only what was read can be told to a model.
    let read = talk::known(Some(project), &[], 0).documents;
    let mut text = fill(&t.documents_read, &[("n", &read.to_string())]);
    let unread = project.documents.iter().filter(|document| document.problem.is_some());
    let names: Vec<String> = unread.take(3).map(|document| document.name()).collect();
    if !names.is_empty() {
        text += &format!(", {}", fill(&t.documents_unread, &[("names", &names.join(", "))]));
    }
    text
}

/// For tests, which must not read files.
#[doc(hidden)]
pub fn for_test(folder: Folder, progress: Option<(usize, usize)>) -> ProjectWindow {
    ProjectWindow { folder, reading: None, progress, project: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Language;

    /// The window of a project and the hints of a call count the same documents: those that have text.
    #[test]
    fn the_window_counts_the_documents_that_a_model_can_be_told_about() {
        let dir = tempfile::tempdir().unwrap();
        let files = dir.path().join("Документы");
        std::fs::create_dir_all(&files).unwrap();
        for (name, text) in [("Бриф.txt", "Срок 12 дней"), ("Смета.md", "Цена 180 000"), ("Скан.pdf", "not a pdf")]
        {
            std::fs::write(files.join(name), text).unwrap();
        }
        let library = Library::open(dir.path().join("library")).unwrap();
        let folder = library.create_folder("Пекарня", None).unwrap();
        let open = |documents| Project::open(&library, &Folder { documents, ..folder.clone() }, |_, _| {}).unwrap();

        let project = open(vec![files.clone()]);
        assert_eq!(talk::known(Some(&project), &[], 0).documents, 2);
        let said = read_state(&project, Language::Russian.strings());
        assert_eq!(said, "Прочитано: 2 документа, не удалось прочитать: Скан.pdf");
        let alone = |file: &str, language: Language| read_state(&open(vec![files.join(file)]), language.strings());
        assert_eq!(alone("Бриф.txt", Language::Russian), "Прочитано: 1 документ");
        assert_eq!(alone("Скан.pdf", Language::English), "0 documents read, could not be read: Скан.pdf");
    }
}
