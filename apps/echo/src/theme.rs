//! Echo's design tokens: colors, type and icons. A color or a size used in more than one place belongs here.

use std::sync::{Arc, LazyLock};

use egui::epaint::text::VariationCoords;
use egui::{Color32, FontData, FontDefinitions, FontFamily, FontId, FontTweak, Theme, Ui};

pub struct Palette {
    pub background: Color32,
    /// Rows and buttons under the pointer.
    pub surface: Color32,
    pub foreground: Color32,
    pub secondary: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    /// Selected rows in the list, and the mode that is open.
    pub highlight: Color32,
    /// The line being played.
    pub row_active: Color32,
    pub card_divider: Color32,
    /// Fields and buttons that lie on the list, and menus.
    pub surface_raised: Color32,
    pub card: Color32,
    /// The list of recordings, and the bar with the modes.
    pub chrome: Color32,
    /// The rail with the modes: one step further back than the list next to it.
    pub rail: Color32,
    /// The strip of a running call, between the chrome and the canvas.
    pub strip: Color32,
    /// The content area.
    pub canvas: Color32,
    pub destructive: Color32,
    /// Red text. Lighter than the button on a dark background, or it could not be read.
    pub destructive_text: Color32,
    pub success: Color32,
    /// Words that a search has found, behind the usual text.
    pub found: Color32,
    /// The found word at which the search stands, and the letters on it.
    pub found_current: Color32,
    pub on_found_current: Color32,
    /// Lines with found words, as marks on the timeline. They lie on the canvas, where the yellow of the text would be
    /// too pale in the light theme.
    pub found_mark: Color32,
    pub found_mark_current: Color32,
    /// The parts of a bar that says who is heard in recordings: me, the others, and recordings without two sides.
    /// From the loudest to the quietest, and the quietest can still be told from the canvas that it lies on. A tile
    /// is a little lighter than the canvas, and only the first two lie on one.
    pub part_me: Color32,
    pub part_others: Color32,
    pub part_unsplit: Color32,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

static DARK: Palette = Palette {
    background: rgb(0x111111),
    surface: rgb(0x262626),
    foreground: rgb(0xf0f0f0),
    secondary: rgb(0x999999),
    border: rgb(0x2e2e2e),
    border_strong: rgb(0x3a3a3a),
    highlight: rgb(0x333333),
    row_active: rgb(0x333333),
    card_divider: rgb(0x3a3a3a),
    surface_raised: rgb(0x2a2a2a),
    card: rgb(0x2a2a2a),
    chrome: rgb(0x111111),
    rail: rgb(0x0b0b0b),
    strip: rgb(0x171717),
    canvas: rgb(0x1f1f1f),
    destructive: rgb(0xcc0000),
    destructive_text: rgb(0xf87171),
    success: rgb(0x22c55e),
    found: rgb(0x5c4a00),
    found_current: rgb(0xf5d90a),
    on_found_current: rgb(0x111111),
    found_mark: rgb(0x8f7c00),
    found_mark_current: rgb(0xf5d90a),
    part_me: rgb(0xf0f0f0),
    part_others: rgb(0xa8a8a8),
    part_unsplit: rgb(0x6b6b6b),
};

static LIGHT: Palette = Palette {
    background: rgb(0xffffff),
    surface: rgb(0xf2f2f2),
    foreground: rgb(0x0a0a0a),
    secondary: rgb(0x3d3d3d),
    border: rgb(0xe5e5e5),
    border_strong: rgb(0xd0d0d0),
    highlight: rgb(0xe8e8e8),
    row_active: rgb(0xf2f2f2),
    card_divider: rgb(0xe5e5e5),
    surface_raised: rgb(0xffffff),
    card: rgb(0xf8f8f8),
    chrome: rgb(0xf2f2f2),
    rail: rgb(0xf7f7f7),
    strip: rgb(0xf7f7f7),
    canvas: rgb(0xffffff),
    destructive: rgb(0xcc0000),
    destructive_text: rgb(0xcc0000),
    success: rgb(0x16864a),
    found: rgb(0xfff1a6),
    found_current: rgb(0xf5d90a),
    on_found_current: rgb(0x111111),
    found_mark: rgb(0xa38500),
    found_mark_current: rgb(0x6b5600),
    part_me: rgb(0x0a0a0a),
    part_others: rgb(0x525252),
    part_unsplit: rgb(0x949494),
};

impl Palette {
    /// The line under words that lead somewhere. It lies on the ground of a list, where a border could hardly be
    /// seen, and is quieter than the words above it.
    pub fn link_line(&self) -> Color32 {
        self.border_strong.lerp_to_gamma(self.secondary, 0.5)
    }
}

pub fn colors(ui: &Ui) -> &'static Palette {
    if ui.visuals().dark_mode { &DARK } else { &LIGHT }
}

/// Corner radii.
pub mod radius {
    pub const SM: u8 = 4;
    pub const MD: u8 = 6;
    pub const LG: u8 = 8;
    pub const XL: u8 = 10;
    pub const WINDOW: u8 = 12;
}

/// The sign of recording. Brighter than the destructive color, so that a small dot is visible on black.
pub const RECORDING: Color32 = rgb(0xef4444);
/// The tile behind the logo is black in both themes. Its edge sets it off from a ground that is nearly as dark.
pub const LOGO_TILE: Color32 = rgb(0x0a0a0a);
pub const LOGO_TILE_EDGE: Color32 = rgb(0x2e2e2e);
/// The veil that the tour lays over the window, around the one thing it speaks about. It darkens whatever lies
/// under it, so it is the same in both themes, and so is the line around its opening, which has to be seen on it.
/// Half of the light is left: the screen behind it can still be read, in the dark theme as well.
pub const VEIL: Color32 = Color32::from_black_alpha(128);
pub const VEIL_EDGE: Color32 = Color32::from_rgba_premultiplied(120, 120, 120, 120);

/// The frame around the screens: where the modes are chosen, the list of recordings, and what a call adds.
pub mod frame {
    /// The rail with the modes, at the left edge.
    pub const RAIL: f32 = 68.0;
    /// A mode in the rail: an icon above a small word, with air between it and the edges of the rail.
    pub const RAIL_BUTTON: egui::Vec2 = egui::vec2(56.0, 50.0);
    const _: () = assert!(RAIL_BUTTON.x + 8.0 <= RAIL);
    /// The words in the rail. A word that is wider than its button is shortened in its language, not set smaller.
    pub const RAIL_LABEL: f32 = 10.5;
    /// The bar with the modes, across the top.
    pub const BAR: f32 = 48.0;
    /// The strip of a running call, above the screen.
    pub const STRIP: f32 = 44.0;
    /// The list of recordings, as narrow and as wide as it gets. At its narrowest the second line of a recording
    /// still has room for its length, its date and the sign of the memory.
    pub const LIST: std::ops::RangeInclusive<f32> = 244.0..=300.0;
    /// The opened list of projects.
    pub const CHOOSER: f32 = 336.0;
}

/// Hover and press feedback, in seconds.
pub const FAST: f32 = 0.15;

// Type

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    Regular,
    Medium,
    Semibold,
    Bold,
}

static FAMILIES: LazyLock<[FontFamily; 4]> =
    LazyLock::new(|| ["regular", "medium", "semibold", "bold"].map(|name| FontFamily::Name(name.into())));
static MONO: LazyLock<[FontFamily; 2]> =
    LazyLock::new(|| ["mono", "mono-semibold"].map(|name| FontFamily::Name(name.into())));
static ICONS: LazyLock<[FontFamily; 3]> =
    LazyLock::new(|| ["icon-bold", "icon-fill", "icon-light"].map(|name| FontFamily::Name(name.into())));

pub fn font(size: f32, weight: Weight) -> FontId {
    FontId::new(size, FAMILIES[weight as usize].clone())
}

/// Digits of one width: times, durations and counters.
pub fn mono(size: f32, weight: Weight) -> FontId {
    let index = usize::from(matches!(weight, Weight::Semibold | Weight::Bold));
    FontId::new(size, MONO[index].clone())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum IconStyle {
    Bold,
    Fill,
    Light,
}

pub fn icon_font(size: f32, style: IconStyle) -> FontId {
    FontId::new(size, ICONS[style as usize].clone())
}

/// Names from Phosphor, the icon set of the current app.
pub mod icons {
    pub use egui_phosphor::bold::*;
}

fn fonts() -> FontDefinitions {
    static INTER: &[u8] = include_bytes!("../../../assets/fonts/Inter-Variable.ttf");
    static JETBRAINS_MONO: &[u8] = include_bytes!("../../../assets/fonts/JetBrainsMono-Variable.ttf");
    let weighted = |bytes: &'static [u8], weight: f32| {
        let coords = VariationCoords::new([("wght", weight)]);
        FontData::from_static(bytes).tweak(FontTweak { coords, ..FontTweak::default() })
    };
    // Starts from egui's own set for the symbols that Inter lacks.
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut add = |name: &str, data: FontData, fallback: &[String]| {
        fonts.font_data.insert(name.into(), Arc::new(data));
        let chain = std::iter::once(name.to_owned()).chain(fallback.iter().cloned()).collect::<Vec<_>>();
        fonts.families.insert(FontFamily::Name(name.into()), chain);
    };
    for (name, weight) in [("regular", 400.0), ("medium", 500.0), ("semibold", 600.0), ("bold", 700.0)] {
        add(name, weighted(INTER, weight), &fallback);
    }
    for (name, weight) in [("mono", 400.0), ("mono-semibold", 600.0)] {
        add(name, weighted(JETBRAINS_MONO, weight), &fallback);
    }
    for (name, bytes) in [
        ("icon-bold", egui_phosphor::bytes::bold::FONT),
        ("icon-fill", egui_phosphor::bytes::fill::FONT),
        ("icon-light", egui_phosphor::bytes::light::FONT),
    ] {
        add(name, FontData::from_static(bytes), &[]);
    }
    // Text fields and tooltips use the default families.
    fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "regular".into());
    fonts.families.entry(FontFamily::Monospace).or_default().insert(0, "mono".into());
    fonts
}

/// Sets up fonts and the look of egui's own widgets.
pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    for (theme, palette) in [(Theme::Dark, &DARK), (Theme::Light, &LIGHT)] {
        ctx.style_mut_of(theme, |style| {
            let visuals = &mut style.visuals;
            visuals.override_text_color = Some(palette.foreground);
            visuals.panel_fill = palette.canvas;
            visuals.window_fill = palette.surface_raised;
            visuals.window_stroke = egui::Stroke::new(1.0, palette.border);
            visuals.window_corner_radius = radius::LG.into();
            visuals.menu_corner_radius = radius::LG.into();
            visuals.popup_shadow =
                egui::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(48) };
            visuals.selection.bg_fill = palette.border_strong;
            visuals.selection.stroke = egui::Stroke::new(1.0, palette.foreground);
            visuals.text_cursor.stroke = egui::Stroke::new(1.5, palette.foreground);
            visuals.weak_text_color = Some(palette.secondary);
            style.interaction.tooltip_delay = 0.6;
            style.interaction.selectable_labels = false;
            style.spacing.item_spacing = egui::Vec2::ZERO;
            style.spacing.scroll.floating = true;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How far two colors are apart for the eye, from 1 to 21, as the rules for readable text count it.
    fn contrast(one: Color32, other: Color32) -> f32 {
        let light = |color: Color32| {
            let part = |value: u8| {
                let value = f32::from(value) / 255.0;
                if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * part(color.r()) + 0.7152 * part(color.g()) + 0.0722 * part(color.b())
        };
        let (one, other) = (light(one), light(other));
        (one.max(other) + 0.05) / (one.min(other) + 0.05)
    }

    #[test]
    fn found_words_can_be_read_and_their_marks_can_be_seen_in_both_themes() {
        for (name, palette) in [("dark", &DARK), ("light", &LIGHT)] {
            let text = contrast(palette.foreground, palette.found);
            assert!(text >= 4.5, "{name}: the usual text on a found word has {text:.1}");
            let current = contrast(palette.on_found_current, palette.found_current);
            assert!(current >= 4.5, "{name}: the text on the current word has {current:.1}");
            // A mark is a sign, not text, and a sign needs less.
            for mark in [palette.found_mark, palette.found_mark_current] {
                let seen = contrast(mark, palette.canvas);
                assert!(seen >= 3.0, "{name}: a mark on the timeline has {seen:.1}");
            }
            let (quiet, strong) = (palette.found_mark, palette.found_mark_current);
            assert!(contrast(strong, palette.canvas) > contrast(quiet, palette.canvas), "{name}: the current one");
        }
    }

    /// Next to the hints of a call stand quiet words, and those that lead somewhere have a line under them. Both
    /// lie on the ground of a list, which is grey in the light theme.
    #[test]
    fn quiet_words_and_the_line_under_a_link_can_be_seen_on_the_ground_of_a_list_in_both_themes() {
        for (name, palette) in [("dark", &DARK), ("light", &LIGHT)] {
            let words = contrast(palette.secondary, palette.chrome);
            assert!(words >= 4.5, "{name}: quiet words have {words:.1}");
            // A line is a sign, not text, and a sign needs less.
            let line = contrast(palette.link_line(), palette.chrome);
            assert!(line >= 3.0, "{name}: the line under a link has {line:.1}");
            assert!(line < words, "{name}: the line is quieter than the words above it");
            // A border would be lost there, which is why the line is not drawn in its color.
            let border = contrast(palette.border_strong, palette.chrome);
            assert!(border < 3.0, "{name}: a border has {border:.1}");
        }
    }

    /// The bars of the overview say who is heard by three tones of one color. Their order never changes, a legend
    /// names them and every bar says its numbers in words, so the tone is never the only thing that tells.
    #[test]
    fn the_parts_of_a_bar_can_be_seen_on_their_ground_and_told_from_each_other_in_both_themes() {
        for (name, palette) in [("dark", &DARK), ("light", &LIGHT)] {
            let parts = [palette.part_me, palette.part_others, palette.part_unsplit];
            // A bar is a sign, not text, and a sign needs less.
            for (part, ground) in [(parts[0], palette.card), (parts[1], palette.card)]
                .into_iter()
                .chain(parts.map(|part| (part, palette.canvas)))
            {
                let seen = contrast(part, ground);
                assert!(seen >= 3.0, "{name}: {part:?} on {ground:?} has {seen:.1}");
            }
            // From the loudest to the quietest, and each a clear step away from the next one.
            for pair in parts.windows(2) {
                let (louder, quieter) = (contrast(pair[0], palette.canvas), contrast(pair[1], palette.canvas));
                assert!(louder > quieter, "{name}: {:?} is louder than {:?}", pair[1], pair[0]);
                let apart = contrast(pair[0], pair[1]);
                assert!(apart >= 2.0, "{name}: {:?} and {:?} are {apart:.1} apart", pair[0], pair[1]);
            }
        }
    }
}
