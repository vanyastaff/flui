//! A list drawn beneath the panes of glass before it, which read none of its pixels, looks as one drawn
//! after them, and the panes copy the page once.

use std::sync::Arc;

use super::{
    clip_frames::Stage, frame_graph::lowered_onto, held_draws::farthest, shown_contents::frame, *,
};
use crate::{
    layers::{dispatcher::LayerDispatcher, recorder::record_scene},
    record::{cache::CachePolicy, command_ir::DrawItem},
    tests::support::{Numbers, shaped_paragraph},
};
use flui_foundation::geometry::{Matrix4, Offset, Point, RRect, Vec2};
use flui_layer::{BackdropFilterLayer, BackdropGroupKey, Scene, SceneBuilder, TransformLayer};
use flui_painting::{
    BlurSigma, BoxShadowSide, Canvas, DisplayList, FontCollection, ShapedParagraph,
    paint::{BlendMode, Clip, FilterLength, Image, ImageFilter, Paint, Path},
    styling::Color,
    typography::{TextSpan, TextStyle},
};

const WINDOW: (u32, u32) = (640, 480);

/// Records `scene` as a frame does.
fn record(painter: &mut FramePainter, scene: &Scene) {
    let mut dispatcher = LayerDispatcher::new(painter);
    record_scene(scene.version(), None, CachePolicy::Bypass, &mut dispatcher)
        .expect("the scene records");
}

/// A list of its own of what `draw` draws.
fn picture(draw: impl FnOnce(&mut Canvas)) -> DisplayList {
    let mut canvas = Canvas::new();
    draw(&mut canvas);
    canvas.finish()
}

fn glass(area: Rect<f64>, sigma: f64) -> BackdropFilterLayer {
    let blur = ImageFilter::blur(FilterLength::new(sigma));
    BackdropFilterLayer::new(blur, BlendMode::SrcOver, area)
}

/// Draws one of the kinds of ink that reach their pixels in ways of their own.
fn ink(
    canvas: &mut Canvas,
    random: &mut Numbers,
    area: Rect<f64>,
    image: &Image,
    words: &Arc<ShapedParagraph>,
) {
    let alpha = [255, 140][random.below(2) as usize];
    let color = Color::rgba(random.below(256) as u8, 90, random.below(256) as u8, alpha);
    let fill = Paint::fill(color);
    match random.below(9) {
        0 => canvas.draw_rect(area, &fill),
        1 => canvas.draw_image(image.clone(), area, None),
        2 => canvas.draw_rrect(RRect::from_rect_circular(area, 6.0), &fill),
        3 => canvas.draw_paragraph(words, area.min.into(), color),
        4 => canvas.draw_box_shadow(
            RRect::from_rect_circular(area, 4.0),
            BoxShadowSide::Outer,
            Offset::new(1.0, 2.0),
            BlurSigma::try_new(2.0).expect("a finite blur"),
            color,
        ),
        5 => {
            let mut path = Path::new();
            path.move_to(Point::new(area.left(), area.bottom()));
            path.line_to(Point::new(area.center().x, area.top()));
            path.line_to(Point::new(area.right(), area.bottom()));
            path.close();
            canvas.draw_path(&path, &Paint::stroke(color, 3.0));
        }
        // A target of its own, and the copy of the page a mode that reads takes.
        6 => {
            canvas.save_layer(Some(area), &Paint::fill(Color::BLACK).with_opacity(0.6));
            canvas.draw_rect(area, &fill);
            canvas.draw_oval(area, &Paint::fill(Color::WHITE));
            canvas.restore();
        }
        7 => canvas.draw_rect(area, &fill.with_blend_mode(BlendMode::Difference)),
        // Every pixel the clips around it show.
        _ => canvas.draw_color(Color::rgba(40, 200, 90, 40), BlendMode::SrcOver),
    }
}

/// Random pages of pictures and panes, in groups of the application's own and in none, in layers, under
/// clips, filters and maps of every kind.
///
/// Red-check: leave out any one of the tests of `FramePainter::go_beneath`: of the pixels of a pane, of the
/// open segment's, of a group the application gave.
#[test]
fn lists_beneath_the_panes_before_them_look_as_after_them() {
    const SIZE: (u32, u32) = (160, 120);
    let mut stage = Stage::new(SIZE);
    let image = Image::from_rgba8(4, 4, [200, 90, 10, 255, 10, 60, 220, 128].repeat(8));
    let words = TextSpan::styled("Held", TextStyle::new().with_font_size(13.0));
    let words = shaped_paragraph(&FontCollection::new(), words);
    let groups = [BackdropGroupKey::new(), BackdropGroupKey::new()];
    let (mut own_passes, mut shared_passes) = (0, 0);
    for seed in 1..=60 {
        let mut random = Numbers::new(seed);
        let mut scene = SceneBuilder::new();
        let ground = Rect::from_xywh(0.0, 0.0, 160.0, 90.0);
        scene.add_picture(picture(|canvas| {
            canvas.draw_rect(ground, &Paint::fill(Color::rgb(40, 120, 220)));
        }));
        let mut depth = 0;
        for _ in 0..16 {
            let mut place = |bound: u32| f64::from(random.below(bound * 2)) / 2.0;
            let (left, top) = (place(140), place(100));
            let area = Rect::from_xywh(left, top, 8.0 + place(25), 8.0 + place(20));
            match random.below(14) {
                0 if depth < 3 => {
                    depth += 1;
                    let wide = area.inflate(30.0, 20.0);
                    match random.below(6) {
                        0 => scene.push_opacity(0.6),
                        1 => scene.push_clip_rect(wide, Clip::HardEdge),
                        2 => scene
                            .push_clip_rrect(RRect::from_rect_circular(wide, 9.0), Clip::AntiAlias),
                        3 => scene.push_image_filter(ImageFilter::blur(FilterLength::new(1.5))),
                        4 => {
                            scene.push_transform(TransformLayer::at_rest(Matrix4::rotation_z(0.03)))
                        }
                        _ => scene.push_transform(TransformLayer::at_rest(Matrix4::scaling(
                            1.1, 0.7, 1.0,
                        ))),
                    };
                }
                1 if depth > 0 => {
                    depth -= 1;
                    scene.pop();
                }
                2..7 => {
                    let mut pane = glass(area, [1.0, 2.5][random.below(2) as usize]);
                    if let Some(group) = groups.get(random.below(6) as usize) {
                        pane = pane.with_group(Some(group.clone()));
                    }
                    scene.add(pane);
                }
                _ => {
                    scene.add_picture(picture(|canvas| {
                        for at in 0..=random.below(2) {
                            let area = area.translate(Vec2::new(f64::from(at) * 5.0, 0.0));
                            ink(canvas, &mut random, area, &image, &words);
                        }
                    }));
                }
            }
        }
        let scene = scene.build();
        let mut drawn = |apart| frame(&mut stage, apart, |painter| record(painter, &scene));
        let (own, shared) = (drawn(true), drawn(false));
        let worst = farthest(&own.pixels, &shared.pixels);
        assert!(worst.0 <= 2, "seed {seed}: {worst:?} levels off, x, y");
        own_passes += own.work.render_passes;
        shared_passes += shared.work.render_passes;
    }
    assert!(shared_passes < own_passes);
}

/// The items of a frame of `scene`, by their kind.
fn items_of(scene: &Scene) -> Vec<&'static str> {
    let (mut painter, items) = lowered_onto(WINDOW, |painter| record(painter, scene));
    painter.release_frame_graph_for_test();
    kinds(&items)
}

fn kinds(items: &[DrawItem]) -> Vec<&'static str> {
    let kind = |item: &DrawItem| match item {
        DrawItem::Segment(_) => "segment",
        DrawItem::Backdrop(_) => "pane",
        _ => "other",
    };
    items.iter().map(kind).collect()
}

/// Post `at` of a feed of two columns.
fn post(at: u32) -> Rect<f64> {
    let (column, row) = (f64::from(at % 2), f64::from(at / 2));
    Rect::from_xywh(10.0 + column * 310.0, 8.0 + row * 118.0, 300.0, 110.0)
}

/// A feed of eight posts, each a picture, a frosted button `inset` from its corner in `group` and the
/// label of that, the rows of it lists of their own.
fn feed(inset: f64, group: Option<&BackdropGroupKey>) -> Scene {
    let mut scene = SceneBuilder::new();
    for area in (0..8).map(post) {
        let button = Rect::from_xywh(area.right() - inset - 60.0, area.top() + 40.0, 60.0, 30.0);
        scene.add_picture(picture(|canvas| {
            canvas.draw_rect(area, &Paint::fill(Color::rgb(240, 120, 40)));
        }));
        let pane = glass(button, 4.0);
        scene.add(pane.with_group(group.cloned()));
        scene.add_picture(picture(|canvas| {
            canvas.draw_rect(button.inflate(-20.0, -10.0), &Paint::fill(Color::WHITE));
        }));
    }
    scene.build()
}

/// The buttons of a feed read the page of all its pictures, and one segment holds their labels. A button
/// whose blur reaches the next picture stays between the two, and so does one of a group: the next of it
/// shows the page as the first found it.
#[test]
fn the_buttons_of_a_feed_read_one_page() {
    let of_panes = |panes: usize| {
        let mut items = vec!["segment"];
        items.extend(vec!["pane"; panes]);
        items.push("segment");
        items
    };
    assert_eq!(items_of(&feed(40.0, None)), of_panes(8));
    let near = items_of(&feed(2.0, None));
    assert!(near.len() > of_panes(8).len(), "{near:?}");
    let given = items_of(&feed(40.0, Some(&BackdropGroupKey::new())));
    assert!(given.len() > of_panes(8).len(), "{given:?}");
}

/// Under a map that turns, the box of a list does not say which pixels it changes: the feed keeps its order.
#[test]
fn a_turned_feed_keeps_its_order() {
    let mut scene = SceneBuilder::new();
    scene.push_transform(TransformLayer::at_rest(Matrix4::rotation_z(0.02)));
    for area in [post(0), post(4)] {
        scene.add_picture(picture(|canvas| {
            canvas.draw_rect(area, &Paint::fill(Color::rgb(240, 120, 40)));
        }));
        scene.add(glass(area.inflate(-40.0, -30.0), 4.0));
    }
    let items = items_of(&scene.build());
    assert_eq!(items, ["segment", "pane", "segment", "pane"]);
}

/// A list goes beneath the panes of its own rect of a partial frame, into a segment of that rect.
#[test]
fn a_list_stays_in_its_rect_of_a_partial_frame() {
    let solid = |area: Rect<f64>| {
        picture(|canvas| canvas.draw_rect(area, &Paint::fill(Color::rgb(240, 120, 40))))
    };
    let (left, right) = (post(0), post(1));
    let (inner, below) = (right.inflate(-40.0, -30.0), post(5));
    let items_in_rects = |scenes: &[Scene]| {
        let (mut painter, items) = lowered_onto(WINDOW, |painter| {
            for (pass, scene) in (1..).zip(scenes) {
                painter.begin_region_pass(pass);
                let area = if pass == 1 { left } else { right.union(&below) };
                let rect = flui_layer::DamageRect::try_enclosing(area, WINDOW);
                let rect = rect.expect("finite").expect("on the window");
                let background = flui_layer::SceneBackground::default();
                let clear = crate::device::clear::ClearColor::of(background, false);
                painter.begin_partial_rect(rect, clear);
                record(painter, scene);
                painter.end_region_pass();
            }
        });
        painter.release_frame_graph_for_test();
        kinds(&items)
    };
    let scene = |fill: &dyn Fn(&mut SceneBuilder)| {
        let mut scene = SceneBuilder::new();
        fill(&mut scene);
        scene.build()
    };
    let ends_in_a_pane = scene(&|scene| {
        scene.add_picture(solid(left));
        scene.add(glass(left.inflate(-40.0, -30.0), 4.0));
    });
    let begins_with_a_list = scene(&|scene| {
        scene.add_picture(solid(right));
        scene.add(glass(inner, 4.0));
        scene.add_picture(solid(below));
    });
    assert_eq!(
        items_in_rects(&[ends_in_a_pane, begins_with_a_list]),
        ["segment", "pane", "segment", "pane"]
    );
    let ends_in_a_list = scene(&|scene| {
        scene.add_picture(solid(left));
    });
    let begins_with_a_pane = scene(&|scene| {
        scene.add(glass(inner, 4.0));
        scene.add_picture(solid(below));
    });
    assert_eq!(
        items_in_rects(&[ends_in_a_list, begins_with_a_pane]),
        ["segment", "segment", "pane"]
    );
}

/// A pane in a blurred layer reads what is drawn past the edge of the window, so a list out there
/// stays on it.
#[test]
fn a_list_past_the_edge_of_the_window_stays_on_the_pane_it_meets() {
    let mut stage = Stage::new((160, 120));
    let mut scene = SceneBuilder::new();
    scene.push_image_filter(ImageFilter::blur(FilterLength::new(6.0)));
    let area = Rect::from_xywh(-16.0, 20.0, 40.0, 60.0);
    scene.add_picture(picture(|canvas| {
        let page = Rect::from_xywh(-40.0, -40.0, 240.0, 200.0);
        canvas.draw_rect(page, &Paint::fill(Color::rgb(40, 120, 220)));
    }));
    scene.add(glass(area, 2.0));
    scene.add_picture(picture(|canvas| {
        let mark = Rect::from_xywh(-16.0, 24.0, 13.0, 50.0);
        canvas.draw_rect(mark, &Paint::fill(Color::RED));
    }));
    let scene = scene.build();
    let mut drawn = |apart| frame(&mut stage, apart, |painter| record(painter, &scene)).pixels;
    let worst = farthest(&drawn(true), &drawn(false));
    assert!(worst.0 <= 1, "{worst:?} levels off, x, y");
}

/// A line of no width is a pixel wide on a target that shows it smaller, past the extent of its list: one at the edge of
/// a label on the glass stays on the label.
#[test]
fn a_hairline_at_the_edge_of_a_label_stays_on_it() {
    let mut stage = Stage::new((160, 120));
    for step in 0..16 {
        let edge = 90.0 + f64::from(step) / 16.0;
        let mut scene = SceneBuilder::new();
        scene.add(glass(Rect::from_xywh(20.0, 10.0, 60.0, 30.0), 1.0));
        scene.add_picture(picture(|canvas| {
            let label = Rect::from_xywh(20.0, 20.0, 60.0, 70.0);
            canvas.draw_rect(label, &Paint::fill(Color::WHITE));
        }));
        scene.push_transform(TransformLayer::at_rest(Matrix4::scaling(0.25, 0.25, 1.0)));
        scene.add_picture(picture(|canvas| {
            let mut line = Path::new();
            line.move_to(Point::new(80.0, edge * 4.0));
            line.line_to(Point::new(320.0, edge * 4.0 + 1.0));
            canvas.draw_path(&line, &Paint::stroke(Color::RED, 0.0));
        }));
        scene.pop();
        let scene = scene.build();
        let mut drawn = |apart| frame(&mut stage, apart, |painter| record(painter, &scene)).pixels;
        let worst = farthest(&drawn(true), &drawn(false));
        assert!(worst.0 <= 1, "at {edge}: {worst:?} levels off, x, y");
    }
}
