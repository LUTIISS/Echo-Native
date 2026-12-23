//! The first steps on a new computer: the speech model, a look at whether sound can be recorded, and a language model
//! for those who want one. It takes the place of the start screen until the user puts it aside.

use std::sync::mpsc::Receiver;

use egui::{Align2, Rect, Stroke, Ui, pos2, vec2};

use crate::ai;
use crate::app::{Action, EchoApp};
use crate::i18n::{self, Strings};
use crate::settings_window::Section;
use crate::theme::{IconStyle, Weight, colors, font, icons, mono, radius};
use crate::widgets::{self, Button, ButtonKind, icon, line, paint, paragraph};

/// Whether sound can be recorded on this computer.
#[derive(Default)]
pub enum SoundCheck {
    #[default]
    NotYet,
    Listening(Receiver<Sound>),
    Done(Sound),
}

/// What three seconds of recording have shown.
#[derive(Clone, Debug, PartialEq)]
pub enum Sound {
    Heard {
        call: bool,
        microphone: bool,
    },
    /// The system does not let Echo use the microphone.
    Denied,
    Failed(String),
}

impl SoundCheck {
    /// Takes in the result when it has arrived.
    pub fn update(&mut self) {
        if let Self::Listening(result) = self
            && let Ok(sound) = result.try_recv()
        {
            *self = Self::Done(sound);
        }
    }

    pub fn is_listening(&self) -> bool {
        matches!(self, Self::Listening(_))
    }
}

const WIDTH: f32 = 560.0;
const PAD: f32 = 20.0;
/// The round sign in front of a step, and the room for it.
const SIGN: f32 = 24.0;
const BUTTONS: f32 = 150.0;

/// How loud a step speaks.
#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Calm,
    /// Something to look at, such as a microphone that was not heard. Nothing is broken.
    Notice,
    Wrong,
}

/// What a step says about itself, and what can be done about it.
struct Step {
    title: String,
    words: String,
    /// The words of a program, in small print.
    detail: String,
    is_done: bool,
    tone: Tone,
    /// From 0 to 1 while something is on its way.
    progress: Option<f32>,
    is_waiting: bool,
    /// A button at the right, with what it does.
    button: Option<(String, ButtonKind, bool, Action)>,
    /// A second one under the words.
    below: Option<(String, Action)>,
}

impl Step {
    fn new(title: &str, words: String) -> Self {
        Self {
            title: title.to_owned(),
            words,
            detail: String::new(),
            is_done: false,
            tone: Tone::Calm,
            progress: None,
            is_waiting: false,
            button: None,
            below: None,
        }
    }
}

fn model(app: &EchoApp, t: &Strings) -> Step {
    let size = crate::drop_zone::gigabytes(app.model_source.0.bytes);
    let download = |kind| Some((t.steps_download.clone(), kind, true, Action::DownloadModel));
    let step = Step::new(&t.steps_model, i18n::fill(&t.steps_model_hint, &[("size", &size)]));
    if app.tools.model.is_some() {
        return Step { words: t.steps_model_ready.clone(), is_done: true, ..step };
    }
    if let Some(download) = &app.download {
        let done = crate::drop_zone::gigabytes(download.received());
        let words = if download.received() == app.model_source.0.bytes {
            t.checking_model.clone()
        } else {
            i18n::fill(&t.downloading_model, &[("done", &done), ("size", &size)])
        };
        let cancel = Some((t.cancel.clone(), ButtonKind::Quiet, true, Action::CancelDownload));
        return Step { words, progress: Some(download.fraction()), button: cancel, ..step };
    }
    if app.tools.ffmpeg.is_none() || app.tools.whisper.is_none() {
        // A broken installation. A download would not help.
        return Step { words: app.missing_tools().unwrap_or_default(), tone: Tone::Wrong, ..step };
    }
    match &app.download_problem {
        Some(problem) => {
            let (words, detail) = crate::drop_zone::download_problem(problem, &size, t);
            Step { words, detail, tone: Tone::Wrong, button: download(ButtonKind::Primary), ..step }
        }
        None => Step { button: download(ButtonKind::Primary), ..step },
    }
}

fn sound(app: &EchoApp, t: &Strings) -> Step {
    // A call that is being recorded has the devices, and it shows by itself whether they work.
    let is_free = app.call.is_none();
    let check = |kind| Some((t.steps_sound_check.clone(), kind, is_free, Action::CheckSound));
    let settings = Some((t.open_system_settings.clone(), Action::OpenPrivacySettings));
    let step = Step::new(&t.steps_sound, t.steps_sound_hint.clone());
    match &app.sound_check {
        SoundCheck::NotYet => Step { button: check(ButtonKind::Raised), ..step },
        SoundCheck::Listening(_) => Step { words: t.steps_sound_checking.clone(), is_waiting: true, ..step },
        SoundCheck::Done(Sound::Heard { call: true, microphone: true }) => {
            Step { words: t.steps_sound_both.clone(), is_done: true, button: check(ButtonKind::Quiet), ..step }
        }
        SoundCheck::Done(Sound::Heard { call, microphone }) => {
            let words = match (call, microphone) {
                (false, true) => &t.steps_sound_no_call,
                (true, false) => &t.steps_sound_no_microphone,
                _ => &t.steps_sound_nothing,
            };
            let button = check(ButtonKind::Raised);
            Step { words: words.clone(), tone: Tone::Notice, button, below: settings, ..step }
        }
        SoundCheck::Done(Sound::Denied) => Step {
            words: t.microphone_denied.clone(),
            tone: Tone::Wrong,
            button: check(ButtonKind::Raised),
            below: settings,
            ..step
        },
        SoundCheck::Done(Sound::Failed(error)) => Step {
            words: format!("{}.", t.recording_failed),
            detail: error.clone(),
            tone: Tone::Wrong,
            button: check(ButtonKind::Raised),
            ..step
        },
    }
}

fn model_for_words(app: &EchoApp, t: &Strings) -> Step {
    let open =
        |label: &String| Some((label.clone(), ButtonKind::Raised, true, Action::OpenSettings(Some(Section::Ai))));
    let step = Step::new(&t.steps_ai, t.steps_ai_hint.clone());
    match ai::service(&app.settings) {
        Some(service) => {
            let (name, _) = ai::label(service, t);
            let words = i18n::fill(&t.steps_ai_connected, &[("name", &name)]);
            Step { words, is_done: true, button: open(&t.settings), ..step }
        }
        None => Step { button: open(&t.connect_ai), ..step },
    }
}

pub fn show(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let palette = colors(ui);
    let area = ui.max_rect();
    let width = WIDTH.min(area.width() - 48.0);
    let text_width = width - PAD - SIGN - 14.0 - BUTTONS - PAD;
    let steps = [model(app, t), sound(app, t), model_for_words(app, t)];

    // Everything is measured first, so that the whole can stand in the middle of the screen.
    let subtitle = paragraph(ui, &t.steps_subtitle, font(15.0, Weight::Regular), palette.secondary, width, 23.0);
    let measured: Vec<_> = steps
        .iter()
        .map(|step| {
            let color = match step.tone {
                Tone::Calm => palette.secondary,
                Tone::Notice => palette.foreground,
                Tone::Wrong => palette.destructive_text,
            };
            let words = paragraph(ui, &step.words, font(12.0, Weight::Regular), color, text_width, 17.0);
            let detail = (!step.detail.is_empty())
                .then(|| paragraph(ui, &step.detail, mono(11.0, Weight::Regular), palette.secondary, text_width, 16.0));
            let mut height = 16.0 + 20.0 + 4.0 + words.size().y + 16.0;
            height += detail.as_ref().map_or(0.0, |detail| detail.size().y + 4.0);
            height += if step.progress.is_some() { 12.0 } else { 0.0 };
            height += if step.below.is_some() { 36.0 } else { 0.0 };
            (words, detail, height)
        })
        .collect();
    let card_height: f32 = measured.iter().map(|(.., height)| height).sum::<f32>() + 2.0;
    let total = 28.0 + 8.0 + subtitle.size().y + 24.0 + card_height + 20.0 + 44.0;
    let left = area.center().x - width / 2.0;
    let mut y = (area.center().y - total / 2.0).max(area.top() + 24.0);

    let title = line(ui, &t.steps_title, font(20.0, Weight::Semibold), palette.foreground, width);
    let place = paint(ui.painter(), title, Align2::LEFT_CENTER, pos2(left, y + 14.0));
    widgets::read_aloud(ui, place, "title", &t.steps_title);
    y += 36.0;
    y = paint(ui.painter(), subtitle, Align2::LEFT_TOP, pos2(left, y)).bottom() + 24.0;

    let card = Rect::from_min_size(pos2(left, y), vec2(width, card_height));
    ui.painter().rect_filled(card, radius::LG, palette.card);
    let mut actions = Vec::new();
    for (index, (step, (words, detail, height))) in steps.into_iter().zip(measured).enumerate() {
        let row = Rect::from_min_size(pos2(left, y), vec2(width, height));
        if index > 0 {
            let divider = row.shrink2(vec2(PAD, 0.0)).x_range();
            ui.painter().hline(divider, row.top(), Stroke::new(1.0, palette.card_divider));
        }
        sign(ui, pos2(row.left() + PAD + SIGN / 2.0, row.top() + 16.0 + 10.0), index + 1, step.is_done, step.tone);
        let x = row.left() + PAD + SIGN + 14.0;
        let name = line(ui, &step.title, font(15.0, Weight::Medium), palette.foreground, text_width);
        paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(x, row.top() + 16.0 + 10.0));
        let mut below = row.top() + 16.0 + 20.0 + 4.0;
        if let Some(fraction) = step.progress {
            widgets::progress(ui, Rect::from_min_size(pos2(x, below + 3.0), vec2(text_width, 4.0)), Some(fraction));
            below += 12.0;
        }
        let place = paint(ui.painter(), words, Align2::LEFT_TOP, pos2(x, below));
        // The name comes along, so that whoever only hears the screen knows which step is spoken about.
        widgets::read_aloud(ui, place, ("step", index), &format!("{}. {}", step.title, step.words));
        below = place.bottom();
        if let Some(detail) = detail {
            let place = paint(ui.painter(), detail, Align2::LEFT_TOP, pos2(x, below + 4.0));
            widgets::read_aloud(ui, place, ("detail", index), &step.detail);
            below = place.bottom();
        }
        if let Some((label, action)) = step.below {
            let place = Rect::from_min_size(pos2(x, below + 8.0), vec2(220.0, 28.0));
            if Button::new(&label, ButtonKind::Raised).small().on_card().show_in(ui, place).clicked() {
                actions.push(action);
            }
        }
        let right = Rect::from_min_max(
            pos2(row.right() - PAD - BUTTONS + 16.0, row.top() + 16.0 - 4.0),
            pos2(row.right() - PAD, row.top() + 16.0 + 24.0),
        );
        if step.is_waiting {
            widgets::spinner(ui, pos2(right.right() - 12.0, right.center().y), 18.0, palette.secondary);
        }
        if let Some((label, kind, is_enabled, action)) = step.button
            && Button::new(&label, kind).small().on_card().enabled(is_enabled).show_in(ui, right).clicked()
        {
            actions.push(action);
        }
        y += height;
    }

    // One thing on the screen is the next thing to do: the model while it is missing, and the way on after that.
    let kind = if app.tools.model.is_some() { ButtonKind::Primary } else { ButtonKind::Outline };
    let done = Rect::from_min_size(pos2(left, card.bottom() + 20.0), vec2(width, 44.0));
    if Button::new(&t.steps_done, kind).large().show_in(ui, done).clicked() {
        actions.push(Action::FinishSetup);
    }
    actions.into_iter().for_each(|action| app.act(action));
}

/// The number of a step in a ring, a check mark once the step is done, or a sign that it wants a look.
fn sign(ui: &Ui, center: egui::Pos2, number: usize, is_done: bool, tone: Tone) {
    let palette = colors(ui);
    if is_done {
        ui.painter().circle_filled(center, SIGN / 2.0, palette.foreground);
        icon(ui.painter(), center, icons::CHECK, 13.0, IconStyle::Bold, palette.background);
    } else if tone != Tone::Calm {
        let color = if tone == Tone::Wrong { palette.destructive_text } else { palette.foreground };
        icon(ui.painter(), center, icons::WARNING_CIRCLE, SIGN, IconStyle::Light, color);
    } else {
        ui.painter().circle_stroke(center, SIGN / 2.0 - 0.5, Stroke::new(1.0, palette.border_strong));
        let number = line(ui, &number.to_string(), mono(12.0, Weight::Regular), palette.secondary, SIGN);
        paint(ui.painter(), number, Align2::CENTER_CENTER, center);
    }
}
