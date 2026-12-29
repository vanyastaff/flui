//! What a filter over a node does to its place in the scene (ADR-0447 §1, §6): where its layer
//! stands, what another filter repaints, and how far a filtered row reaches past its ink when a clip
//! decides whether the scene holds the row.
//!
//! The fixture is `paint_reach`'s: a 100 x 50 window that clips its children, over 20 px rows it puts
//! `pitch` apart.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Point, Rect, Size};
use flui_layer::{Layer, MotionTrack, Spring, SpringTrack, TrackTime, TransformTrack};
use flui_objects::{RenderImageFiltered, RenderMask, RenderRepaintBoundary, RenderTransform};
use flui_painting::paint::{
    BlendMode, Clip, ColorFilter, ColorMatrix, FilterLength, FragmentProgram, ImageFilter, TileMode,
};
use flui_painting::styling::Color;
use flui_rendering::layout::Mounted;
use flui_rendering::{
    testing::{TreeNode, box_node, update_render_object},
    traits::{PaintClip, PaintEffects, PaintFilter, PaintOpacity, PaintTransform},
};

use crate::measured_children::{draw_line, drawn, restate, stating};
use crate::paint_reach::{Stage, Strips, Window, far, layers_of, strip_at};

fn blur(sigma: f64) -> ImageFilter {
    ImageFilter::blur(FilterLength::new(sigma))
}

fn tiled(tile_mode: TileMode) -> ImageFilter {
    let sigma = FilterLength::new(1.0);
    ImageFilter::blur_with_tile_mode(sigma, sigma, tile_mode)
}

fn program() -> ImageFilter {
    let program = FragmentProgram::try_new(
        "still",
        "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> { return flui_input(vec2<f32>(0.0)); }",
        0,
    )
    .expect("a valid program");
    ImageFilter::try_program(program.shader(), 0.0, 0.0).expect("no reach")
}

/// A tint in `mode`: `SrcOver` colours transparent pixels, `SrcIn` none.
fn tint(mode: BlendMode) -> PaintEffects {
    let filter = ColorFilter::mode(Color::rgba(0, 0, 255, 128), mode);
    PaintEffects::NONE.with_filter(PaintFilter::color(filter))
}

fn image(filter: ImageFilter) -> PaintEffects {
    PaintEffects::NONE.with_filter(PaintFilter::image(filter))
}

fn scaled() -> PaintTransform {
    PaintTransform::at_rest(Matrix4::scaling(0.5, 0.5, 1.0))
}

fn blurred(sigma: f64) -> TreeNode {
    box_node(Mounted::new(RenderImageFiltered::new(blur(sigma)))).label("filtered")
}

fn node(stage: &Stage, label: &'static str) -> RenderId {
    stage.labels.get(label).expect("the node is labelled")
}

/// Gives the node labelled `filtered` a blur of `sigma`, as a rebuild of its widget does.
fn set_sigma(stage: &mut Stage, sigma: f64) {
    let id = node(stage, "filtered");
    update_render_object::<Mounted<RenderImageFiltered>>(&mut stage.owner, id, |node| {
        node.update(&mut RenderImageFiltered::new(blur(sigma)))
    });
}

/// How many nodes the next frame paints.
fn painted(stage: &mut Stage) -> u64 {
    let before = stage.owner.counters();
    let _ = stage.tree();
    stage.owner.counters().since(before).nodes_painted
}

/// A first strip in view and `row` under it, `window` deciding how far.
fn over_a_row(
    window: Window,
    mut strips: Strips,
    row: impl FnOnce(&mut Strips) -> TreeNode,
) -> Stage {
    let root = box_node(window).label("window").child(strips.next());
    let row = row(&mut strips);
    Stage::of(root.child(row), strips)
}

/// The layers from the root down to the first picture, by kind: the filter stands inside the node's
/// clip, which cuts what it spills, and outside its transform, so its lengths are the node's
/// (ADR-0447 §2).
#[test]
fn a_node_with_a_clip_and_a_filter_pushes_the_clip_outside_the_filter() {
    let kind = |layer: &Layer| match layer {
        Layer::Opacity(_) => Some("opacity"),
        Layer::ClipRect(_) => Some("clip"),
        Layer::ColorFilter(_) | Layer::ImageFilter(_) => Some("filter"),
        Layer::Transform(_) => Some("transform"),
        _ => None,
    };
    for filtered in [image(blur(4.0)), tint(BlendMode::SrcIn)] {
        let clip = PaintClip::Rect {
            rect: Rect::from_origin_size(Point::ZERO, Size::new(100.0, 20.0)),
            behavior: Clip::HardEdge,
        };
        let effects = filtered
            .with_transform(scaled())
            .with_clip(clip)
            .with_opacity(PaintOpacity::new(0.5));
        let mut strips = Strips::default();
        let root = stating(effects).label("window").child(strips.next());
        let tree = Stage::of(root, strips).tree();
        let below = |id| {
            let children = tree.children(id)?;
            children.first().copied()
        };
        let order = std::iter::successors(Some(tree.root()), |&id| below(id))
            .filter_map(|id| kind(tree.get(id)?.layer()))
            .collect::<Vec<&str>>();
        assert_eq!(order, ["opacity", "clip", "filter", "transform"]);
    }
}

/// A new filter on one step of its reach is a patch of one layer: neither the filtered node nor its
/// child is painted.
#[test]
fn a_filter_change_does_not_repaint_the_child() {
    let mut strips = Strips::default();
    let root = box_node(Mounted::new(RenderRepaintBoundary))
        .label("window")
        .child(blurred(4.0).child(strips.next()));
    let mut stage = Stage::of(root, strips);
    assert_eq!(painted(&mut stage), 3);
    for sigma in [5.0, 6.0, 4.0] {
        set_sigma(&mut stage, sigma);
        assert_eq!(painted(&mut stage), 0, "a blur of {sigma}");
        assert_eq!(stage.paints(), [1]);
    }
}

/// A filter that is off is no layer.
#[test]
fn a_disabled_image_filter_pushes_no_layer() {
    for (enabled, layers) in [(true, 1), (false, 0)] {
        let mut stage = over_a_row(Window::new(), Strips::default(), |strips| {
            let node = RenderImageFiltered::new(blur(4.0)).with_enabled(enabled);
            box_node(Mounted::new(node)).child(strips.next())
        });
        assert_eq!(layers_of(&stage.tree(), "ImageFilter"), layers);
        assert_eq!(stage.drawn(), [strip_at(0, 0.0), strip_at(1, 0.0)]);
    }
}

/// A row whose ink stands 5 px below the clip draws its halo into it, and one with no blur does not
/// show.
#[test]
fn a_blurred_child_outside_a_clip_is_painted_for_its_halo() {
    let window = || Window {
        pitch: 55.0,
        ..Window::new()
    };
    let mut sharp = over_a_row(window(), Strips::default(), Strips::next);
    assert_eq!(sharp.frame().len(), 1);
    let mut stage = over_a_row(window(), Strips::default(), |strips| {
        blurred(1.0).child(strips.next())
    });
    assert_eq!(
        stage.frame().len(),
        2,
        "a blur of 1 reaches 5 px and a pixel"
    );
}

/// Of a column of 500 rows, each under a blur of its own, the scene holds the ones whose ink stands
/// within the margin of its step from the clip, and a second paint of the column walks no other. An
/// effect transform above the clip, which could be brought by an update that paints nothing, changes
/// neither.
#[test]
fn a_blurred_row_far_from_its_clip_is_left_out() {
    for above in [Matrix4::IDENTITY, Matrix4::scaling(0.25, 0.25, 1.0)] {
        let paints = Rc::new(Cell::new(0));
        let mut root = box_node(Window::new()).label("window");
        for _ in 0..500 {
            let paints = Rc::clone(&paints);
            root = root.child(
                box_node(Mounted::new(RenderImageFiltered::new(blur(1.0)))).child(drawn(
                    move |ctx| {
                        paints.set(paints.get() + 1);
                        draw_line(ctx, 0.0);
                    },
                )),
            );
        }
        let above = box_node(Mounted::new(RenderTransform::new(above)));
        let mut stage = Stage::of(above.child(root), Strips::default());
        // Three rows start inside the clip. A blur of 1 is on the shortest step, 16 px and two
        // units: the row at 60 px is within it, and the one at 80 px is not.
        let _ = stage.tree();
        assert_eq!(stage.drawn().len(), 4);
        let learned = paints.replace(0);
        assert_eq!(
            learned,
            500 + 1,
            "each once, and the row at 60 px measured first"
        );
        stage.owner.mark_needs_paint(stage.window);
        let _ = stage.tree();
        assert_eq!(stage.drawn().len(), 4);
        assert_eq!(paints.get(), 4, "no clean row out of reach is walked");
    }
}

/// A sigma that animates from 0 to 40 leaves the steps of 16, 32, 64, 128 and 256 units, and paints
/// its boundary once for each whatever the number of its frames. Every other frame is a patch. Under
/// a clip above the boundary the content that placed it there is painted in the frame after each, one
/// paint serving two steps a frame apart.
#[test]
fn a_growing_sigma_paints_its_boundary_once_a_step() {
    const STEPS: u32 = 5;
    // The nodes a paint takes: the boundary, the filter and its strip; the window and the row in
    // its own picture.
    const BOUNDARY: u32 = 3;
    const WINDOW: u32 = 2;
    let animated = |strips: &mut Strips| {
        box_node(Mounted::new(RenderRepaintBoundary)).child(blurred(0.0).child(strips.next()))
    };
    // Of twenty frames the first two each leave a step.
    for (frames, window_paints) in [(20_u32, STEPS - 1), (200, STEPS)] {
        let grow = |stage: &mut Stage| {
            let _ = stage.tree();
            let before = stage.owner.counters();
            for frame in 1..=frames {
                set_sigma(stage, 40.0 * f64::from(frame) / f64::from(frames));
                let _ = stage.tree();
            }
            stage.owner.counters().since(before).nodes_painted
        };
        let mut strips = Strips::default();
        let root = animated(&mut strips).label("window");
        let mut alone = Stage::of(root, strips);
        let painted = grow(&mut alone);
        assert_eq!(painted, u64::from(STEPS * BOUNDARY), "over {frames} frames");

        let mut clipped = over_a_row(Window::new(), Strips::default(), animated);
        let painted = grow(&mut clipped);
        assert_eq!(
            painted,
            u64::from(STEPS * BOUNDARY + window_paints * WINDOW),
            "over {frames} frames"
        );
        assert_eq!(
            clipped.paints(),
            [1 + window_paints, 1 + STEPS].map(|paints| paints as usize),
            "over {frames} frames"
        );
    }
}

/// A row a clip hides comes into the content once its blur reaches the clip, as a first paint has it.
#[test]
fn a_left_out_row_whose_blur_grows_comes_into_the_content() {
    let mount = |sigma: f64| {
        let window = Window {
            pitch: 100.0,
            ..Window::new()
        };
        over_a_row(window, Strips::default(), |strips| {
            blurred(sigma).child(strips.next())
        })
    };
    let mut stage = mount(1.0);
    assert_eq!(
        stage.frame().len(),
        1,
        "50 px away, a blur of 1 is left out"
    );
    set_sigma(&mut stage, 20.0);
    let shown = stage.frame();
    assert_eq!(shown.len(), 2);
    assert_eq!(shown, mount(20.0).frame());
    set_sigma(&mut stage, 1.0);
    assert_eq!(stage.frame().len(), 1, "and leaves it again");
}

/// A boundary the scene keeps past the edge of a clip grows its halo in place, and is placed by the
/// new one from then on: a scroll puts it 280 px from the clip, out of reach of the old halo and of
/// the 250 px a boundary is kept for, and it is drawn.
#[test]
fn a_boundary_whose_blur_grew_is_placed_by_its_new_halo() {
    let mount = |sigma: f64, scroll: f64| {
        let window = Window {
            pitch: 290.0,
            scroll,
            ..Window::new()
        };
        over_a_row(window, Strips::default(), |strips| {
            box_node(Mounted::new(RenderRepaintBoundary)).child(blurred(sigma).child(strips.next()))
        })
    };
    let mut stage = mount(1.0, 0.0);
    assert_eq!(stage.frame().len(), 2, "240 px away, the boundary is kept");
    set_sigma(&mut stage, 100.0);
    let _ = stage.tree();
    stage.update_window(|window| window.scroll = -40.0);
    let scrolled = stage.frame();
    assert_eq!(scrolled, mount(100.0, -40.0).frame());
    assert_eq!(scrolled.len(), 2, "its halo reaches the clip");
    assert_eq!(
        mount(1.0, -40.0).frame().len(),
        1,
        "premise: the old one does not"
    );
}

/// No measure bounds a row that holds a boundary, whose content has to be served to be read: with a
/// blur of its own the row stays in the content however far it is, and with none it is left out.
#[test]
fn a_blurred_row_that_holds_a_boundary_stays_in_the_content() {
    let mount = |bounded: bool| {
        over_a_row(far(), Strips::default(), |strips| {
            let strip = strips.next();
            blurred(1.0).child(if bounded {
                box_node(Mounted::new(RenderRepaintBoundary)).child(strip)
            } else {
                strip
            })
        })
    };
    assert_eq!(layers_of(&mount(true).tree(), "ImageFilter"), 1);
    assert_eq!(layers_of(&mount(false).tree(), "ImageFilter"), 0);
}

/// A clip that no other leaves room for shows nothing, whatever an effect under it does: the row in
/// it is left out, and a clean one is not walked.
#[test]
fn an_effect_opens_no_cull_that_is_shut() {
    for (what, effects) in [
        ("near", image(blur(4.0))),
        (
            "moved by a transform",
            PaintEffects::NONE.with_transform(scaled()),
        ),
        ("moved by a filter", image(program())),
        ("everywhere", tint(BlendMode::SrcOver)),
        (
            "everywhere, a group",
            PaintEffects::NONE.with_opacity(PaintOpacity::new(1.0).with_blend(BlendMode::DstIn)),
        ),
    ] {
        let mut stage = over_a_row(far(), Strips::default(), |strips| {
            box_node(Window::new()).child(stating(effects).child(strips.next()))
        });
        assert_eq!(stage.frame(), [strip_at(0, 0.0)], "{what}");
        stage.owner.mark_needs_paint(stage.window);
        assert_eq!(stage.frame(), [strip_at(0, 0.0)], "{what}");
        assert_eq!(stage.paints(), [2, 1], "{what}");
    }
}

/// A filter draws one picture over the box around two runs: with one above the clip and one below,
/// each too far to blur into it, the box shows through the clip and the row is kept. With no filter
/// each run is judged where it is, and neither shows.
#[test]
fn a_row_of_two_runs_under_a_blur_is_one_part() {
    let mount = |effects: PaintEffects| {
        let runs = drawn(|ctx| {
            draw_line(ctx, -200.0);
            ctx.paint_child(0);
            draw_line(ctx, 200.0);
        });
        let row = stating(effects).child(runs.child(drawn(|_| {})));
        Stage::of(
            box_node(Window::new())
                .label("window")
                .child(row)
                .child(drawn(|_| {})),
            Strips::default(),
        )
    };
    assert_eq!(mount(PaintEffects::NONE).frame().len(), 0);
    assert_eq!(mount(image(blur(1.0))).frame().len(), 2);
}

/// Nothing bounds where a tiled blur or a program draws, so their rows stay in the content however
/// far their ink is from the clip.
#[test]
fn a_tiled_blur_is_never_left_out() {
    for (what, filter) in [
        ("clamp", tiled(TileMode::Clamp)),
        ("repeat", tiled(TileMode::Repeat)),
        ("mirror", tiled(TileMode::Mirror)),
        ("a program", program()),
        ("decal", tiled(TileMode::Decal)),
    ] {
        let kept = usize::from(what != "decal");
        let mut stage = over_a_row(far(), Strips::default(), |strips| {
            stating(image(filter)).child(strips.next())
        });
        assert_eq!(layers_of(&stage.tree(), "ImageFilter"), kept, "{what}");
    }
}

/// A row that draws nothing, or stands far from the clip, still fills the clip once its tint colours
/// transparent pixels: the update that brings the mode in is a paint, and the scene after it is a
/// first paint's.
#[test]
fn a_tint_that_starts_colouring_transparent_pixels_repaints() {
    let mount = |mode: BlendMode| {
        over_a_row(far(), Strips::default(), |strips| {
            stating(tint(mode)).label("tinted").child(strips.next())
        })
    };
    let scene = |stage: &mut Stage| (layers_of(&stage.tree(), "ColorFilter"), stage.drawn());
    let (cut, filled) = (
        scene(&mut mount(BlendMode::SrcIn)),
        scene(&mut mount(BlendMode::SrcOver)),
    );
    assert_eq!(
        (cut.0, filled.0),
        (0, 1),
        "premise: the tint that fills shows"
    );
    let mut stage = mount(BlendMode::SrcIn);
    assert_eq!(scene(&mut stage), cut);
    let tinted = node(&stage, "tinted");
    for (mode, first) in [
        (BlendMode::SrcOver, &filled),
        (BlendMode::SrcIn, &cut),
        (BlendMode::SrcOver, &filled),
    ] {
        restate(&mut stage, tinted, tint(mode));
        assert_eq!(&scene(&mut stage), first, "a tint in {mode:?}");
    }
}

/// A filter that gains or loses its kernel opens or closes the cull below it, which decides where
/// the runs there are cut: after each update the scene is the one a first paint of that tree gives.
#[test]
fn an_image_filter_that_gains_or_loses_a_kernel_repaints() {
    let gray = || image(ImageFilter::matrix(ColorMatrix::grayscale()));
    let mount = |effects: PaintEffects| {
        let runs = drawn(|ctx| {
            draw_line(ctx, 0.0);
            ctx.paint_child(0);
            ctx.paint_child(1);
            draw_line(ctx, 10.0);
        });
        let row = stating(effects)
            .label("filtered")
            .child(runs.child(drawn(|_| {})).child(drawn(|_| {})));
        let window = box_node(Window::new())
            .label("window")
            .child(row)
            .child(drawn(|_| {}));
        Stage::of(
            box_node(Mounted::new(RenderRepaintBoundary)).child(window),
            Strips::default(),
        )
    };
    let scene = |stage: &mut Stage| (layers_of(&stage.tree(), "Picture"), stage.drawn());
    let cut = scene(&mut mount(gray()));
    let whole = scene(&mut mount(image(blur(4.0))));
    assert_eq!(
        (cut.0, whole.0),
        (2, 1),
        "premise: under the clip the runs are two pictures, under the blur one"
    );
    let mut stage = mount(gray());
    assert_eq!(scene(&mut stage), cut);
    let filtered = node(&stage, "filtered");
    for (effects, first) in [(image(blur(4.0)), &whole), (gray(), &cut)] {
        restate(&mut stage, filtered, effects);
        assert_eq!(&scene(&mut stage), first);
    }
}

/// A track replaces how a transform moves, and a transform moves its ink where no clip knows before
/// and after: setting one is a patch.
#[test]
fn a_track_set_on_a_transform_repaints_nothing() {
    let still = || {
        MotionTrack::from(
            SpringTrack::try_new(
                Spring::try_with_damping_ratio(1.0, 900.0, 1.0).expect("a spring"),
                TrackTime::from_nanos(0),
                0.0,
                0.0,
                0.25,
            )
            .expect("an axis"),
        )
    };
    let mut strips = Strips::default();
    let root = box_node(Mounted::new(RenderRepaintBoundary))
        .label("window")
        .child(
            stating(PaintEffects::NONE.with_transform(scaled()))
                .label("moved")
                .child(strips.next()),
        );
    let mut stage = Stage::of(root, strips);
    let _ = stage.tree();
    let mut effects = PaintEffects::NONE.with_transform(scaled());
    effects.track = Some(Arc::new(TransformTrack::translation(still(), still())));
    let moved = node(&stage, "moved");
    restate(&mut stage, moved, effects);
    assert_eq!(painted(&mut stage), 0);
}

/// A mask's groups are bounded by the clip it opens, so of a column of masked rows the scene holds the
/// ones in view, though the group of a mask erases all its clips show.
#[test]
fn a_masked_row_outside_a_clip_is_left_out() {
    let mut strips = Strips::default();
    let mut root = box_node(Window::new()).label("window");
    for _ in 0..4 {
        let row = box_node(Mounted::new(RenderMask)).child(strips.next());
        root = root.child(row.child(strips.next()));
    }
    let mut stage = Stage::of(root, strips);
    // Three rows of 20 px start inside the 50 px of the clip.
    assert_eq!(layers_of(&stage.tree(), "Opacity"), 3 * 2);
}
