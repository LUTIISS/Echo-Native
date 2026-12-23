//! The search inside a recording: what is typed, where it was found, and the field for it.

use std::ops::Range;
use std::sync::Arc;

use echo_core::Segment;
use echo_core::search::Query;
use egui::text::{CCursor, CCursorRange};
use egui::{Align2, Frame, Galley, Id, Key, Margin, Rect, Stroke, StrokeKind, TextEdit, Ui, Vec2, pos2};

use crate::app::EchoApp;
use crate::i18n::{Strings, fill};
use crate::sidebar::text_field;
use crate::theme::{FAST, IconStyle, Weight, colors, icons, mono, radius};
use crate::widgets::{self, blend, icon, icon_button, line, paint};

/// How wide the field is when there is room for it.
pub const WIDEST: f32 = 300.0;
/// In a field narrower than this nobody could read what they type. Then it takes a row of its own.
pub const NARROWEST: f32 = 220.0;
pub const HEIGHT: f32 = 30.0;

/// One place where the words were found.
#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    /// Which line of the recording.
    pub line: usize,
    /// Which bytes of its text.
    pub range: Range<usize>,
}

/// The places that were found in one line, for drawing it.
#[derive(Clone, Copy, Default)]
pub struct Found<'a> {
    pub places: &'a [Match],
    /// Which of them the search stands at, if it is one of these.
    pub current: Option<usize>,
}

#[derive(Default)]
pub struct Find {
    /// What is in the field.
    query: String,
    /// What the places below were looked up for. A call has thousands of lines, so they are read once for every
    /// change of the query or of the text, and never while drawing.
    searched: String,
    /// Whether that was something to look for at all.
    is_asked: bool,
    places: Vec<Match>,
    /// When the lines with a place begin, in seconds: the marks on the timeline.
    moments: Vec<f64>,
    /// The place at which the search stands.
    current: usize,
    /// The list has not shown that place yet.
    reveal: bool,
    /// The field is waiting for the cursor.
    wants_focus: bool,
}

impl Find {
    /// Reads all lines again. The search stays where it stood, as far as that place is still there.
    pub fn search(&mut self, segments: &[Segment]) {
        let stood = self.places.get(self.current).map(|place| (place.line, place.range.start));
        self.searched.clone_from(&self.query);
        self.places.clear();
        self.moments.clear();
        let query = Query::new(&self.query);
        self.is_asked = query.is_some();
        if let Some(query) = query {
            for (line, segment) in segments.iter().enumerate() {
                let found = query.find(&segment.text);
                if !found.is_empty() {
                    self.moments.push(segment.start_time);
                }
                self.places.extend(found.into_iter().map(|range| Match { line, range }));
            }
        }
        // Another letter must not lead back to the top of a long call.
        let next =
            stood.map_or(0, |stood| self.places.partition_point(|place| (place.line, place.range.start) < stood));
        self.current = if next < self.places.len() { next } else { 0 };
    }

    /// Reads the lines again if something else is wanted now, and shows what came of it.
    fn follow(&mut self, segments: &[Segment]) {
        if self.query != self.searched {
            self.search(segments);
            self.reveal = true;
        }
    }

    /// To the next place or to the one before. After the last one comes the first, and before the first the last.
    pub fn step(&mut self, forward: bool) {
        let count = self.places.len();
        if count > 0 {
            self.current = (self.current + if forward { 1 } else { count - 1 }) % count;
            self.reveal = true;
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Whether something is being looked for.
    pub fn is_on(&self) -> bool {
        self.is_asked
    }

    /// The cursor goes into the field the next time it is drawn.
    pub fn focus(&mut self) {
        self.wants_focus = true;
    }

    pub fn in_line(&self, line: usize) -> Found<'_> {
        let start = self.places.partition_point(|place| place.line < line);
        let end = self.places.partition_point(|place| place.line <= line);
        let current = (start..end).contains(&self.current).then(|| self.current - start);
        Found { places: &self.places[start..end], current }
    }

    /// The line at which the search stands.
    pub fn line(&self) -> Option<usize> {
        self.places.get(self.current).map(|place| place.line)
    }

    /// The line that the list has to bring into view. Asked once after every move of the search.
    pub fn take_reveal(&mut self) -> Option<usize> {
        std::mem::take(&mut self.reveal).then(|| self.line()).flatten()
    }

    pub fn moments(&self) -> &[f64] {
        &self.moments
    }

    /// "2 of 5", or the news that there is nothing. Nothing at all while nothing is asked.
    fn counter(&self, t: &Strings) -> Option<String> {
        if !self.is_asked {
            return None;
        }
        if self.places.is_empty() {
            return Some(t.find_none.clone());
        }
        let (at, all) = ((self.current + 1).to_string(), self.places.len().to_string());
        Some(fill(&t.find_count, &[("n", &at), ("all", &all)]))
    }

    /// Where the counter ends inside the field: left of the buttons while there is somewhere to go.
    fn counter_right(&self, field: Rect) -> f32 {
        if self.places.is_empty() { field.right() - 10.0 } else { button(field, 1.0).left() - 6.0 }
    }
}

fn field_id() -> Id {
    Id::unique("find in recording")
}

/// One of the two buttons at the right end of the field, counted from the right.
fn button(field: Rect, from_right: f32) -> Rect {
    Rect::from_center_size(pos2(field.right() - 15.0 - from_right * 24.0, field.center().y), Vec2::splat(22.0))
}

fn counter_text(ui: &Ui, counter: &str) -> Arc<Galley> {
    line(ui, counter, mono(11.0, Weight::Regular), colors(ui).secondary, 140.0)
}

/// The field with its counter and the two buttons that go from place to place.
pub fn field(app: &mut EchoApp, ui: &mut Ui, rect: Rect, segments: &[Segment]) {
    /// Where the letters begin, after the looking glass.
    const LEFT: i8 = 29;
    let t = app.t();
    let palette = colors(ui);
    let find = &mut app.transcript.find;
    let id = field_id();
    let lit = ui.ctx().animate_bool_with_time(id.with("lit"), ui.memory(|memory| memory.has_focus(id)), FAST);
    let border = blend(palette.border_strong, palette.secondary, lit);
    ui.painter().rect(rect, radius::MD, palette.surface_raised, Stroke::new(1.0, border), StrokeKind::Inside);
    // The box is painted, and a field that nobody names is only "a field" for a screen reader.
    widgets::read_aloud(ui, rect, "find", &t.find_in_recording);
    let y = rect.center().y;
    let faded = palette.foreground.gamma_multiply(0.4);
    icon(ui.painter(), pos2(rect.left() + 16.0, y), icons::MAGNIFYING_GLASS, 14.0, IconStyle::Bold, faded);

    // The field comes before the buttons, so that Tab leads from it to them. What the counter says is known only
    // after the field has taken what was typed, so the room for typing is the one that the last counter has left.
    let counter = find.counter(t).map(|counter| counter_text(ui, &counter).size().x + 8.0);
    let typing = rect.with_max_x(find.counter_right(rect) - counter.unwrap_or(0.0));
    let edit = text_field(&mut find.query, 13.0, Weight::Regular).hint_text(t.find_in_recording.as_str());
    // A click on the looking glass is a click into the field.
    let edit = edit.frame(Frame::NONE.inner_margin(Margin { left: LEFT, ..Margin::ZERO }));
    // In a room of its own: whatever comes after the field begins where the row ends, not where the typing does.
    let response = widgets::inside(ui, rect, "typing", |ui| ui.put(typing, edit.id(id)));
    if std::mem::take(&mut find.wants_focus) {
        response.request_focus();
        // Whatever was looked for before is selected, so that typing takes its place.
        let all = CCursorRange::two(CCursor::new(0), CCursor::new(find.query.chars().count()));
        let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        state.cursor.set_char_range(Some(all));
        state.store(ui.ctx(), id);
    }
    if response.lost_focus() {
        let (enter, back, escape) =
            ui.input(|input| (input.key_pressed(Key::Enter), input.modifiers.shift, input.key_pressed(Key::Escape)));
        if escape {
            find.clear();
        } else if enter {
            find.step(!back);
            // Enter ends the typing in a field of one line. Here it only goes on to the next place.
            response.request_focus();
        }
    }
    find.follow(segments);

    if !find.places.is_empty() {
        if icon_button(ui, button(rect, 1.0), icons::CARET_UP, 12.0, &t.find_previous).clicked() {
            find.step(false);
        }
        if icon_button(ui, button(rect, 0.0), icons::CARET_DOWN, 12.0, &t.find_next).clicked() {
            find.step(true);
        }
    }
    if let Some(counter) = find.counter(t) {
        let text = counter_text(ui, &counter);
        let place = paint(ui.painter(), text, Align2::RIGHT_CENTER, pos2(find.counter_right(rect), y));
        widgets::read_aloud(ui, place, "found", &counter);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Language;

    fn lines(texts: &[&str]) -> Vec<Segment> {
        let line = |(index, text): (usize, &&str)| Segment {
            id: index.to_string(),
            start_time: index as f64 * 10.0,
            end_time: index as f64 * 10.0 + 8.0,
            text: (*text).to_owned(),
            speaker: None,
        };
        texts.iter().enumerate().map(line).collect()
    }

    fn typed(find: &mut Find, query: &str, segments: &[Segment]) {
        find.query = query.to_owned();
        find.follow(segments);
    }

    /// Where the search stands: the line, and which of the places in that line.
    fn stands(find: &Find) -> Option<(usize, usize)> {
        let line = find.line()?;
        Some((line, find.in_line(line).current?))
    }

    #[test]
    fn every_line_is_read_and_the_places_keep_their_order() {
        let call = lines(&["Цена и кнопка", "Ничего", "Цена, цена и ещё раз ЦЕНА", "Оценка"]);
        let mut find = Find::default();
        typed(&mut find, "цена", &call);
        let places: Vec<(usize, Range<usize>)> =
            find.places.iter().map(|place| (place.line, place.range.clone())).collect();
        assert_eq!(places, [(0, 0..8), (2, 0..8), (2, 10..18), (2, 36..44)]);
        assert_eq!(find.moments(), [0.0, 20.0], "one mark for a line, however often it says the word");
        assert_eq!(find.counter(Language::English.strings()).as_deref(), Some("1 of 4"));
        assert_eq!(
            (find.in_line(0).places.len(), find.in_line(1).places.len(), find.in_line(2).places.len()),
            (1, 0, 3)
        );
        assert_eq!(find.in_line(7).places.len(), 0, "a line that is not there has nothing");
        assert_eq!(find.take_reveal(), Some(0), "the list is asked to show the first place");
        assert_eq!(find.take_reveal(), None, "once");
    }

    /// The field asks in every picture whether there is something new to look for. A call has thousands of lines.
    #[test]
    fn the_lines_are_read_once_and_not_again_while_nothing_is_typed() {
        let call = lines(&["раз", "два раза"]);
        let mut find = Find::default();
        typed(&mut find, "раз", &call);
        find.take_reveal();
        // If these were read, there would be five places, and the list would be asked to move.
        let other = lines(&["раз, раз и ещё раз", "раз", "раз"]);
        find.follow(&other);
        find.follow(&other);
        assert_eq!((find.places.len(), find.take_reveal()), (2, None));
        typed(&mut find, "раза", &call);
        assert_eq!(find.places.len(), 1, "but as soon as something else is wanted");
    }

    #[test]
    fn after_the_last_place_comes_the_first_and_before_the_first_the_last() {
        let call = lines(&["раз", "два раза", "три"]);
        let mut find = Find::default();
        typed(&mut find, "раз", &call);
        assert_eq!(stands(&find), Some((0, 0)));
        find.take_reveal();
        find.step(true);
        assert_eq!((stands(&find), find.take_reveal()), (Some((1, 0)), Some(1)));
        find.step(true);
        assert_eq!(stands(&find), Some((0, 0)), "around the end");
        find.step(false);
        assert_eq!(stands(&find), Some((1, 0)), "and around the beginning");
        find.step(false);
        assert_eq!(stands(&find), Some((0, 0)));
    }

    #[test]
    fn nothing_found_and_nothing_asked_are_not_the_same() {
        let call = lines(&["раз", "два"]);
        let t = Language::Russian.strings();
        let mut find = Find::default();
        assert_eq!(find.counter(t), None);
        for spaces in [" ", "   ", "\t"] {
            typed(&mut find, spaces, &call);
            assert_eq!((find.counter(t), find.line()), (None, None), "{spaces:?} is no search");
        }
        typed(&mut find, "три", &call);
        assert_eq!(find.counter(t).as_deref(), Some("Нет совпадений"));
        assert_eq!((find.line(), find.take_reveal(), find.moments().len()), (None, None, 0));
        find.step(true);
        find.step(false);
        assert_eq!(find.line(), None, "there is nowhere to go");
        typed(&mut find, "два", &call);
        assert_eq!(find.counter(t).as_deref(), Some("1 из 1"));
        find.clear();
        assert_eq!((find.query.as_str(), find.counter(t), find.in_line(1).places.len()), ("", None, 0));
    }

    /// Somebody has gone to the third place and types on. The search must not jump back to the top of the call.
    #[test]
    fn the_search_stays_where_it_stood_when_the_words_change() {
        let call = lines(&["решили", "ре", "решение", "репа", "решили решить"]);
        let mut find = Find::default();
        typed(&mut find, "ре", &call);
        find.step(true);
        find.step(true);
        find.step(true);
        assert_eq!(stands(&find), Some((3, 0)));
        typed(&mut find, "реш", &call);
        assert_eq!(stands(&find), Some((4, 0)), "the next place from there on");
        assert_eq!(find.counter(Language::English.strings()).as_deref(), Some("3 of 4"));
        // The text has become more exact, or the library was read again: the same place, and the list is left alone.
        find.take_reveal();
        find.search(&call);
        assert_eq!((stands(&find), find.take_reveal()), (Some((4, 0)), None));
        // Nothing follows the place where the search stood: it begins again at the top.
        find.step(true);
        typed(&mut find, "решен", &call);
        assert_eq!(stands(&find), Some((2, 0)));
    }
}
