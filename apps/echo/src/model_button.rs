//! The button with the name of the model that serves a purpose, and under it the models of the connection to choose
//! from. One thing in three places: the hints of a call, the chat about a project, and the questions about a
//! recording.

use std::sync::Arc;

use egui::{Align2, Galley, Rect, RectAlign, Response, Ui};

use crate::ai::{self, Purpose};
use crate::app::{Action, EchoApp};
use crate::i18n::fill;
use crate::theme::{Weight, colors, font, icons};
use crate::widgets::{self, Button, ButtonKind, MenuItem, line, paint};

/// As high as the button is.
pub const HEIGHT: f32 = 28.0;

/// The button, measured before it is drawn: whoever gives it a place has to know how wide it is.
pub struct ModelButton {
    purpose: Purpose,
    /// Who writes, for people: "Claude Opus".
    name: String,
    /// The same with what it is for, for whoever listens to the screen: "Модель для ответов: Claude Opus".
    spoken: String,
    /// One model, or none at all: there is nothing to choose from, so the name is no button.
    alone: Option<Arc<Galley>>,
    /// How wide the button would be with all the room it likes.
    wanted: f32,
    /// How wide it is in the room that it has.
    pub width: f32,
    on_card: bool,
    opens_upwards: bool,
}

impl ModelButton {
    /// The button for the model of `purpose`, in at most `room`.
    pub fn new(app: &mut EchoApp, ui: &Ui, purpose: Purpose, room: f32) -> Self {
        let t = app.t();
        let palette = colors(ui);
        // The list of the models has their names for people, and it is what the menu offers. Unless the settings
        // were open, nobody has asked for it since Echo was started. So the button asks: once, and in the background.
        if app.ai.state == ai::State::Unknown {
            app.act(Action::CheckAi(None));
        }
        let name = ai::author(&app.settings, purpose, &app.ai.state);
        let said = if purpose == Purpose::Answers { &t.answers_model } else { &t.hints_model };
        let spoken = fill(said, &[("name", &name)]);
        let wanted = button(&name, &spoken, false, false).width(ui);
        let is_only_one = matches!(&app.ai.state, ai::State::Ready(models) if models.len() < 2);
        let alone = is_only_one.then(|| line(ui, &name, font(12.0, Weight::Medium), palette.secondary, room));
        let width = alone.as_ref().map_or(wanted.min(room), |alone| alone.size().x);
        Self { purpose, name, spoken, alone, wanted, width, on_card: false, opens_upwards: false }
    }

    /// With the edge of a card, for a ground on which the usual outline of a button is hardly seen.
    pub fn on_card(mut self) -> Self {
        self.on_card = true;
        self
    }

    /// For a button at the foot of a screen: the models are listed above it, and its arrow points there.
    pub fn opens_upwards(mut self) -> Self {
        self.opens_upwards = true;
        self
    }

    /// Draws the button in its place, and takes the choice of a model. The purpose gets that model and nothing
    /// else changes: a running call follows the settings from there, and so does the next answer.
    pub fn show(self, app: &mut EchoApp, ui: &Ui, place: Rect) {
        if let Some(alone) = self.alone {
            let place = paint(ui.painter(), alone, Align2::LEFT_CENTER, place.left_center());
            widgets::read_aloud(ui, place, "model", &self.spoken);
            return;
        }
        let response = button(&self.name, &self.spoken, self.on_card, self.opens_upwards).show_in(ui, place);
        // A try that has failed is made once more when somebody wants to see the list.
        let opens = response.clicked() && !egui::Popup::is_id_open(ui.ctx(), widgets::popover_id(&response));
        if opens && matches!(app.ai.state, ai::State::Broken(_)) {
            app.act(Action::CheckAi(None));
        }
        let current = ai::model(&app.settings, self.purpose);
        let chosen = list(app, ui, &response, current.as_deref(), self.opens_upwards);
        // The model that writes already stays, and what it is writing goes on undisturbed.
        if let Some(model) = chosen.filter(|model| Some(model) != current.as_ref()) {
            ai::choose(&mut app.settings, self.purpose, model);
            app.act(Action::SaveSettings);
        }
        if self.wanted > place.width() + 0.5 {
            // The whole name, for a pointer that rests on the one that was cut.
            response.on_hover_text(&self.name);
        }
    }
}

fn button<'a>(name: &'a str, spoken: &'a str, on_card: bool, upwards: bool) -> Button<'a> {
    let button = Button::new(name, ButtonKind::Raised).small();
    let button = if on_card { button.on_card() } else { button };
    // The arrow points to where the list appears.
    let arrow = if upwards { icons::CARET_UP } else { icons::CARET_DOWN };
    button.opens(arrow, false).known_as("model", spoken)
}

/// The list at the button with the name of the model: the models of the connection with the one in use marked, or
/// a quiet line that says why there is nothing to choose from yet. Returns the model that was chosen.
fn list(app: &EchoApp, ui: &Ui, button: &Response, current: Option<&str>, upwards: bool) -> Option<String> {
    const WIDTH: f32 = 240.0;
    let t = app.t();
    let mut chosen = None;
    // egui moves a menu that has no room under its button above it by itself. A button at the foot of a screen
    // still says where its list belongs, as the other menus at a lower edge do.
    let menu = |content: &mut dyn FnMut(&mut Ui)| {
        if upwards {
            widgets::menu_above(button, WIDTH, |ui| content(ui));
        } else {
            widgets::menu_below(button, WIDTH, |ui| content(ui));
        }
    };
    match &app.ai.state {
        ai::State::Ready(models) if models.len() > ai::SHORT_LIST => {
            // A service may have hundreds of models, and this runs with every picture. So the list is put
            // together only while somebody looks at it.
            let is_wanted = button.clicked() || egui::Popup::is_id_open(ui.ctx(), widgets::popover_id(button));
            let options = if is_wanted { ai::named(models) } else { Vec::new() };
            let name = models.iter().find(|model| Some(model.id.as_str()) == current).map(|model| model.name.as_str());
            let name = name.or(current).unwrap_or_default();
            let align = if upwards { RectAlign::TOP_START } else { RectAlign::BOTTOM_START };
            chosen = widgets::search_list(ui, button, 300.0, align, name, &t.ai_find_model, &options);
        }
        ai::State::Ready(models) => menu(&mut |ui| {
            for model in models {
                let is_current = current == Some(model.id.as_str());
                let mark = is_current.then_some(icons::CHECK);
                if (MenuItem { selected: is_current, trailing: mark, ..MenuItem::new(&model.name) }).show(ui) {
                    chosen = Some(model.id.clone());
                    // A click closes a menu by itself. The Enter key does not.
                    ui.close();
                }
            }
        }),
        ai::State::Unknown | ai::State::Checking => menu(&mut |ui| widgets::menu_note(ui, &t.models_loading)),
        // Why there is no list, in the words that the settings use for it.
        ai::State::Broken(problem) => {
            menu(&mut |ui| widgets::menu_note(ui, &ai::explain(problem, ai::service(&app.settings), t)));
        }
    }
    chosen
}
