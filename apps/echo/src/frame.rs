//! What stands around every screen: the modes of the window, in a rail on the left or in a bar across the top, the
//! list of recordings, and the strip of a call that goes on while another mode is open.

use echo_core::settings::Navigation;
use egui::{Align2, Pos2, Rect, Response, Role, Sense, Stroke, Ui, Vec2, WidgetInfo, pos2, vec2};

use crate::app::{Action, EchoApp, Hinting, Mode};
use crate::record::clock;
use crate::settings_window::Section;
use crate::talk::Kind;
use crate::theme::{IconStyle, RECORDING, Weight, colors, font, frame as size, icons, mono, radius};
use crate::widgets::{self, Button, ButtonKind, clickable, icon, icon_button, line, paint, pulse};
use crate::{chooser, sidebar, tour};

/// Draws the frame into `area` and returns the place that is left for the screen of the open mode.
pub fn show(app: &mut EchoApp, ui: &mut Ui, area: Rect) -> Rect {
    let palette = colors(ui);
    let rest = match app.settings.navigation {
        Navigation::Left => {
            let (place, rest) = area.split_left_right_at_x(area.left() + size::RAIL);
            widgets::clipped(ui, place, "rail", |ui| rail(app, ui));
            rest
        }
        Navigation::Top => {
            let (place, rest) = area.split_top_bottom_at_y(area.top() + size::BAR);
            widgets::clipped(ui, place, "bar", |ui| bar(app, ui));
            rest
        }
    };
    let width = app.sidebar.animated_width(ui.ctx());
    let (list, right) = rest.split_left_right_at_x(rest.left() + width);
    let mut screen = right;
    // Hidden, the list leaves no edge behind: the screen begins where the rail or the window ends.
    if width >= 1.0 {
        ui.painter().rect_filled(list, 0, palette.chrome);
        widgets::clipped(ui, list, "sidebar", |ui| sidebar::show(app, ui));
        app.sidebar.resize_handle(ui, list);
        ui.painter().vline(right.left() + 2.5, right.y_range(), Stroke::new(1.0, palette.border));
        screen = right.with_min_x(right.left() + 3.0);
    }
    // The screen of the call says all of this itself.
    if app.live.is_some() && app.mode != Mode::Live {
        let (place, below) = screen.split_top_bottom_at_y(screen.top() + size::STRIP);
        widgets::clipped(ui, place, "strip", |ui| strip(app, ui));
        screen = below;
    }
    screen
}

/// How long the running call has been going on, for the mode that shows it.
fn running(app: &EchoApp, mode: Mode) -> Option<String> {
    app.live.as_ref().filter(|_| mode == Mode::Live).map(|live| clock(live.elapsed))
}

/// The place of a mode in the rail or in the bar: a tab that says whether it is the open one. While a call is
/// recorded, the tab of the call also says for how long, to whoever listens to the screen.
fn mode_tab(app: &EchoApp, ui: &Ui, rect: Rect, mode: Mode, clock: Option<&str>) -> Response {
    let t = app.t();
    let name = mode.name(t);
    let response = clickable(ui, rect, ("mode", name), name);
    response.widget_info(|| WidgetInfo::selected(Role::Tab, true, app.mode == mode, name));
    if let Some(clock) = clock {
        let said = format!("{} {clock}", t.recording);
        ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(said));
    }
    response
}

/// The sign of a mode. The one of the call is a ring with a dot, and the dot is red while a call is recorded.
fn mode_sign(ui: &Ui, center: Pos2, mode: Mode, size: f32, color: egui::Color32, is_recording: bool) {
    match mode {
        Mode::Records => icon(ui.painter(), center, icons::STACK, size, IconStyle::Bold, color),
        Mode::Media => icon(ui.painter(), center, icons::MONITOR_PLAY, size, IconStyle::Bold, color),
        Mode::Overview => icon(ui.painter(), center, icons::CHART_BAR, size, IconStyle::Bold, color),
        Mode::Chat => icon(ui.painter(), center, icons::CHATS_CIRCLE, size, IconStyle::Bold, color),
        Mode::Dictation => icon(ui.painter(), center, icons::MICROPHONE, size, IconStyle::Bold, color),
        Mode::Live => {
            let unit = size / 20.0;
            ui.painter().circle_stroke(center, 7.4 * unit, Stroke::new(1.7 * unit, color));
            let dot = if is_recording { pulse(ui, RECORDING) } else { color };
            ui.painter().circle_filled(center, 3.4 * unit, dot);
        }
    }
}

// The rail

fn rail(app: &mut EchoApp, ui: &mut Ui) {
    let palette = colors(ui);
    let area = ui.max_rect();
    ui.painter().rect_filled(area, 0, palette.rail);
    ui.painter().vline(area.right() - 0.5, area.y_range(), Stroke::new(1.0, palette.border));
    let x = area.center().x;
    let tile = Rect::from_center_size(pos2(x, area.top() + 32.0), Vec2::splat(32.0));
    widgets::logo_tile(ui, tile);

    let mut top = tile.bottom() + 18.0;
    for mode in Mode::ALL {
        let place = Rect::from_min_size(pos2(x - size::RAIL_BUTTON.x / 2.0, top), size::RAIL_BUTTON);
        tour::mark(app, tour::Spot::Mode(mode), place);
        if rail_button(app, ui, place, mode).clicked() {
            app.act(Action::Switch(mode));
        }
        top = place.bottom() + 6.0;
    }

    // From the lower edge upwards: who is at this computer, and above that the icons that used to sit under the list.
    let user = Rect::from_center_size(pos2(x, area.bottom() - 12.0 - 14.0), Vec2::splat(28.0));
    initials(app, ui, user);
    let square =
        |place: f32| Rect::from_center_size(pos2(x, user.top() - 6.0 - 18.0 - 36.0 * place), Vec2::splat(36.0));
    list_toggle(app, ui, square(3.0), 18.0);
    tools(app, ui, [square(2.0), square(1.0), square(0.0)], 18.0);
}

fn rail_button(app: &EchoApp, ui: &Ui, rect: Rect, mode: Mode) -> Response {
    let palette = colors(ui);
    let is_open = app.mode == mode;
    let clock = running(app, mode);
    let response = mode_tab(app, ui, rect, mode, clock.as_deref());
    let state = widgets::feedback(ui, &response);
    let fill = if is_open { palette.highlight } else { palette.highlight.gamma_multiply(0.6 * state.hover) };
    ui.painter().rect_filled(rect, radius::LG, fill);
    let color =
        if is_open { palette.foreground } else { widgets::blend(palette.secondary, palette.foreground, state.hover) };
    let sign = pos2(rect.center().x, rect.top() + 16.5);
    mode_sign(ui, sign, mode, 20.0 * state.icon_scale(), color, clock.is_some());
    // While a call is recorded its time stands where the name was: the place of the mode and its sign say which
    // one it is.
    let label = match &clock {
        Some(clock) => line(ui, clock, mono(size::RAIL_LABEL, Weight::Regular), color, rect.width()),
        None => {
            let weight = if is_open { Weight::Semibold } else { Weight::Medium };
            line(ui, mode.name(app.t()), font(size::RAIL_LABEL, weight), color, rect.width())
        }
    };
    paint(ui.painter(), label, Align2::CENTER_CENTER, pos2(rect.center().x, rect.top() + 36.5));
    response
}

// The bar

fn bar(app: &mut EchoApp, ui: &mut Ui) {
    let t = app.t();
    let palette = colors(ui);
    let area = ui.max_rect();
    ui.painter().rect_filled(area, 0, palette.chrome);
    ui.painter().hline(area.x_range(), area.bottom() - 0.5, Stroke::new(1.0, palette.border));
    let y = area.center().y;
    let square = |center: f32, size: f32| Rect::from_center_size(pos2(center, y), Vec2::splat(size));

    // The list lies under this corner, so the button that hides it stands here.
    let toggle = square(area.left() + 12.0 + 15.0, 30.0);
    list_toggle(app, ui, toggle, 18.0);
    let tile = square(toggle.right() + 6.0 + 14.0, 28.0);
    widgets::logo_tile(ui, tile);
    let name = line(ui, &t.app_name, font(17.0, Weight::Bold), palette.foreground, 120.0);
    let name = paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(tile.right() + 10.0, y));
    widgets::read_aloud(ui, name, "name", &t.app_name);
    let tabs = tabs(app, ui, pos2(name.right() + 14.0, y));

    // From the right edge inwards.
    let user = square(area.right() - 12.0 - 14.0, 28.0);
    initials(app, ui, user);
    let tool = |place: f32| square(user.left() - 6.0 - 15.0 - 30.0 * place, 30.0);
    tools(app, ui, [tool(2.0), tool(1.0), tool(0.0)], 18.0);
    let room = Rect::from_min_max(pos2(tabs.right() + 16.0, y - 15.0), pos2(tool(2.0).left() - 8.0, y + 15.0));
    chooser::in_bar(app, ui, room);
}

/// The modes side by side in one group. Returns the place of the group.
fn tabs(app: &mut EchoApp, ui: &Ui, left_center: Pos2) -> Rect {
    const PADDING: f32 = 12.0;
    const GAP: f32 = 2.0;
    const DOT: f32 = 8.0;
    /// Between the dot, the name and the time.
    const BETWEEN: f32 = 7.0;
    let t = app.t();
    let palette = colors(ui);
    let measured = Mode::ALL.map(|mode| {
        // As wide as the bold name, so that nothing moves when another mode is opened.
        let name = line(ui, mode.name(t), font(13.0, Weight::Semibold), palette.foreground, f32::INFINITY).size().x;
        let clock = running(app, mode);
        let time = clock.as_ref().map(|clock| line(ui, clock, mono(12.0, Weight::Regular), palette.secondary, 80.0));
        let extra = time.as_ref().map_or(0.0, |time| DOT + BETWEEN + BETWEEN + time.size().x);
        (mode, clock, time, name + extra + 2.0 * PADDING)
    });
    let width = measured.iter().map(|(.., width)| width + GAP).sum::<f32>() + GAP;
    let group = Rect::from_min_size(left_center - vec2(0.0, 16.0), vec2(width, 32.0));
    ui.painter().rect_filled(group, radius::LG, palette.canvas);
    let mut left = group.left() + GAP;
    for (mode, clock, time, width) in measured {
        let rect = Rect::from_min_size(pos2(left, group.top() + GAP), vec2(width, 28.0));
        tour::mark(app, tour::Spot::Mode(mode), rect);
        left = rect.right() + GAP;
        let is_open = app.mode == mode;
        let response = mode_tab(app, ui, rect, mode, clock.as_deref());
        let hover = widgets::feedback(ui, &response).hover;
        let fill = if is_open { palette.highlight } else { palette.highlight.gamma_multiply(0.5 * hover) };
        ui.painter().rect_filled(rect, radius::MD, fill);
        let color =
            if is_open { palette.foreground } else { widgets::blend(palette.secondary, palette.foreground, hover) };
        let weight = if is_open { Weight::Semibold } else { Weight::Medium };
        let mut x = rect.left() + PADDING;
        if time.is_some() {
            ui.painter().circle_filled(pos2(x + DOT / 2.0, rect.center().y), DOT / 2.0, pulse(ui, RECORDING));
            x += DOT + BETWEEN;
        }
        let name = line(ui, mode.name(t), font(13.0, weight), color, f32::INFINITY);
        let name = paint(ui.painter(), name, Align2::LEFT_CENTER, pos2(x, rect.center().y));
        if let Some(time) = time {
            paint(ui.painter(), time, Align2::RIGHT_CENTER, pos2(rect.right() - PADDING, name.center().y));
        }
        if response.clicked() {
            app.act(Action::Switch(mode));
        }
    }
    group
}

// What the rail and the bar share

/// Hides the list of recordings and brings it back.
fn list_toggle(app: &mut EchoApp, ui: &Ui, place: Rect, size: f32) {
    let t = app.t();
    let label = if app.sidebar.collapsed { &t.show_sidebar } else { &t.hide_sidebar };
    if icon_button(ui, place, icons::SIDEBAR_SIMPLE, size, label).clicked() {
        app.sidebar.collapsed = !app.sidebar.collapsed;
    }
}

/// The folder of the library, the theme and the settings, in this order.
fn tools(app: &mut EchoApp, ui: &Ui, places: [Rect; 3], size: f32) {
    let t = app.t();
    let dark = ui.visuals().dark_mode;
    let (sun, theme) = if dark { (icons::SUN, &t.light_mode) } else { (icons::MOON, &t.dark_mode) };
    if icon_button(ui, places[0], icons::FOLDER_OPEN, size, &t.open_library).clicked() {
        app.act(Action::Reveal(app.library.root().to_owned()));
    }
    if icon_button(ui, places[1], sun, size, theme).clicked() {
        app.act(Action::SetDark(!dark));
    }
    if icon_button(ui, places[2], icons::GEAR_SIX, size, &t.settings).clicked() {
        app.act(Action::OpenSettings(Some(Section::General)));
    }
}

/// Two letters for whoever is at this computer. The whole name has no room here: it is read aloud, and shown to a
/// pointer that rests on the tile.
fn initials(app: &EchoApp, ui: &Ui, tile: Rect) {
    let palette = colors(ui);
    let user = if app.user.is_empty() { app.t().user.as_str() } else { app.user.as_str() };
    ui.painter().rect_filled(tile, radius::MD, palette.surface_raised);
    let letters: String = user.chars().take(2).flat_map(char::to_uppercase).collect();
    let letters = line(ui, &letters, font(11.0, Weight::Semibold), palette.secondary, tile.width());
    paint(ui.painter(), letters, Align2::CENTER_CENTER, tile.center());
    widgets::read_aloud(ui, tile, "user", user).on_hover_text(user);
}

// The strip of a running call

/// A call goes on and another mode is open: how long it has been going, where it will be kept, and the three
/// things that cannot wait for a change of mode. They do what the same buttons on the screen of the call do.
fn strip(app: &mut EchoApp, ui: &mut Ui) {
    let Some(elapsed) = app.live.as_ref().map(|live| live.elapsed) else { return };
    let t = app.t();
    let palette = colors(ui);
    let area = ui.max_rect();
    ui.painter().rect_filled(area, 0, palette.strip);
    ui.painter().hline(area.x_range(), area.bottom() - 0.5, Stroke::new(1.0, palette.border));
    let y = area.center().y;

    // Hints come only from a call that writes its text down and has a model to ask.
    let hints = app.hinting() == Hinting::Ready;
    let buttons = widgets::inside(ui, area.shrink2(vec2(16.0, 0.0)), "buttons", |ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if Button::new(&t.stop, ButtonKind::Destructive).small().show(ui).clicked() {
                app.act(Action::StopRecording);
            }
            let (small, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
            let edge = Stroke::new(1.0, palette.border);
            ui.painter().rect(small, radius::MD, palette.surface_raised, edge, egui::StrokeKind::Inside);
            if icon_button(ui, small, icons::PICTURE_IN_PICTURE, 15.0, &t.on_top).clicked() {
                app.act(Action::SetBar(true));
            }
            if hints && Button::new(&t.hint_now, ButtonKind::Raised).small().icon(icons::SPARKLE).show(ui).clicked() {
                // The answer is written on the screen of the call, so that is where the user is taken.
                app.act(Action::Help(Kind::Now));
                app.act(Action::Switch(Mode::Live));
            }
            ui.min_rect().left()
        })
        .inner
    });

    let words = match app.call_place() {
        Some(place) => format!("{} · {}", t.call_running, place.name),
        None => t.call_running.clone(),
    };
    let clock = clock(elapsed);
    let time = line(ui, &clock, mono(15.0, Weight::Semibold), palette.foreground, 120.0);
    let dot = pos2(area.left() + 20.0, y);
    let time_left = dot.x + 14.0;
    // Always as wide as a time of minutes and seconds, so that the words do not move with every second.
    let words_left = time_left + time.size().x.max(46.0) + 10.0;
    let text = line(ui, &words, font(13.0, Weight::Regular), palette.secondary, buttons - 16.0 - words_left);
    let link = Rect::from_min_max(pos2(area.left() + 8.0, y - 14.0), pos2(words_left + text.size().x + 8.0, y + 14.0));
    let response = clickable(ui, link, "the call", &words);
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_description(clock));
    let hover = widgets::feedback(ui, &response).hover;
    ui.painter().rect_filled(link, radius::MD, palette.highlight.gamma_multiply(0.6 * hover));
    ui.painter().circle_filled(dot, 4.0, pulse(ui, RECORDING));
    paint(ui.painter(), time, Align2::LEFT_CENTER, pos2(time_left, y));
    paint(ui.painter(), text, Align2::LEFT_CENTER, pos2(words_left, y));
    if response.clicked() {
        app.act(Action::Switch(Mode::Live));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Language;

    /// The rail is as wide as the mockup has it. A word that does not fit under its sign has to be a shorter word
    /// of that language: German and French say "Archiv" and "Archives" where "Aufnahmen" and "Enregistrements"
    /// would stick out.
    #[test]
    fn the_name_of_every_mode_fits_under_its_sign_in_every_language() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        // One frame, so that the fonts are loaded. Its pictures are of no use to anybody here.
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
        let width = |text: &str, font: egui::FontId| {
            let text = text.to_owned();
            ctx.fonts_mut(|fonts| fonts.layout_no_wrap(text, font, egui::Color32::WHITE).size().x)
        };
        // Two points of air on each side of the fill that marks the open mode.
        let room = size::RAIL_BUTTON.x - 4.0;
        for (language, code, _) in Language::ALL {
            let t = language.strings();
            for mode in Mode::ALL {
                // The open mode is written bolder, and that is the widest it gets.
                let name = width(mode.name(t), font(size::RAIL_LABEL, Weight::Semibold));
                assert!(name <= room, "{code}: {:?} is {name} wide and has {room}", mode.name(t));
            }
        }
        // The time of a call takes the place of the name, also when the call is in its second hour.
        let time = width("10:00:00", mono(size::RAIL_LABEL, Weight::Regular));
        assert!(time <= room, "the time of a long call is {time} wide and has {room}");
        // The words that were too long, so that nobody brings them back without looking.
        for too_long in ["Aufnahmen", "Enregistrements", "Recordings"] {
            assert!(width(too_long, font(size::RAIL_LABEL, Weight::Semibold)) > room, "{too_long} would fit after all");
        }
    }
}
