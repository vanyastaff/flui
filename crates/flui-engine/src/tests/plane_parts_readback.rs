//! A plane that shows in parts is drawn once, and looks as if it were drawn anew for each (ADR-0591 §4).

use flui_foundation::geometry::{Matrix4, Point, RRect, Rect};
use flui_layer::{
    BackdropFilterLayer, ClipPathLayer, ClipRRectLayer, CrossingLayer, ImageFilterLayer, Layer,
    LayerTree, OffsetLayer, OpacityLayer, PictureLayer, PlanePart, TransformLayer,
};
use flui_painting::{
    Canvas,
    paint::{BlendMode, Clip, FilterLength, ImageFilter, Paint, Path, TileMode},
    styling::Color,
};

use super::support::{Numbers, renderer_or_skip};
use crate::headless::HeadlessRenderer;

const SIDE: u32 = 200;

#[derive(Clone)]
struct Node(Layer, Vec<Node>);

fn picture(draw: impl FnOnce(&mut Canvas)) -> Node {
    let mut canvas = Canvas::new();
    draw(&mut canvas);
    Node(PictureLayer::new(canvas.finish()).into(), Vec::new())
}

/// What a frame draws of `nodes` over stripes, its passes but those of clip masks, and the masks.
fn drawn(renderer: &HeadlessRenderer, nodes: Vec<Node>) -> (Vec<u8>, u64, u64) {
    fn push(tree: &mut LayerTree, parent: flui_layer::LayerId, Node(layer, inside): Node) {
        let id = tree.push_child(parent, layer);
        for node in inside {
            push(tree, id, node);
        }
    }
    let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
    let root = tree.root();
    let stripes = picture(|canvas| {
        for y in 0..SIDE / 10 {
            let color = [Color::rgb(230, 240, 250), Color::rgb(90, 160, 110)][(y % 2) as usize];
            let stripe = Rect::from_xywh(0.0, f64::from(y) * 10.0, f64::from(SIDE), 10.0);
            canvas.draw_rect(stripe, &Paint::fill(color));
        }
    });
    push(&mut tree, root, stripes);
    for node in nodes {
        push(&mut tree, root, node);
    }
    let shown = renderer
        .render_layer_tree(&tree, (SIDE, SIDE))
        .expect("the frame draws");
    let work = renderer.last_counters().gpu;
    (shown, work.render_passes - work.clip_masks, work.clip_masks)
}

/// A plane of `size` about the middle of the window, turned and seen from `distance`, or from no camera.
fn seen(turn: [f64; 3], distance: Option<f64>) -> Matrix4 {
    let middle = f64::from(SIDE) / 2.0;
    let camera = distance.map_or(Matrix4::IDENTITY, Matrix4::camera_at);
    Matrix4::translation(middle, middle, 0.0)
        * camera
        * Matrix4::rotation_x(turn[0])
        * Matrix4::rotation_y(turn[1])
        * Matrix4::rotation_z(turn[2])
}

/// The part of the window beyond a line through `at` that leans by `angle`.
fn half(at: [f64; 2], angle: f64, edge: Clip) -> ClipPathLayer {
    let (along, across) = ((angle.cos(), angle.sin()), (-angle.sin(), angle.cos()));
    let corner = |a: f64, b: f64| {
        let (a, b) = (a * 900.0, b * 900.0);
        Point::new(
            at[0] + along.0 * a + across.0 * b,
            at[1] + along.1 * a + across.1 * b,
        )
    };
    let mut path = Path::new();
    path.move_to(corner(-1.0, 0.0));
    path.line_to(corner(1.0, 0.0));
    path.line_to(corner(1.0, 1.0));
    path.line_to(corner(-1.0, 1.0));
    path.close();
    ClipPathLayer::new(path, edge)
}

/// The space of `planes`, each with its parts, and what it is where every part is a plane of its own.
fn both_ways(planes: Vec<(Node, Vec<PlanePart>)>) -> [Vec<Node>; 2] {
    let mut parts: Vec<_> = (planes.iter())
        .flat_map(|(plane, parts)| parts.iter().map(move |part| (part.clone(), plane.clone())))
        .collect();
    parts.sort_by_key(|(part, _)| part.place());
    let apart = parts.into_iter().map(|(part, plane)| {
        let clips = part.clips().iter().rev();
        clips.fold(plane, |inside, clip| {
            Node(clip.clone().into(), vec![inside])
        })
    });
    let apart = apart.collect();
    let planes = planes.into_iter().map(|(plane, parts)| {
        let layer = CrossingLayer::plane(parts);
        Node(layer.into(), vec![plane])
    });
    let space = Node(CrossingLayer::space().into(), planes.collect());
    [vec![space], apart]
}

/// Planes at random, in parts at random, with glass and blurs on them, under a fade and under a clip, some
/// seen through no camera: the space shows what its parts would as planes of their own.
///
/// Red-check: show a later part of a picture under no clip, or ask no more of a picture than its first part
/// shows.
/// ```diff
/// src/record/command_ir/external.rs
/// -let over = Mixed::by(BlendMode::SrcOver, self.clip.as_ref());
/// +let over = Mixed::by(BlendMode::SrcOver, None);
///  PlacedQuad::of(self.output, over, ImageColoring::PLAIN, on)
/// ```
/// ```diff
/// src/layers/recorder.rs
/// -PlanePicture::Unrecorded(layer.over_its_parts())
/// +PlanePicture::Unrecorded(layer.parts()[0].clips().first().map(flui_layer::ClipPathLayer::bounds))
/// ```
#[test]
fn a_plane_in_parts_looks_as_if_drawn_for_each() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let (mut together, mut anew) = (0, 0);
    for seed in 0..60 {
        let mut random = Numbers::new(seed + 1);
        let mut between = |low: f64, high: f64| {
            low + (high - low) * f64::from(random.below(1 << 16)) / f64::from(1 << 16)
        };
        let count = 2 + (seed % 3) as usize;
        let mut places: Vec<u32> = (0..count as u32 * 3).collect();
        for at in (1..places.len()).rev() {
            places.swap(at, between(0.0, at as f64 + 0.99) as usize);
        }
        let planes = (0..count).map(|n| {
            let distance = (seed % 5 != 4 || n != 0).then(|| between(180.0, 700.0));
            let turn = [between(-1.0, 1.0), between(-1.0, 1.0), between(-0.5, 0.5)];
            let area = Rect::from_ltrb(
                -between(30.0, 90.0),
                -between(30.0, 90.0),
                between(30.0, 90.0),
                between(30.0, 90.0),
            );
            let alpha = [255, 150][n % 2];
            let color = [
                Color::rgba(200, 60, 40, alpha),
                Color::rgba(26, 102, 230, alpha),
                Color::rgba(240, 200, 30, alpha),
                Color::rgba(120, 40, 160, alpha),
            ][n];
            let mut on_it = vec![picture(|canvas| {
                canvas.draw_rrect(RRect::from_rect_circular(area, 14.0), &Paint::fill(color));
                let spot = Rect::from_ltrb(-20.0, -12.0, 18.0, 22.0);
                canvas.draw_oval(spot, &Paint::fill(Color::WHITE));
            })];
            let blur = |sigma| {
                let sigma = FilterLength::new(sigma);
                ImageFilter::blur_with_tile_mode(sigma, sigma, TileMode::Decal)
            };
            if (seed as usize + n).is_multiple_of(3) {
                let over = Rect::from_ltrb(-10.0, -30.0, 40.0, 8.0);
                let glass = BackdropFilterLayer::new(blur(3.0), BlendMode::SrcOver, over);
                on_it.push(Node(glass.into(), Vec::new()));
            }
            if (seed as usize + n).is_multiple_of(4) {
                on_it = vec![Node(ImageFilterLayer::new(blur(2.0)).into(), on_it)];
            }
            let plane = Node(TransformLayer::at_rest(seen(turn, distance)).into(), on_it);
            let parts = (0..3).map(|part| {
                let clips = (0..=(seed + part) % 3).map(|_| {
                    let at = [between(50.0, 150.0), between(50.0, 150.0)];
                    let edge = [Clip::HardEdge, Clip::AntiAlias][between(0.0, 1.99) as usize];
                    half(at, between(0.0, std::f64::consts::TAU), edge)
                });
                PlanePart::new(places[n * 3 + part as usize], clips.collect())
            });
            let parts = parts.collect();
            (plane, parts)
        });
        let planes = planes.collect();
        let around = |inside: Vec<Node>| match seed % 4 {
            1 => vec![Node(OpacityLayer::new(0.6).into(), inside)],
            2 => {
                let area = Rect::from_ltrb(30.0, 25.0, 170.5, 160.0);
                let round = RRect::from_rect_circular(area, 30.0);
                vec![Node(ClipRRectLayer::anti_alias(round).into(), inside)]
            }
            _ => inside,
        };
        let [one, each] = both_ways(planes).map(|nodes| drawn(&renderer, around(nodes)));
        let worst = (one.0.iter().zip(&each.0))
            .map(|(one, other)| one.abs_diff(*other))
            .enumerate()
            .max_by_key(|(_, levels)| *levels);
        // The planes lie elsewhere in the textures their passes share.
        assert!(
            worst.is_some_and(|(_, levels)| levels <= 2),
            "seed {seed}: {worst:?}"
        );
        assert!(one.1 <= each.1, "seed {seed}: {} and {}", one.1, each.1);
        together += one.1;
        anew += each.1;
    }
    assert!(together * 3 < anew * 2, "{together} passes for {anew}");
}

/// However many parts two planes show in, they take the passes of two planes that stand apart.
#[test]
fn more_parts_take_no_more_passes() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let passes = |parts: u32| {
        let planes = (0..2).map(|n| {
            let turn = [0.2, 0.6 - 1.2 * f64::from(n), 0.0];
            let area = Rect::from_ltrb(-60.0, -50.0, 60.0, 50.0);
            let color = [Color::RED, Color::BLUE][n as usize].with_alpha(140);
            let sheet = picture(|canvas| canvas.draw_rect(area, &Paint::fill(color)));
            let map = TransformLayer::at_rest(seen(turn, Some(400.0)));
            let strip = |part: u32| {
                let [from, to] = [part, part + 1].map(|at| f64::from(at * SIDE) / f64::from(parts));
                let strip = Path::rectangle(Rect::from_ltrb(0.0, from, f64::from(SIDE), to));
                PlanePart::new(part * 2 + n, vec![ClipPathLayer::hard_edge(strip)])
            };
            (
                Node(map.into(), vec![sheet]),
                (0..parts).map(strip).collect(),
            )
        });
        let [space, _] = both_ways(planes.collect());
        drawn(&renderer, space).1
    };
    assert_eq!([2, 5, 20].map(passes), [passes(1); 3]);
}
