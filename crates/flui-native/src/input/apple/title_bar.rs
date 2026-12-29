//! A press on a title bar the application draws (ADR-0286 §8): where the
//! chrome regions put a left press, and what a double-click on the bar
//! does after the user's setting. AppKit reads the setting and moves the
//! window; this decides. Also what a press into a window that is not key
//! does (`acceptsFirstMouse:`): it moves the window from the bar, reaches
//! the application marked as the first click where a first-click region
//! holds it, and only activates the window anywhere else.

#![forbid(unsafe_code)]

use flui_foundation::geometry::DevicePoint;
use flui_platform::input::regions::{ChromeHit, DeviceInputRegion, InputRegionKind, chrome_hit};

/// What a left press on the window does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Press {
    /// It reaches the application.
    App,
    /// It moves the window, as the system's title bar does.
    Drag,
    /// The second click of a double-click on the bar: the user's setting decides
    /// ([`double_click`]).
    DoubleClick,
}

/// What a double-click on the title bar does, after System Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DoubleClick {
    Zoom,
    Minimize,
    Nothing,
}

/// The press at `(x, y)`, the window's logical coordinates from its top-left corner,
/// whose `click_count`-th click it is, against `regions` projected at `scale`. A
/// point that is no device pixel reaches the application.
fn press(regions: &[DeviceInputRegion], x: f64, y: f64, scale: f64, click_count: isize) -> Press {
    let Some(point) = device_point(x, y, scale) else {
        return Press::App;
    };
    match chrome_hit(regions, point) {
        // AppKit counts on through a triple click; each second one is a double-click.
        ChromeHit::Move if click_count >= 2 && click_count % 2 == 0 => Press::DoubleClick,
        ChromeHit::Move => Press::Drag,
        // The system draws the caption buttons and the resize borders: a region of
        // theirs is the application's drawing, and its press is the application's.
        _ => Press::App,
    }
}

/// Whether a press at `(x, y)`, in the window's logical coordinates, is a native view's by
/// `regions` projected at `scale`.
pub(crate) fn native_view_holds(regions: &[DeviceInputRegion], scale: f64, x: f64, y: f64) -> bool {
    let is_a_view = |kind| matches!(kind, InputRegionKind::NativeView(_));
    device_point(x, y, scale).is_some_and(|at| {
        (regions.iter()).any(|region| is_a_view(region.kind()) && region.contains(at))
    })
}

/// The device pixel `(x, y)` lies in, `None` when it is not finite or past `i32`.
fn device_point(x: f64, y: f64, scale: f64) -> Option<DevicePoint> {
    let pixel = |value: f64| {
        let device = (value * scale).floor();
        (device.is_finite() && device >= f64::from(i32::MIN) && device <= f64::from(i32::MAX)).then(
            || {
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "the value is a whole number inside i32's range, checked above"
                )]
                let device = device as i32;
                device
            },
        )
    };
    Some(DevicePoint::new(pixel(x)?, pixel(y)?))
}

/// A press as the view reads it from its `NSEvent`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PressReading {
    /// The press is the left button's (`NSEventType::LeftMouseDown`).
    pub(crate) left: bool,
    /// Where it is, in the window's logical coordinates from its top-left
    /// corner.
    pub(crate) x: f64,
    pub(crate) y: f64,
    /// Which click of a run it is (`clickCount`).
    pub(crate) click_count: isize,
}

/// What the press `reading` does against `regions` projected at `scale`:
/// the one answer both the press's delivery and `acceptsFirstMouse:`
/// take. Only a left press can move the window.
pub(crate) fn press_of(regions: &[DeviceInputRegion], scale: f64, reading: PressReading) -> Press {
    if !reading.left {
        return Press::App;
    }
    press(regions, reading.x, reading.y, scale, reading.click_count)
}

/// What a click into a window that is not key does (`acceptsFirstMouse:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FirstMouse {
    /// It only makes the window key: AppKit's convention for a window's
    /// content, where the click that brings a window forward does not act
    /// on what it lands on.
    Activates,
    /// It makes the window key and moves it: a press on the move area of
    /// a title bar the application draws starts moving the window at
    /// once, as a press on the system's title bar of a window behind
    /// does.
    Moves,
    /// It makes the window key and reaches the application, marked as the
    /// first click: it landed in an [`InputRegionKind::FirstClick`]
    /// region. The region is a rough pre-filter: the gesture binding
    /// decides by the press's hit path whether it reaches a widget.
    Delivered,
}

impl FirstMouse {
    /// Whether AppKit delivers the press as well as activating the window:
    /// the answer to `acceptsFirstMouse:`.
    pub(crate) fn delivers(self) -> bool {
        self != Self::Activates
    }
}

/// Which press an `NSEvent` is: its event number (`-[NSEvent eventNumber]`)
/// and its timestamp. The number alone does not tell presses apart:
/// synthesized events all carry 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PressStamp {
    number: isize,
    /// The timestamp's bits (`f64::to_bits`), seconds since boot.
    timestamp: u64,
}

impl PressStamp {
    /// The press numbered `number` at `timestamp` seconds since boot.
    pub(crate) fn new(number: isize, timestamp: f64) -> Self {
        Self {
            number,
            timestamp: timestamp.to_bits(),
        }
    }
}

/// The press `acceptsFirstMouse:` last delivered as a first click, by its
/// stamp: AppKit asks before it sends the press, and the press it then
/// sends is marked when its stamp matches. Any press spends the ticket,
/// so an answer whose press never came marks no later one.
#[derive(Debug, Default)]
pub(crate) struct FirstClickTicket(std::cell::Cell<Option<PressStamp>>);

impl FirstClickTicket {
    /// `acceptsFirstMouse:` delivers the press `stamp` as a first click.
    pub(crate) fn issue(&self, stamp: PressStamp) {
        self.0.set(Some(stamp));
    }

    /// The press `stamp` arrived: whether it is the first click the ticket
    /// was issued for.
    pub(crate) fn redeem(&self, stamp: PressStamp) -> bool {
        self.0.take() == Some(stamp)
    }
}

/// What the press `reading` does when it lands in a window that is not
/// key, against `regions` projected at `scale`. Any button's press in a
/// first-click region is delivered: the widget there reads the button.
pub(crate) fn first_mouse(
    regions: &[DeviceInputRegion],
    scale: f64,
    reading: PressReading,
) -> FirstMouse {
    match press_of(regions, scale, reading) {
        Press::Drag | Press::DoubleClick => FirstMouse::Moves,
        Press::App => {
            let accepted = regions.iter().any(|region| {
                region.kind() == InputRegionKind::FirstClick
                    && holds_with_edges(region, reading.x, reading.y, scale)
            });
            if accepted {
                FirstMouse::Delivered
            } else {
                FirstMouse::Activates
            }
        }
    }
}

/// Whether `region`, projected at `scale`, holds the logical point
/// `(x, y)`, its edges included: read back in logical units, as the
/// framework's hit test counts a box. The device rectangle was rounded
/// outward from the logical one, so this holds every point the hit test
/// of the region's box holds, and the binding never refuses a press for
/// lying past an edge the host let through the other way.
fn holds_with_edges(region: &DeviceInputRegion, x: f64, y: f64, scale: f64) -> bool {
    if !(scale.is_finite() && scale > 0.0) {
        return false;
    }
    let rect = region.rect();
    let [left, top, right, bottom] =
        [rect.min.x, rect.min.y, rect.max.x, rect.max.y].map(|edge| f64::from(edge) / scale);
    left <= x && x <= right && top <= y && y <= bottom
}

/// What a double-click on the bar does: `action` is `AppleActionOnDoubleClick`
/// (`Maximize`, `Minimize` or `None`), `minimize` the older
/// `AppleMiniaturizeOnDoubleClick`, read only where the newer key is not set. Unset,
/// the bar zooms, as on a system title bar.
pub(crate) fn double_click(action: Option<&str>, minimize: Option<bool>) -> DoubleClick {
    match action {
        Some("Maximize" | "Fill") => DoubleClick::Zoom,
        Some("Minimize") => DoubleClick::Minimize,
        Some("None") => DoubleClick::Nothing,
        _ if minimize == Some(true) => DoubleClick::Minimize,
        _ => DoubleClick::Zoom,
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::IdMint;
    use flui_foundation::geometry::{DevicePoint, DeviceRect};
    use flui_platform::input::regions::{CaptionButton, DeviceInputRegion, InputRegionKind};

    use super::{
        DoubleClick, FirstClickTicket, FirstMouse, Press, PressReading, PressStamp, double_click,
        first_mouse, native_view_holds, press_of,
    };

    /// A part of 100 by 50 pixels on a screen of two to a point, beside a region of another kind.
    #[test]
    fn a_press_is_a_native_views_in_its_parts_alone() {
        let view = InputRegionKind::NativeView(IdMint::new().next().expect("one is made"));
        let region = |kind, left| {
            let corners = (DevicePoint::new(left, 10), DevicePoint::new(left + 100, 60));
            DeviceInputRegion::new(kind, DeviceRect::from_min_max(corners.0, corners.1))
        };
        let regions = [region(view, 0), region(InputRegionKind::WindowMove, 100)];
        for (x, y, is_a_views) in [
            (0.0, 5.0, true),
            (49.9, 29.9, true),
            (0.0, 4.9, false),
            (20.0, 30.0, false),
            (50.0, 10.0, false),
            (f64::NAN, 10.0, false),
        ] {
            assert_eq!(
                native_view_holds(&regions, 2.0, x, y),
                is_a_views,
                "({x}, {y})"
            );
        }
    }

    #[test]
    fn a_left_press_on_the_bar_moves_the_window_and_a_second_click_asks_the_setting() {
        use FirstMouse::{Activates, Delivered, Moves};
        let region = |kind, left, right| {
            DeviceInputRegion::new(
                kind,
                DeviceRect::from_min_max(DevicePoint::new(left, 0), DevicePoint::new(right, 56)),
            )
        };
        let regions = [
            region(InputRegionKind::WindowMove, 0, 800),
            // A button on the bar, which takes the first click too.
            region(InputRegionKind::WindowContent, 200, 260),
            region(InputRegionKind::FirstClick, 200, 260),
            region(
                InputRegionKind::CaptionButton(CaptionButton::Close),
                700,
                760,
            ),
            // Content beside the bar that takes the first click.
            region(InputRegionKind::FirstClick, 900, 1000),
        ];
        // (x, y, scale, clicks): logical points on a 2x screen; then what
        // a left press does, and what it and another button's press do
        // when they land in a window that is not key.
        let cases = [
            ((10.0, 10.0, 2.0, 1), Press::Drag, Moves, Activates),
            ((10.0, 10.0, 2.0, 2), Press::DoubleClick, Moves, Activates),
            ((10.0, 10.0, 2.0, 3), Press::Drag, Moves, Activates),
            ((10.0, 10.0, 2.0, 4), Press::DoubleClick, Moves, Activates),
            ((110.0, 10.0, 2.0, 1), Press::App, Delivered, Delivered),
            ((110.0, 10.0, 2.0, 2), Press::App, Delivered, Delivered),
            // The first pixel past the button is the bar's again; the
            // first-click pre-filter still holds the button's edge, which
            // the framework's hit test of the button includes too.
            ((130.0, 10.0, 2.0, 1), Press::Drag, Moves, Delivered),
            ((130.5, 10.0, 2.0, 1), Press::Drag, Moves, Activates),
            ((360.0, 10.0, 2.0, 1), Press::App, Activates, Activates),
            ((460.0, 10.0, 2.0, 1), Press::App, Delivered, Delivered),
            ((460.0, 40.0, 2.0, 1), Press::App, Activates, Activates),
            ((10.0, 40.0, 2.0, 1), Press::App, Activates, Activates),
            ((99.9, 10.0, 2.0, 1), Press::Drag, Moves, Activates),
            ((f64::NAN, 10.0, 2.0, 1), Press::App, Activates, Activates),
            ((1e12, 10.0, 2.0, 1), Press::App, Activates, Activates),
        ];
        for ((x, y, scale, clicks), expected, left_first, other_first) in cases {
            // The reading the view makes of a left press, through the one
            // answer its delivery and `acceptsFirstMouse:` both take.
            let left = PressReading {
                left: true,
                x,
                y,
                click_count: clicks,
            };
            let at = format!("({x}, {y}) at {scale}x, click {clicks}");
            assert_eq!(press_of(&regions, scale, left), expected, "{at}");
            assert_eq!(
                first_mouse(&regions, scale, left),
                left_first,
                "{at}, into an inactive window"
            );
            assert_eq!(left_first.delivers(), left_first != Activates);
            // Any other button reaches the application; into an inactive
            // window only a first-click region delivers it.
            let other = PressReading {
                left: false,
                ..left
            };
            assert_eq!(
                press_of(&regions, scale, other),
                Press::App,
                "{at}, another button"
            );
            assert_eq!(
                first_mouse(&regions, scale, other),
                other_first,
                "{at}, another button into an inactive window"
            );
        }
    }

    #[test]
    fn a_first_click_is_marked_only_on_the_press_it_was_answered_for() {
        let press = PressStamp::new;
        let ticket = FirstClickTicket::default();
        assert!(!ticket.redeem(press(7, 1.0)), "no answer, no mark");
        ticket.issue(press(7, 1.0));
        assert!(
            ticket.redeem(press(7, 1.0)),
            "the press answered for is marked"
        );
        assert!(!ticket.redeem(press(7, 1.0)), "once");
        // An answer whose press never came marks no later press.
        ticket.issue(press(8, 2.0));
        assert!(!ticket.redeem(press(9, 2.5)));
        assert!(
            !ticket.redeem(press(8, 2.0)),
            "the press that came spent the ticket"
        );
        // Synthesized events all carry the number 0: the timestamp tells
        // a stale answer from a later press.
        ticket.issue(press(0, 3.0));
        assert!(!ticket.redeem(press(0, 3.5)));
        // A second question about the same press keeps it marked.
        ticket.issue(press(10, 4.0));
        ticket.issue(press(10, 4.0));
        assert!(ticket.redeem(press(10, 4.0)));
    }

    #[test]
    fn a_double_click_on_the_bar_does_what_system_settings_says() {
        let cases = [
            ((Some("Maximize"), None), DoubleClick::Zoom),
            ((Some("Fill"), None), DoubleClick::Zoom),
            ((Some("Minimize"), None), DoubleClick::Minimize),
            ((Some("None"), Some(true)), DoubleClick::Nothing),
            ((Some("Maximize"), Some(true)), DoubleClick::Zoom),
            ((None, Some(true)), DoubleClick::Minimize),
            ((None, Some(false)), DoubleClick::Zoom),
            ((None, None), DoubleClick::Zoom),
            ((Some("Unknown"), None), DoubleClick::Zoom),
        ];
        for ((action, minimize), expected) in cases {
            assert_eq!(
                double_click(action, minimize),
                expected,
                "{action:?}, {minimize:?}"
            );
        }
    }
}
