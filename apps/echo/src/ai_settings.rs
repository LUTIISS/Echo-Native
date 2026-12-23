//! Settings: which language model helps, and with what.

use echo_ai::chat::{Model, Problem};
use echo_ai::{Kind, Service};
use egui::{Align2, Rect, ScrollArea, Ui, pos2, vec2};

use crate::ai::{self, State};
use crate::app::{Action, EchoApp, strip};
use crate::settings_window::{card, field};
use crate::theme::{Weight, colors, font};
use crate::widgets::{self, Button, ButtonKind, paint, paragraph};

pub fn show(app: &mut EchoApp, ui: &mut Ui) {
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        connection(app, ui);
        let Some(service) = ai::service(&app.settings) else { return };
        status(app, ui, service);
        if let State::Ready(models) = &app.ai.state {
            help(app, ui, service, &models.clone());
        }
        let privacy = if service.kind() == Kind::Local { &app.t().ai_privacy_local } else { &app.t().ai_privacy };
        note(ui, privacy);
    });
}

/// A quiet line under a card.
fn note(ui: &mut Ui, text: &str) {
    let width = ui.available_width() - 8.0;
    let text = paragraph(ui, text, font(12.0, Weight::Regular), colors(ui).secondary, width, 17.0);
    let row = strip(ui, text.size().y + 8.0);
    paint(ui.painter(), text, Align2::LEFT_TOP, row.min + vec2(4.0, 2.0));
}

fn connection(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let service = ai::service(&app.settings);
    let mut services = vec![(None, t.ai_none.clone(), None)];
    services.extend(Service::ALL.map(|service| {
        let (name, note) = ai::label(service, t);
        (Some(service), if note.is_empty() { name } else { format!("{name} ({note})") }, None)
    }));
    let mut labels = vec![t.ai_service.as_str()];
    if service == Some(Service::Custom) {
        labels.push(&t.ai_address);
    }
    let kind = service.map(Service::kind);
    let key_row = matches!(kind, Some(Kind::Key | Kind::Custom)).then(|| {
        labels.push(&t.ai_key);
        labels.len() - 1
    });
    card(ui, &labels, |ui, index, place| {
        if index == 0 {
            let place = field(place).with_min_x(place.right() - 270.0);
            if let Some(chosen) = widgets::combo(ui, place, "service", &service, &services) {
                app.settings.ai.service = chosen.map(ai::id);
                app.act(Action::SaveSettings);
                app.act(Action::CheckAi(None));
            }
            return;
        }
        let wide = field(place).with_min_x(place.left() + 90.0);
        if Some(index) == key_row {
            let (input, button) = wide.split_left_right_at_x(wide.right() - 108.0);
            let input = input.with_max_x(input.right() - 8.0);
            let saved = matches!(app.ai.state, State::Ready(_));
            let hint = if saved { t.ai_key_saved.as_str() } else { "" };
            let typed = widgets::secret_input(ui, input, "key", &mut app.ai.key, hint);
            let enter = typed.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            let ready = !app.ai.key.trim().is_empty();
            let button = Button::new(&t.save, ButtonKind::Outline).dialog().enabled(ready).show_in(ui, button);
            if ready && (button.clicked() || enter) {
                let key = std::mem::take(&mut app.ai.key);
                app.act(Action::CheckAi(Some(key)));
            }
        } else {
            let address = app.settings.ai.address.get_or_insert_default();
            let typed = widgets::input(ui, wide, "address", address, "https://example.com/v1");
            if typed.lost_focus() {
                app.act(Action::SaveSettings);
                app.act(Action::CheckAi(None));
            }
        }
    });
}

/// Whether it works, and the one thing to do if it does not.
fn status(app: &mut EchoApp, ui: &mut Ui, service: Service) {
    let t = app.t();
    let palette = colors(ui);
    let (text, color) = match &app.ai.state {
        State::Unknown | State::Checking => (t.ai_checking.clone(), palette.secondary),
        State::Ready(_) => (t.ai_connected.clone(), palette.success),
        State::Broken(problem) => (ai::explain(problem, Some(service), t), palette.destructive_text),
    };
    let check = Action::CheckAi(None);
    let website = service.website().map(Action::OpenWebsite);
    let button = match &app.ai.state {
        State::Broken(Problem::SignedOut) => Some((&t.ai_sign_in, ButtonKind::Primary, Some(Action::SignIn))),
        State::Broken(Problem::NotInstalled) => Some((&t.ai_install, ButtonKind::Primary, website)),
        State::Broken(Problem::NoKey | Problem::WrongKey(_)) if website.is_some() => {
            Some((&t.ai_get_key, ButtonKind::Outline, website))
        }
        State::Broken(_) => Some((&t.ai_check_again, ButtonKind::Outline, Some(check))),
        _ => None,
    };
    let width = ui.available_width() - 8.0 - if button.is_some() { 160.0 } else { 0.0 };
    let text = paragraph(ui, &text, font(13.0, Weight::Medium), color, width - 16.0, 19.0);
    let row = strip(ui, text.size().y.max(28.0) + 4.0);
    let left = pos2(row.left() + 8.0, row.center().y);
    if app.ai.state == State::Checking {
        widgets::spinner(ui, left, 14.0, palette.secondary);
    } else {
        ui.painter().circle_filled(left, 4.0, color);
    }
    paint(ui.painter(), text, Align2::LEFT_CENTER, left + vec2(14.0, 0.0));
    if let Some((label, kind, Some(action))) = button {
        let place = Rect::from_center_size(pos2(row.right() - 75.0, row.center().y), vec2(150.0, 28.0));
        if Button::new(label, kind).small().show_in(ui, place).clicked() {
            app.act(action);
        }
    }
    ui.add_space(8.0);
}

/// What the model is used for.
fn help(app: &mut EchoApp, ui: &mut Ui, service: Service, models: &[Model]) {
    let t = app.t();
    let labels = [&t.ai_hints_model, &t.ai_summary_model, &t.ai_auto_hints, &t.ai_auto_summary];
    card(ui, &labels.map(String::as_str), |ui, index, place| {
        let end = pos2(place.right(), place.center().y);
        let toggle = match index {
            2 => &mut app.settings.ai.auto_hints,
            3 => &mut app.settings.ai.auto_summary,
            _ => {
                let chosen = app.settings.ai.models.get(&ai::id(service)).cloned().unwrap_or_default();
                let own = if index == 0 { chosen.hints.clone() } else { chosen.summary.or(chosen.hints) };
                let current = own.or(service.default_model().map(str::to_owned));
                if let Some(model) = choose(ui, field(place), labels[index], current.as_deref(), models, t) {
                    let chosen = app.settings.ai.models.entry(ai::id(service)).or_default();
                    *(if index == 0 { &mut chosen.hints } else { &mut chosen.summary }) = Some(model);
                    app.act(Action::SaveSettings);
                }
                return;
            }
        };
        if let Some(on) = widgets::switch(ui, end, labels[index], labels[index], *toggle) {
            *toggle = on;
            app.act(Action::SaveSettings);
        }
    });
}

fn choose(
    ui: &Ui,
    place: Rect,
    id: &str,
    current: Option<&str>,
    models: &[Model],
    t: &crate::i18n::Strings,
) -> Option<String> {
    let known = current.and_then(|current| models.iter().find(|model| model.id == current));
    let name = known.map(|model| model.name.as_str()).or(current).unwrap_or(&t.ai_choose_model);
    let options: Vec<(String, String)> = models.iter().map(|model| (model.id.clone(), model.name.clone())).collect();
    if options.len() > 8 {
        return widgets::finder(ui, place, id, name, &t.ai_find_model, &options);
    }
    let mut options: Vec<_> = options.into_iter().map(|(id, name)| (id, name, None)).collect();
    let value = current.unwrap_or_default().to_owned();
    if known.is_none() {
        options.insert(0, (value.clone(), name.to_owned(), None));
    }
    widgets::combo(ui, place, id, &value, &options)
}
