//! The control bar of a call as a window: how big it is, where it stands, and what a system does when it is asked
//! to keep it out of a shared screen. `call_screen::bar` draws it, and `EchoApp` tells the window.

use echo_keys::screen::Display;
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
    /// How far Echo has moved the bar up, so that its body ends above the Dock or the taskbar of its display.
    pub(crate) lift: f32,
    /// Where its upper left corner was at the last look.
    pub(crate) corner: Option<Pos2>,
    /// When the window became the bar, in seconds of the interface clock.
    pub(crate) since: f64,
    /// When Echo last told the window where to stand.
    pub(crate) moved: f64,
    /// The user has the bar by its handle, and the system moves the window along with the pointer.
    pub(crate) is_held: bool,
    /// The bar is not on the screen at all: the user has put it away with the key, as before a screen is shared.
    pub is_put_away: bool,
}

impl Bar {
    /// Where the head of the bar belongs: where the user has left it. The bar itself may stand higher.
    pub fn home(&self) -> Option<Pos2> {
        self.corner.map(|corner| corner + vec2(0.0, self.lift))
    }
}

/// The display that a window is on whose upper left corner is at `corner` and which is `width` points of egui
/// wide: the room that its Dock, menu bar or taskbar leave free, and what a point of egui is there, both in the
/// numbers that the system counts its screens in. `None` if no display shows any of the upper edge of the window,
/// as high as the head of the bar: the display it was left on has been unplugged, or the place is from another desk.
///
/// It is the display that shows most of that edge. Where the system counts in pixels, how large a window is
/// depends on the display, so each display is asked with its own scale.
fn display_of(corner: Pos2, width: f32, zoom: f32, units: Units, displays: &[Display]) -> Option<(Rect, f32)> {
    let rect = |rect: echo_keys::screen::Rect| {
        Rect::from_min_size(pos2(rect.x as f32, rect.y as f32), vec2(rect.width as f32, rect.height as f32))
    };
    let shown = displays.iter().filter_map(|display| {
        let point = match units {
            Units::Points => zoom,
            Units::Pixels => zoom * display.scale as f32,
        };
        let seen = Rect::from_min_size(corner, vec2(width, HEAD) * point).intersect(rect(display.frame));
        // Two rectangles that do not meet have a common part of a negative size.
        seen.is_positive().then(|| (seen.area() / (point * point), rect(display.work), point))
    });
    let (_, free, point) = shown.max_by(|(one, ..), (other, ..)| one.total_cmp(other))?;
    Some((free, point))
}

/// Where a window of this `size` in points of egui belongs that was left at `left`: there, or as near to it as
/// the whole window can be seen, in the room that its display leaves free. `None` if it is on no display at all.
///
/// For a closed bar, whose size is its head: a display may have become smaller since, or a Dock may have come,
/// and a bar whose buttons hang over the edge cannot stop a call.
///
/// `left` and the answer are counted the way the system counts its screens, and `zoom` is the zoom of egui.
pub fn in_sight(left: Pos2, size: Vec2, zoom: f32, units: Units, displays: &[Display]) -> Option<Pos2> {
    let (free, point) = display_of(left, size.x, zoom, units, displays)?;
    let size = size * point;
    // In a room that is smaller than the window, the upper left corner is what stays in sight.
    let (right, bottom) = (free.right() - size.x, free.bottom() - size.y);
    Some(pos2(left.x.min(right).max(free.left()), left.y.min(bottom).max(free.top())))
}

/// Where a bar that is `height` points of egui high stands when its head belongs at `home`: as much higher as its
/// body needs to end above the Dock or the taskbar of its display, and never with its head above the room that
/// is free there. Sideways it stays where the user has put it. `None` if it is on no display.
///
/// `home` and the answer are counted the way the system counts its screens, and `zoom` is the zoom of egui.
pub fn place(home: Pos2, height: f32, zoom: f32, units: Units, displays: &[Display]) -> Option<Pos2> {
    let (free, point) = display_of(home, WIDTH, zoom, units, displays)?;
    Some(pos2(home.x, home.y.min(free.bottom() - height * point).max(free.top())))
}

/// The same from what egui alone tells, for a system that cannot be asked about its displays: `display` is the
/// size of the display that the window is on, and nothing is known about the others or about a Dock. Everything
/// here is in points of egui.
///
/// Places are counted from the upper left corner of the main display, so only there are the edges known. A head
/// that lies inside `0..display` is on the main display, and there the bar stands as much higher as its body needs.
/// Anywhere else it stays where it is.
pub fn place_by_egui(home: Pos2, size: Vec2, display: Option<Vec2>) -> Pos2 {
    let Some(display) = display else { return home };
    let head = Rect::from_min_size(home, vec2(size.x, HEAD));
    let is_on_main = Rect::from_min_size(Pos2::ZERO, display).contains_rect(head);
    pos2(home.x, if is_on_main { home.y.min(display.y - size.y).max(0.0) } else { home.y })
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

    const CLOSED: Vec2 = vec2(WIDTH, HEAD);

    fn rect(x: f64, y: f64, width: f64, height: f64) -> echo_keys::screen::Rect {
        echo_keys::screen::Rect { x, y, width, height }
    }

    /// A laptop of 1440 by 900 points with a menu bar of 25 and a Dock of 70, and a display of 1920 by 1080 to its
    /// right, 100 points higher, with a taskbar of 40. Counted in points.
    fn desk() -> Vec<Display> {
        vec![
            Display { frame: rect(0.0, 0.0, 1440.0, 900.0), work: rect(0.0, 25.0, 1440.0, 805.0), scale: 2.0 },
            Display {
                frame: rect(1440.0, -100.0, 1920.0, 1080.0),
                work: rect(1440.0, -100.0, 1920.0, 1040.0),
                scale: 1.0,
            },
        ]
    }

    fn placed(home: Pos2, height: f32) -> Option<Pos2> {
        place(home, height, 1.0, Units::Points, &desk())
    }

    #[test]
    fn an_open_bar_stays_above_the_dock_of_whatever_display_it_is_on() {
        // With room below it, the bar is where it was left.
        assert_eq!(placed(pos2(1000.0, 100.0), 400.0), Some(pos2(1000.0, 100.0)));
        assert_eq!(placed(pos2(1000.0, 430.0), 400.0), Some(pos2(1000.0, 430.0)), "just enough above the Dock");
        // Its body would reach into the Dock, which begins at 830: up, by what is missing.
        assert_eq!(placed(pos2(1000.0, 700.0), 400.0), Some(pos2(1000.0, 430.0)));
        assert_eq!(placed(pos2(1000.0, 780.0), HEAD), Some(pos2(1000.0, 780.0)), "closed, it fits");
        // The same on the second display, whose room ends at 940.
        assert_eq!(placed(pos2(2000.0, 800.0), 400.0), Some(pos2(2000.0, 540.0)));
        assert_eq!(placed(pos2(2000.0, 300.0), 400.0), Some(pos2(2000.0, 300.0)));
        // Under the menu bar nothing can be seen or taken hold of: the head begins below it.
        assert_eq!(placed(pos2(600.0, 5.0), HEAD), Some(pos2(600.0, 25.0)));
        // And a room that is lower than the bar is high shows the head.
        assert_eq!(placed(pos2(600.0, 300.0), 900.0), Some(pos2(600.0, 25.0)));
        // Sideways the bar stays where the user has put it, also when a part of it hangs over the edge.
        assert_eq!(placed(pos2(-100.0, 700.0), 400.0), Some(pos2(-100.0, 430.0)));
        assert_eq!(placed(pos2(1200.0, 700.0), 400.0), Some(pos2(1200.0, 430.0)), "most of it is on the laptop");
        assert_eq!(placed(pos2(1320.0, 700.0), 400.0), Some(pos2(1320.0, 540.0)), "most of it is on the second");
    }

    #[test]
    fn a_bar_is_on_the_display_that_shows_most_of_its_head_and_on_none_if_none_shows_any_of_it() {
        // Right of both displays, left of them, below the laptop, and in the corner that neither display covers.
        for nowhere in [pos2(3400.0, 200.0), pos2(-400.0, 300.0), pos2(600.0, 1000.0), pos2(600.0, -90.0)] {
            assert_eq!(placed(nowhere, HEAD), None, "{nowhere:?}");
            assert_eq!(in_sight(nowhere, CLOSED, 1.0, Units::Points, &desk()), None, "{nowhere:?}");
        }
        // A sliver of the head is enough to be there.
        assert_eq!(placed(pos2(3350.0, 200.0), HEAD), Some(pos2(3350.0, 200.0)));
        assert_eq!(placed(pos2(-320.0, 300.0), HEAD), Some(pos2(-320.0, 300.0)));
        assert_eq!(placed(pos2(-324.0, 300.0), HEAD), None, "its right edge only touches the display");
        assert_eq!(placed(pos2(600.0, 890.0), HEAD), Some(pos2(600.0, 782.0)), "ten points of it above the lower edge");
        assert_eq!(place(pos2(100.0, 100.0), HEAD, 1.0, Units::Points, &[]), None, "no display at all");
        assert_eq!(in_sight(pos2(100.0, 100.0), CLOSED, 1.0, Units::Points, &[]), None, "no display at all");
    }

    /// The display it was left on has become smaller, or the bar was left on a wide display that now stands
    /// elsewhere, or a Dock has come. What is left of the place is a bar whose buttons cannot be seen.
    #[test]
    fn a_bar_that_was_left_half_out_of_sight_comes_back_whole_as_near_as_it_can() {
        let seen = |left| in_sight(left, CLOSED, 1.0, Units::Points, &desk());
        // Wholly in the free room: where it was left.
        assert_eq!(seen(pos2(1000.0, 100.0)), Some(pos2(1000.0, 100.0)));
        assert_eq!(seen(pos2(0.0, 25.0)), Some(pos2(0.0, 25.0)));
        assert_eq!(seen(pos2(1116.0, 782.0)), Some(pos2(1116.0, 782.0)), "the last place above the Dock");
        // Over the left edge of the desk, and under the menu bar.
        assert_eq!(seen(pos2(-100.0, 5.0)), Some(pos2(0.0, 25.0)));
        // Where the Dock is now.
        assert_eq!(seen(pos2(600.0, 840.0)), Some(pos2(600.0, 782.0)));
        // Over the right edge of the second display, whose room ends at 3360 and at 940.
        assert_eq!(seen(pos2(3200.0, 960.0)), Some(pos2(3036.0, 892.0)));
        // Between the two displays the bar goes to the one that shows more of it.
        assert_eq!(seen(pos2(1200.0, 400.0)), Some(pos2(1116.0, 400.0)));
        assert_eq!(seen(pos2(1320.0, 400.0)), Some(pos2(1440.0, 400.0)));
        // In a room that is narrower than the bar its left end is what can be seen.
        let narrow = [Display { frame: rect(0.0, 0.0, 300.0, 600.0), work: rect(40.0, 0.0, 260.0, 600.0), scale: 1.0 }];
        assert_eq!(in_sight(pos2(100.0, 580.0), CLOSED, 1.0, Units::Points, &narrow), Some(pos2(40.0, 552.0)));
    }

    /// The usual window comes back from the bar when a call ends. If the display it was on has been unplugged
    /// meanwhile, it is put where the bar stands.
    #[test]
    fn a_window_of_any_size_is_brought_in_sight_like_the_bar() {
        let big = vec2(1300.0, 750.0);
        let seen = |left| in_sight(left, big, 1.0, Units::Points, &desk());
        // On the laptop, whose free room is 1440 by 805 from 25 on: as far left and up as it takes.
        assert_eq!(seen(pos2(100.0, 40.0)), Some(pos2(100.0, 40.0)));
        assert_eq!(seen(pos2(500.0, 200.0)), Some(pos2(140.0, 80.0)));
        // With more of its upper edge on the second display, 1920 by 1040 from 1440 and from 100 above, it goes there.
        assert_eq!(seen(pos2(900.0, 200.0)), Some(pos2(1440.0, 190.0)));
        assert_eq!(seen(pos2(2500.0, 400.0)), Some(pos2(2060.0, 190.0)));
        // A piece of its upper edge is enough to be there, and nothing of it is not.
        assert_eq!(seen(pos2(-1200.0, 300.0)), Some(pos2(0.0, 80.0)));
        assert_eq!(seen(pos2(-1300.0, 300.0)), None);
        assert_eq!(seen(pos2(0.0, 950.0)), None, "its upper edge is below the laptop and left of the second display");
    }

    /// Windows counts in pixels, and a bar of 324 points is as many pixels wide and high as its display says.
    #[test]
    fn where_a_system_counts_in_pixels_the_bar_is_as_large_as_the_scale_of_its_display_makes_it() {
        // 1920 by 1080 at 150 % with a taskbar of 72 pixels, and to its right 2560 by 1440 at 100 % with one of 48.
        let displays = [
            Display { frame: rect(0.0, 0.0, 1920.0, 1080.0), work: rect(0.0, 0.0, 1920.0, 1008.0), scale: 1.5 },
            Display { frame: rect(1920.0, 0.0, 2560.0, 1440.0), work: rect(1920.0, 0.0, 2560.0, 1392.0), scale: 1.0 },
        ];
        let placed = |home, height| place(home, height, 1.0, Units::Pixels, &displays);
        // 400 points are 600 pixels on the first display: the bar ends at the taskbar, 1008.
        assert_eq!(placed(pos2(300.0, 900.0), 400.0), Some(pos2(300.0, 408.0)));
        // And 400 pixels on the second one, whose room ends at 1392.
        assert_eq!(placed(pos2(2500.0, 1300.0), 400.0), Some(pos2(2500.0, 992.0)));
        // At 1680 the first display shows 240 of the 486 pixels that the head is wide there, which are 160 points.
        // The second one would show 84 of its 324. So the bar is on the first, and stands above its taskbar.
        assert_eq!(placed(pos2(1680.0, 1000.0), HEAD), Some(pos2(1680.0, 936.0)));
        // At 1800 it is 80 points against 204, and the room of the second display ends lower.
        assert_eq!(placed(pos2(1800.0, 1000.0), HEAD), Some(pos2(1800.0, 1000.0)));
        assert_eq!(placed(pos2(4500.0, 100.0), HEAD), None, "right of the second display");
        // A closed bar is 486 by 72 pixels on the first display, and 324 by 48 on the second.
        let seen = |left| in_sight(left, CLOSED, 1.0, Units::Pixels, &displays);
        assert_eq!(seen(pos2(-50.0, 1000.0)), Some(pos2(0.0, 936.0)));
        assert_eq!(seen(pos2(4400.0, 1400.0)), Some(pos2(4156.0, 1344.0)));
        // The zoom of egui makes its points larger on every system.
        assert_eq!(place(pos2(300.0, 900.0), 400.0, 1.25, Units::Pixels, &displays), Some(pos2(300.0, 258.0)));
        assert_eq!(place(pos2(1000.0, 700.0), 400.0, 1.25, Units::Points, &desk()), Some(pos2(1000.0, 330.0)));
        assert_eq!(in_sight(pos2(1200.0, 800.0), CLOSED, 1.25, Units::Points, &desk()), Some(pos2(1035.0, 770.0)));
    }

    /// A system that cannot be asked about its displays. egui tells the size of the one that the window is on.
    #[test]
    fn without_the_displays_of_the_system_the_bar_keeps_above_the_lower_edge_of_the_main_one() {
        let display = Some(vec2(1440.0, 900.0));
        let bar = |height: f32| vec2(WIDTH, height);
        assert_eq!(place_by_egui(pos2(1000.0, 100.0), bar(400.0), display), pos2(1000.0, 100.0));
        assert_eq!(place_by_egui(pos2(1000.0, 840.0), bar(400.0), display), pos2(1000.0, 500.0));
        assert_eq!(place_by_egui(pos2(0.0, 300.0), bar(520.0), Some(vec2(800.0, 480.0))), pos2(0.0, 0.0));
        // Where another display begins and ends is not known, so a bar there is left alone rather than moved by
        // a guess. So is one for which no display is named.
        for elsewhere in [pos2(1500.0, 840.0), pos2(-400.0, 840.0), pos2(1000.0, -600.0), pos2(1000.0, 880.0)] {
            assert_eq!(place_by_egui(elsewhere, bar(400.0), display), elsewhere, "{elsewhere:?}");
        }
        assert_eq!(place_by_egui(pos2(1000.0, 840.0), bar(400.0), None), pos2(1000.0, 840.0));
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
