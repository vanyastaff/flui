//! The scale a Wayland window's buffer is drawn at.
//!
//! With `wp_viewporter` the surface's destination is its logical size and
//! the buffer any size, so the buffer is drawn at the scale the compositor
//! prefers: a fractional one where it offers `wp_fractional_scale_v1`
//! (`preferred_scale`, as a numerator over 120), else the whole one `wl_surface`
//! version 6 prefers, else the largest of the outputs the surface is on
//! (`OnOutputs`).
//! Without the viewporter the buffer is the surface's size: scale 1, and
//! the compositor scales it.
//!
//! Each of those numbers is the compositor's, and a buffer drawn at one
//! is as many pixels. So a scale is a [`BufferScale`], which no scale
//! past [`BufferScale::MAX`] gets into: the window's content and the
//! frame it draws itself are drawn at that one and the viewport
//! stretches them. A configure of any `int` asks for a content of any size,
//! and the renderer configures no surface past [`MAX_SURFACE_EXTENT`]
//! device pixels on a side: so the scale is lowered further until the
//! content fits ([`BufferScale::fitted`]), and the window still draws, at
//! fewer pixels the viewport stretches. A window's metrics are
//! [`metrics`]'s, which publishes none it cannot draw: a content past the
//! extent with no viewport to stretch it, or one that is no size.

#![forbid(unsafe_code)]

use flui_foundation::geometry::{
    Bounds, DevicePixelRatio, DeviceSize, Point, Size, WindowMetrics, device_size,
};
use flui_platform::MAX_SURFACE_EXTENT;

use super::configure::protocol_extent;
use crate::display::scale::{RefusedScale, ScaleStreak};
use crate::host::ScreenBounds;
use crate::owner::linux::wayland::outputs::OnOutputs;

/// The scale a surface's buffer is drawn at: the scale the compositor
/// named, up to [`Self::MAX`]. Where it named a fraction that this scale
/// still is, the numerator is kept, so that [`metrics`] sizes the buffer as
/// `wp_fractional_scale_v1` does, in integers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BufferScale {
    ratio: DevicePixelRatio,
    /// The numerator over 120 the compositor named, where `ratio` is it.
    per_120: Option<u32>,
}

impl BufferScale {
    /// The largest scale a buffer is drawn at: screens are driven at one
    /// to four, so a buffer drawn finer than twice the densest shows no
    /// pixel more, and only costs memory and fill.
    pub(crate) const MAX: f64 = 8.0;
    /// One device pixel per logical pixel.
    pub(crate) const ONE: Self = Self::whole(DevicePixelRatio::ONE);

    /// The scale a buffer is drawn at where the compositor names `told`,
    /// lowered to [`Self::MAX`] past it.
    pub(crate) fn of(told: DevicePixelRatio) -> Self {
        if told.get() > Self::MAX {
            Self::LARGEST
        } else {
            Self::whole(told)
        }
    }

    /// The scale a buffer is drawn at where the compositor names the
    /// fraction `told`, lowered to [`Self::MAX`] past it.
    pub(crate) fn of_fraction(told: FractionalScale) -> Self {
        if told.ratio.get() > Self::MAX {
            Self::LARGEST
        } else {
            Self {
                ratio: told.ratio,
                per_120: Some(told.per_120),
            }
        }
    }

    /// `ratio` with no fraction the compositor named.
    const fn whole(ratio: DevicePixelRatio) -> Self {
        Self {
            ratio,
            per_120: None,
        }
    }

    /// [`Self::MAX`] as a buffer scale.
    const LARGEST: Self = Self::whole(match DevicePixelRatio::try_new(Self::MAX) {
        Some(ratio) => ratio,
        None => panic!("BUG: the largest buffer scale is a ratio a screen can have"),
    });

    /// Device pixels per logical pixel.
    pub(crate) const fn get(self) -> f64 {
        self.ratio.get()
    }

    /// The scale as a device pixel ratio.
    pub(crate) const fn ratio(self) -> DevicePixelRatio {
        self.ratio
    }

    /// This scale, lowered where `content` logical pixels drawn at it would
    /// pass [`MAX_SURFACE_EXTENT`] device pixels on a side, so they fit, but
    /// never below [`DevicePixelRatio::MIN`]: a content too long to fit at it
    /// does not fit at all, and [`metrics`] publishes none; this scale where
    /// the content is no size. A lowered scale is no fraction the compositor
    /// named.
    pub(crate) fn fitted(self, content: Size<f64>) -> Self {
        let longest = content.width.max(content.height);
        if !(longest.is_finite() && longest > 0.0) {
            return self;
        }
        let fits = f64::from(MAX_SURFACE_EXTENT) / longest;
        if self.get() <= fits {
            return self;
        }
        DevicePixelRatio::try_new(fits.max(DevicePixelRatio::MIN.get())).map_or(self, Self::whole)
    }
}

/// A scale `wp_fractional_scale_v1.preferred_scale` named: a numerator over
/// 120, and the ratio a screen can have that it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FractionalScale {
    per_120: u32,
    ratio: DevicePixelRatio,
}

/// The metrics of a window whose content is `content` logical pixels
/// drawn at `scale`, which [`buffer_scale`] fitted to it. `None` where it
/// has no drawable area: an extent that is no size, or one past
/// [`MAX_SURFACE_EXTENT`] in device pixels, which a window with no
/// viewport cannot draw at a scale below one; nothing is published and
/// nothing drawn until a configure gives a size a surface can have. A side
/// that the scale would round below one device pixel (a window far longer
/// than it is wide, lowered to fit) is drawn one pixel across, so the
/// window still draws. At a fraction the compositor named, the buffer is
/// sized as the protocol sizes it from the surface size the viewport is
/// given: `surface × numerator / 120` rounded half away from zero, in
/// integers, where the product in `f64` can fall a hair short of the half.
pub(crate) fn metrics(content: Size<f64>, scale: BufferScale) -> Option<WindowMetrics> {
    let least = 1.0 / scale.get();
    let side = |logical: f64| {
        if logical > 0.0 {
            logical.max(least)
        } else {
            logical
        }
    };
    let content = Size::new(side(content.width), side(content.height));
    let fraction = scale.per_120.and_then(|per_120| {
        let width = fraction_extent(content.width, per_120)?;
        let height = fraction_extent(content.height, per_120)?;
        WindowMetrics::try_new(DeviceSize::new(width, height), scale.ratio()).ok()
    });
    let metrics = match fraction {
        Some(metrics) => metrics,
        None => WindowMetrics::from_logical(content, scale.ratio()).ok()?,
    };
    let physical = metrics.physical();
    let fits = |side: i32| u32::try_from(side).is_ok_and(|side| side <= MAX_SURFACE_EXTENT);
    (fits(physical.width) && fits(physical.height)).then_some(metrics)
}

/// The buffer side of a surface side of `logical` pixels at `per_120` over
/// 120, as `wp_fractional_scale_v1` sizes it: the surface side the viewport
/// is given ([`protocol_extent`]) times the numerator over 120, rounded half
/// away from zero, in integers. `None` where the side is no size
/// or the buffer side passes `i32`.
fn fraction_extent(logical: f64, per_120: u32) -> Option<i32> {
    if !(logical.is_finite() && logical > 0.0) {
        return None;
    }
    // At least one pixel, as the destination is (`set_destination`).
    let surface = u64::try_from(protocol_extent(logical).max(1)).ok()?;
    // A side below 2^31 times a numerator below 2^32 is below 2^63.
    i32::try_from((surface * u64::from(per_120) + 60) / 120).ok()
}

/// One scale the compositor tells a window after it opens, kept by the hosts'
/// one rule (`display::scale::ScaleStreak::check`): a value that is a ratio a
/// screen can have replaces the one held, and one that is not is refused and
/// changes nothing, so the window keeps the scale it had, as the Win32 window
/// does at a `WM_DPICHANGED` it refuses. `T` is the number as the protocol
/// carries it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ToldScale<T> {
    held: Option<(T, DevicePixelRatio)>,
    streak: ScaleStreak,
}

impl<T> Default for ToldScale<T> {
    fn default() -> Self {
        Self {
            held: None,
            streak: ScaleStreak::default(),
        }
    }
}

impl<T: Copy> ToldScale<T> {
    /// The compositor told `raw`, which is the ratio `ratio`; `what` names the
    /// event. The refusal to report, with nothing borrowed, when this one
    /// starts a run of them.
    #[must_use = "a refused scale is reported, with nothing borrowed"]
    pub(crate) fn tell(&mut self, raw: T, ratio: f64, what: &'static str) -> Option<RefusedScale> {
        match self.streak.check(ratio, what) {
            Ok(ratio) => {
                self.held = Some((raw, ratio));
                None
            }
            Err(refused) => refused,
        }
    }

    /// The ratio held: the last one told that was a ratio.
    pub(crate) fn ratio(&self) -> Option<DevicePixelRatio> {
        self.held.map(|(_, ratio)| ratio)
    }

    /// The number held, as the protocol carried it.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn raw(&self) -> Option<T> {
        self.held.map(|(raw, _)| raw)
    }
}

impl ToldScale<u32> {
    /// The fraction held, as `wp_fractional_scale_v1` named it.
    pub(crate) fn fractional(&self) -> Option<FractionalScale> {
        self.held
            .map(|(per_120, ratio)| FractionalScale { per_120, ratio })
    }
}

/// What the compositor said of the scale a surface is drawn at, each a ratio
/// a screen can have by its type, and the outputs the surface is on.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct ScaleTold {
    /// `wp_fractional_scale_v1.preferred_scale`.
    pub(crate) fractional: Option<FractionalScale>,
    /// `wl_surface.preferred_buffer_scale`.
    pub(crate) preferred: Option<DevicePixelRatio>,
    /// The outputs the surface is on, whose densest scale is the fallback.
    pub(crate) outputs: OnOutputs,
}

/// The scale a window's buffers are drawn at: the compositor's (the
/// fractional scale, else the preferred one, else the densest output's),
/// fitted so that `drawn`, the logical size of everything drawn at it (the
/// content, and the frame around it where the window draws one), fits the
/// largest surface.
pub(crate) fn buffer_scale(viewported: bool, told: ScaleTold, drawn: Size<f64>) -> BufferScale {
    if !viewported {
        return BufferScale::ONE;
    }
    told.fractional
        .map(BufferScale::of_fraction)
        .or_else(|| told.preferred.or(told.outputs.densest).map(BufferScale::of))
        .unwrap_or(BufferScale::ONE)
        .fitted(drawn)
}

/// Where a window lies as its accessibility bridge places it, when the
/// compositor keeps the window's position to itself: the window at the
/// origin, and the content of `metrics` below the title bar of `header`
/// logical pixels the window draws itself (zero where it draws none), both
/// at the content's scale. `None` where the window and its title bar are
/// taller than a coordinate holds.
pub(crate) fn unplaced_bounds(metrics: WindowMetrics, header: f64) -> Option<ScreenBounds> {
    let content = metrics.physical();
    let header = device_size(Size::new(0.0, header), metrics.scale()).height;
    ScreenBounds::try_new(
        Bounds::new(
            Point::new(0, 0),
            Size::new(content.width, content.height.checked_add(header)?),
        ),
        Bounds::new(Point::new(0, header), content),
    )
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a window holds after the compositor told it `fractional` (each a
    /// numerator over 120) and `preferred` in turn, the densest output it is
    /// on of scale `output`: each event through the hosts' one rule, as the
    /// window's handlers send it.
    fn told(fractional: &[u32], preferred: &[i32], output: Option<f64>) -> ScaleTold {
        let mut held_fractional = ToldScale::default();
        for &numerator in fractional {
            let _ = held_fractional.tell(numerator, f64::from(numerator) / 120.0, "test");
        }
        let mut held_preferred = ToldScale::default();
        for &factor in preferred {
            let _ = held_preferred.tell(factor, f64::from(factor), "test");
        }
        ScaleTold {
            fractional: held_fractional.fractional(),
            preferred: held_preferred.ratio(),
            outputs: OnOutputs {
                first: None,
                densest: output.map(|scale| DevicePixelRatio::try_new(scale).expect("a ratio")),
            },
        }
    }

    /// The fractional scale wins over the whole ones, and each falls back
    /// to the next where the compositor said nothing usable. A scale the
    /// compositor tells that no screen has is refused and the window keeps
    /// the one it held, so its buffer scale does not change.
    #[test]
    fn a_buffer_is_drawn_at_the_scale_the_compositor_prefers() {
        for (case, viewported, told, expected) in [
            ("nothing said", true, told(&[], &[], None), 1.0),
            (
                "a fractional scale",
                true,
                told(&[180], &[2], Some(2.0)),
                1.5,
            ),
            (
                "a whole preferred scale",
                true,
                told(&[], &[2], Some(1.0)),
                2.0,
            ),
            ("the output's", true, told(&[], &[], Some(3.0)), 3.0),
            ("a zero fraction", true, told(&[0], &[2], None), 2.0),
            (
                "a zero preferred scale",
                true,
                told(&[], &[0], Some(1.25)),
                1.25,
            ),
            ("no viewporter", false, told(&[180], &[2], Some(2.0)), 1.0),
            ("a numerator over 120", true, told(&[150], &[], None), 1.25),
            // A compositor names any scale. Past the largest buffer scale
            // and within the range a screen can have, the buffer is drawn at
            // the largest; past the range it is refused, as one the
            // compositor did not say.
            (
                "a fraction past the buffer cap",
                true,
                told(&[30 * 120], &[], None),
                BufferScale::MAX,
            ),
            (
                "a fraction below the smallest falls back to the preferred",
                true,
                told(&[1], &[2], Some(3.0)),
                2.0,
            ),
            (
                "a fraction in the hundreds falls back to the output's",
                true,
                told(&[442 * 120], &[], Some(3.0)),
                3.0,
            ),
            (
                "the largest fraction the protocol carries",
                true,
                told(&[u32::MAX], &[], None),
                1.0,
            ),
            (
                "the largest whole scale the protocol carries",
                true,
                told(&[], &[i32::MAX], None),
                1.0,
            ),
            (
                "a refused fraction keeps the one held",
                true,
                told(&[180, 0], &[2], Some(3.0)),
                1.5,
            ),
            (
                "a fraction past the range keeps the one held",
                true,
                told(&[180, u32::MAX], &[2], Some(3.0)),
                1.5,
            ),
            (
                "a refused preferred scale keeps the one held",
                true,
                told(&[], &[2, 0], Some(3.0)),
                2.0,
            ),
            (
                "a scale told after a refusal is taken",
                true,
                told(&[180, 0, 240], &[], None),
                2.0,
            ),
        ] {
            assert_eq!(
                buffer_scale(viewported, told, Size::new(400.0, 300.0)).get(),
                expected,
                "{case}"
            );
        }
    }

    /// A refused scale is reported once per run of them, and a scale taken
    /// ends the run.
    #[test]
    fn a_run_of_refused_told_scales_is_reported_once() {
        let mut held = ToldScale::default();
        let refused: Vec<bool> = [180, 0, 0, u32::MAX, 240, 0]
            .into_iter()
            .map(|numerator| {
                held.tell(numerator, f64::from(numerator) / 120.0, "test")
                    .is_some()
            })
            .collect();
        assert_eq!(refused, [false, true, false, false, false, true]);
        assert_eq!(held.raw(), Some(240), "the last scale taken is held");
    }

    /// A window publishes what the renderer can draw, whatever the
    /// compositor says. Told a scale past the buffer cap, a 400 by 300 window is
    /// drawn at the largest buffer scale, not 12 000 pixels across. A configure
    /// whose content at the compositor's scale would pass the largest
    /// surface is drawn at the scale that fits it, so the window still
    /// draws and publishes metrics the renderer accepts. With no viewport
    /// to stretch it, a content past the largest surface publishes none, and
    /// no product of a size and a scale overflows or is published
    /// non-finite.
    #[test]
    fn a_window_publishes_what_a_surface_can_be() {
        let fractional = |numerator| told(&[numerator], &[], None);
        let published = |viewported, numerator, (width, height): (f64, f64)| {
            let content = Size::new(width, height);
            metrics(
                content,
                buffer_scale(viewported, fractional(numerator), content),
            )
            .map(|metrics| {
                (
                    metrics.physical().width,
                    metrics.physical().height,
                    metrics.scale().get(),
                )
            })
        };
        let extent = f64::from(MAX_SURFACE_EXTENT);
        let max = MAX_SURFACE_EXTENT.cast_signed();
        for (case, viewported, numerator, content, expected) in [
            (
                "a scale past the buffer cap",
                true,
                30 * 120,
                (400.0, 300.0),
                Some((3_200, 2_400, BufferScale::MAX)),
            ),
            (
                "a window at one",
                true,
                120,
                (400.0, 300.0),
                Some((400, 300, 1.0)),
            ),
            (
                "a fractional scale",
                true,
                180,
                (400.0, 300.0),
                Some((600, 450, 1.5)),
            ),
            (
                // 50 × 138 / 120 is 57.5, which the protocol rounds half away
                // from zero; 50 × (138 / 120.0) is a hair under it in f64.
                "a buffer sized from the numerator, half rounded up",
                true,
                138,
                (50.0, 20.0),
                Some((58, 23, 1.15)),
            ),
            (
                // The surface the viewport is given is 20 × 50; the buffer
                // is sized from it, not from 49.6 × 1.15 (57.04).
                "a buffer sized from the surface side the viewport is given",
                true,
                138,
                (20.0, 49.6),
                Some((23, 58, 1.15)),
            ),
            (
                // 179 / 120 is 1.49...: a hair under the half stays down.
                "a product under the half rounds down",
                true,
                179,
                (1.0, 1.0),
                Some((1, 1, 179.0 / 120.0)),
            ),
            (
                // A side under half a pixel is a surface pixel, as its
                // destination is: 3 buffer pixels at 360 / 120.
                "a side under half a pixel is one surface pixel",
                true,
                360,
                (0.4, 1.0),
                Some((3, 3, 3.0)),
            ),
            (
                "the widest content at the largest scale",
                true,
                960,
                (extent / BufferScale::MAX, 300.0),
                Some((max, 2_400, BufferScale::MAX)),
            ),
            (
                "a configure past the largest surface at the largest scale",
                true,
                960,
                (4_096.0, 1_024.0),
                Some((max, 4_096, 4.0)),
            ),
            (
                "a configure past the largest surface at one",
                true,
                120,
                (32_768.0, 100.0),
                Some((max, 50, 0.5)),
            ),
            (
                "a configure past the largest surface with no viewport",
                false,
                120,
                (extent + 1.0, 300.0),
                None,
            ),
            (
                "the longest content the smallest ratio fits",
                true,
                120,
                (extent / DevicePixelRatio::MIN.get(), 1.0),
                Some((max, 1, DevicePixelRatio::MIN.get())),
            ),
            (
                "a configure too long to fit at the smallest ratio",
                true,
                120,
                (1e6, 1.0),
                None,
            ),
            (
                "the largest configure at the largest scale",
                true,
                960,
                (f64::from(i32::MAX), f64::from(i32::MAX)),
                None,
            ),
            ("a size that is none", true, 120, (0.0, 300.0), None),
            (
                "a size that is not finite",
                true,
                120,
                (f64::NAN, 300.0),
                None,
            ),
        ] {
            assert_eq!(
                published(viewported, numerator, content),
                expected,
                "{case}"
            );
        }
    }

    /// The bridge of a window the compositor does not place puts it at the
    /// origin and its content below the title bar the window draws itself,
    /// in the device pixels the tree's nodes are laid out in.
    #[test]
    fn an_unplaced_window_has_its_content_below_its_own_title_bar() {
        let bounds = |x, y, width, height| Bounds::new(Point::new(x, y), Size::new(width, height));
        for (case, metrics, header, outer, content) in [
            (
                "no title bar of its own",
                WindowMetrics::from_logical(Size::new(400.0, 300.0), DevicePixelRatio::ONE),
                0.0,
                bounds(0, 0, 400, 300),
                bounds(0, 0, 400, 300),
            ),
            (
                "its own title bar at a fractional scale",
                WindowMetrics::from_logical(
                    Size::new(400.0, 300.0),
                    DevicePixelRatio::try_new(1.5).expect("a ratio in range"),
                ),
                37.0,
                bounds(0, 0, 600, 506),
                bounds(0, 56, 600, 450),
            ),
        ] {
            let metrics = metrics.expect("a window's metrics");
            assert_eq!(
                unplaced_bounds(metrics, header),
                ScreenBounds::try_new(outer, content).ok(),
                "{case}"
            );
        }
    }
}
