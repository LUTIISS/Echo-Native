//! A finished transcript with the player under it.

use std::sync::Arc;

use echo_core::model::Segment;
use echo_core::{Entry, text};
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Align, Align2, Color32, Key, Label, Rect, ScrollArea, Sense, Stroke, Ui, Vec2, pos2, vec2};

use crate::app::{Action, EchoApp, strip};
use crate::drop_zone;
use crate::player::{Player, SPEEDS};
use crate::video::Video;
use crate::theme::{IconStyle, Weight, colors, font, icons, mono, radius};
use crate::widgets::{self, Button, ButtonKind, clickable, icon, icon_button, line, paint};

#[derive(Default)]
pub struct Transcript {
    entry: Option<Arc<Entry>>,
    player: Option<Player>,
    video: Option<Video>,
    /// The picture takes most of the window.
    wide_video: bool,
    /// Why there is no sound, if there should be some.
    problem: Option<String>,
    rows: Rows,
    /// The segment that is being played.
    active: Option<usize>,
    /// The segment the list has scrolled to, so that it does not fight with the user's own scrolling.
    followed: Option<usize>,
    copied: Option<f64>,
}

impl Transcript {
    pub fn is_showing(&self, id: &str) -> bool {
        self.entry.as_ref().is_some_and(|entry| entry.id == id)
    }

    fn open(app: &EchoApp, entry: &Arc<Entry>) -> Self {
        let media = app.library.media_path(entry);
        let player = match (&app.tools.ffmpeg, &media) {
            (Some(ffmpeg), Some(media)) => Some(Player::new(ffmpeg, media, entry.audio_duration.unwrap_or(0.0))),
            _ => None,
        };
        let video = match (&app.tools.ffmpeg, &media) {
            (Some(ffmpeg), Some(media)) if entry.is_video() => Some(Video::new(ffmpeg, media)),
            _ => None,
        };
        Self { entry: Some(entry.clone()), player, video, ..Self::default() }
    }

    fn sound(&mut self, action: impl FnOnce(&mut Player) -> anyhow::Result<()>) {
        if let Some(player) = &mut self.player {
            self.problem = action(player).err().map(|error| format!("{error:#}"));
        }
    }
}

const PAD: f32 = 16.0;
const CONTROLS: f32 = 53.0;
const BOTTOM: f32 = 47.0;
/// Beside a large video the text side is this narrow, and less important things step aside.
const NARROW: f32 = 520.0;

pub fn show(app: &mut EchoApp, ui: &mut Ui, id: &str) {
    let Some(entry) = app.entry(id).cloned() else { return };
    let same = app.transcript.entry.as_ref().is_some_and(|open| Arc::ptr_eq(open, &entry));
    if !same {
        if app.transcript.is_showing(id) {
            // Renamed or moved: the sound goes on.
            app.transcript.rows = Rows::default();
            app.transcript.entry = Some(entry.clone());
        } else {
            app.transcript = Transcript::open(app, &entry);
        }
    }
    if let Some(Err(error)) = app.transcript.player.as_mut().map(Player::update) {
        app.transcript.problem = Some(format!("{error:#}"));
    }
    keyboard(app, ui);
    let area = ui.max_rect();
    if app.transcript.video.is_some() {
        let open = ui.ctx().animate_bool_with_time(ui.scope_id().with("wide video"), app.transcript.wide_video, 0.2);
        let narrow = (area.width() * 0.3).clamp(180.0, 500.0);
        let width = egui::lerp(narrow..=(area.width() - 440.0).max(narrow), open);
        let (text, picture) = area.split_left_right_at_x(area.right() - width);
        video(app, ui, picture, &entry);
        widgets::inside(ui, text, "text side", |ui| text_side(app, ui, &entry));
    } else {
        text_side(app, ui, &entry);
    }
}

/// The picture with the current line as a subtitle.
fn video(app: &mut EchoApp, ui: &mut Ui, area: Rect, entry: &Entry) {
    let t = app.t();
    ui.painter().rect_filled(area, 0, Color32::BLACK);
    let position = app.transcript.player.as_ref().map_or(0.0, Player::position);
    let playing = app.transcript.player.as_ref().is_some_and(Player::is_playing);
    let side = area.width().min(area.height());
    let picture = app.transcript.video.as_mut().and_then(|video| video.picture(ui, position, side));
    match picture {
        Some(picture) => {
            let place = Rect::from_center_size(area.center(), Vec2::splat(side));
            let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            ui.painter().image(picture, place, whole, Color32::WHITE);
        }
        None => widgets::spinner(ui, area.center(), 32.0, Color32::from_white_alpha(180)),
    }
    let response = clickable(ui, area, "picture", if playing { &t.pause } else { &t.play });
    if response.clicked() {
        app.transcript.sound(Player::toggle);
    }
    if playing && let Some(line) = app.transcript.active.and_then(|index| entry.segments.get(index)) {
        let text = widgets::centered(
            ui,
            &line.text,
            font(15.0, Weight::Regular),
            Color32::WHITE,
            area.width() - 56.0,
            22.0,
        );
        let size = text.size() + vec2(28.0, 12.0);
        let place = Rect::from_center_size(pos2(area.center().x, area.bottom() - 24.0 - size.y / 2.0), size);
        ui.painter().rect_filled(place, radius::MD, Color32::from_black_alpha(190));
        paint(ui.painter(), text, Align2::CENTER_CENTER, place.center());
    }
    let corner = Rect::from_min_size(pos2(area.right() - 46.0, area.top() + 10.0), Vec2::splat(36.0));
    let wide = app.transcript.wide_video;
    let (glyph, label) =
        if wide { (icons::ARROWS_IN, &t.narrower_video) } else { (icons::ARROWS_OUT, &t.wider_video) };
    let toggle = clickable(ui, corner, "wide", label).on_hover_text(label);
    ui.painter().rect_filled(corner, radius::LG, Color32::from_black_alpha(if toggle.hovered() { 180 } else { 128 }));
    icon(ui.painter(), corner.center(), glyph, 18.0, IconStyle::Bold, Color32::from_white_alpha(217));
    if toggle.clicked() {
        app.transcript.wide_video = !wide;
    }
}

fn text_side(app: &mut EchoApp, ui: &mut Ui, entry: &Entry) {
    header(ui, entry);
    if entry.audio_duration.is_some() && ui.available_width() > NARROW {
        stats(app, ui, entry);
    }
    let problem = match &app.transcript {
        Transcript { problem: Some(error), .. } => {
            Some(crate::i18n::fill(&app.t().audio_error, &[("error", error)]))
        }
        Transcript { player: None, .. } => Some(app.t().media_not_available.clone()),
        _ => None,
    };
    if let Some(problem) = problem {
        banner(ui, &problem);
    }
    let has_player = app.transcript.player.is_some();
    let height = ui.available_height() - BOTTOM - if has_player { CONTROLS } else { 0.0 };
    let area = strip(ui, height.max(0.0));
    if entry.segments.is_empty() {
        no_text(app, ui, area, entry);
    } else {
        segments(app, ui, area, &entry.segments);
    }
    if has_player {
        controls(app, ui);
    }
    bottom_bar(app, ui, entry);
}

fn keyboard(app: &mut EchoApp, ui: &Ui) {
    if ui.ctx().memory(|memory| memory.focused().is_some()) || app.settings_section.is_some() {
        return;
    }
    let (space, left, right) = ui.input(|input| {
        (input.key_pressed(Key::Space), input.key_pressed(Key::ArrowLeft), input.key_pressed(Key::ArrowRight))
    });
    if space {
        app.transcript.sound(Player::toggle);
    }
    if left || right {
        skip(app, if right { 10.0 } else { -10.0 });
    }
}

fn skip(app: &mut EchoApp, seconds: f64) {
    app.transcript.sound(|player| player.seek(player.position() + seconds));
}

fn header(ui: &mut Ui, entry: &Entry) {
    let palette = colors(ui);
    let row = strip(ui, 56.0);
    let badge = entry.detected_language.as_deref();
    let width = row.width() - 2.0 * PAD - if badge.is_some() { 110.0 } else { 0.0 };
    let name = line(ui, &entry.file_name, font(20.0, Weight::Semibold), palette.foreground, width);
    let name = paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(row.left() + PAD, row.center().y));
    if let Some(language) = badge {
        widgets::badge(ui, pos2(name.right() + 10.0, row.center().y), language, 12.0, palette.surface);
    }
}

fn stats(app: &EchoApp, ui: &mut Ui, entry: &Entry) {
    let t = app.t();
    let palette = colors(ui);
    let row = strip(ui, 62.0).shrink2(vec2(PAD, 0.0));
    let cards = [
        (&t.duration, text::duration(entry.audio_duration.unwrap_or(0.0))),
        (&t.processed_in, text::duration(entry.transcription_duration.unwrap_or(0.0))),
        (&t.speed, format!("{:.1}x", entry.speed_ratio())),
        (&t.words, entry.word_count.unwrap_or(0).to_string()),
        (&t.characters, entry.character_count.unwrap_or(0).to_string()),
    ];
    let width = (row.width() - 4.0 * 8.0) / 5.0;
    for (index, (label, value)) in cards.iter().enumerate() {
        let left = row.left() + index as f32 * (width + 8.0);
        let card = Rect::from_min_size(pos2(left, row.top()), vec2(width, 54.0));
        ui.painter().rect_filled(card, radius::MD, palette.card);
        let label = line(ui, label, font(11.0, Weight::Regular), palette.secondary, width - 20.0);
        paint(ui.painter(), label, Align2::LEFT_CENTER, card.min + vec2(12.0, 17.0));
        let value = line(ui, value, mono(15.0, Weight::Semibold), palette.foreground, width - 20.0);
        paint(ui.painter(), value, Align2::LEFT_CENTER, card.min + vec2(12.0, 36.0));
    }
}

fn banner(ui: &mut Ui, message: &str) {
    let palette = colors(ui);
    let row = strip(ui, 36.0).shrink2(vec2(PAD, 0.0));
    let place = row.with_max_y(row.top() + 28.0);
    ui.painter().rect_filled(place, radius::SM, palette.surface);
    let message = line(ui, message, font(12.0, Weight::Regular), palette.secondary, place.width() - 32.0);
    paint(ui.painter(), message, Align2::LEFT_CENTER, pos2(place.left() + PAD, place.center().y));
}

fn no_text(app: &mut EchoApp, ui: &Ui, area: Rect, entry: &Entry) {
    let t = app.t();
    // A finished transcription without a single word is not the same as one that was never made.
    let finished = entry.transcription_duration.is_some();
    let title = if finished { &t.nothing_heard } else { &t.no_transcript_yet };
    let bottom = drop_zone::message(ui, area, title, if finished { "" } else { &t.no_transcript_hint });
    if app.transcript.player.is_none() {
        return;
    }
    let button = Rect::from_center_size(pos2(area.center().x, bottom + 38.0), vec2(190.0, 36.0));
    let ready = app.missing_tools().is_none();
    if Button::new(&t.transcribe, ButtonKind::Primary).enabled(ready).show_in(ui, button).clicked() {
        app.act(Action::Transcribe(entry.id.clone()));
    }
}

// Segments

/// Heights of all rows for one width. A long call has thousands of them, and only a screenful is drawn at a time.
#[derive(Default)]
struct Rows {
    width: f32,
    /// The top of every row, and the bottom of the last one.
    tops: Vec<f32>,
}

const TIME: f32 = 56.0;
const ROW_PAD: Vec2 = vec2(12.0, 8.0);
const NAME: f32 = 20.0;

impl Rows {
    fn measure(&mut self, ui: &Ui, segments: &[Segment], width: f32) {
        if self.width == width && self.tops.len() == segments.len() + 1 {
            return;
        }
        self.width = width;
        self.tops = Vec::with_capacity(segments.len() + 1);
        let mut top = 0.0;
        for (index, segment) in segments.iter().enumerate() {
            self.tops.push(top);
            let text = ui.painter().layout_job(text_job(&segment.text, Color32::WHITE, text_width(width)));
            let name = if names_speaker(segments, index) { NAME } else { 0.0 };
            top += text.size().y + name + 2.0 * ROW_PAD.y;
        }
        self.tops.push(top);
    }

    fn visible(&self, from: f32, to: f32) -> std::ops::Range<usize> {
        let count = self.tops.len().saturating_sub(1);
        let first = self.tops.partition_point(|top| *top <= from).saturating_sub(1);
        let last = self.tops.partition_point(|top| *top < to);
        first..last.min(count)
    }
}

fn text_width(row: f32) -> f32 {
    row - 2.0 * ROW_PAD.x - TIME - 12.0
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

fn segments(app: &mut EchoApp, ui: &mut Ui, area: Rect, segments: &[Segment]) {
    let palette = colors(ui);
    let names = app.speaker_names();
    let width = area.width() - 2.0 * PAD;
    app.transcript.rows.measure(ui, segments, width);
    let playing = app.transcript.player.as_ref().is_some_and(Player::is_playing);
    if playing {
        let now = app.transcript.player.as_ref().map_or(0.0, Player::position);
        // Between two segments the last one stays lit.
        let index = segments.partition_point(|segment| segment.start_time <= now);
        app.transcript.active = index.checked_sub(1).or(app.transcript.active);
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
    }
    let mut clicked = None;
    widgets::inside(ui, area.shrink2(vec2(PAD, 0.0)), "segments", |ui| {
        let list = ScrollArea::vertical().auto_shrink(false).id_salt("list");
        list.show_viewport(ui, |ui, viewport| {
            let tops = &app.transcript.rows.tops;
            ui.set_height(tops.last().copied().unwrap_or(0.0));
            let origin = ui.max_rect().min;
            let place = |index: usize| {
                Rect::from_min_size(origin + vec2(0.0, tops[index]), vec2(width, tops[index + 1] - tops[index]))
            };
            if playing && app.transcript.active != app.transcript.followed {
                app.transcript.followed = app.transcript.active;
                if let Some(active) = app.transcript.active {
                    ui.scroll_to_rect(place(active), Some(Align::Center));
                }
            }
            for index in app.transcript.rows.visible(viewport.top(), viewport.bottom()) {
                let segment = &segments[index];
                let row = place(index);
                let active = app.transcript.active == Some(index);
                let has_sound = app.transcript.player.is_some();
                let sense = if has_sound { Sense::click() } else { Sense::hover() };
                let response = ui.interact(row, ui.scope_id().with(("segment", index)), sense);
                let hovered = has_sound && response.contains_pointer();
                if active || hovered {
                    ui.painter().rect_filled(row, radius::SM, if active { palette.row_active } else { palette.surface });
                }
                if active {
                    let bar = Rect::from_min_max(row.min + vec2(0.0, 6.0), pos2(row.left() + 3.0, row.bottom() - 6.0));
                    ui.painter().rect_filled(bar, 1.5, palette.foreground);
                }
                let mut top = row.top() + ROW_PAD.y;
                let left = row.left() + ROW_PAD.x + TIME + 12.0;
                if names_speaker(segments, index)
                    && let Some(speaker) = segment.speaker
                {
                    let mine = speaker == echo_core::Speaker::Me;
                    let color = if mine { palette.foreground } else { palette.secondary };
                    let name = line(ui, names.of(speaker), font(12.0, Weight::Semibold), color, 200.0);
                    paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(left, top + 8.0));
                    top += NAME;
                }
                let color = if active || hovered { palette.foreground } else { palette.secondary };
                let time = text::timestamp(segment.start_time);
                let time = line(ui, &time, mono(12.0, Weight::Regular), color, TIME);
                paint(ui.painter(), time, Align2::LEFT_CENTER, pos2(row.left() + ROW_PAD.x, top + 12.0));
                let place = Rect::from_min_size(pos2(left, top), vec2(text_width(width), row.bottom() - top));
                let text = widgets::inside(ui, place, ("text", index), |ui| {
                    let job = text_job(&segment.text, palette.foreground, place.width());
                    ui.add(Label::new(job).selectable(true))
                });
                if response.clicked() || (has_sound && text.clicked()) {
                    clicked = Some(index);
                }
            }
        });
    });
    if let Some(index) = clicked {
        app.transcript.active = Some(index);
        app.transcript.followed = Some(index);
        app.transcript.sound(|player| {
            player.seek(segments[index].start_time)?;
            player.play()
        });
    }
}

// Player and actions

fn controls(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let palette = colors(ui);
    let row = strip(ui, CONTROLS);
    ui.painter().hline(row.x_range(), row.top() + 0.5, Stroke::new(1.0, palette.border));
    let Some(player) = &app.transcript.player else { return };
    let (position, duration) = (player.position(), player.duration());
    let (playing, speed, volume, muted) = (player.is_playing(), player.speed(), player.volume(), player.is_muted());
    let y = row.center().y;
    let square = |x: f32, size: f32| Rect::from_center_size(pos2(x, y), Vec2::splat(size));

    let mut left = row.left() + PAD;
    if icon_button(ui, square(left + 11.0, 28.0), icons::SKIP_BACK, 14.0, &t.back10).clicked() {
        skip(app, -10.0);
    }
    left += 32.0;
    let place = square(left + 16.0, 32.0);
    let label = if playing { &t.pause } else { &t.play };
    let response = clickable(ui, place, "play", label);
    let state = widgets::feedback(ui, &response);
    ui.painter().circle_filled(place.center(), 16.0, widgets::blend(palette.surface, palette.highlight, state.hover));
    let glyph = if playing { icons::PAUSE } else { icons::PLAY };
    icon(ui.painter(), place.center(), glyph, 14.0 * state.icon_scale(), IconStyle::Fill, palette.foreground);
    if response.clicked() {
        app.transcript.sound(Player::toggle);
    }
    left += 42.0;
    if icon_button(ui, square(left + 11.0, 28.0), icons::SKIP_FORWARD, 14.0, &t.forward10).clicked() {
        skip(app, 10.0);
    }
    left += 34.0;
    let small = |seconds: f64| {
        line(ui, &text::timestamp(seconds), mono(12.0, Weight::Regular), palette.secondary, 60.0)
    };
    left = paint(ui.painter(), small(position), Align2::LEFT_CENTER, pos2(left, y)).right().max(left + 40.0) + 14.0;

    // From the right edge inwards.
    let mut right = row.right() - PAD;
    let roomy = row.width() > NARROW;
    if roomy {
        let volume_bar = Rect::from_min_max(pos2(right - 70.0, y - 12.0), pos2(right - 6.0, y + 12.0));
        if let Some(volume) = widgets::slider(ui, volume_bar, "volume", &t.volume, volume, 4.0, 6.0) {
            app.transcript.player.as_mut().into_iter().for_each(|player| player.set_volume(volume));
        }
        right -= 80.0;
    }
    let (glyph, label) = if muted { (icons::SPEAKER_SLASH, &t.unmute) } else { (icons::SPEAKER_HIGH, &t.mute) };
    if icon_button(ui, square(right - 14.0, 28.0), glyph, 14.0, label).clicked() {
        app.transcript.player.as_mut().into_iter().for_each(Player::toggle_mute);
    }
    right -= 38.0;
    let speeds: Vec<_> = SPEEDS.iter().map(|speed| (*speed, format!("{speed}x"), None)).collect();
    let place = Rect::from_min_max(pos2(right - 72.0, y - 14.0), pos2(right, y + 14.0));
    if let Some(speed) = widgets::combo(ui, place, "speed", &speed, &speeds) {
        app.transcript.sound(|player| player.set_speed(speed));
    }
    right -= 84.0;
    if roomy {
        right = paint(ui.painter(), small(duration), Align2::RIGHT_CENTER, pos2(right, y)).left() - 14.0;
    }

    let track = Rect::from_min_max(pos2(left, y - 14.0), pos2(right, y + 14.0));
    let fraction = if duration > 0.0 { (position / duration) as f32 } else { 0.0 };
    if let Some(fraction) = widgets::slider(ui, track, "seek", &t.position, fraction, 6.0, 8.0) {
        app.transcript.sound(|player| player.seek(f64::from(fraction) * duration));
        app.transcript.active = None;
    }
}

fn bottom_bar(app: &mut EchoApp, ui: &mut Ui, entry: &Entry) {
    let t = app.t();
    let palette = colors(ui);
    let row = strip(ui, BOTTOM);
    ui.painter().hline(row.x_range(), row.top() + 0.5, Stroke::new(1.0, palette.border));
    if entry.segments.is_empty() {
        return;
    }
    let now = ui.input(|input| input.time);
    let copied = app.transcript.copied.is_some_and(|since| now - since < 1.5);
    let area = row.shrink2(vec2(PAD, 0.0));
    widgets::inside(ui, area, "bottom", |ui| {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let copy = Button::new(if copied { &t.copied } else { &t.copy }, ButtonKind::Outline);
            let copy = if copied { copy.icon(icons::CHECK) } else { copy };
            if copy.show(ui).clicked() {
                app.act(Action::Copy(entry.id.clone()));
                app.transcript.copied = Some(now);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(1600));
            }
            if Button::new(&t.export_txt, ButtonKind::Primary).show(ui).clicked() {
                app.act(Action::ExportText(entry.id.clone()));
            }
        });
    });
}
