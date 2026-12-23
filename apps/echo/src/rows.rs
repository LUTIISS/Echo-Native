//! Lines of a conversation: the time, who speaks, and the text. A long call has thousands of them, and only a
//! screenful is drawn.

use std::collections::HashMap;
use std::ops::Range;

use echo_core::text::{self, SpeakerNames};
use echo_core::{Segment, Speaker};
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Align2, Color32, Galley, Label, Rect, Response, Shape, Ui, Vec2, pos2, vec2};

use crate::find::Found;
use crate::theme::{Weight, colors, font, mono, radius};
use crate::widgets::{self, line, paint};

const TIME: f32 = 56.0;
const PAD: Vec2 = vec2(12.0, 8.0);
const NAME: f32 = 20.0;

/// Where every row is, for one width.
#[derive(Default)]
pub struct Rows {
    width: f32,
    /// The height of every text. Measuring one takes longer than drawing it, so nothing is measured twice.
    heights: HashMap<String, f32>,
    /// The top of every row, and the bottom of the last one.
    tops: Vec<f32>,
    /// Which segments these are.
    ids: Vec<String>,
}

impl Rows {
    pub fn measure(&mut self, ui: &Ui, segments: &[Segment], width: f32) {
        // An echo may be taken back in the same moment in which a real phrase arrives, so counting is not enough.
        let ids = segments.iter().map(|segment| &segment.id);
        if self.width != width {
            self.heights.clear();
        } else if !self.tops.is_empty() && self.ids.iter().eq(ids.clone()) {
            return;
        }
        self.ids = ids.cloned().collect();
        self.width = width;
        self.tops.clear();
        let mut top = 0.0;
        for (index, segment) in segments.iter().enumerate() {
            self.tops.push(top);
            let height = *self.heights.entry(segment.id.clone()).or_insert_with(|| {
                let job = text_job(&segment.text, Color32::WHITE, text_width(width));
                ui.painter().layout_job(job).size().y
            });
            top += height + 2.0 * PAD.y + if names_speaker(segments, index) { NAME } else { 0.0 };
        }
        self.tops.push(top);
    }

    /// Something has changed that the number of segments does not show.
    pub fn forget(&mut self) {
        self.tops.clear();
    }

    pub fn height(&self) -> f32 {
        self.tops.last().copied().unwrap_or(0.0)
    }

    pub fn place(&self, index: usize, origin: egui::Pos2) -> Rect {
        let (top, bottom) = (self.tops[index], self.tops[index + 1]);
        Rect::from_min_size(origin + vec2(0.0, top), vec2(self.width, bottom - top))
    }

    pub fn visible(&self, from: f32, to: f32) -> Range<usize> {
        let count = self.tops.len().saturating_sub(1);
        let first = self.tops.partition_point(|top| *top <= from).saturating_sub(1);
        let last = self.tops.partition_point(|top| *top < to);
        first..last.min(count)
    }
}

fn text_width(row: f32) -> f32 {
    row - 2.0 * PAD.x - TIME - 12.0
}

fn text_job(text: &str, color: Color32, width: f32) -> LayoutJob {
    let format =
        TextFormat { font_id: font(15.0, Weight::Regular), color, line_height: Some(24.0), ..TextFormat::default() };
    let wrap = TextWrapping { max_width: width, ..TextWrapping::default() };
    LayoutJob { wrap, ..LayoutJob::single_section(text.to_owned(), format) }
}

/// A name is shown where the speaker changes.
fn names_speaker(segments: &[Segment], index: usize) -> bool {
    segments[index].speaker.is_some() && (index == 0 || segments[index - 1].speaker != segments[index].speaker)
}

/// Draws one row and returns its text, which can be selected and clicked. `found` are the places in the text that a
/// search has stopped at.
pub fn draw(
    ui: &mut Ui,
    row: Rect,
    segments: &[Segment],
    index: usize,
    names: SpeakerNames,
    time: Color32,
    found: Found,
) -> Response {
    let palette = colors(ui);
    let segment = &segments[index];
    let mut top = row.top() + PAD.y;
    let left = row.left() + PAD.x + TIME + 12.0;
    if names_speaker(segments, index)
        && let Some(speaker) = segment.speaker
    {
        name(ui, pos2(left, top + 8.0), speaker, names);
        top += NAME;
    }
    let clock = line(ui, &text::timestamp(segment.start_time), mono(12.0, Weight::Regular), time, TIME);
    paint(ui.painter(), clock, Align2::LEFT_CENTER, pos2(row.left() + PAD.x, top + 12.0));
    let place = Rect::from_min_size(pos2(left, top), vec2(text_width(row.width()), row.bottom() - top));
    let text = ui.painter().layout_job(text_job(&segment.text, palette.foreground, place.width()));
    // The found places lie under the letters, but where the letters are is known only when the text has its place.
    let under = ui.painter().add(Shape::Noop);
    let label = Label::new(text.clone()).selectable(true);
    let response = widgets::inside(ui, place, ("text", index), |ui| ui.add(label));
    let mut quiet = Vec::new();
    for (number, hit) in found.places.iter().enumerate() {
        for mark in marks(&text, &segment.text, &hit.range) {
            let mark = mark.translate(response.rect.min.to_vec2()).expand(1.0);
            if found.current != Some(number) {
                quiet.push(Shape::rect_filled(mark, radius::SM, palette.found));
                continue;
            }
            // The place at which the search stands lies over the letters, and they are painted once more in the color
            // for that ground. A piece of the text with a look of its own would be shaped apart from its neighbours,
            // and then a line could break at another word than in the text that was measured.
            ui.painter().rect_filled(mark, radius::SM, palette.found_current);
            let letters = ui.painter().with_clip_rect(mark);
            letters.galley_with_override_text_color(response.rect.min, text.clone(), palette.on_found_current);
        }
    }
    ui.painter().set(under, Shape::Vec(quiet));
    response
}

/// Where the letters of `bytes` are in a text that has been laid out: one box for every row that they reach, as high
/// as the font and not as the line, so that found words in two rows stay apart.
fn marks(galley: &Galley, text: &str, bytes: &Range<usize>) -> Vec<Rect> {
    let letters = |until: usize| text.get(..until).map(|before| before.chars().count());
    // A place that does not fit the text would belong to another text. Better no mark than a window that is gone.
    let (Some(from), Some(to)) = (letters(bytes.start), letters(bytes.end)) else { return Vec::new() };
    let mut marks = Vec::new();
    let mut first = 0;
    for row in &galley.rows {
        let count = row.glyphs.len();
        let (start, end) = (from.max(first), to.min(first + count));
        if start < end {
            let glyphs = &row.glyphs[start - first..end - first];
            let font = glyphs[0].font_rect();
            let right = glyphs[glyphs.len() - 1].max_x();
            marks.push(Rect::from_min_max(font.min, pos2(right, font.bottom())).translate(row.pos.to_vec2()));
        }
        first += count + usize::from(row.ends_with_newline);
    }
    marks
}

fn name(ui: &Ui, left_center: egui::Pos2, speaker: Speaker, names: SpeakerNames) {
    let palette = colors(ui);
    let color = if speaker == Speaker::Me { palette.foreground } else { palette.secondary };
    let name = line(ui, names.of(speaker), font(12.0, Weight::Semibold), color, 200.0);
    paint(ui.painter(), name, Align2::LEFT_CENTER, left_center);
}

/// What somebody is saying right now, under the finished rows. Takes the space it needs.
pub fn draft(ui: &mut Ui, text: &str, speaker: Speaker, names: SpeakerNames, shows_name: bool) {
    let palette = colors(ui);
    let width = ui.available_width();
    let text = ui.painter().layout_job(text_job(text, palette.secondary, text_width(width)));
    let name_height = if shows_name { NAME } else { 0.0 };
    let row = crate::app::strip(ui, text.size().y + name_height + 2.0 * PAD.y);
    let left = row.left() + PAD.x + TIME + 12.0;
    let top = row.top() + PAD.y + name_height;
    if shows_name {
        name(ui, pos2(left, row.top() + PAD.y + 8.0), speaker, names);
    }
    widgets::waiting_dots(ui, pos2(row.left() + PAD.x + 4.0, top + 13.0));
    paint(ui.painter(), text, Align2::LEFT_TOP, pos2(left, top));
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    /// A text in a column of this width, in the fonts of Echo.
    fn laid_out(text: &str, width: f32) -> Arc<Galley> {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        // One frame, so that the fonts are loaded. Its pictures are of no use to anybody here.
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
        ctx.fonts_mut(|fonts| fonts.layout_job(text_job(text, Color32::WHITE, width)))
    }

    #[test]
    fn a_found_place_is_marked_in_every_row_of_the_text_that_it_reaches() {
        let text = "Тогда берём первый вариант, а второй проверим на маленькой группе пользователей.";
        let galley = laid_out(text, 260.0);
        let rows: Vec<Rect> = galley.rows.iter().map(|row| row.rect()).collect();
        assert!(rows.len() >= 3, "the column is narrow enough for {} rows", rows.len());
        let place = |words: &str| {
            let start = text.find(words).expect("the words are in the text");
            start..start + words.len()
        };

        let word = marks(&galley, text, &place("берём"));
        assert_eq!(word.len(), 1);
        assert!(rows[0].contains_rect(word[0]) && word[0].left() > 0.0 && word[0].width() > 20.0, "{word:?}");
        assert!(word[0].height() < rows[0].height(), "as high as the letters, so that two rows do not run together");

        // From the first word of a row to the first word of the next one.
        let (first, second) = (galley.rows[0].text(), galley.rows[1].text());
        let over = format!("{}{}", first, second.split_whitespace().next().unwrap());
        let both = marks(&galley, text, &place(over.trim_start()));
        assert_eq!(both.len(), 2, "{over:?}");
        assert!(rows[0].contains_rect(both[0]) && rows[1].contains_rect(both[1]));
        assert_eq!((both[0].left(), both[1].left()), (rows[0].left(), rows[1].left()));
        assert!(both[0].bottom() < both[1].top(), "one box a row, with air between them");

        let whole = marks(&galley, text, &(0..text.len()));
        assert_eq!(whole.len(), rows.len(), "the whole text");
        // A place that belongs to another text marks nothing, and breaks nothing: beyond the end, or inside a letter.
        assert!(marks(&galley, text, &(0..text.len() + 2)).is_empty());
        assert!(marks(&galley, text, &(1..4)).is_empty());
        assert!(marks(&galley, text, &(4..4)).is_empty(), "and nothing is nothing");
    }
}
