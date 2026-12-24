//! The place for a new file: drop it or choose it. Until the speech model is there, it is offered here.

use egui::{Align2, Color32, Pos2, Rect, Stroke, Ui, pos2, vec2};

use crate::app::{Action, EchoApp};
use crate::i18n;
use crate::theme::{IconStyle, Weight, colors, font, icons, mono, radius};
use crate::widgets::{self, Button, ButtonKind, centered, clickable, icon, line, paint};

pub fn show(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let palette = colors(ui);
    let area = ui.max_rect().shrink(16.0);
    let response = clickable(ui, area, "drop zone", &t.drop_title);
    let state = widgets::feedback(ui, &response);
    let fill = widgets::blend(Color32::TRANSPARENT, palette.surface, state.hover * 0.35);
    ui.painter().rect_filled(area, radius::XL, fill);
    let border = widgets::blend(palette.border, palette.border_strong, state.hover);
    widgets::dashed_rect(ui.painter(), area.shrink(1.0), f32::from(radius::XL), Stroke::new(2.0, border));

    let center = area.center();
    icon(ui.painter(), center - vec2(0.0, 36.0), icons::ARROW_DOWN, 40.0, IconStyle::Light, palette.secondary);
    let title = line(ui, &t.drop_title, font(20.0, Weight::Semibold), palette.foreground, area.width() - 32.0);
    paint(ui.painter(), title, Align2::CENTER_CENTER, center + vec2(0.0, 9.0));
    let hint =
        centered(ui, &t.drop_subtitle, font(12.0, Weight::Regular), palette.secondary, area.width() - 64.0, 17.0);
    let hint = paint(ui.painter(), hint, Align2::CENTER_TOP, center + vec2(0.0, 34.0));
    let top = hint.bottom() + 28.0;
    if app.download.is_some() {
        downloading(app, ui, pos2(center.x, top));
        return;
    }
    if app.tools.model.is_none() && app.tools.ffmpeg.is_some() && app.tools.whisper.is_some() {
        let label = i18n::fill(&t.download_model, &[("size", &gigabytes(app.model_source.0.bytes))]);
        let button = Rect::from_center_size(pos2(center.x, top + 20.0), vec2(360.0, 40.0));
        if Button::new(&label, ButtonKind::Primary).icon(icons::DOWNLOAD_SIMPLE).show_in(ui, button).clicked() {
            app.act(Action::DownloadModel);
            return;
        }
        let below = button.center_bottom() + vec2(0.0, 10.0);
        match &app.download_problem {
            // The button is still there for another try.
            Some(problem) => {
                let (words, detail) = download_problem(problem, &gigabytes(app.model_source.0.bytes), t);
                let width = (area.width() - 64.0).min(520.0);
                let said = centered(ui, &words, font(13.0, Weight::Medium), palette.destructive_text, width, 19.0);
                let place = paint(ui.painter(), said, Align2::CENTER_TOP, below);
                widgets::read_aloud(ui, place, "download problem", &words);
                if !detail.is_empty() {
                    // The words of the program, for whoever is asked for help.
                    let small = centered(ui, &detail, mono(11.0, Weight::Regular), palette.secondary, width, 16.0);
                    let place = paint(ui.painter(), small, Align2::CENTER_TOP, place.center_bottom() + vec2(0.0, 6.0));
                    widgets::read_aloud(ui, place, "download detail", &detail);
                }
            }
            None => {
                let once =
                    line(ui, &t.download_hint, font(12.0, Weight::Regular), palette.secondary, area.width() - 64.0);
                paint(ui.painter(), once, Align2::CENTER_TOP, below);
            }
        }
    } else if let Some(missing) = app.missing_tools() {
        let missing =
            centered(ui, &missing, font(12.0, Weight::Medium), palette.destructive_text, area.width() - 64.0, 17.0);
        let place = paint(ui.painter(), missing.clone(), Align2::CENTER_TOP, pos2(center.x, hint.bottom() + 14.0));
        widgets::read_aloud(ui, place, "missing", missing.text());
    } else {
        // The whole place can be clicked, and not everybody tries that. A button says it.
        let button = Rect::from_center_size(pos2(center.x, top + 16.0), vec2(180.0, 32.0));
        if Button::new(&t.choose_file, ButtonKind::Raised).dialog().show_in(ui, button).clicked() {
            app.act(Action::PickFiles);
            return;
        }
    }
    if response.clicked() {
        app.act(Action::PickFiles);
    }
}

/// How far the model has come, with a way to stop.
fn downloading(app: &mut EchoApp, ui: &Ui, top: Pos2) {
    let Some(download) = &app.download else { return };
    let t = app.t();
    let palette = colors(ui);
    let whole = app.model_source.0.bytes;
    let (done, size) = (gigabytes(download.received()), gigabytes(whole));
    let label = if download.received() == whole {
        t.checking_model.clone()
    } else {
        i18n::fill(&t.downloading_model, &[("done", &done), ("size", &size)])
    };
    let bar = Rect::from_center_size(top + vec2(0.0, 4.0), vec2(320.0, 4.0));
    widgets::progress(ui, bar, Some(download.fraction()));
    let label = line(ui, &label, mono(12.0, Weight::Regular), palette.secondary, 420.0);
    paint(ui.painter(), label, Align2::CENTER_TOP, top + vec2(0.0, 18.0));
    let cancel = Rect::from_center_size(top + vec2(0.0, 62.0), vec2(96.0, 30.0));
    if Button::new(&t.cancel, ButtonKind::Quiet).show_in(ui, cancel).clicked() {
        app.act(Action::CancelDownload);
    }
}

/// Why a download did not get to its end: a sentence for the user, and the last words of the program that did the
/// work. curl says what happened with a number, and a few of them cover nearly everything that goes wrong at home.
pub fn download_problem(problem: &str, size: &str, t: &i18n::Strings) -> (String, String) {
    let code = problem.split("curl: (").nth(1).and_then(|rest| rest.split(')').next()?.parse::<u32>().ok());
    let is_damaged = problem.contains("damaged");
    let words = match code {
        // No name for the server, no answer, a line that broke off: everything that a missing connection looks like.
        Some(5 | 6 | 7 | 18 | 28 | 35 | 52 | 55 | 56 | 92) => t.download_no_connection.clone(),
        Some(22) => t.download_refused.clone(),
        Some(23) => i18n::fill(&t.download_no_room, &[("size", size)]),
        _ if is_damaged => t.download_damaged.clone(),
        _ => t.download_failed.clone(),
    };
    let last = problem.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or_default().trim();
    (words, if is_damaged { String::new() } else { last.to_owned() })
}

pub fn gigabytes(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1e9)
}

/// Covers the window while files hover over it.
pub fn overlay(ui: &Ui, title: &str) {
    let palette = colors(ui);
    let window = ui.ctx().content_rect();
    let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop overlay"));
    let painter = ui.ctx().layer_painter(layer);
    painter.rect_filled(window, 0, palette.background.gamma_multiply(0.85));
    let center = window.center();
    icon(&painter, center - vec2(0.0, 24.0), icons::ARROW_DOWN, 48.0, IconStyle::Light, palette.foreground);
    let title = line(ui, title, font(20.0, Weight::Semibold), palette.foreground, window.width());
    paint(&painter, title, Align2::CENTER_CENTER, center + vec2(0.0, 26.0));
}

/// A message in the middle of an area, with an optional explanation under it. Returns the lower edge of the text.
pub fn message(ui: &Ui, area: Rect, title: &str, text: &str) -> f32 {
    let palette = colors(ui);
    let width = (area.width() - 48.0).min(360.0);
    let title = centered(ui, title, font(20.0, Weight::Semibold), palette.foreground, width, 26.0);
    let text = centered(ui, text, font(15.0, Weight::Regular), palette.secondary, width, 22.0);
    let top = area.center().y - (title.size().y + text.size().y + 12.0) / 2.0;
    let (title_words, text_words) = (title.text().to_owned(), text.text().to_owned());
    let title = paint(ui.painter(), title, Align2::CENTER_TOP, pos2(area.center().x, top));
    let text = paint(ui.painter(), text, Align2::CENTER_TOP, pos2(area.center().x, title.bottom() + 12.0));
    // An empty screen that says nothing aloud would leave some people guessing whether anything is there at all.
    widgets::read_aloud(ui, title, "message title", &title_words);
    if !text_words.is_empty() {
        widgets::read_aloud(ui, text, "message text", &text_words);
    }
    text.bottom()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Language;

    #[test]
    fn a_failed_download_is_told_in_the_words_of_the_user() {
        let t = Language::Russian.strings();
        let told = |problem: &str| download_problem(problem, "1.6", t);
        let offline = "the download was interrupted: exit status: 6\ncurl: (6) Could not resolve host: huggingface.co";
        assert_eq!(
            told(offline),
            (t.download_no_connection.clone(), "curl: (6) Could not resolve host: huggingface.co".into())
        );
        for code in [7, 28, 35, 56] {
            assert_eq!(
                told(&format!("the download was interrupted: exit status: {code}\ncurl: ({code}) something")).0,
                t.download_no_connection
            );
        }
        let refused = "the download was interrupted: exit status: 22\ncurl: (22) The requested URL returned error: 404";
        assert_eq!(
            told(refused),
            (t.download_refused.clone(), "curl: (22) The requested URL returned error: 404".into())
        );
        let full = "the download was interrupted: exit status: 23\ncurl: (23) Failure writing output to destination";
        assert!(told(full).0.contains("1.6 ГБ"), "{}", told(full).0);
        // Echo's own words need no second line that says the same in English.
        assert_eq!(
            told("the downloaded file is damaged, please try again"),
            (t.download_damaged.clone(), String::new())
        );
        assert_eq!(told("curl was not found"), (t.download_failed.clone(), "curl was not found".into()));
        assert_eq!(told(""), (t.download_failed.clone(), String::new()));
    }

    #[test]
    fn a_model_is_as_large_as_people_say_it_is() {
        assert_eq!(gigabytes(1_624_555_275), "1.6");
        assert_eq!(gigabytes(0), "0.0");
    }
}
