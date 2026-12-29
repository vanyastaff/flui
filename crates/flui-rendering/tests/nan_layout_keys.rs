//! A layout value that holds NaN is equal to itself, as `Eq` promises and as its `Hash` already
//! treats it, so it is found again as a map key; a value that differs in any one field is still
//! a different value (#4761).

use std::hash::Hash;

use rustc_hash::FxHashSet;

use flui_foundation::geometry::Offset;
use flui_rendering::constraints::{
    AxisDirection, BoxConstraints, GrowthDirection, SliverConstraints, SliverGeometry,
};
use flui_rendering::parent_data::{
    BoxParentData, FlexFit, FlexParentData, HorizontalInsets, SliverParentData,
    SliverPhysicalParentData, StackParentData,
};
use flui_rendering::view::ScrollDirection;

/// `value` is equal to a copy of itself, and a set keeps one of the two.
fn is_one_key<T: Clone + Eq + Hash + std::fmt::Debug>(value: &T) {
    assert_eq!(value, &value.clone());
    let set: FxHashSet<T> = [value.clone(), value.clone()].into_iter().collect();
    assert_eq!(set.len(), 1, "{value:?}");
}

/// Builds the value with every float NaN, and again with float `changed` set to 1.0 instead:
/// the first is one key, and the two differ.
fn every_float_counts<T: Clone + Eq + Hash + std::fmt::Debug, const N: usize>(
    build: impl Fn([f64; N]) -> T,
) {
    let all_nan = build([f64::NAN; N]);
    is_one_key(&all_nan);
    for changed in 0..N {
        let mut floats = [f64::NAN; N];
        floats[changed] = 1.0;
        assert_ne!(build(floats), all_nan, "float {changed}");
    }
}

#[test]
fn box_constraints_holding_nan_are_one_key() {
    every_float_counts(|[a, b, c, d]| BoxConstraints::new(a, b, c, d));
    assert_eq!(
        BoxConstraints::tight_for(Some(0.0), None),
        BoxConstraints::tight_for(Some(-0.0), None)
    );
}

#[test]
fn sliver_constraints_holding_nan_are_one_key() {
    let build = |[a, b, c, d, e, f, g, h]: [f64; 8]| {
        SliverConstraints::new(
            AxisDirection::TopToBottom,
            GrowthDirection::Forward,
            ScrollDirection::Idle,
            a,
            b,
            c,
            d,
            e,
            AxisDirection::LeftToRight,
            f,
            g,
            h,
        )
    };
    every_float_counts(build);
    let base = build([f64::NAN; 8]);
    let mut other = base;
    other.axis_direction = AxisDirection::BottomToTop;
    assert_ne!(other, base, "axis direction");
    let mut other = base;
    other.growth_direction = GrowthDirection::Reverse;
    assert_ne!(other, base, "growth direction");
    let mut other = base;
    other.user_scroll_direction = ScrollDirection::Forward;
    assert_ne!(other, base, "scroll direction");
    let mut other = base;
    other.cross_axis_direction = AxisDirection::RightToLeft;
    assert_ne!(other, base, "cross axis direction");
}

#[test]
fn sliver_geometry_holding_nan_is_one_key() {
    // `new` sets `visible` from the paint extent; it is held at `false` here so that only the
    // float under test differs, and tested on its own below.
    let build = |[a, b, c, d, e, f, g, h, i, j, k]: [f64; 11]| {
        let mut geometry = SliverGeometry::new(a, b, c)
            .with_layout_extent(d)
            .with_max_paint_extent(e)
            .with_max_scroll_obstruction(f)
            .with_pinned_extent(k)
            .with_cross_axis_extent(g)
            .with_hit_test_extent(h)
            .with_scroll_offset_correction(i)
            .with_cache_extent(j);
        geometry.visible = false;
        geometry
    };
    every_float_counts(build);
    let base = build([f64::NAN; 11]);
    assert_ne!(base.with_visual_overflow(true), base, "visual overflow");
    let mut hidden = base;
    hidden.visible = !base.visible;
    assert_ne!(hidden, base, "visible");
    let mut no_cross = base;
    no_cross.cross_axis_extent = None;
    assert_ne!(no_cross, base, "cross axis extent absent");
    assert_ne!(base, no_cross, "cross axis extent absent, other side");
    let mut no_correction = base;
    no_correction.scroll_offset_correction = None;
    assert_ne!(no_correction, base, "correction absent");
    is_one_key(&no_correction);
}

#[test]
fn box_parent_data_holding_nan_is_one_key() {
    every_float_counts(|[dx, dy]| BoxParentData::new(Offset::new(dx, dy)));
    every_float_counts(|[dx, dy]| SliverPhysicalParentData::new(Offset::new(dx, dy)));
    every_float_counts(|[offset]| SliverParentData::new(offset));
}

#[test]
fn flex_parent_data_holding_nan_is_one_key() {
    let build =
        |[dx, dy]: [f64; 2]| FlexParentData::new(Offset::new(dx, dy), Some(1), FlexFit::Tight);
    every_float_counts(build);
    let base = build([f64::NAN; 2]);
    assert_ne!(base.clone().with_flex(Some(2)), base, "flex");
    assert_ne!(base.clone().with_fit(FlexFit::Loose), base, "fit");
}

#[test]
fn stack_parent_data_holding_nan_is_one_key() {
    let build = |horizontal: fn(f64, f64) -> HorizontalInsets| {
        move |[dx, dy, top, bottom, first, second, width, height]: [f64; 8]| {
            let mut data = StackParentData::new()
                .with_top(top)
                .with_bottom(bottom)
                .with_horizontal(horizontal(first, second))
                .with_width(width)
                .with_height(height);
            data.offset = Offset::new(dx, dy);
            data
        }
    };
    let physical = |left, right| HorizontalInsets::Physical {
        left: Some(left),
        right: Some(right),
    };
    let directional = |start, end| HorizontalInsets::Directional {
        start: Some(start),
        end: Some(end),
    };
    every_float_counts(build(physical));
    every_float_counts(build(directional));
    let as_physical = build(physical)([f64::NAN; 8]);
    let as_directional = build(directional)([f64::NAN; 8]);
    assert_ne!(
        as_physical, as_directional,
        "physical against directional insets"
    );
    assert_ne!(
        as_directional, as_physical,
        "directional against physical insets"
    );
    let mut absent = as_physical.clone();
    absent.top = None;
    assert_ne!(absent, as_physical, "top absent");
    is_one_key(&StackParentData::new());
}
