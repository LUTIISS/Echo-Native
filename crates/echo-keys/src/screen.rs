//! Where a small window above the Dock goes.
//!
//! The sign that Echo listens is a window of its own, at the foot of the display that the user looks at: the one
//! with the pointer. [`desktop`] asks the system for the displays and the pointer, and [`Desktop::above_the_dock`]
//! works out the place. The second is plain arithmetic and is tested with made-up displays.
//!
//! `cargo run -p echo-keys --example keys` prints the displays of this computer and the place on each.
//!
//! # The coordinates
//!
//! A place is told the way winit takes it in `Window::set_outer_position`, which is not the same on the two
//! systems (winit 0.30, `window_delegate.rs` and `window.rs` of its two platforms):
//!
//! - **On a Mac it is points**, counted from the top left corner of the main display, the one with the menu bar,
//!   to the right and downwards. A display to the left of it or above it has negative numbers. Every display counts
//!   in the same points, whatever its scale.
//! - **On Windows it is pixels** of the virtual screen, counted from the top left corner of the primary display. A
//!   display that is set to 150 % has one and a half pixels to a point, so a window of the same size in points is
//!   larger in these numbers there. The place is worked out with the scale of the display that the window goes to.
//!
//! egui stands between the app and winit. `ViewportCommand::OuterPosition(pos)` becomes
//! `set_outer_position(PhysicalPosition(pos * pixels_per_point))` in egui-winit 0.38, where `pixels_per_point` is
//! egui's zoom times the scale of the display that the window is on at that moment. On a Mac winit divides by that
//! scale again, so only the zoom is left. On Windows nothing is divided, so the same `pos` is another place for a
//! window on a display with another scale. [`Place::for_egui`] undoes both: it gives the `pos` for a window that
//! exists, from what egui says about that window. When such a window arrives on a display with another scale,
//! winit keeps its size in points, which is the size that the place was worked out for.
//!
//! # What the caller has to know
//!
//! - **On a Mac, ask on the main thread.** AppKit tells about its displays nowhere else, and [`desktop`] fails
//!   elsewhere. The frame of egui runs on the main thread. On Windows any thread will do.
//! - **A Dock that hides itself leaves no room**, so the place is at the foot of the display, where the Dock covers
//!   it when it comes out. The same goes for a taskbar that hides.
//! - **A Dock at the side or a taskbar at the top** has nothing above it. The place is at the foot of the room that
//!   is left, in the middle.
//! - **The size and the gap are in points of the system**, which are egui's points times its zoom.

use anyhow::Result;

use crate::system;

/// A rectangle in the coordinates of the desktop: see the head of this file. `y` grows downwards.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn right(&self) -> f64 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.height
    }

    /// From the four edges, as Windows tells a rectangle.
    #[cfg(any(windows, test))]
    pub(crate) fn from_edges(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        let (x, y) = (f64::from(left), f64::from(top));
        Self { x, y, width: f64::from(right) - x, height: f64::from(bottom) - y }
    }

    /// How far a point is from the rectangle. Zero inside it.
    fn distance(&self, (x, y): (f64, f64)) -> f64 {
        let beside = (self.x - x).max(x - self.right()).max(0.0);
        let above = (self.y - y).max(y - self.bottom()).max(0.0);
        beside.hypot(above)
    }
}

/// A display.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Display {
    /// All of it.
    pub frame: Rect,
    /// What the Dock and the menu bar leave free, or the taskbar.
    pub work: Rect,
    /// Pixels to a point: 2 on most Macs, 1.5 on a Windows display that is set to 150 %.
    pub scale: f64,
}

/// What the coordinates of a desktop count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Units {
    /// A Mac.
    Points,
    /// Windows.
    Pixels,
}

/// The displays of the computer and the pointer, at one moment.
#[derive(Clone, Debug, PartialEq)]
pub struct Desktop {
    /// In the order of the system. The first one is the main display.
    pub displays: Vec<Display>,
    pub pointer: (f64, f64),
    pub units: Units,
}

/// The top left corner for a window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub x: f64,
    pub y: f64,
    /// The display that it is on, by its number in [`Desktop::displays`].
    pub display: usize,
    pub units: Units,
}

/// Asks the system where the displays are and where the pointer is. Nothing is changed and nothing is asked of the
/// user.
pub fn desktop() -> Result<Desktop> {
    system::desktop()
}

impl Desktop {
    /// The display with the pointer, by its number in [`Desktop::displays`]. A pointer that is on none of them, as
    /// it is for a moment on the very edge, belongs to the nearest one. `None` without a display.
    pub fn pointed(&self) -> Option<usize> {
        let distance = |display: &Display| display.frame.distance(self.pointer);
        let nearest =
            self.displays.iter().enumerate().min_by(|(_, one), (_, other)| distance(one).total_cmp(&distance(other)));
        Some(nearest?.0)
    }

    /// The place for a window of the size `bubble`, `gap` above the Dock or the taskbar of the display with the
    /// pointer, in the middle. Width, height and gap are in points of the system. `None` without a display.
    pub fn above_the_dock(&self, bubble: (f64, f64), gap: f64) -> Option<Place> {
        let display = self.pointed()?;
        Some(self.above_the_dock_of(display, bubble, gap))
    }

    /// The same for a display that the caller names, by its number in [`Desktop::displays`].
    ///
    /// # Panics
    /// When there is no display with that number.
    pub fn above_the_dock_of(&self, display: usize, bubble: (f64, f64), gap: f64) -> Place {
        let Display { work, scale, .. } = self.displays[display];
        // What a point is in the numbers of this desktop.
        let point = match self.units {
            Units::Points => 1.0,
            Units::Pixels => scale,
        };
        let (width, height, gap) = (bubble.0 * point, bubble.1 * point, gap * point);
        // A window that is larger than the room begins in its corner: its head and its left edge stay in sight.
        let x = (work.x + (work.width - width) / 2.0).max(work.x);
        let y = (work.bottom() - gap - height).max(work.y);
        Place { x: x.round(), y: y.round(), display, units: self.units }
    }
}

impl Place {
    /// The position for `egui::ViewportCommand::OuterPosition`, sent to a window that exists.
    ///
    /// `zoom_factor` is `egui::Context::zoom_factor()`. `native_pixels_per_point` is what egui says about the window
    /// that is moved, in `ViewportInfo::native_pixels_per_point`: the scale of the display that it is on now, not of
    /// the one that it goes to.
    pub fn for_egui(&self, zoom_factor: f32, native_pixels_per_point: f32) -> [f32; 2] {
        let per_unit = match self.units {
            Units::Points => f64::from(zoom_factor),
            Units::Pixels => f64::from(zoom_factor) * f64::from(native_pixels_per_point),
        };
        [(self.x / per_unit) as f32, (self.y / per_unit) as f32]
    }
}

/// The desktop of a Mac, from what AppKit tells: for every display its frame, the part that is free, and its
/// scale, and then the pointer. AppKit counts from the bottom left corner of the main display, upwards. winit
/// counts from its top left corner, downwards.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn from_cocoa(screens: &[(Rect, Rect, f64)], pointer: (f64, f64)) -> Desktop {
    // The main display is the first one, and its bottom left corner is where the counting starts.
    let height = screens.first().map_or(0.0, |(frame, ..)| frame.height);
    let turned = |rect: &Rect| Rect { y: height - rect.y - rect.height, ..*rect };
    let display =
        |(frame, work, scale): &(Rect, Rect, f64)| Display { frame: turned(frame), work: turned(work), scale: *scale };
    Desktop {
        displays: screens.iter().map(display).collect(),
        pointer: (pointer.0, height - pointer.1),
        units: Units::Points,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect { x, y, width, height }
    }

    /// The bubble of these tests: 180 by 44 points, 12 points above the Dock.
    const BUBBLE: (f64, f64) = (180.0, 44.0);
    const GAP: f64 = 12.0;

    /// A MacBook of 1512 by 982 points with a menu bar of 38, and whatever the Dock leaves.
    fn macbook(work: Rect) -> Display {
        Display { frame: rect(0.0, 0.0, 1512.0, 982.0), work, scale: 2.0 }
    }

    fn mac(displays: Vec<Display>, pointer: (f64, f64)) -> Desktop {
        Desktop { displays, pointer, units: Units::Points }
    }

    fn windows(displays: Vec<Display>, pointer: (f64, f64)) -> Desktop {
        Desktop { displays, pointer, units: Units::Pixels }
    }

    fn corner(desktop: &Desktop) -> (f64, f64, usize) {
        let place = desktop.above_the_dock(BUBBLE, GAP).unwrap();
        (place.x, place.y, place.display)
    }

    #[test]
    fn the_bubble_sits_in_the_middle_just_above_a_dock_at_the_bottom() {
        // A Dock of 70 points: the free room ends at 912.
        let desktop = mac(vec![macbook(rect(0.0, 38.0, 1512.0, 874.0))], (700.0, 500.0));
        // The middle of 1512 is 756, and half a bubble to the left of it is 666. Its foot is at 900.
        assert_eq!(corner(&desktop), (666.0, 856.0, 0));
        // A larger gap lifts it, and a wider bubble still has its middle in the middle.
        let place = desktop.above_the_dock((300.0, 60.0), 40.0).unwrap();
        assert_eq!((place.x, place.y), (606.0, 812.0));
        assert_eq!(place.units, Units::Points);
    }

    #[test]
    fn with_the_dock_at_the_side_the_bubble_sits_at_the_foot_of_the_room_that_is_left() {
        // On the left, 64 points wide. The room begins at 64, and its middle is at 788.
        let left = mac(vec![macbook(rect(64.0, 38.0, 1448.0, 944.0))], (700.0, 500.0));
        assert_eq!(corner(&left), (698.0, 926.0, 0));
        // On the right. The room ends at 1448, and its middle is at 724.
        let right = mac(vec![macbook(rect(0.0, 38.0, 1448.0, 944.0))], (700.0, 500.0));
        assert_eq!(corner(&right), (634.0, 926.0, 0));
    }

    #[test]
    fn with_a_dock_that_hides_itself_the_bubble_sits_at_the_foot_of_the_display() {
        let desktop = mac(vec![macbook(rect(0.0, 38.0, 1512.0, 944.0))], (700.0, 500.0));
        assert_eq!(corner(&desktop), (666.0, 926.0, 0));
        // A program that fills the whole display takes the menu bar away as well. Nothing changes at the foot.
        let desktop = mac(vec![macbook(rect(0.0, 0.0, 1512.0, 982.0))], (700.0, 500.0));
        assert_eq!(corner(&desktop), (666.0, 926.0, 0));
    }

    #[test]
    fn the_bubble_goes_to_the_display_with_the_pointer_also_left_of_and_above_the_main_one() {
        let laptop = macbook(rect(0.0, 38.0, 1512.0, 874.0));
        // A display of 1920 by 1080 to the left, with its top 200 points higher, and no Dock on it.
        let left = Display {
            frame: rect(-1920.0, -200.0, 1920.0, 1080.0),
            work: rect(-1920.0, -175.0, 1920.0, 1055.0),
            scale: 1.0,
        };
        // And one of 2560 by 1440 above, which begins 500 points to the left.
        let above = Display {
            frame: rect(-500.0, -1440.0, 2560.0, 1440.0),
            work: rect(-500.0, -1415.0, 2560.0, 1415.0),
            scale: 2.0,
        };
        let displays = vec![laptop, left, above];
        assert_eq!(corner(&mac(displays.clone(), (700.0, 500.0))), (666.0, 856.0, 0));
        // Its middle is at -960, and its foot is at 880.
        assert_eq!(corner(&mac(displays.clone(), (-1000.0, 300.0))), (-1050.0, 824.0, 1));
        // Its middle is at 780, and its foot is at 0, the top of the laptop.
        assert_eq!(corner(&mac(displays.clone(), (1800.0, -700.0))), (690.0, -56.0, 2));
        // A place can be asked for a display without the pointer as well.
        let place = mac(displays, (700.0, 500.0)).above_the_dock_of(2, BUBBLE, GAP);
        assert_eq!((place.x, place.y, place.display), (690.0, -56.0, 2));
    }

    #[test]
    fn a_pointer_on_the_edge_or_beyond_every_display_belongs_to_the_nearest_one() {
        let laptop = macbook(rect(0.0, 38.0, 1512.0, 874.0));
        let beside =
            Display { frame: rect(1512.0, 0.0, 1920.0, 1080.0), work: rect(1512.0, 25.0, 1920.0, 1055.0), scale: 1.0 };
        let pointed = |pointer| mac(vec![laptop, beside], pointer).pointed();
        assert_eq!(pointed((1511.9, 500.0)), Some(0));
        // The edge that two displays share belongs to one of them, and the next point to the other for sure.
        assert!(pointed((1512.0, 500.0)).is_some());
        assert_eq!(pointed((1513.0, 500.0)), Some(1));
        // Below the laptop, where no display is: the laptop is nearer than the one beside it. Further to the right
        // it is the other way round.
        assert_eq!(pointed((700.0, 1050.0)), Some(0));
        assert_eq!(pointed((1500.0, 1050.0)), Some(1));
        assert_eq!(pointed((1600.0, 1200.0)), Some(1));
        // Far away from everything, as a pointer may be told while a display is being unplugged.
        assert_eq!(pointed((-5000.0, -5000.0)), Some(0));
        assert_eq!(pointed((9000.0, 300.0)), Some(1));
        // And without any display there is no place.
        let nothing = mac(Vec::new(), (10.0, 10.0));
        assert_eq!((nothing.pointed(), nothing.above_the_dock(BUBBLE, GAP)), (None, None));
    }

    #[test]
    fn on_windows_the_bubble_sits_above_the_taskbar_and_is_as_large_as_the_scale_of_its_display_makes_it() {
        // 1920 by 1080 at 100 %, with a taskbar of 48 pixels. Then the same display at 150 %, where the taskbar has
        // 72 pixels and the bubble 270 by 66, with a gap of 18.
        let plain = Display { frame: rect(0.0, 0.0, 1920.0, 1080.0), work: rect(0.0, 0.0, 1920.0, 1032.0), scale: 1.0 };
        assert_eq!(corner(&windows(vec![plain], (5.0, 5.0))), (870.0, 976.0, 0));
        let large = Display { frame: rect(0.0, 0.0, 1920.0, 1080.0), work: rect(0.0, 0.0, 1920.0, 1008.0), scale: 1.5 };
        assert_eq!(corner(&windows(vec![large], (5.0, 5.0))), (825.0, 924.0, 0));
        // Two displays with two scales. Each place is worked out with the scale of the display it is on.
        let second =
            Display { frame: rect(-2560.0, 0.0, 2560.0, 1440.0), work: rect(-2560.0, 0.0, 2560.0, 1368.0), scale: 1.5 };
        assert_eq!(corner(&windows(vec![plain, second], (-100.0, 700.0))), (-1415.0, 1284.0, 1));
        assert_eq!(corner(&windows(vec![plain, second], (100.0, 700.0))), (870.0, 976.0, 0));
        // A scale of 125 % makes half pixels, and a window begins on a whole one.
        let odd = Display { frame: rect(0.0, 0.0, 1366.0, 768.0), work: rect(0.0, 0.0, 1366.0, 728.0), scale: 1.25 };
        assert_eq!(corner(&windows(vec![odd], (5.0, 5.0))), (571.0, 658.0, 0));
    }

    #[test]
    fn with_the_taskbar_at_the_top_or_at_the_side_the_bubble_sits_at_the_foot_of_the_display() {
        let top = Display { frame: rect(0.0, 0.0, 1920.0, 1080.0), work: rect(0.0, 48.0, 1920.0, 1032.0), scale: 1.0 };
        assert_eq!(corner(&windows(vec![top], (5.0, 5.0))), (870.0, 1024.0, 0));
        let left = Display { frame: rect(0.0, 0.0, 1920.0, 1080.0), work: rect(62.0, 0.0, 1858.0, 1080.0), scale: 1.0 };
        assert_eq!(corner(&windows(vec![left], (5.0, 5.0))), (901.0, 1024.0, 0));
    }

    #[test]
    fn a_bubble_that_is_larger_than_the_room_keeps_its_head_and_its_left_edge_in_sight() {
        let small =
            Display { frame: rect(100.0, 50.0, 320.0, 240.0), work: rect(100.0, 74.0, 320.0, 216.0), scale: 1.0 };
        let place = mac(vec![small], (200.0, 100.0)).above_the_dock((400.0, 300.0), GAP).unwrap();
        assert_eq!((place.x, place.y), (100.0, 74.0));
        // Wide but not high: it still stands above the Dock.
        let place = mac(vec![small], (200.0, 100.0)).above_the_dock((400.0, 40.0), GAP).unwrap();
        assert_eq!((place.x, place.y), (100.0, 238.0));
    }

    #[test]
    fn what_a_mac_counts_from_the_bottom_is_turned_into_what_winit_counts_from_the_top() {
        let displays = [
            // The laptop: a Dock of 70 points at the bottom and a menu bar of 38 at the top.
            (rect(0.0, 0.0, 1512.0, 982.0), rect(0.0, 70.0, 1512.0, 874.0), 2.0),
            // A display above it. For AppKit it begins where the laptop ends, at 982.
            (rect(-500.0, 982.0, 2560.0, 1440.0), rect(-500.0, 982.0, 2560.0, 1415.0), 2.0),
            // A display to the left, whose foot is 300 points lower than the foot of the laptop.
            (rect(-1920.0, -300.0, 1920.0, 1080.0), rect(-1920.0, -300.0, 1920.0, 1055.0), 1.0),
        ];
        // The pointer is 100 points above the foot of the laptop.
        let desktop = from_cocoa(&displays, (700.0, 100.0));
        assert_eq!(desktop.units, Units::Points);
        assert_eq!(desktop.pointer, (700.0, 882.0));
        let laptop = desktop.displays[0];
        assert_eq!(
            (laptop.frame, laptop.work, laptop.scale),
            (rect(0.0, 0.0, 1512.0, 982.0), rect(0.0, 38.0, 1512.0, 874.0), 2.0)
        );
        assert_eq!(laptop.work.bottom(), 912.0, "the Dock begins 70 points above the foot");
        // Above means negative, and the menu bar of that display is at its top.
        assert_eq!(desktop.displays[1].frame, rect(-500.0, -1440.0, 2560.0, 1440.0));
        assert_eq!(desktop.displays[1].work, rect(-500.0, -1415.0, 2560.0, 1415.0));
        // 300 points lower at the foot is 202 points lower at the top, for a display that is 98 points higher.
        assert_eq!(desktop.displays[2].frame, rect(-1920.0, 202.0, 1920.0, 1080.0));
        assert_eq!(desktop.displays[2].work, rect(-1920.0, 227.0, 1920.0, 1055.0));
        assert_eq!(corner(&desktop), (666.0, 856.0, 0));
        // A pointer on the display above is found there.
        assert_eq!(from_cocoa(&displays, (0.0, 2000.0)).pointed(), Some(1));
        assert_eq!(from_cocoa(&[], (5.0, 5.0)).displays, []);
    }

    #[test]
    fn what_windows_tells_by_four_edges_is_a_rectangle_with_a_size() {
        let second = Rect::from_edges(-2560, -360, 0, 1080);
        assert_eq!(second, rect(-2560.0, -360.0, 2560.0, 1440.0));
        assert_eq!((second.right(), second.bottom()), (0.0, 1080.0));
    }

    /// What egui-winit 0.38 and winit 0.30 do with a position, as their sources have it. `scale` is the scale of the
    /// display that the window is on when it is moved.
    fn moved_to(position: [f32; 2], zoom: f32, scale: f32, units: Units) -> (f64, f64) {
        // egui-winit: `PhysicalPosition::new(pixels_per_point * pos.x, pixels_per_point * pos.y)`.
        let pixels_per_point = zoom * scale;
        let physical = (f64::from(pixels_per_point * position[0]), f64::from(pixels_per_point * position[1]));
        match units {
            // winit on a Mac: `position.to_logical(self.scale_factor())`.
            Units::Points => (physical.0 / f64::from(scale), physical.1 / f64::from(scale)),
            // winit on Windows: `position.to_physical::<i32>(self.scale_factor())`, and a physical one stays.
            Units::Pixels => physical,
        }
    }

    #[test]
    fn the_place_reaches_the_window_through_egui_whatever_its_zoom_and_the_scale_of_the_display_it_leaves() {
        for units in [Units::Points, Units::Pixels] {
            let place = Place { x: -1415.0, y: 1284.0, display: 1, units };
            for (zoom, scale) in [(1.0, 1.0), (1.0, 2.0), (1.25, 1.5), (0.8, 2.0), (2.0, 1.25)] {
                let (x, y) = moved_to(place.for_egui(zoom, scale), zoom, scale, units);
                assert!((x - place.x).abs() < 0.01 && (y - place.y).abs() < 0.01, "{units:?} {zoom} {scale}: {x} {y}");
            }
        }
        // On a Mac the scale of the display plays no part, and on Windows it does.
        let mac = Place { x: 600.0, y: 900.0, display: 0, units: Units::Points };
        assert_eq!(mac.for_egui(1.0, 1.0), mac.for_egui(1.0, 2.0));
        assert_eq!(mac.for_egui(1.0, 2.0), [600.0, 900.0]);
        let windows = Place { x: 600.0, y: 900.0, display: 0, units: Units::Pixels };
        assert_eq!(windows.for_egui(1.0, 1.5), [400.0, 600.0]);
        assert_eq!(windows.for_egui(2.0, 1.5), [200.0, 300.0]);
    }
}
