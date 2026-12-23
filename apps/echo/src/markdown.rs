//! Shows what the models write: headings, lists, tasks, bold words, and moments of the recording that can be clicked.
//!
//! Only the Markdown that models really use, and patient with text that is still being written.

use std::ops::Range;

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Align2, Color32, CursorIcon, Label, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2};

use crate::app::strip;
use crate::theme::{IconStyle, Weight, colors, font, icons, mono, radius};
use crate::widgets::{self, clickable, icon, line, paint};

/// What somebody clicked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Click {
    /// A moment of the recording, in seconds.
    Time(f64),
    /// The task in this line of the text.
    Task(usize),
}

#[derive(Debug, PartialEq)]
enum Kind<'a> {
    Heading,
    Text,
    Bullet,
    Number(&'a str),
    Task(bool),
}

#[derive(Debug, PartialEq)]
struct Block<'a> {
    kind: Kind<'a>,
    depth: usize,
    text: &'a str,
    /// Which line of the text it is.
    number: usize,
    after_gap: bool,
}

fn blocks(text: &str) -> Vec<Block<'_>> {
    let mut blocks = Vec::new();
    let mut gap = false;
    for (number, line) in text.lines().enumerate() {
        let content = line.trim_start();
        let depth = (line.len() - content.len()).div_ceil(3).min(3);
        if content.trim_end().is_empty() || content.chars().all(|sign| matches!(sign, '-' | '*' | '_' | ' ')) {
            gap = true;
            continue;
        }
        let (kind, text) = kind(content);
        blocks.push(Block { kind, depth, text: text.trim(), number, after_gap: gap });
        gap = false;
    }
    blocks
}

fn kind(line: &str) -> (Kind<'_>, &str) {
    if let Some(text) = line.strip_prefix('#') {
        return (Kind::Heading, text.trim_start_matches('#').trim_matches([' ', '*']));
    }
    if let Some(text) = ["- ", "* ", "• "].iter().find_map(|sign| line.strip_prefix(sign)) {
        let text = text.trim_start();
        return match text.get(..3) {
            Some("[ ]") => (Kind::Task(false), &text[3..]),
            Some("[x]" | "[X]") => (Kind::Task(true), &text[3..]),
            _ => (Kind::Bullet, text),
        };
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=3).contains(&digits) && line[digits..].starts_with([')', '.']) && line[digits + 1..].starts_with(' ') {
        return (Kind::Number(&line[..=digits]), &line[digits + 2..]);
    }
    (Kind::Text, line)
}

/// A piece of a line with one look.
#[derive(Debug, Default, PartialEq)]
struct Span<'a> {
    text: &'a str,
    bold: bool,
    italic: bool,
    code: bool,
    /// Seconds from the start of the recording.
    time: Option<f64>,
}

fn spans(text: &str) -> Vec<Span<'_>> {
    let mut spans = Vec::new();
    let (mut bold, mut italic, mut code) = (false, false, false);
    let mut start = 0;
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        let before = text[..at].chars().next_back();
        // How many letters of the text are a sign, and what comes of it.
        let mut length = 0;
        let mut time = None;
        if rest.starts_with('`') {
            length = 1;
        } else if code {
        } else if rest.starts_with("**") || rest.starts_with("__") {
            length = 2;
        } else if rest.starts_with('*')
            || (rest.starts_with('_') && (italic || before.is_none_or(|b| !b.is_alphanumeric())))
        {
            length = 1;
        } else if let Some((size, moment)) = moment(rest) {
            (length, time) = (size, Some(moment));
        }
        if length == 0 {
            at += rest.chars().next().map_or(1, char::len_utf8);
            continue;
        }
        let look = |text| Span { text, bold, italic, code, time: None };
        if start < at {
            spans.push(look(&text[start..at]));
        }
        match (time, length) {
            (Some(_), _) => spans.push(Span { time, ..look(rest[..length].trim_matches(['[', ']', ',', ' '])) }),
            (None, 2) => bold = !bold,
            (None, _) if rest.starts_with('`') => code = !code,
            (None, _) => italic = !italic,
        }
        at += length;
        start = at;
    }
    if start < text.len() {
        spans.push(Span { text: &text[start..], bold, italic, code, time: None });
    }
    spans
}

/// `[12:34]` or `[1:02:34]` at the beginning of a text: how long it is, and the seconds. Models also write several
/// moments in one pair of brackets, and then every one becomes a link: `[12:34, 13:10]`.
fn moment(text: &str) -> Option<(usize, f64)> {
    let inside = text.strip_prefix('[').or_else(|| text.strip_prefix(", "))?;
    let open = text.len() - inside.len();
    let length = inside.bytes().take_while(|byte| byte.is_ascii_digit() || *byte == b':').count();
    let seconds = parse_time(&inside[..length])?;
    let rest = &inside[length..];
    if rest.starts_with(']') {
        return Some((open + length + 1, seconds));
    }
    // More follow, as in the example above. A list of anything else is just text.
    rest.strip_prefix(", ")
        .is_some_and(|rest| moment(&format!("[{rest}")).is_some())
        .then_some((open + length, seconds))
}

fn parse_time(text: &str) -> Option<f64> {
    let parts: Vec<&str> = text.split(':').collect();
    let is_time = matches!(parts.len(), 2 | 3)
        && (1..=3).contains(&parts[0].len())
        && parts[1..].iter().all(|part| part.len() == 2);
    is_time.then(|| parts.iter().try_fold(0.0, |total, part| Some(total * 60.0 + part.parse::<f64>().ok()?)))?
}

/// Shows a text, and returns what was clicked.
pub fn show(ui: &mut Ui, text: &str, size: f32) -> Option<Click> {
    const GUTTER: f32 = 20.0;
    let palette = colors(ui);
    let mut clicked = None;
    for (index, block) in blocks(text).iter().enumerate() {
        let is_heading = block.kind == Kind::Heading;
        if index > 0 {
            ui.add_space(match (is_heading, block.after_gap) {
                (true, _) => size + 4.0,
                (false, true) => size * 0.6,
                (false, false) => 5.0,
            });
        }
        let (size, weight) = if is_heading { (size + 1.0, Weight::Semibold) } else { (size, Weight::Regular) };
        let is_item = !matches!(block.kind, Kind::Heading | Kind::Text);
        let indent = block.depth as f32 * GUTTER * f32::from(is_item) + if is_item { GUTTER } else { 0.0 };
        let is_done = block.kind == Kind::Task(true);
        let color = if is_done { palette.secondary } else { palette.foreground };
        let width = ui.available_width() - indent;
        let (job, times) = layout(ui, &spans(block.text), size, weight, color, width);
        let galley = ui.painter().layout_job(job.clone());
        let row = strip(ui, galley.size().y);
        let place = row.with_min_x(row.left() + indent);
        let response = widgets::inside(ui, place, ("line", block.number), |ui| {
            ui.add(Label::new(job).selectable(true).sense(Sense::click()))
        });
        if let Some(pointer) = response.hover_pos().filter(|_| !times.is_empty()) {
            let letter = galley.cursor_from_pos(pointer - response.rect.min).index.0;
            if let Some((_, seconds)) = times.iter().find(|(place, _)| place.contains(&letter)) {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                if response.clicked() {
                    clicked = Some(Click::Time(*seconds));
                }
            }
        }
        let sign = pos2(place.left() - GUTTER + 7.0, row.top() + size * 0.75);
        match block.kind {
            Kind::Bullet => {
                ui.painter().circle_filled(sign, 2.0, palette.secondary);
            }
            Kind::Number(number) => {
                let number = line(ui, number, mono(size - 2.0, Weight::Regular), palette.secondary, 30.0);
                paint(ui.painter(), number, Align2::RIGHT_CENTER, pos2(place.left() - 5.0, sign.y));
            }
            Kind::Task(done) => {
                let check = Rect::from_center_size(sign, Vec2::splat(15.0));
                if check_box(ui, check, block, done) {
                    clicked = Some(Click::Task(block.number));
                }
            }
            Kind::Heading | Kind::Text => {}
        }
    }
    clicked
}

fn check_box(ui: &Ui, rect: Rect, block: &Block, done: bool) -> bool {
    let palette = colors(ui);
    let response = clickable(ui, rect.expand(5.0), ("task", block.number), block.text);
    let hover = widgets::feedback(ui, &response).hover;
    if done {
        ui.painter().rect_filled(rect, radius::SM, palette.secondary);
        icon(ui.painter(), rect.center(), icons::CHECK, 10.0, IconStyle::Bold, palette.canvas);
    } else {
        let border = widgets::blend(palette.secondary, palette.foreground, hover);
        ui.painter().rect_stroke(rect, radius::SM, Stroke::new(1.5, border), StrokeKind::Inside);
    }
    response.clicked()
}

/// The laid out line, and which of its letters belong to a moment.
fn layout(
    ui: &Ui,
    spans: &[Span],
    size: f32,
    weight: Weight,
    color: Color32,
    width: f32,
) -> (LayoutJob, Vec<(Range<usize>, f64)>) {
    let palette = colors(ui);
    let wrap = TextWrapping { max_width: width.max(1.0), ..TextWrapping::default() };
    let mut job = LayoutJob { wrap, ..LayoutJob::default() };
    let mut times = Vec::new();
    let mut letters = 0;
    for span in spans {
        let font_id = match span {
            Span { time: Some(_), .. } => mono(size - 2.0, Weight::Regular),
            Span { code: true, .. } => mono(size - 1.0, Weight::Regular),
            Span { bold: true, .. } => font(size, Weight::Semibold),
            _ => font(size, weight),
        };
        let format = TextFormat {
            font_id,
            color: if span.time.is_some() { palette.secondary } else { color },
            background: if span.time.is_some() || span.code { palette.surface } else { Color32::TRANSPARENT },
            expand_bg: 2.0,
            italics: span.italic,
            line_height: Some((size * 1.5).round()),
            valign: egui::Align::Center,
            ..TextFormat::default()
        };
        let leading = if span.time.is_some() { 7.0 } else { 0.0 };
        job.append(span.text, leading, format);
        let count = span.text.chars().count();
        if let Some(time) = span.time {
            times.push((letters..letters + count + 1, time));
        }
        letters += count;
    }
    (job, times)
}

/// Checks or unchecks the task in a line, and returns the whole text again.
pub fn toggle_task(text: &str, number: usize) -> String {
    let toggle = |(index, line): (usize, &str)| {
        if index != number {
            return line.to_owned();
        }
        match line.find("[ ]") {
            Some(_) => line.replacen("[ ]", "[x]", 1),
            None => line.replacen("[x]", "[ ]", 1).replacen("[X]", "[ ]", 1),
        }
    };
    text.lines().enumerate().map(toggle).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn understands_what_models_write() {
        let text = "## Кратко\nРешили **быстро**.\n\n- пункт\n  * вложенный\n- [ ] сделать [01:05]\n- [x] готово\n3. третий\n---\n2026. Год";
        let kinds: Vec<_> = blocks(text).into_iter().map(|block| (block.kind, block.depth, block.text)).collect();
        assert_eq!(
            kinds,
            [
                (Kind::Heading, 0, "Кратко"),
                (Kind::Text, 0, "Решили **быстро**."),
                (Kind::Bullet, 0, "пункт"),
                (Kind::Bullet, 1, "вложенный"),
                (Kind::Task(false), 0, "сделать [01:05]"),
                (Kind::Task(true), 0, "готово"),
                (Kind::Number("3."), 0, "третий"),
                (Kind::Text, 0, "2026. Год"),
            ]
        );
    }

    #[test]
    fn finds_bold_words_and_moments() {
        let plain = |text| Span { text, ..Span::default() };
        assert_eq!(
            spans("Срок **12 дней** [62:05]"),
            [
                plain("Срок "),
                Span { bold: true, ..plain("12 дней") },
                plain(" "),
                Span { time: Some(3725.0), ..plain("62:05") },
            ]
        );
        let times = |text| spans(text).iter().filter_map(|span| span.time).collect::<Vec<_>>();
        assert_eq!(times("раз [00:10, 01:20] и [1:00:01]"), [10.0, 80.0, 3601.0]);
        assert_eq!(times("[ссылка] [1, 2] [12] 10:30"), [0.0; 0]);
        // Still being written: the closing stars have not arrived.
        assert_eq!(spans("**Важно"), [Span { bold: true, ..plain("Важно") }]);
        assert_eq!(spans("snake_case_name"), [plain("snake_case_name")]);
        assert_eq!(spans("`a*b`"), [Span { code: true, ..plain("a*b") }]);
    }

    #[test]
    fn a_task_can_be_checked_and_unchecked() {
        let text = "## Задачи\n- [ ] раз\n- [ ] два [ ]";
        let done = toggle_task(text, 2);
        assert_eq!(done, "## Задачи\n- [ ] раз\n- [x] два [ ]");
        assert_eq!(toggle_task(&done.replace("два [ ]", "два"), 2), "## Задачи\n- [ ] раз\n- [ ] два");
    }
}
