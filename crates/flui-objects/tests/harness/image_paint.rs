//! Rows of `RenderImage` (`crates/flui-objects/src/image/render_image.rs`): what it answers
//! before its image resolves, what its colour, blend mode, inversion and opacity setters mark,
//! the one colour filter its tint and inversion draw with, how a
//! decode reduced below its source lays out and draws, a nine-slice of one included, and what
//! its layout writes to its `DisplayDemand`. The pixels those properties paint are held by the
//! facade's `image_paint_readback` rows.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::geometry::{Rect, Size};
use flui_objects::{DisplayDemand, RenderImage};
use flui_painting::DrawOp;
use flui_painting::paint::{BlendMode, ColorFilter, ColorMatrix, FilterQuality, Image};
use flui_painting::styling::Color;
use flui_painting::{Alignment, BoxFit, ImagePlacement};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::testing::{BoxQueryRun, Probe, RenderTester, box_node};

/// A `RenderImage` with no image yet answers finite intrinsics, a finite dry layout and a
/// finite size under unbounded constraints, whether it reserves no space (what the `Image`
/// widget mounts while its provider loads), reserves its natural size, has one extent forced,
/// or has a scale small enough that its natural size passes `f64::MAX`.
pub(super) fn harness_image_intrinsics_are_finite_before_the_image_resolves() {
    let placement = ImagePlacement::fitted(BoxFit::Contain, Alignment::CENTER);
    let unbounded = BoxConstraints::new(0.0, f64::INFINITY, 0.0, f64::INFINITY);
    let placeholder = || RenderImage::new(Size::ZERO, placement);
    let reserved = || RenderImage::new(Size::new(40.0, 20.0), placement);
    let cases: [(&str, RenderImage, Size); 5] = [
        ("no space reserved", placeholder(), Size::ZERO),
        (
            "its natural size reserved",
            reserved(),
            Size::new(40.0, 20.0),
        ),
        (
            "its width forced",
            {
                let mut image = reserved();
                let _ = image.set_width(Some(60.0));
                image
            },
            Size::new(60.0, 30.0),
        ),
        (
            "its height forced, no space reserved",
            {
                let mut image = placeholder();
                let _ = image.set_height(Some(25.0));
                image
            },
            Size::new(0.0, 25.0),
        ),
        (
            "a scale that overflows its natural size",
            {
                let mut image = reserved();
                let _ = image.set_scale(f64::from_bits(1));
                image
            },
            Size::new(f64::MAX, f64::MAX / 2.0),
        ),
    ];
    for (case, image, laid_out) in cases {
        let mut run = RenderTester::mount(box_node(image))
            .with_constraints(unbounded)
            .run_layout();
        let root = run.root();
        assert_eq!(run.box_geometry(root), laid_out, "{case}: laid out");
        assert_eq!(
            run.dry_layout(root, unbounded),
            laid_out,
            "{case}: the dry layout is the layout"
        );
        for extent in [0.0, 50.0, f64::INFINITY] {
            for (query, value) in [
                ("min width", run.min_intrinsic_width(root, extent)),
                ("max width", run.max_intrinsic_width(root, extent)),
                ("min height", run.min_intrinsic_height(root, extent)),
                ("max height", run.max_intrinsic_height(root, extent)),
            ] {
                assert!(
                    value.is_finite() && value >= 0.0,
                    "{case}: {query} at a cross extent of {extent} is {value}"
                );
            }
        }
        assert_eq!(
            run.max_intrinsic_width(root, f64::INFINITY),
            laid_out.width,
            "{case}: the max intrinsic width at an unbounded height is the laid-out width"
        );
        assert_eq!(
            run.max_intrinsic_height(root, f64::INFINITY),
            laid_out.height,
            "{case}: the max intrinsic height at an unbounded width is the laid-out height"
        );
    }
}

/// The colour, its blend mode, the inversion and the opacity each mark paint and nothing else when they
/// change, and nothing when set to the value already held: the opacity compares after it is
/// clamped, so an out-of-range or NaN opacity that clamps to the held one is no change.
pub(super) fn harness_image_paint_properties_mark_paint_only_on_a_change() {
    let mut image = RenderImage::new(
        Size::new(40.0, 20.0),
        ImagePlacement::fitted(BoxFit::Contain, Alignment::CENTER),
    );
    let paint = RenderUpdateImpact::PAINT;
    let none = RenderUpdateImpact::NONE;
    /// One setter call on the image, returning the impact it marks.
    type Set = fn(&mut RenderImage) -> RenderUpdateImpact;
    assert_eq!(image.filter_quality(), FilterQuality::Low);
    let steps: [(&str, Set, RenderUpdateImpact); 23] = [
        ("no colour, as held", |image| image.set_color(None), none),
        (
            "a colour",
            |image| image.set_color(Some(Color::GREEN)),
            paint,
        ),
        (
            "the same colour",
            |image| image.set_color(Some(Color::GREEN)),
            none,
        ),
        (
            "another colour",
            |image| image.set_color(Some(Color::RED)),
            paint,
        ),
        ("no colour", |image| image.set_color(None), paint),
        (
            "the default mode, as held",
            |image| image.set_color_blend_mode(BlendMode::SrcIn),
            none,
        ),
        (
            "another mode",
            |image| image.set_color_blend_mode(BlendMode::Modulate),
            paint,
        ),
        (
            "the same mode",
            |image| image.set_color_blend_mode(BlendMode::Modulate),
            none,
        ),
        (
            "not inverted, as held",
            |image| image.set_invert_colors(false),
            none,
        ),
        ("inverted", |image| image.set_invert_colors(true), paint),
        (
            "inverted again",
            |image| image.set_invert_colors(true),
            none,
        ),
        (
            "not inverted",
            |image| image.set_invert_colors(false),
            paint,
        ),
        (
            "full opacity, as held",
            |image| image.set_opacity(1.0),
            none,
        ),
        (
            "an opacity above one, clamped to the held one",
            |image| image.set_opacity(2.0),
            none,
        ),
        ("half opacity", |image| image.set_opacity(0.5), paint),
        ("the same opacity", |image| image.set_opacity(0.5), none),
        ("zero opacity", |image| image.set_opacity(0.0), paint),
        (
            "NaN, which is zero",
            |image| image.set_opacity(f64::NAN),
            none,
        ),
        (
            "default filter quality, as held",
            |image| image.set_filter_quality(FilterQuality::Low),
            none,
        ),
        (
            "Medium filter quality",
            |image| image.set_filter_quality(FilterQuality::Medium),
            paint,
        ),
        (
            "the same Medium filter quality",
            |image| image.set_filter_quality(FilterQuality::Medium),
            none,
        ),
        (
            "High filter quality",
            |image| image.set_filter_quality(FilterQuality::High),
            paint,
        ),
        (
            "None filter quality",
            |image| image.set_filter_quality(FilterQuality::None),
            paint,
        ),
    ];
    for (step, set, expected) in steps {
        assert_eq!(set(&mut image), expected, "{step}");
    }
}

/// Pixels of `width` by `height`, opaque red.
fn pixels(width: u32, height: u32) -> Image {
    Image::from_rgba8(
        width,
        height,
        [255, 0, 0, 255].repeat((width * height) as usize),
    )
}

/// A `RenderImage` drawing a reduced decode lays out, answers its dry layout and its intrinsics
/// at the source's size, as the full decode does, and draws the whole of its pixels over the
/// rectangle the full source fills (ADR-0422 §6), for a fit that letterboxes, one that crops
/// and one that stretches.
pub(super) fn harness_image_lays_out_by_its_source_and_draws_its_pixels_over_it() {
    let source = Size::new(400.0, 300.0);
    for fit in [BoxFit::Contain, BoxFit::Cover, BoxFit::Fill] {
        let placement = ImagePlacement::fitted(fit, Alignment::CENTER);
        let full = RenderImage::from_image(pixels(400, 300), placement);
        let mut reduced = RenderImage::new(source, placement);
        assert_eq!(
            reduced.set_image(Some(pixels(100, 75))),
            RenderUpdateImpact::PAINT,
            "{fit:?}: new pixels repaint and keep the box"
        );
        assert_eq!(reduced.source_size(), source);
        for constraints in [
            BoxConstraints::new(0.0, f64::INFINITY, 0.0, f64::INFINITY),
            BoxConstraints::loose(Size::new(200.0, 50.0)),
            BoxConstraints::tight(Size::new(50.0, 50.0)),
        ] {
            let mut runs = [full.clone(), reduced.clone()].map(|image| {
                RenderTester::mount(box_node(image))
                    .with_constraints(constraints)
                    .run_frame()
            });
            let answers = runs.each_mut().map(|run| {
                let root = run.root();
                (
                    run.box_geometry(root),
                    run.dry_layout(root, constraints),
                    [0.0, 30.0, f64::INFINITY].map(|extent| {
                        [
                            run.min_intrinsic_width(root, extent),
                            run.max_intrinsic_width(root, extent),
                            run.min_intrinsic_height(root, extent),
                            run.max_intrinsic_height(root, extent),
                        ]
                    }),
                )
            });
            assert_eq!(
                answers[0], answers[1],
                "{fit:?} under {constraints:?}: the reduced decode answers as the full one"
            );
            let [full_draws, reduced_draws] = runs.map(|run| image_regions(&run));
            assert_eq!(full_draws.len(), 1, "{fit:?}: {full_draws:?}");
            assert_eq!(reduced_draws.len(), 1, "{fit:?}: {reduced_draws:?}");
            let ((full_src, full_dst), (reduced_src, reduced_dst)) =
                (full_draws[0], reduced_draws[0]);
            assert_eq!(
                reduced_dst, full_dst,
                "{fit:?} under {constraints:?}: drawn where the source is"
            );
            // The source region of the reduced pixels is the full one, scaled per axis.
            let scaled = Rect::from_ltrb(
                full_src.left() / 4.0,
                full_src.top() / 4.0,
                full_src.right() / 4.0,
                full_src.bottom() / 4.0,
            );
            for (reduced_edge, scaled_edge) in [
                (reduced_src.left(), scaled.left()),
                (reduced_src.top(), scaled.top()),
                (reduced_src.right(), scaled.right()),
                (reduced_src.bottom(), scaled.bottom()),
            ] {
                assert!(
                    (reduced_edge - scaled_edge).abs() < 1e-9,
                    "{fit:?} under {constraints:?}: {reduced_src:?} samples what {full_src:?} \
                     does of the source"
                );
            }
        }
    }
}

/// The image regions a run drew, as source and destination rectangles.
fn image_regions(run: &flui_rendering::testing::FrameRun) -> Vec<(Rect, Rect)> {
    run.draw_list()
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::ImageRegion { region, .. } => {
                let placed = command.payload(*region);
                Some((placed.src, placed.dst))
            }
            _ => None,
        })
        .collect()
}

/// A nine-slice whose `center` is in source pixels draws a decode reduced by non-uniform
/// steps (337 by 253 of a 400 by 300 source) as the full decode does: the same nine
/// destinations, and each source rectangle the full one scaled by the pixels' share of the
/// source on its axis, the far edges landing on the pixels' own extent (ADR-0422 §6).
/// `paint_rect_in` answers the box for both.
pub(super) fn harness_image_slices_a_reduced_decode_at_its_scaled_centre() {
    let source = Size::new(400.0, 300.0);
    let placement = ImagePlacement::sliced(Rect::from_ltrb(40.0, 30.0, 360.0, 270.0));
    let full = RenderImage::from_image(pixels(400, 300), placement);
    let mut reduced = RenderImage::new(source, placement);
    let _ = reduced.set_image(Some(pixels(337, 253)));
    let box_size = Size::new(500.0, 200.0);
    for image in [&full, &reduced] {
        assert_eq!(
            image.paint_rect_in(box_size),
            Some(Rect::from_ltrb(0.0, 0.0, 500.0, 200.0))
        );
    }
    let [full_regions, reduced_regions] = [full, reduced].map(|image| {
        image_regions(
            &RenderTester::mount(box_node(image))
                .with_size(box_size)
                .run_frame(),
        )
    });
    assert_eq!(full_regions.len(), 9, "{full_regions:#?}");
    assert_eq!(reduced_regions.len(), 9, "{reduced_regions:#?}");
    let (share_x, share_y) = (337.0 / 400.0, 253.0 / 300.0);
    for ((full_src, full_dst), (reduced_src, reduced_dst)) in
        full_regions.into_iter().zip(reduced_regions)
    {
        for (reduced_edge, full_edge) in [
            (reduced_dst.left(), full_dst.left()),
            (reduced_dst.right(), full_dst.right()),
            (reduced_dst.top(), full_dst.top()),
            (reduced_dst.bottom(), full_dst.bottom()),
        ] {
            assert!(
                (reduced_edge - full_edge).abs() < 1e-9,
                "{reduced_dst:?} lands where {full_dst:?} does"
            );
        }
        for (reduced_edge, full_edge, share) in [
            (reduced_src.left(), full_src.left(), share_x),
            (reduced_src.right(), full_src.right(), share_x),
            (reduced_src.top(), full_src.top(), share_y),
            (reduced_src.bottom(), full_src.bottom(), share_y),
        ] {
            assert!(
                (reduced_edge - full_edge * share).abs() < 1e-9,
                "{reduced_src:?} samples what {full_src:?} does of the source"
            );
        }
        assert!(reduced_src.right() <= 337.0 && reduced_src.bottom() <= 253.0);
    }
}

/// The box `RenderImage::box_size` answers for folded constraints is the box `compute_size`
/// takes once the forced extents are folded in.
pub(super) fn harness_image_box_size_is_the_box_its_layout_takes() {
    let mut image = RenderImage::new(
        Size::new(400.0, 300.0),
        ImagePlacement::fitted(BoxFit::Contain, Alignment::CENTER),
    );
    let _ = image.set_scale(2.0);
    let _ = image.set_width(Some(50.0));
    let parent = BoxConstraints::loose(Size::new(120.0, 120.0));
    assert_eq!(
        RenderImage::box_size(
            &parent.tighten(Some(50.0), None),
            Size::new(400.0, 300.0),
            2.0
        ),
        image.compute_size(&parent),
    );
    assert_eq!(image.compute_size(&parent), Size::new(50.0, 37.5));
    assert_eq!(
        RenderImage::box_size(&parent, Size::new(400.0, 300.0), 2.0),
        Size::new(120.0, 90.0),
        "unfolded, the box is the source's logical size bounded by the parent"
    );
}

/// A layout writes its folded constraints to the image's `DisplayDemand` and wakes it when they
/// differ from the last ones written; a layout under the same ones, a dry layout and an
/// intrinsic query wake nothing. A change written while no wake is installed is delivered by
/// the next layout once one is (ADR-0422 §1).
pub(super) fn harness_image_writes_its_folded_constraints_to_its_display_demand() {
    let demand = DisplayDemand::new();
    let mut image = RenderImage::new(
        Size::new(400.0, 300.0),
        ImagePlacement::fitted(BoxFit::Contain, Alignment::CENTER),
    );
    assert_eq!(
        image.set_display_demand(Some(demand.clone())),
        RenderUpdateImpact::LAYOUT
    );
    assert_eq!(
        image.set_display_demand(Some(demand.clone())),
        RenderUpdateImpact::NONE,
        "the same record"
    );
    let parent = BoxConstraints::loose(Size::new(200.0, 100.0));
    let mut run = RenderTester::mount(box_node(image))
        .with_constraints(parent)
        .run_layout();
    let root = run.root();
    assert_eq!(
        demand.constraints(),
        Some(parent),
        "written with no wake installed"
    );

    let wakes = Rc::new(Cell::new(0_u32));
    let counted = Rc::clone(&wakes);
    demand.set_wake(Some(Rc::new(move || counted.set(counted.get() + 1))));
    run.update::<RenderImage>(root, |_| {});
    run.relayout();
    assert_eq!(wakes.get(), 1, "the change written before the wake is owed");

    run.update::<RenderImage>(root, |_| {});
    run.relayout();
    let _ = run.dry_layout(root, BoxConstraints::tight(Size::new(10.0, 10.0)));
    let _ = run.max_intrinsic_width(root, 20.0);
    assert_eq!(
        wakes.get(),
        1,
        "the same constraints, a dry layout and a query"
    );
    assert_eq!(demand.constraints(), Some(parent));

    run.update::<RenderImage>(root, |image| {
        let _ = image.set_width(Some(80.0));
    });
    run.relayout();
    assert_eq!(
        wakes.get(),
        2,
        "the forced width folds into new constraints"
    );
    assert_eq!(demand.constraints(), Some(parent.tighten(Some(80.0), None)));

    run.update::<RenderImage>(root, |image| {
        assert_eq!(
            image.set_display_demand(None),
            RenderUpdateImpact::LAYOUT,
            "removing the record lays out again"
        );
        let _ = image.set_width(Some(60.0));
    });
    run.relayout();
    assert_eq!(wakes.get(), 2, "a removed record is not written");
    assert_eq!(demand.constraints(), Some(parent.tighten(Some(80.0), None)));
}

/// A paint marks the image's `DisplayDemand` painted and wakes it at the first paint, with no
/// pixels held yet; a layout alone leaves it unpainted, as a sliver leaves a child it lays out in
/// its cache extent (ADR-0431).
pub(super) fn harness_image_marks_its_display_demand_painted_at_its_first_paint() {
    let mount = |demand: &DisplayDemand| {
        let mut image = RenderImage::new(
            Size::new(400.0, 300.0),
            ImagePlacement::fitted(BoxFit::Contain, Alignment::CENTER),
        );
        let _ = image.set_display_demand(Some(demand.clone()));
        let wakes = Rc::new(Cell::new(0_u32));
        let counted = Rc::clone(&wakes);
        demand.set_wake(Some(Rc::new(move || counted.set(counted.get() + 1))));
        let tester = RenderTester::mount(box_node(image))
            .with_constraints(BoxConstraints::loose(Size::new(200.0, 100.0)));
        (tester, wakes)
    };

    let laid_out = DisplayDemand::new();
    let (tester, wakes) = mount(&laid_out);
    let _run = tester.run_layout();
    assert!(!laid_out.painted(), "a layout alone paints nothing");
    assert_eq!(wakes.get(), 1, "the layout's constraints alone wake it");

    let shown = DisplayDemand::new();
    let (tester, wakes) = mount(&shown);
    let run = tester.run_frame();
    assert!(shown.painted(), "a frame paints the placeholder");
    assert_eq!(
        wakes.get(),
        2,
        "the layout's constraints and the first paint"
    );
    let _run = run.run_frame_again();
    assert!(shown.painted());
    assert_eq!(wakes.get(), 2, "a later frame wakes nothing more");
}

/// The source size and the display demand each mark layout when they change, and nothing when
/// set to what is held: a new image holds no demand, a clone of the record held is the same
/// record, and another record is a change the next layout writes.
pub(super) fn harness_image_source_size_and_display_demand_mark_layout_only_on_a_change() {
    let mut image = RenderImage::new(
        Size::new(400.0, 300.0),
        ImagePlacement::fitted(BoxFit::Contain, Alignment::CENTER),
    );
    let (layout, none) = (RenderUpdateImpact::LAYOUT, RenderUpdateImpact::NONE);
    let (held, other) = (DisplayDemand::new(), DisplayDemand::new());
    let steps: [(&str, RenderUpdateImpact, RenderUpdateImpact); 9] = [
        (
            "no record, as a new image holds",
            image.set_display_demand(None),
            none,
        ),
        (
            "the source size held",
            image.set_source_size(Size::new(400.0, 300.0)),
            none,
        ),
        (
            "another source size",
            image.set_source_size(Size::new(200.0, 300.0)),
            layout,
        ),
        (
            "a record",
            image.set_display_demand(Some(held.clone())),
            layout,
        ),
        (
            "a clone of the record held",
            image.set_display_demand(Some(held.clone())),
            none,
        ),
        (
            "another record",
            image.set_display_demand(Some(other.clone())),
            layout,
        ),
        (
            "a clone of that record",
            image.set_display_demand(Some(other.clone())),
            none,
        ),
        ("no record", image.set_display_demand(None), layout),
        ("no record again", image.set_display_demand(None), none),
    ];
    for (step, marked, expected) in steps {
        assert_eq!(marked, expected, "{step}");
    }

    let _ = image.set_display_demand(Some(held.clone()));
    let _ = image.set_display_demand(Some(other.clone()));
    let parent = BoxConstraints::loose(Size::new(200.0, 100.0));
    let _run = RenderTester::mount(box_node(image))
        .with_constraints(parent)
        .run_layout();
    assert_eq!(
        (held.constraints(), other.constraints()),
        (None, Some(parent)),
        "the layout writes the record installed last"
    );
}

/// A nine-slice's `center` is scaled to the pixels drawn only for a reduced decode of a source
/// with finite, positive extents: a decode of the whole source draws its slices at the `center`
/// given, to the last bit, and so does a source with an infinite extent, whose share of it is no
/// scale. A source one pixel wide is a usable source, and its reduced height scales.
pub(super) fn harness_image_scales_a_slice_centre_only_for_a_reduced_finite_source() {
    /// A case: its name, the source size, the pixels drawn, the `center` given and the source
    /// rectangle of the first slice drawn.
    type Sliced = (&'static str, Size, (u32, u32), Rect, Rect);
    let cases: [Sliced; 4] = [
        (
            "a decode of the whole source",
            Size::new(49.0, 49.0),
            (49, 49),
            Rect::from_ltrb(1.0, 1.0, 48.0, 48.0),
            Rect::from_ltrb(0.0, 0.0, 1.0, 1.0),
        ),
        (
            "an infinite width",
            Size::new(f64::INFINITY, 300.0),
            (100, 75),
            Rect::from_ltrb(10.0, 10.0, 90.0, 65.0),
            Rect::from_ltrb(0.0, 0.0, 10.0, 10.0),
        ),
        (
            "an infinite height",
            Size::new(400.0, f64::INFINITY),
            (100, 75),
            Rect::from_ltrb(10.0, 10.0, 90.0, 65.0),
            Rect::from_ltrb(0.0, 0.0, 10.0, 10.0),
        ),
        (
            "a source one pixel wide",
            Size::new(1.0, 300.0),
            (1, 75),
            Rect::from_ltrb(0.0, 75.0, 1.0, 225.0),
            Rect::from_ltrb(0.0, 0.0, 1.0, 18.75),
        ),
    ];
    for (case, source, (width, height), center, first) in cases {
        let mut image = RenderImage::new(source, ImagePlacement::sliced(center));
        let _ = image.set_image(Some(pixels(width, height)));
        let regions = image_regions(
            &RenderTester::mount(box_node(image))
                .with_size(Size::new(500.0, 400.0))
                .run_frame(),
        );
        assert_eq!(
            regions.first().map(|(src, _)| *src),
            Some(first),
            "{case}: the first slice drawn samples {first:?}: {regions:#?}"
        );
    }
}

/// Changing `filter_quality` on a mounted `RenderImage` marks `needs_paint` without
/// marking `needs_layout`, repaints on the next frame, and records `FilterQuality::Medium`
/// and `FilterQuality::High` into the `DisplayList`.
pub(super) fn harness_image_filter_quality_marks_needs_paint_and_reaches_display_list() {
    use flui_rendering::testing::update_render_object;

    let mut image = RenderImage::from_image(
        pixels(8, 8),
        ImagePlacement::fitted(BoxFit::Fill, Alignment::CENTER),
    );
    let demand = DisplayDemand::new();
    let _ = image.set_display_demand(Some(demand.clone()));
    let mut run = RenderTester::mount(box_node(image))
        .with_size(Size::new(32.0, 32.0))
        .run_frame();
    let root = run.root();

    let recorded = |run: &flui_rendering::testing::FrameRun| -> Vec<Option<FilterQuality>> {
        run.draw_list()
            .iter()
            .filter_map(|command| match &command.op {
                DrawOp::ImageRegion { paint, .. } => {
                    Some(paint.as_deref().map(|paint| paint.filter_quality))
                }
                _ => None,
            })
            .collect()
    };

    assert_eq!(recorded(&run), vec![None]);
    let layout_wakes = Rc::new(Cell::new(0_u32));
    let counted = Rc::clone(&layout_wakes);
    demand.set_wake(Some(Rc::new(move || counted.set(counted.get() + 1))));

    for quality in [FilterQuality::Medium, FilterQuality::High] {
        update_render_object(run.owner_mut(), root, |img: &mut RenderImage| {
            img.set_filter_quality(quality)
        });
        assert!(
            run.owner().has_dirty_nodes(),
            "{quality:?} marks the pipeline dirty for repaint"
        );
        let report = run.pump();
        assert!(report.painted, "{quality:?} triggers a repaint");
        assert_eq!(layout_wakes.get(), 0, "{quality:?} runs zero layouts");
        assert_eq!(recorded(&run), vec![Some(quality)]);

        // Re-applying the same `filter_quality` marks nothing and skips painting.
        update_render_object(run.owner_mut(), root, |img: &mut RenderImage| {
            img.set_filter_quality(quality)
        });
        assert!(!run.owner().has_dirty_nodes());
        let idle = run.pump();
        assert!(!idle.painted);
    }
}

/// The tint and the inversion draw every region through one colour filter, the inversion
/// after the tint: a `Mode` for the tint alone, the inversion matrix alone, a
/// `ModeThenMatrix` of the two, and no filter for neither. A nine-slice draws its nine
/// regions with the same filter.
pub(super) fn harness_image_draws_its_tint_then_its_inversion_as_one_filter() {
    let invert = ColorMatrix::invert();
    let cases: [(&str, Option<Color>, bool, Option<ColorFilter>); 4] = [
        ("neither", None, false, None),
        (
            "the tint",
            Some(Color::GREEN),
            false,
            Some(ColorFilter::mode(Color::GREEN, BlendMode::Modulate)),
        ),
        (
            "the inversion",
            None,
            true,
            Some(ColorFilter::matrix(invert)),
        ),
        (
            "the tint, then the inversion",
            Some(Color::GREEN),
            true,
            Some(ColorFilter::mode_then_matrix(
                Color::GREEN,
                BlendMode::Modulate,
                invert,
            )),
        ),
    ];
    for placement in [
        ImagePlacement::fitted(BoxFit::Fill, Alignment::CENTER),
        ImagePlacement::sliced(Rect::from_ltrb(2.0, 2.0, 6.0, 6.0)),
    ] {
        for (case, color, inverted, expected) in cases {
            let mut image = RenderImage::from_image(pixels(8, 8), placement);
            let _ = image.set_color(color)
                | image.set_color_blend_mode(BlendMode::Modulate)
                | image.set_invert_colors(inverted);
            let run = RenderTester::mount(box_node(image))
                .with_size(Size::new(32.0, 32.0))
                .run_frame();
            let described = run
                .render_snapshot()
                .find_by_kind("RenderImage")
                .unique()
                .expect("one image")
                .get::<bool>("invert_colors");
            assert_eq!(described, Ok(inverted), "{case}: the description says it");
            let filters: Vec<Option<ColorFilter>> = run
                .draw_list()
                .iter()
                .filter_map(|command| match &command.op {
                    DrawOp::ImageRegion { region, .. } => Some(command.payload(*region).filter),
                    _ => None,
                })
                .collect();
            assert!(!filters.is_empty(), "{case}, {placement:?}: a region drawn");
            assert!(
                filters.iter().all(|filter| *filter == expected),
                "{case}, {placement:?}: {filters:?}, expected {expected:?} on each"
            );
        }
    }
}
