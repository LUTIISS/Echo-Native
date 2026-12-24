//! "Записи": a finished recording with the player under it, or a word about choosing one.

use std::sync::Arc;

use echo_core::model::Segment;
use echo_core::text::SpeakerNames;
use echo_core::{Entry, Speaker, text};
use egui::{
    Align, Align2, Color32, CursorIcon, Key, KeyboardShortcut, Modifiers, Rect, ScrollArea, Sense, Stroke, Ui, Vec2,
    pos2, vec2,
};

use crate::app::{Access, Action, EchoApp, Status, strip};
use crate::drop_zone;
use crate::export::Format;
use crate::find::{self, Find};
use crate::i18n::fill;
use crate::player::{Player, SPEEDS};
use crate::rows::{self, Rows};
use crate::sidebar;
use crate::study::{self, Tab};
use crate::theme::{IconStyle, Weight, colors, font, icons, mono, radius};
use crate::video::Video;
use crate::widgets::{self, Button, ButtonKind, MenuItem, Switch, clickable, icon, icon_button, line, paint};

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
    /// The search in the lines of the text. Another recording begins with an empty one.
    pub find: Find,
    /// How much of the talking was mine, from 0 to 1, if two sides are talking.
    share: Option<f32>,
    /// The search has taken the list to a place. The sound does not take it back before the player is touched.
    held: bool,
    /// A field had the cursor, or a menu was open, when the last picture was drawn.
    was_busy: bool,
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

    fn entry_id(&self) -> String {
        self.entry.as_ref().map(|entry| entry.id.clone()).unwrap_or_default()
    }

    fn sound(&mut self, action: impl FnOnce(&mut Player) -> anyhow::Result<()>) {
        self.held = false;
        if let Some(player) = &mut self.player {
            self.problem = action(player).err().map(|error| format!("{error:#}"));
        }
    }

    /// The recording leaves the screen and stays open. Nothing may go on playing where no button can stop it.
    pub fn fall_silent(&mut self) {
        if let Some(player) = &mut self.player {
            player.pause();
        }
    }

    /// Puts a player in the place of the real one that says it is playing this second of the recording, without
    /// speakers and without a sound. For tests of what the screen does while a recording plays.
    #[doc(hidden)]
    pub fn play_made_up(&mut self, seconds: f64) {
        let duration = self.player.as_ref().map_or(seconds, Player::duration);
        self.player = Some(Player::made_up(duration, seconds));
    }
}

const PAD: f32 = 16.0;
const CONTROLS: f32 = 53.0;
const BOTTOM: f32 = 47.0;
/// Beside a large video the text side is this narrow, and less important things step aside.
const NARROW: f32 = 520.0;

/// No recording is open: what to do here, said quietly. While the library is still being opened, the list next to
/// this says so, and there is nothing to add.
pub fn nothing_open(app: &EchoApp, ui: &Ui) {
    if app.access != Access::Open {
        return;
    }
    let t = app.t();
    let title = if app.entries.is_empty() { &t.no_transcriptions } else { &t.choose_recording };
    drop_zone::message(ui, ui.max_rect(), title, &t.drop_anywhere);
}

pub fn show(app: &mut EchoApp, ui: &mut Ui, id: &str) {
    let Some(entry) = app.entry(id).cloned() else { return };
    let same = app.transcript.entry.as_ref().is_some_and(|open| Arc::ptr_eq(open, &entry));
    if !same {
        if app.transcript.is_showing(id) {
            // Renamed, moved, or the text has become more exact: the sound goes on.
            app.transcript.rows.forget();
            if let (Some(player), Some(duration)) = (&mut app.transcript.player, entry.audio_duration) {
                player.set_duration(duration);
            }
            app.transcript.entry = Some(entry.clone());
        } else {
            app.transcript = Transcript::open(app, &entry);
        }
        // A call has thousands of lines. They are counted and read here, once, and not while drawing.
        app.transcript.share = my_share(&entry.segments);
        app.transcript.find.search(&entry.segments);
    }
    if let Some(Err(error)) = app.transcript.player.as_mut().map(Player::update) {
        app.transcript.problem = Some(format!("{error:#}"));
    }
    follow_sound(app, ui, &entry.segments);
    keyboard(app, ui, !entry.segments.is_empty());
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

/// The clock, the picture and the subtitle go along with the sound, whichever part of the recording is open.
fn follow_sound(app: &mut EchoApp, ui: &Ui, segments: &[Segment]) {
    let Some(player) = app.transcript.player.as_ref().filter(|player| player.is_playing()) else { return };
    let now = player.position();
    // Between two segments the last one stays lit.
    let index = segments.partition_point(|segment| segment.start_time <= now);
    app.transcript.active = index.checked_sub(1).or(app.transcript.active);
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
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
        let text =
            widgets::centered(ui, &line.text, font(15.0, Weight::Regular), Color32::WHITE, area.width() - 56.0, 22.0);
        let size = text.size() + vec2(28.0, 12.0);
        let place = Rect::from_center_size(pos2(area.center().x, area.bottom() - 24.0 - size.y / 2.0), size);
        ui.painter().rect_filled(place, radius::MD, Color32::from_black_alpha(190));
        paint(ui.painter(), text, Align2::CENTER_CENTER, place.center());
    }
    let corner = Rect::from_min_size(pos2(area.right() - 46.0, area.top() + 10.0), Vec2::splat(36.0));
    let wide = app.transcript.wide_video;
    let (glyph, label) = if wide { (icons::ARROWS_IN, &t.narrower_video) } else { (icons::ARROWS_OUT, &t.wider_video) };
    let toggle = clickable(ui, corner, "wide", label).on_hover_text(label);
    ui.painter().rect_filled(corner, radius::LG, Color32::from_black_alpha(if toggle.hovered() { 180 } else { 128 }));
    icon(ui.painter(), corner.center(), glyph, 18.0, IconStyle::Bold, Color32::from_white_alpha(217));
    if toggle.clicked() {
        app.transcript.wide_video = !wide;
    }
}

fn text_side(app: &mut EchoApp, ui: &mut Ui, entry: &Entry) {
    header(app, ui, entry);
    let has_text = !entry.segments.is_empty();
    let tab = if has_text { app.tab } else { Tab::Text };
    if has_text {
        tab_row(app, ui, entry, tab);
    }
    if tab == Tab::Text && (has_text || entry.transcription_duration.is_some()) {
        about(app, ui, entry);
    }
    let problem = match &app.transcript {
        Transcript { problem: Some(error), .. } => Some(crate::i18n::fill(&app.t().audio_error, &[("error", error)])),
        Transcript { player: None, .. } => Some(app.t().media_not_available.clone()),
        _ => None,
    };
    if let Some(problem) = problem {
        banner(ui, &problem);
    }
    let has_player = app.transcript.player.is_some();
    let height = ui.available_height() - BOTTOM - if has_player { CONTROLS } else { 0.0 };
    let area = strip(ui, height.max(0.0));
    match tab {
        _ if !has_text => no_text(app, ui, area, entry),
        Tab::Text => segments(app, ui, area, &entry.segments),
        Tab::Summary => widgets::inside(ui, area, ("summary", &entry.id), |ui| study::summary(app, ui, entry)),
        Tab::Questions => widgets::inside(ui, area, ("questions", &entry.id), |ui| study::questions(app, ui, entry)),
    }
    if has_player {
        controls(app, ui, entry, tab);
    }
    bottom_bar(app, ui, entry, tab);
}

fn tab_row(app: &mut EchoApp, ui: &mut Ui, entry: &Entry, tab: Tab) {
    let t = app.t();
    let row = strip(ui, 44.0);
    let tabs = [
        (Tab::Text, t.tab_text.as_str(), 0),
        (Tab::Summary, &t.tab_summary, 0),
        (Tab::Questions, &t.tab_questions, entry.notes.len()),
    ];
    let (chosen, taken) = widgets::tabs(ui, pos2(row.left() + PAD, row.top() + 16.0), tab, &tabs);
    if let Some(chosen) = chosen {
        app.tab = chosen;
    }
    // The search reads the lines of the text, so its field is there only with them.
    if tab != Tab::Text {
        return;
    }
    let right = row.right() - PAD;
    let room = right - taken.right() - PAD;
    let field = if room >= find::NARROWEST {
        let size = vec2(room.min(find::WIDEST), find::HEIGHT);
        Rect::from_min_size(pos2(right - size.x, taken.center().y - size.y / 2.0), size)
    } else {
        // Beside a large video the tabs leave no room. Under them the field never gets in their way.
        let own = strip(ui, find::HEIGHT + 10.0);
        Rect::from_min_max(pos2(own.left() + PAD, own.top()), pos2(right, own.top() + find::HEIGHT))
    };
    find::field(app, ui, field, &entry.segments);
}

/// Goes to a moment of the recording and plays it.
pub fn play(app: &mut EchoApp, seconds: f64) {
    app.transcript.sound(|player| {
        player.seek(seconds)?;
        player.play()
    });
    app.transcript.active = None;
}

fn keyboard(app: &mut EchoApp, ui: &Ui, has_text: bool) {
    let is_focused = ui.ctx().memory(|memory| memory.focused().is_some());
    let has_menu = egui::Popup::is_any_open(ui.ctx());
    let was_busy = std::mem::replace(&mut app.transcript.was_busy, is_focused || has_menu);
    // A window above the recording takes the keys.
    if app.settings_section.is_some() || ui.ctx().memory(|memory| memory.top_modal_layer().is_some()) {
        return;
    }
    // Cmd+F on a Mac, Ctrl+F elsewhere: wherever the cursor is, and whichever part of the recording is open.
    let shortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::F);
    if has_text && ui.input_mut(|input| input.consume_shortcut(&shortcut)) {
        app.tab = Tab::Text;
        app.transcript.find.focus();
    }
    if is_focused {
        return;
    }
    let (space, left, right, escape) = ui.input(|input| {
        let pressed = |key| input.key_pressed(key);
        (pressed(Key::Space), pressed(Key::ArrowLeft), pressed(Key::ArrowRight), pressed(Key::Escape))
    });
    if space {
        app.transcript.sound(Player::toggle);
    }
    if left || right {
        skip(app, if right { 10.0 } else { -10.0 });
    }
    // Escape gives up the search, also when the cursor has left its field. But Escape takes the cursor out of a
    // field, and closes a menu, before this is asked. A key that was meant for one of them is not meant here.
    if escape && !was_busy && !has_menu && app.tab == Tab::Text {
        app.transcript.find.clear();
    }
}

fn skip(app: &mut EchoApp, seconds: f64) {
    app.transcript.sound(|player| player.seek(player.position() + seconds));
}

/// How much of the right end of the title row is written out: the language of the recording, the words that say that
/// its text is being made exact, and the name of the switch for the memory of its project or folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TitleRow {
    language: bool,
    refining_words: bool,
    switch_name: bool,
}

impl TitleRow {
    /// The name of the recording keeps at least this much of its row.
    const NAME: f32 = 180.0;
    /// Between the language and the name before it.
    const LANGUAGE_GAP: f32 = 10.0;
    /// Before the words about the text. Their turning sign stands in it.
    const REFINING_GAP: f32 = 36.0;
    /// Before the switch and its name.
    const SWITCH_GAP: f32 = 20.0;

    /// Chooses what is written out in a row with this much room. `language` is the room that the language takes,
    /// and the other two come as a pair: the room they take when written out, and when cut down to their sign.
    ///
    /// Beside a large video, or in a small window with long words, the name of the recording would be left with
    /// nothing. Then the language goes first, then the words about the text, and at last the name of the switch. The
    /// turning sign with its number and the switch itself always stay: one says that the text will change, and the
    /// other is the only place where the memory can be set.
    fn fitting(room: f32, language: f32, refining: Option<(f32, f32)>, switch: Option<(f32, f32)>) -> Self {
        // What is not in the row takes no room.
        let (refining, switch) = (refining.unwrap_or_default(), switch.unwrap_or_default());
        let step = |language, refining_words, switch_name| Self { language, refining_words, switch_name };
        // From everything to the bare signs, each step with the room that it takes beside the name.
        let steps = [
            (step(true, true, true), language + refining.0 + switch.0),
            (step(false, true, true), refining.0 + switch.0),
            (step(false, false, true), refining.1 + switch.0),
            (step(false, false, false), refining.1 + switch.1),
        ];
        let leaves_the_name_its_room = |(_, taken): &(Self, f32)| room - taken >= Self::NAME;
        steps.into_iter().find(leaves_the_name_its_room).unwrap_or(steps[3]).0
    }
}

fn header(app: &mut EchoApp, ui: &mut Ui, entry: &Entry) {
    let t = app.t();
    let palette = colors(ui);
    let row = strip(ui, 56.0);
    let y = row.center().y;
    let small = |text: &str| line(ui, text, font(12.0, Weight::Regular), palette.secondary, 240.0);
    // The exact transcript is still being made, and meanwhile the text from the call is shown.
    let refining = app.sessions.iter().find(|session| session.entry.as_deref() == Some(&entry.id));
    let refining = refining.filter(|session| !matches!(session.status, Status::Failed(_))).map(|session| {
        let percent = format!("{:.0}%", session.fraction * 100.0);
        (format!("{} {percent}", t.refining_text), percent)
    });
    // Only a recording in a folder has a memory to be in: that of its project, or of the folder itself where there
    // is no project. What the switch means also depends on whether there is anything to remember yet: it can be set
    // either way, because the summary may come later.
    let memory = app.meta.memory_of(entry.folder_id.as_deref()).map(|keeper| {
        let (hint, kind) = match (keeper.is_project(), entry.summary.is_some()) {
            (true, true) => (&t.project_memory_hint, "project"),
            (true, false) => (&t.project_memory_waits, "project"),
            (false, true) => (&t.folder_memory_hint, "folder"),
            (false, false) => (&t.folder_memory_waits, "folder"),
        };
        fill(hint, &[(kind, &keeper.name)])
    });
    let switch = |hint| Switch::new(&t.project_memory, entry.in_project_memory).hint(hint);
    let language = entry.detected_language.as_deref();
    let badge = language.map(|language| small(language).size().x + 16.0 + TitleRow::LANGUAGE_GAP);
    let shown = TitleRow::fitting(
        row.width() - 2.0 * PAD,
        badge.unwrap_or(0.0),
        refining.as_ref().map(|(words, percent)| {
            (small(words).size().x + TitleRow::REFINING_GAP, small(percent).size().x + TitleRow::REFINING_GAP)
        }),
        memory.as_deref().map(|hint| {
            let (named, alone) = switch(hint).widths(ui);
            (named + TitleRow::SWITCH_GAP, alone + TitleRow::SWITCH_GAP)
        }),
    );

    // From the right edge inwards. The switch never moves, whatever comes and goes beside it.
    let mut right = row.right() - PAD;
    if let Some(hint) = memory.as_deref() {
        let (chosen, place) = switch(hint).named(shown.switch_name).show(ui, pos2(right, y), "memory");
        if let Some(remembered) = chosen {
            app.act(Action::Remember(entry.id.clone(), remembered));
        }
        right = place.left() - TitleRow::SWITCH_GAP;
    }
    if let Some((words, percent)) = &refining {
        let text = small(if shown.refining_words { words } else { percent });
        let place = paint(ui.painter(), text, Align2::RIGHT_CENTER, pos2(right, y));
        // Whoever listens to the screen hears the whole sentence, also where only its number is written.
        let said = widgets::read_aloud(ui, place, "refining", words);
        if !shown.refining_words {
            said.on_hover_text(words);
        }
        widgets::spinner(ui, pos2(place.left() - 14.0, y), 13.0, palette.secondary);
        right = place.left() - TitleRow::REFINING_GAP;
    }
    let badge = badge.filter(|_| shown.language);
    let width = right - row.left() - PAD - badge.unwrap_or(0.0);
    let name = line(ui, &entry.file_name, font(20.0, Weight::Semibold), palette.foreground, width);
    let name = paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(row.left() + PAD, y));
    if let Some(language) = language.filter(|_| shown.language) {
        widgets::badge(ui, pos2(name.right() + TitleRow::LANGUAGE_GAP, y), language, 12.0, palette.surface);
    }
}

/// How much of the talking was mine, from 0 to 1. `None` unless both sides have something to say: a file has one
/// side, and so has a call in which the microphone was off.
fn my_share(segments: &[Segment]) -> Option<f32> {
    let of = |speaker: Speaker, measure: fn(&Segment) -> f64| {
        segments.iter().filter(|segment| segment.speaker == Some(speaker)).map(measure).sum::<f64>()
    };
    let speaks = |speaker: Speaker| segments.iter().any(|segment| segment.speaker == Some(speaker));
    if !speaks(Speaker::Me) || !speaks(Speaker::Others) {
        return None;
    }
    // By the time that the lines take. A text that another program has written may come without times, and then its
    // letters are counted.
    let time: fn(&Segment) -> f64 = |segment| (segment.end_time - segment.start_time).max(0.0);
    let letters: fn(&Segment) -> f64 = |segment| segment.text.chars().count() as f64;
    [time, letters].into_iter().find_map(|measure| {
        let (mine, theirs) = (of(Speaker::Me, measure), of(Speaker::Others, measure));
        (mine + theirs > 0.0).then(|| (mine / (mine + theirs)) as f32)
    })
}

/// One quiet line about the recording: how long it is, when it was made, how many words it has, and for a call who
/// did how much of the talking. What only the machine counts waits in a tooltip.
fn about(app: &EchoApp, ui: &mut Ui, entry: &Entry) {
    let t = app.t();
    let palette = colors(ui);
    let row = strip(ui, 30.0).shrink2(vec2(PAD, 0.0));
    let y = row.top() + 9.0;
    let length = entry.audio_duration.filter(|seconds| *seconds >= 0.5).map(|seconds| app.language.length(seconds));
    let day = sidebar::date(entry).map(|date| app.language.date(date));
    let words = entry.word_count.filter(|words| *words > 0);
    let words = words.map(|words| fill(&t.words_count, &[("n", &words.to_string())]));
    let said = [length, day, words].into_iter().flatten().collect::<Vec<_>>().join(" · ");
    let text = line(ui, &said, font(12.0, Weight::Regular), palette.secondary, row.width());
    let place = paint(ui.painter(), text, Align2::LEFT_CENTER, pos2(row.left(), y));
    let response = widgets::read_aloud(ui, place.expand2(vec2(0.0, 4.0)), "about", &said);
    if let Some(mine) = app.transcript.share {
        share(ui, row.with_min_x(place.right() + 24.0), y, mine, app.speaker_names());
    }

    let characters = entry.character_count.filter(|characters| *characters > 0);
    if entry.transcription_duration.is_none() && characters.is_none() {
        return;
    }
    // Put together only when somebody asks for them, and not for every picture.
    let more = || {
        let took = entry.transcription_duration.map(|took| (t.processed_in.as_str(), app.language.length(took)));
        let speed = Some(entry.speed_ratio()).filter(|speed| *speed > 0.0);
        let speed = speed.map(|speed| (t.speed.as_str(), format!("{speed:.1}x")));
        let characters = characters.map(|characters| (t.characters.as_str(), characters.to_string()));
        [took, speed, characters].into_iter().flatten().collect::<Vec<_>>()
    };
    // A tooltip is for the pointer. Whoever listens to the screen gets the same numbers with the line itself.
    ui.ctx().accesskit_node_builder(response.id, |node| {
        let spoken: Vec<String> = more().iter().map(|(name, number)| format!("{name} {number}")).collect();
        node.set_description(spoken.join(", "));
    });
    response.on_hover_cursor(CursorIcon::Help).on_hover_ui(|ui| facts(ui, &more()));
}

/// A small table for a tooltip: what was counted on the left, and the number on the right.
fn facts(ui: &mut Ui, facts: &[(&str, String)]) {
    let palette = colors(ui);
    let texts = |(name, number): &(&str, String)| {
        let name = line(ui, name, font(12.0, Weight::Regular), palette.secondary, 240.0);
        (name, line(ui, number, mono(12.0, Weight::Regular), palette.foreground, 240.0))
    };
    let rows: Vec<_> = facts.iter().map(texts).collect();
    let names = rows.iter().map(|(name, _)| name.size().x).fold(0.0, f32::max);
    let numbers = rows.iter().map(|(_, number)| number.size().x).fold(0.0, f32::max);
    for ((name, number), (label, value)) in rows.into_iter().zip(facts) {
        let (place, _) = ui.allocate_exact_size(vec2(names + 20.0 + numbers, 20.0), Sense::hover());
        widgets::read_aloud(ui, place, ("fact", *label), &format!("{label} {value}"));
        paint(ui.painter(), name, Align2::LEFT_CENTER, place.left_center());
        paint(ui.painter(), number, Align2::RIGHT_CENTER, place.right_center());
    }
}

/// "Me 42%", a thin bar, "Others 58%", at the right end of `room`. Steps aside when the room is too small.
fn share(ui: &Ui, room: Rect, y: f32, mine: f32, names: SpeakerNames) {
    const GAP: f32 = 8.0;
    const BAR: std::ops::RangeInclusive<f32> = 48.0..=120.0;
    let palette = colors(ui);
    let percent = (mine * 100.0).round() as u32;
    let label = |name: &str, percent: u32| format!("{name} {percent}%");
    let said = [label(names.me, percent), label(names.others, 100 - percent)];
    let [me, others] =
        said.each_ref().map(|said| line(ui, said, font(12.0, Weight::Regular), palette.secondary, 200.0));
    let bar = room.width() - me.size().x - others.size().x - 2.0 * GAP;
    if bar < *BAR.start() {
        return;
    }
    let others = paint(ui.painter(), others, Align2::RIGHT_CENTER, pos2(room.right(), y));
    let right = others.left() - GAP;
    let bar = Rect::from_min_max(pos2(right - bar.min(*BAR.end()), y - 2.0), pos2(right, y + 2.0));
    let me = paint(ui.painter(), me, Align2::RIGHT_CENTER, pos2(bar.left() - GAP, y));
    ui.painter().rect_filled(bar, 2.0, palette.border_strong);
    ui.painter().rect_filled(bar.with_max_x(egui::lerp(bar.x_range(), mine)), 2.0, palette.foreground);
    widgets::read_aloud(ui, me, "my share", &said[0]);
    widgets::read_aloud(ui, others, "their share", &said[1]);
}

fn banner(ui: &mut Ui, message: &str) {
    let palette = colors(ui);
    let row = strip(ui, 36.0).shrink2(vec2(PAD, 0.0));
    let place = row.with_max_y(row.top() + 28.0);
    ui.painter().rect_filled(place, radius::SM, palette.surface);
    widgets::read_aloud(ui, place, "banner", message);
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
    // Always there: without the model a click says what is missing, and a dead button would say nothing.
    if Button::new(&t.transcribe, ButtonKind::Primary).show_in(ui, button).clicked() {
        app.act(Action::Transcribe(entry.id.clone()));
    }
}

// Segments

fn segments(app: &mut EchoApp, ui: &mut Ui, area: Rect, segments: &[Segment]) {
    let palette = colors(ui);
    let names = app.speaker_names();
    let width = area.width() - 2.0 * PAD;
    app.transcript.rows.measure(ui, segments, width);
    let playing = app.transcript.player.as_ref().is_some_and(Player::is_playing);
    let mut clicked = None;
    widgets::inside(ui, area.shrink2(vec2(PAD, 0.0)), "segments", |ui| {
        // Every recording begins at its beginning, and is found again where it was left.
        let list = ScrollArea::vertical().auto_shrink(false).id_salt(("list", &app.transcript.entry_id()));
        list.show_viewport(ui, |ui, viewport| {
            ui.set_height(app.transcript.rows.height());
            let origin = ui.max_rect().min;
            let place = |index: usize| app.transcript.rows.place(index, origin);
            // Whoever has just gone to a found place wants to read it, and not be taken back to the line that plays.
            let held = app.transcript.held && app.transcript.find.is_on();
            if playing && !held && app.transcript.active != app.transcript.followed {
                app.transcript.followed = app.transcript.active;
                if let Some(active) = app.transcript.active {
                    ui.scroll_to_rect(place(active), Some(Align::Center));
                }
            }
            // The search has gone to another place. The list moves only if that line cannot be seen as a whole: a
            // text that jumps with every letter that is typed cannot be read.
            if let Some(line) = app.transcript.find.take_reveal().filter(|line| *line < segments.len()) {
                app.transcript.held = true;
                let seen = viewport.translate(origin.to_vec2());
                if !seen.contains_rect(place(line)) {
                    ui.scroll_to_rect(place(line), Some(Align::Center));
                }
            }
            for index in app.transcript.rows.visible(viewport.top(), viewport.bottom()) {
                let row = place(index);
                let active = app.transcript.active == Some(index);
                let has_sound = app.transcript.player.is_some();
                let sense = if has_sound { Sense::click() } else { Sense::hover() };
                let response = ui.interact(row, ui.scope_id().with(("segment", index)), sense);
                let hovered = has_sound && response.contains_pointer();
                if active || hovered {
                    let fill = if active { palette.row_active } else { palette.surface };
                    ui.painter().rect_filled(row, radius::SM, fill);
                }
                if active {
                    let bar = Rect::from_min_max(row.min + vec2(0.0, 6.0), pos2(row.left() + 3.0, row.bottom() - 6.0));
                    ui.painter().rect_filled(bar, 1.5, palette.foreground);
                }
                let time = if active || hovered { palette.foreground } else { palette.secondary };
                let found = app.transcript.find.in_line(index);
                let text = rows::draw(ui, row, segments, index, names, time, found);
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

fn controls(app: &mut EchoApp, ui: &mut Ui, entry: &Entry, tab: Tab) {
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
    let small =
        |seconds: f64| line(ui, &text::timestamp(seconds), mono(12.0, Weight::Regular), palette.secondary, 60.0);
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
    if tab == Tab::Text && duration > 0.0 {
        // Where the lines are that the search has found, and the one at which it stands.
        let find = &app.transcript.find;
        let along = |seconds: f64| (seconds / duration) as f32;
        let current = find.line().and_then(|line| entry.segments.get(line)).map(|line| along(line.start_time));
        widgets::slider_marks(ui, track, 6.0, find.moments().iter().map(|seconds| along(*seconds)), current);
    }
    if let Some(fraction) = widgets::slider(ui, track, "seek", &t.position, fraction, 6.0, 8.0) {
        app.transcript.sound(|player| player.seek(f64::from(fraction) * duration));
        app.transcript.active = None;
    }
}

fn bottom_bar(app: &mut EchoApp, ui: &mut Ui, entry: &Entry, tab: Tab) {
    let t = app.t();
    let palette = colors(ui);
    let row = strip(ui, BOTTOM);
    ui.painter().hline(row.x_range(), row.top() + 0.5, Stroke::new(1.0, palette.border));
    let area = row.shrink2(vec2(PAD, 0.0));
    if tab == Tab::Questions {
        return study::ask_field(app, ui, area, entry);
    }
    let summary = entry.summary.as_ref().filter(|_| tab == Tab::Summary);
    if entry.segments.is_empty() || (tab == Tab::Summary && summary.is_none()) {
        return;
    }
    let now = ui.input(|input| input.time);
    let copied = app.transcript.copied.is_some_and(|since| now - since < 1.5);
    widgets::inside(ui, area, "bottom", |ui| {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let copy = Button::new(if copied { &t.copied } else { &t.copy }, ButtonKind::Outline);
            let copy = if copied { copy.icon(icons::CHECK) } else { copy };
            if copy.show(ui).clicked() {
                match summary {
                    Some(summary) => ui.ctx().copy_text(summary.text.clone()),
                    None => app.act(Action::Copy(entry.id.clone())),
                }
                app.transcript.copied = Some(now);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(1600));
            }
            // The bar is at the lower edge of the window, so the menu opens upwards, and the arrow says so.
            let export = Button::new(&t.export, ButtonKind::Primary).opens(icons::CARET_UP, app.is_exporting());
            export_menu(app, &export.show(ui), entry, summary.is_some());
            let is_free = app.studies.get(&entry.id).is_none_or(|study| study.summary.is_none());
            if summary.is_some() && is_free && Button::new(&t.write_again, ButtonKind::Quiet).show(ui).clicked() {
                app.act(Action::Summarize(entry.id.clone()));
            }
        });
    });
}

/// What the recording can be saved as: its lines for other programs, then whole documents for other people. Where
/// the summary is open, it comes first and can be saved alone, as the button did before it had a menu.
fn export_menu(app: &mut EchoApp, button: &egui::Response, entry: &Entry, with_summary: bool) {
    let t = app.t();
    widgets::menu_above(button, 264.0, |ui| {
        let mut item = |ui: &mut Ui, format: Format| {
            let ending = format!(".{}", format.ending());
            if (MenuItem { note: Some(&ending), ..MenuItem::new(format.label(t)) }).show(ui) {
                app.act(Action::Export(entry.id.clone(), format));
                // A click closes a menu by itself. The Enter key does not.
                ui.close();
            }
        };
        if with_summary {
            item(ui, Format::Summary);
            widgets::menu_divider(ui);
        }
        Format::TEXTS.into_iter().for_each(|format| item(ui, format));
        widgets::menu_divider(ui);
        Format::DOCUMENTS.into_iter().for_each(|format| item(ui, format));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(speaker: Option<Speaker>, seconds: f64, text: &str) -> Segment {
        Segment { id: text.into(), start_time: 10.0, end_time: 10.0 + seconds, text: text.into(), speaker }
    }

    #[test]
    fn the_share_of_talk_is_counted_by_the_time_of_the_lines_of_two_sides() {
        let (me, others) = (Some(Speaker::Me), Some(Speaker::Others));
        // A few words can take long, and many words can be said fast: time counts, not letters.
        let call =
            [line(me, 30.0, "Да"), line(others, 6.0, "Давайте пройдёмся по всем пунктам"), line(others, 4.0, "Так")];
        assert_eq!(my_share(&call), Some(0.75));
        // One side alone, and a file that has no sides at all, are not a conversation.
        assert_eq!(my_share(&call[..1]), None);
        assert_eq!(my_share(&call[1..]), None);
        assert_eq!(my_share(&[line(None, 5.0, "Привет"), line(None, 5.0, "Привет")]), None);
        assert_eq!(my_share(&[]), None);
    }

    /// The name of a recording keeps its room. What stands beside it gives way in a fixed order.
    #[test]
    fn a_narrow_title_row_writes_less_at_its_right_end_before_the_name_loses_its_room() {
        let row = |language, refining_words, switch_name| TitleRow { language, refining_words, switch_name };
        let (language, refining, switch) = (70.0, Some((160.0, 66.0)), Some((190.0, 56.0)));
        let fitting = |room: f32| TitleRow::fitting(room, language, refining, switch);
        // Everything written out, and the name: 70 + 160 + 190 + 180.
        assert_eq!(fitting(600.0), row(true, true, true));
        assert_eq!(fitting(599.0), row(false, true, true), "the language goes first");
        assert_eq!(fitting(530.0), row(false, true, true));
        assert_eq!(fitting(529.0), row(false, false, true), "then the words about the text");
        assert_eq!(fitting(436.0), row(false, false, true));
        assert_eq!(fitting(435.0), row(false, false, false), "and at last the name of the switch");
        assert_eq!(fitting(0.0), row(false, false, false), "the signs stay, however little room there is");

        // What is not in the row takes no room, and nothing gives way to it.
        assert_eq!(TitleRow::fitting(250.0, 70.0, None, None), row(true, true, true));
        assert!(!TitleRow::fitting(249.0, 70.0, None, None).language);
        assert_eq!(TitleRow::fitting(370.0, 0.0, None, switch), row(true, true, true));
        assert!(!TitleRow::fitting(369.0, 0.0, None, switch).switch_name);
        assert_eq!(TitleRow::fitting(340.0, 0.0, refining, None), row(true, true, true));
        assert!(!TitleRow::fitting(339.0, 0.0, refining, None).refining_words);
    }

    /// Lines from another program may have no length, or end before they begin.
    #[test]
    fn without_times_the_share_of_talk_is_counted_by_letters() {
        let (me, others) = (Some(Speaker::Me), Some(Speaker::Others));
        let call = [line(me, 0.0, "Раз"), line(others, -3.0, "Раз, два и"), line(others, f64::NAN, "ещё")];
        let share = my_share(&call).unwrap();
        assert!((share - 3.0 / 16.0).abs() < 1e-6, "3 of 16 letters are mine, not {share}");
        // A line that ends before it begins counts as nothing next to lines that are in order.
        let call = [line(me, 10.0, "Раз"), line(others, -3.0, "Раз, два и"), line(others, 10.0, "ещё")];
        assert_eq!(my_share(&call), Some(0.5));
        assert_eq!(my_share(&[line(me, 0.0, ""), line(others, 0.0, "")]), None, "nothing was said at all");
    }
}
