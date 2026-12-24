//! What a Linux display protocol hands the snapshot, and the step that gives
//! each output its id.
//!
//! Both protocol models (`wayland_model`, `x11_model`, each built with its
//! feature) end in a list of [`OutputView`]s; this
//! module turns that list into [`DisplayDescription`]s. An output the protocol keys
//! gets the id of its key; an output it cannot key gets one fresh id that stays
//! its own while the native object it stands for exists.

use rustc_hash::FxHashMap;

#[cfg(any(feature = "x11", test))]
use flui_foundation::geometry::{Bounds, Point, Size};
use flui_foundation::geometry::{DevicePixelRatio, QuarterTurns};
use flui_platform::{
    CapabilityAbsence, DesktopOrigin, DisplayBounds, DisplayColor, DisplayDescription, DisplayId,
    DisplayKey, RefreshPeriod, SubpixelOrder,
};

/// Which way the stripes of a panel's pixels run: the clockwise turn that brings a panel with red
/// on the left, then green, then blue, to them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct StripeDirection(QuarterTurns);

impl StripeDirection {
    /// Red on the left.
    pub(crate) const RGB: Self = Self(QuarterTurns::Zero);
    /// Red at the top.
    pub(crate) const VERTICAL_RGB: Self = Self(QuarterTurns::One);
    /// Blue on the left.
    pub(crate) const BGR: Self = Self(QuarterTurns::Two);
    /// Blue at the top.
    pub(crate) const VERTICAL_BGR: Self = Self(QuarterTurns::Three);

    /// The order the user sees on such a panel stood `turned` clockwise, with its picture
    /// `mirrored` from left to right: `None` where the stripes lie one above another.
    pub(crate) fn seen(self, turned: QuarterTurns, mirrored: bool) -> Option<SubpixelOrder> {
        let red_on_the_left = match QuarterTurns::from_int(self.0.as_int() + turned.as_int()) {
            QuarterTurns::Zero => true,
            QuarterTurns::Two => false,
            QuarterTurns::One | QuarterTurns::Three => return None,
        };
        Some(if red_on_the_left == mirrored {
            SubpixelOrder::Bgr
        } else {
            SubpixelOrder::Rgb
        })
    }
}

/// How an output is told apart from the others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Identity {
    /// The protocol names the output: the same key is the same display for as
    /// long as the registry lives, across a replug.
    Keyed(DisplayKey),
    /// The protocol has no stable name for it (a `wl_output` older than
    /// version 4). `slot` is the number of the native object, which lives as
    /// long as the output does; the output keeps one id for that long and a
    /// new object is a new display.
    Fresh { slot: u32 },
}

/// One output, as a protocol model describes it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OutputView {
    pub identity: Identity,
    /// The numbers a window backend names this output by: the global name of a
    /// `wl_output`, the CRTCs of an X11 monitor.
    pub natives: Vec<u32>,
    pub name: String,
    /// Where the output sits in the protocol's desktop: device pixels on X11,
    /// the compositor's logical units on Wayland.
    pub origin: DesktopOrigin,
    /// Its extent and usable area in its own logical pixels.
    pub bounds: DisplayBounds,
    pub scale_factor: DevicePixelRatio,
    pub refresh_period: Option<RefreshPeriod>,
    pub is_primary: bool,
    /// What names the output again after a restart; see
    /// [`DisplayDescription::persistent_key`].
    pub persistent_key: Option<String>,
    /// The output's colour, or why the protocol gives none; see
    /// [`DisplayDescription::color`].
    pub color: Result<DisplayColor, CapabilityAbsence>,
    /// The stripes of its pixels as the user sees them; see
    /// [`DisplayDescription::subpixels`].
    pub subpixels: Result<Option<SubpixelOrder>, CapabilityAbsence>,
}

/// The numbers one display answers to, with its id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NativeIds {
    pub natives: Vec<u32>,
    pub id: DisplayId,
}

/// The displays of one resolved sample, and which native numbers belong to
/// which of them.
#[derive(Debug)]
pub(crate) struct Resolved {
    pub displays: Vec<DisplayDescription>,
    pub natives: Vec<NativeIds>,
}

/// The ids handed to outputs that have no key, by the slot of their native
/// object.
#[derive(Debug, Default)]
pub(crate) struct FreshIds {
    issued: FxHashMap<u32, DisplayId>,
}

impl FreshIds {
    /// Give every view an id through `mint`, which maps a key to its id and is
    /// `None` once the id space is used up (that output is then left out).
    ///
    /// A [`Identity::Fresh`] output keeps the id it was first given while its
    /// slot stays in the list; a slot that left the list is forgotten, so a
    /// later object with the same number is a new display.
    pub(crate) fn resolve(
        &mut self,
        views: &[OutputView],
        mut mint: impl FnMut(&DisplayKey) -> Option<DisplayId>,
    ) -> Resolved {
        self.issued.retain(|slot, _| {
            views
                .iter()
                .any(|view| view.identity == Identity::Fresh { slot: *slot })
        });
        let mut displays = Vec::with_capacity(views.len());
        let mut natives = Vec::with_capacity(views.len());
        for view in views {
            let id = match &view.identity {
                Identity::Keyed(key) => mint(key),
                Identity::Fresh { slot } => self.issued.get(slot).copied().or_else(|| {
                    let id = mint(&DisplayKey::Unkeyed)?;
                    self.issued.insert(*slot, id);
                    Some(id)
                }),
            };
            let Some(id) = id else { continue };
            let mut info = DisplayDescription::new(
                id,
                view.name.clone(),
                view.origin,
                view.bounds,
                view.scale_factor,
            )
            .with_primary(view.is_primary)
            .with_color(view.color)
            .with_subpixels(view.subpixels);
            info.refresh_period = view.refresh_period;
            info.persistent_key.clone_from(&view.persistent_key);
            displays.push(info);
            natives.push(NativeIds {
                natives: view.natives.clone(),
                id,
            });
        }
        Resolved { displays, natives }
    }
}

/// The display a native number belongs to: a window names its monitor by the
/// number its host gives it, and any of a display's numbers answers (a tiled X11
/// monitor has several CRTCs).
#[cfg(any(wayland_host, test))]
pub(crate) fn display_of_native_number(natives: &[NativeIds], native: u32) -> Option<DisplayId> {
    natives
        .iter()
        .find(|ids| ids.natives.contains(&native))
        .map(|ids| ids.id)
}

/// The overlap of two rectangles, `None` when they share no area. Computed in
/// 64 bits, so rectangles at the edge of the `i32` range do not overflow.
#[cfg(any(feature = "x11", test))]
pub(crate) fn intersection(a: Bounds<i32>, b: Bounds<i32>) -> Option<Bounds<i32>> {
    let edge = |origin: i32, extent: i32| i64::from(origin) + i64::from(extent);
    let left = i64::from(a.origin.x.max(b.origin.x));
    let top = i64::from(a.origin.y.max(b.origin.y));
    let right = edge(a.origin.x, a.size.width).min(edge(b.origin.x, b.size.width));
    let bottom = edge(a.origin.y, a.size.height).min(edge(b.origin.y, b.size.height));
    if right <= left || bottom <= top {
        return None;
    }
    // Both ends lie inside `a`, which is an `i32` rectangle.
    let to_i32 = |value: i64| i32::try_from(value).ok();
    Some(Bounds::new(
        Point::new(to_i32(left)?, to_i32(top)?),
        Size::new(to_i32(right - left)?, to_i32(bottom - top)?),
    ))
}

#[cfg(test)]
mod tests {
    use flui_platform::DisplayRegistry;

    use super::*;

    fn view(identity: Identity, name: &str) -> OutputView {
        let bounds = DisplayBounds::whole(flui_foundation::geometry::Size::new(1920.0, 1080.0))
            .expect("a display");
        OutputView {
            identity,
            natives: vec![1],
            name: name.into(),
            origin: DesktopOrigin::default(),
            bounds,
            scale_factor: DevicePixelRatio::ONE,
            refresh_period: None,
            is_primary: false,
            persistent_key: None,
            color: Err(CapabilityAbsence::NOT_YET_ON_THIS_HOST),
            subpixels: Err(CapabilityAbsence::NOT_ON_THIS_DEVICE),
        }
    }

    fn mint_with(registry: &DisplayRegistry) -> impl FnMut(&DisplayKey) -> Option<DisplayId> + '_ {
        move |key| registry.mint(key).ok()
    }

    #[test]
    fn stripes_turn_with_the_panel_they_are_on() {
        use QuarterTurns::{One, Three, Two, Zero};
        use SubpixelOrder::{Bgr, Rgb};
        for (panel, turned, mirrored, seen) in [
            (StripeDirection::RGB, Zero, false, Some(Rgb)),
            (StripeDirection::RGB, Zero, true, Some(Bgr)),
            (StripeDirection::RGB, One, false, None),
            (StripeDirection::RGB, Two, false, Some(Bgr)),
            (StripeDirection::RGB, Two, true, Some(Rgb)),
            (StripeDirection::BGR, Zero, false, Some(Bgr)),
            (StripeDirection::BGR, Two, false, Some(Rgb)),
            (StripeDirection::BGR, Three, true, None),
            // Red at the top, and the top is on the right after a clockwise quarter.
            (StripeDirection::VERTICAL_RGB, One, false, Some(Bgr)),
            (StripeDirection::VERTICAL_RGB, Three, false, Some(Rgb)),
            (StripeDirection::VERTICAL_BGR, One, false, Some(Rgb)),
            (StripeDirection::VERTICAL_BGR, Zero, true, None),
        ] {
            assert_eq!(
                panel.seen(turned, mirrored),
                seen,
                "{panel:?} turned {turned:?}, mirrored: {mirrored}"
            );
        }
    }

    #[test]
    fn a_fresh_output_keeps_its_id_while_its_slot_lives() {
        let registry = DisplayRegistry::new();
        let mut fresh = FreshIds::default();
        let views = [view(Identity::Fresh { slot: 7 }, "a")];
        let first = fresh.resolve(&views, mint_with(&registry));
        let again = fresh.resolve(&views, mint_with(&registry));
        assert_eq!(first.displays[0].id, again.displays[0].id);

        // The object goes away and a new one arrives: a new display.
        fresh.resolve(&[], mint_with(&registry));
        let replaced = fresh.resolve(&views, mint_with(&registry));
        assert_ne!(first.displays[0].id, replaced.displays[0].id);
    }

    #[test]
    fn two_fresh_outputs_are_two_displays() {
        let registry = DisplayRegistry::new();
        let mut fresh = FreshIds::default();
        let views = [
            view(Identity::Fresh { slot: 1 }, "a"),
            view(Identity::Fresh { slot: 2 }, "a"),
        ];
        let resolved = fresh.resolve(&views, mint_with(&registry));
        assert_eq!(resolved.displays.len(), 2);
        assert_ne!(resolved.displays[0].id, resolved.displays[1].id);
    }

    #[test]
    fn an_output_without_an_id_is_left_out() {
        let mut fresh = FreshIds::default();
        let views = [view(Identity::Fresh { slot: 1 }, "a")];
        let resolved = fresh.resolve(&views, |_| None);
        assert_eq!(resolved.displays, []);
        assert_eq!(resolved.natives, []);
    }

    #[test]
    fn intersection_does_not_overflow_at_the_edge_of_the_range() {
        // Both right edges (4e9 and 2.5e9) are past `i32::MAX`.
        let far = Bounds::new(Point::new(2_000_000_000, 0), Size::new(2_000_000_000, 10));
        let other = Bounds::new(Point::new(1_000_000_000, 0), Size::new(1_500_000_000, 10));
        let overlap = intersection(far, other).expect("they overlap");
        assert_eq!(overlap.origin.x, 2_000_000_000);
        assert_eq!(overlap.size.width, 500_000_000);
        let apart = Bounds::new(Point::new(100, 0), Size::new(10, 10));
        assert!(intersection(Bounds::new(Point::new(0, 0), Size::new(10, 10)), apart).is_none());
    }
}
