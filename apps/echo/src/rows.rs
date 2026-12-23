//! Lines of a conversation: the time, who speaks, and the text. A long call has thousands of them, and only a
//! screenful is drawn.

use std::collections::HashMap;
use std::ops::Range;

use echo_core::text::{self, SpeakerNames};
use echo_core::{Segment, Speaker};
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Align2, Color32, Label, Rect, Response, Ui, Vec2, pos2, vec2};

use crate::theme::{Weight, colors, font, mono};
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

/// Draws one row and returns its text, which can be selected and clicked.
pub fn draw(
    ui: &mut Ui,
    row: Rect,
    segments: &[Segment],
    index: usize,
    names: SpeakerNames,
    time: Color32,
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
    widgets::inside(ui, place, ("text", index), |ui| {
        ui.add(Label::new(text_job(&segment.text, palette.foreground, place.width())).selectable(true))
    })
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
