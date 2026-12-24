//! The control bar of a call as a window: how big it is, where it stands, and what a system does when it is asked
//! to keep it out of a shared screen. `call_screen::bar` draws it, and `EchoApp` tells the window.

use egui::{Pos2, Rect, Vec2, pos2, vec2};

use crate::app::Before;

/// The bar is this wide, closed and open.
pub const WIDTH: f32 = 324.0;
/// The head with the time and the buttons. A closed bar is nothing else.
pub const HEAD: f32 = 48.0;
/// An open bar is as high as what it shows, up to this. Beyond it the hints are scrolled.
pub const MAX_HEIGHT: f32 = 520.0;

/// In what a system counts the places on its screens. A place that is kept, on disk or for as long as the window
/// is the bar, is kept in these: a point of egui is not the same thing on two displays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Units {
    /// Points, on every display: macOS.
    Points,
    /// Pixels. How many of them a point has is up to the display that the window is on: Windows.
    Pixels,
}

impl Units {
    pub fn of_this_system() -> Self {
        if cfg!(windows) { Self::Pixels } else { Self::Points }
    }

    /// How many of them one point of egui is right now, for the window that `ctx` draws. The zoom of egui lies
    /// between its points and those of the system.
    pub fn per_point(self, ctx: &egui::Context) -> f32 {
        let pixels = ctx.input(|input| input.viewport().native_pixels_per_point).unwrap_or(1.0);
        match self {
            Self::Points => ctx.zoom_factor(),
            Self::Pixels => ctx.zoom_factor() * pixels,
        }
    }
}

/// The window while it is the bar. Its places and distances are in the [`Units`] of the system.
pub struct Bar {
    /// The window as it was before, to give it back.
    pub before: Before,
    /// How high the window was last asked to be.
    pub height: f32,
    /// A hint has come by itself while the bar was closed, and nobody has opened the bar since.
    pub has_news: bool,
    /// How many hints could be seen at the last look.
    pub(crate) hints: usize,
    /// The bar has opened by itself for a side of the call that is lost. It does so once.
    pub(crate) has_warned: bool,
    /// How far Echo has moved the bar up, so that its body stays above the lower edge of the screen.
    pub(crate) lift: f32,
    /// Where its upper left corner was at the last look.
    pub(crate) corner: Option<Pos2>,
    /// A place that is surely on a display: the corner of the big window.
    pub(crate) safe: Option<Pos2>,
    /// When the window became the bar, in seconds of the interface clock.
    pub(crate) since: f64,
    /// When Echo last told the window where to stand.
    pub(crate) moved: f64,
    /// The bar stands where it was left the last time, and that place still has to show that it is on a display.
    pub(crate) is_proving: bool,
}

impl Bar {
    /// Where the head of the bar belongs: where the user has left it. The bar itself may stand higher.
    pub fn home(&self) -> Option<Pos2> {
        self.corner.map(|corner| corner + vec2(0.0, self.lift))
    }
}

/// Where a bar of this `size` stands when its head belongs at `home`. `None` if it is on no display, as far as
/// that can be told. Everything here is in points of egui, for the display that the bar is on.
///
/// Everything that Echo decides about the place of the bar is decided here, because it is decided with very little.
/// `display` is all egui tells: the size of the display that the window is on. Places are counted from the upper
/// left corner of the main display, so only there are the edges known.
///
/// - A Mac names no display for a window that is on none, for example after a second display was unplugged.
///   Windows always names the nearest one, so there such a place cannot be told from a good one.
/// - A head that lies inside `0..display` is on the main display. If the body would reach below its lower edge,
///   the bar stands as much higher as it has to. On any other display it stays where it is.
pub fn place(home: Pos2, size: Vec2, display: Option<Vec2>) -> Option<Pos2> {
    let display = display?;
    let head = Rect::from_min_size(home, vec2(size.x, HEAD));
    let is_on_main = Rect::from_min_size(Pos2::ZERO, display).contains_rect(head);
    let top = if is_on_main { home.y.min(display.y - size.y).max(0.0) } else { home.y };
    Some(pos2(home.x, top))
}

/// What a system does when it is asked to keep a window out of a shared screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hiding {
    /// It keeps the window out of everything that is shown or recorded: Windows from 10 2004 on, macOS up to 14.
    Kept,
    /// From macOS 15 on a share of the whole screen shows the window anyway, in every program that captures the
    /// way Apple now requires. Only a shared window or tab does not contain it.
    NotFromWholeScreen,
}

impl Hiding {
    /// What this computer does. Reads one small file of the system, so it is asked once, before there is a window.
    pub fn find() -> Self {
        if !cfg!(target_os = "macos") {
            // Linux is not looked at: Echo records no calls there.
            return Self::Kept;
        }
        let about = std::fs::read_to_string("/System/Library/CoreServices/SystemVersion.plist").ok();
        Self::of_mac(about.as_deref().and_then(product_version))
    }

    /// A version that cannot be read is one that cannot be relied on. So is "10.16", which is what a newer macOS
    /// calls itself towards programs it takes for old.
    fn of_mac(version: Option<&str>) -> Self {
        let mut numbers = version.unwrap_or_default().split('.').map(|number| number.parse::<u32>().ok());
        match (numbers.next().flatten(), numbers.next().flatten()) {
            (Some(10), Some(minor)) if minor < 16 => Self::Kept,
            (Some(major), _) if (11..15).contains(&major) => Self::Kept,
            _ => Self::NotFromWholeScreen,
        }
    }
}

/// The version of macOS in the file that describes the system: the text after the key `ProductVersion`.
fn product_version(about: &str) -> Option<&str> {
    let (_, after) = about.split_once("<key>ProductVersion</key>")?;
    let (_, value) = after.split_once("<string>")?;
    Some(value.split_once("</string>")?.0.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISPLAY: Option<Vec2> = Some(vec2(1440.0, 900.0));

    #[test]
    fn a_bar_near_the_lower_edge_of_the_main_display_stands_as_much_higher_as_its_body_needs() {
        let bar = |height: f32| vec2(WIDTH, height);
        // With room below it, the bar is where it was left.
        assert_eq!(place(pos2(1000.0, 100.0), bar(400.0), DISPLAY), Some(pos2(1000.0, 100.0)));
        assert_eq!(place(pos2(1000.0, 500.0), bar(400.0), DISPLAY), Some(pos2(1000.0, 500.0)), "just enough");
        // Its body would reach below the edge: up, by what is missing.
        assert_eq!(place(pos2(1000.0, 840.0), bar(400.0), DISPLAY), Some(pos2(1000.0, 500.0)));
        assert_eq!(place(pos2(1000.0, 852.0), bar(HEAD), DISPLAY), Some(pos2(1000.0, 852.0)), "closed, it fits");
        // A display that is lower than the bar is high: the head is what has to be seen.
        assert_eq!(place(pos2(0.0, 300.0), bar(520.0), Some(vec2(800.0, 480.0))), Some(pos2(0.0, 0.0)));
    }

    /// Places are counted from the corner of the main display. Where another display begins and ends is not known,
    /// so a bar there is left alone rather than moved by a guess.
    #[test]
    fn a_bar_on_another_display_stays_where_it_is() {
        let bar = vec2(WIDTH, 400.0);
        for elsewhere in [pos2(1500.0, 840.0), pos2(-400.0, 840.0), pos2(1000.0, -600.0), pos2(1200.0, 840.0)] {
            assert_eq!(place(elsewhere, bar, DISPLAY), Some(elsewhere), "{elsewhere:?}");
        }
        // A head that hangs over the lower edge is not wholly on the main display either.
        assert_eq!(place(pos2(1000.0, 880.0), bar, DISPLAY), Some(pos2(1000.0, 880.0)));
    }

    #[test]
    fn a_bar_for_which_no_display_is_named_is_on_none() {
        assert_eq!(place(pos2(3000.0, 200.0), vec2(WIDTH, HEAD), None), None);
        assert_eq!(place(pos2(100.0, 100.0), vec2(WIDTH, 400.0), None), None);
    }

    #[test]
    fn only_a_mac_before_15_is_relied_on_to_keep_a_window_out_of_a_shared_screen() {
        for kept in ["14.7.1", "14.0", "13.6", "12", "11.0.1", "10.15.7", "10.13"] {
            assert_eq!(Hiding::of_mac(Some(kept)), Hiding::Kept, "{kept}");
        }
        for shown in ["15.0", "15.3.1", "26.0", "27.2.1", "100.1"] {
            assert_eq!(Hiding::of_mac(Some(shown)), Hiding::NotFromWholeScreen, "{shown}");
        }
        // What cannot be read, and the name a newer system gives itself towards an old program.
        for unknown in [None, Some(""), Some("10.16"), Some("10"), Some("Sequoia"), Some("x.1"), Some("9.2.2")] {
            assert_eq!(Hiding::of_mac(unknown), Hiding::NotFromWholeScreen, "{unknown:?}");
        }
    }

    #[test]
    fn the_version_of_macos_is_read_from_the_file_that_describes_the_system() {
        let about = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
	<key>BuildID</key>
	<string>4A7C1D3E-0000-11F1-8000-000000000000</string>
	<key>ProductBuildVersion</key>
	<string>24D60</string>
	<key>ProductName</key>
	<string>macOS</string>
	<key>ProductUserVisibleVersion</key>
	<string>15.3</string>
	<key>ProductVersion</key>
	<string>15.3</string>
	<key>iOSSupportVersion</key>
	<string>18.3</string>
</dict>
</plist>"#;
        assert_eq!(product_version(about), Some("15.3"));
        assert_eq!(Hiding::of_mac(product_version(about)), Hiding::NotFromWholeScreen);
        assert_eq!(product_version(&about.replace("15.3", "14.7.2")), Some("14.7.2"));
        for damaged in ["", "<plist/>", "<key>ProductVersion</key>", "<key>ProductVersion</key><string>15.3"] {
            assert_eq!(product_version(damaged), None, "{damaged}");
        }
    }
}
