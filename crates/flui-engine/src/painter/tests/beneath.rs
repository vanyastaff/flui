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
use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Offset, Point, RRect, Vec2};
use flui_layer::{
    BackdropFilterLayer, BackdropGroupKey, BoundaryContent, Chunk, ContentBuilder, Scene,
    SceneBuilder, SceneOp, SceneOwner, SurfaceKey, TransformLayer,
};
use flui_painting::{
    AreaMesh, BlurSigma, BoxShadowSide, Canvas, DisplayList, FontCollection, LineMesh, LineWidth,
    ShapedParagraph,
    paint::{
        BlendMode, Clip, FilterLength, FilterQuality, Image, ImageFilter, Paint, Path, TextureId,
    },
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
    match random.below(11) {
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
        // Far past the box of its points, by a number of pixels no box of the list holds.
        8 => {
            let ends = [area.min, area.center()].map(|at| [at.x as f32, at.y as f32]);
            let mesh = LineMesh::builder().line(ends).finish();
            let mesh = mesh.expect("points within reach");
            canvas.draw_line_mesh(&mesh, LineWidth::Physical(18.0), color);
        }
        9 => {
            let ring = [
                [area.left(), area.bottom()],
                [area.center().x, area.top()],
                [area.right(), area.bottom()],
            ]
            .map(|at| at.map(|along| along as f32));
            let mut land = AreaMesh::builder();
            land.area(&[ring]).expect("a ring of finite points");
            canvas.draw_area_mesh(&land.finish(), color);
        }
        // Every pixel the clips around it show.
        _ => canvas.draw_color(Color::rgba(40, 200, 90, 40), BlendMode::SrcOver),
    }
}

/// Random pages of pictures and panes, in groups of the application's own and in none, in layers, under
/// clips, filters and maps of every kind.
///
/// Red-check: leave out any one of the tests of `FramePainter::go_beneath`: of the pixels of a pane, of the
/// open segment's, of a group the application gave.
/// ```diff
/// src/painter/beneath.rs
/// -            if read.meets(drawn) {
/// +            if false {
/// ```
/// ```diff
/// src/painter/beneath.rs
/// -            || (!self.current_segment.is_empty() && !self.current_segment.is_apart_from(drawn))
/// ```
/// ```diff
/// src/painter/beneath.rs
/// -            if pane.is_group_given || end - first == MOST_PANES {
/// +            if end - first == MOST_PANES {
/// ```
/// Red-check: leave out the pixels a width of the screen reaches past the list's extent.
/// ```diff
/// src/painter/beneath.rs
/// -                let fringe = FRINGE + list.physical_reach();
/// +                let fringe = FRINGE;
/// ```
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

/// The spike of a corner of a thin line, whose extent tells nothing of it, stays over the label it reaches.
#[test]
fn the_spike_of_a_hairline_stays_on_the_label_it_reaches() {
    let mut stage = Stage::new((160, 120));
    for step in 0..12 {
        let tip = 42.0 + f64::from(step) / 2.0;
        let mut scene = SceneBuilder::new();
        scene.add(glass(Rect::from_xywh(20.0, 5.0, 100.0, 10.0), 1.0));
        scene.add_picture(picture(|canvas| {
            // On the glass, so that it stays above it.
            let label = Rect::from_xywh(20.0, 10.0, 100.0, 30.0);
            canvas.draw_rect(label, &Paint::fill(Color::WHITE));
        }));
        scene.push_transform(TransformLayer::at_rest(Matrix4::scaling(0.1, 0.1, 1.0)));
        scene.add_picture(picture(|canvas| {
            let mut corner = Path::new();
            corner.move_to(Point::new(580.0, tip * 10.0 + 400.0));
            corner.line_to(Point::new(620.0, tip * 10.0));
            corner.line_to(Point::new(660.0, tip * 10.0 + 400.0));
            let line = Paint::stroke(Color::RED, 0.0).with_stroke_miter_limit(20.0);
            canvas.draw_path(&corner, &line);
        }));
        scene.pop();
        let scene = scene.build();
        let mut drawn = |apart| frame(&mut stage, apart, |painter| record(painter, &scene)).pixels;
        let worst = farthest(&drawn(true), &drawn(false));
        assert!(worst.0 <= 1, "at {tip}: {worst:?} levels off, x, y");
    }
}

/// A list that faults beneath a pane is left out alone: what stands around it draws as without it.
#[test]
fn a_list_that_faults_beneath_a_pane_is_left_out_alone() {
    let mut stage = Stage::new(WINDOW);
    let page = |faults: bool| {
        let mut scene = SceneBuilder::new();
        for area in (0..4).map(post) {
            scene.add_picture(picture(|canvas| {
                canvas.draw_rect(area, &Paint::fill(Color::rgb(240, 120, 40)));
            }));
            scene.add(glass(area.inflate(-40.0, -30.0), 4.0));
            scene.add_picture(picture(|canvas| {
                canvas.draw_rect(area.inflate(-60.0, -40.0), &Paint::fill(Color::WHITE));
            }));
            if faults {
                scene.add_picture(picture(|canvas| {
                    let mark = Rect::from_xywh(10.0, 470.0, 60.0, 8.0);
                    canvas.draw_rect(mark, &Paint::fill(Color::RED));
                    // A mode that reads the page seals the segment in the middle of the list.
                    let mixed = Paint::fill(Color::RED).with_blend_mode(BlendMode::Hue);
                    canvas.draw_rect(mark, &mixed);
                    canvas.draw_texture(TextureId::new(77), mark, None, FilterQuality::Low, 1.0);
                }));
            }
        }
        scene.build()
    };
    let mut drawn = |scene: &Scene| {
        let mut left_out = 0;
        let pixels = frame(&mut stage, false, |painter| {
            let mut dispatcher = LayerDispatcher::new(painter);
            let recorded =
                record_scene(scene.version(), None, CachePolicy::Bypass, &mut dispatcher);
            left_out = recorded.expect("the scene records").chunks_left_out;
        });
        (pixels.pixels, left_out)
    };
    let (whole, none) = drawn(&page(false));
    let (without, four) = drawn(&page(true));
    assert_eq!((none, four), (0, 4));
    assert_eq!(farthest(&whole, &without).0, 0);
}

/// Lists kept from one frame to the next are taken from and put into the segment under the panes as
/// into any other.
#[test]
fn kept_lists_look_as_recorded_beneath_the_panes() {
    let mut stage = Stage::new(WINDOW);
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let mut content = BoundaryContent::builder();
    for (at, area) in (0_u32..8).map(|at| (at, post(at))) {
        let mut chunk = |content: &mut ContentBuilder, ordinal, list| {
            let version = writer.next_content_version().expect("a content version");
            let chunk = Chunk::new(RenderId::new(at as usize + 2), ordinal, version, list);
            content.chunk(Arc::new(chunk));
        };
        let button = Rect::from_xywh(area.left() + 180.0, area.top() + 40.0, 60.0, 30.0);
        let photo = picture(|canvas| {
            let round = RRect::from_rect_circular(area, 9.0);
            canvas.draw_rrect(round, &Paint::fill(Color::rgb(30 * at as u8, 120, 40)));
            canvas.draw_circle(area.center(), 30.0, &Paint::fill(Color::WHITE));
        });
        chunk(&mut content, 0, photo);
        content.push_effect(glass(button, 4.0), RenderId::new(at as usize + 2), 1);
        let label = picture(|canvas| {
            canvas.draw_rect(button.inflate(-20.0, -10.0), &Paint::fill(Color::BLACK));
        });
        chunk(&mut content, 2, label);
        content.pop_effect();
    }
    writer.push(SceneOp::Publish {
        node: writer.current().root(),
        content: Arc::new(content.finish()),
    });
    let surface = SurfaceKey::new(WINDOW, flui_foundation::SurfaceGeneration::ZERO);
    owner.apply(surface).expect("the scene applies");
    let items = items_of(&Scene::from_version(owner.current().clone()));
    assert_eq!(items[..9], [&["segment"][..], &["pane"; 8]].concat());
    let mut drawn = |reads, apart| {
        let mut kept = 0;
        let rendered = frame(&mut stage, apart, |painter| {
            let mut dispatcher = LayerDispatcher::new(painter);
            let recorded = record_scene(owner.current(), None, reads, &mut dispatcher);
            kept = recorded.expect("the scene records").recording_cache_hits;
        });
        (rendered.pixels, kept)
    };
    let (own, _) = drawn(CachePolicy::Bypass, true);
    let frames = [(); 4].map(|()| drawn(CachePolicy::Enabled, false));
    assert_eq!(frames[3].1, 16, "every list is kept");
    for (pixels, _) in &frames {
        assert!(farthest(&own, pixels).0 <= 1);
    }
}

/// What a list beneath a pane takes from the budget of the frame is what it draws, whatever the segments
/// of the pool retain.
#[test]
fn lists_beneath_a_pane_are_charged_for_what_they_draw() {
    let marks = |count: u32, faults: bool| {
        let mut scene = SceneBuilder::new();
        scene.add(glass(post(0), 4.0));
        for at in 0..count {
            scene.add_picture(picture(|canvas| {
                let mark = Rect::from_xywh(f64::from(at % 60) * 10.0, 300.0, 8.0, 8.0);
                if faults {
                    canvas.draw_texture(TextureId::new(77), mark, None, FilterQuality::Low, 1.0);
                } else {
                    canvas.draw_rect(mark, &Paint::fill(Color::RED));
                }
            }));
        }
        scene.build()
    };
    // A page of layers leaves segments of many draws in the pool.
    let layers = {
        let mut scene = SceneBuilder::new();
        for area in (0..6).map(post) {
            scene.push_opacity(0.5);
            scene.add_picture(picture(|canvas| {
                for at in 0..2000 {
                    let mark = area.inflate(-f64::from(at % 50), 0.0);
                    canvas.draw_rect(mark, &Paint::fill(Color::RED));
                }
            }));
            scene.pop();
        }
        scene.build()
    };
    let mut stage = Stage::new(WINDOW);
    let mut charged = |count, faults| {
        frame(&mut stage, false, |painter| record(painter, &layers));
        let mut bytes = 0;
        frame(&mut stage, false, |painter| {
            record(painter, &marks(count, faults));
            bytes = painter.current_segment.budget.charges().bytes;
        });
        bytes
    };
    for faults in [false, true] {
        let (few, many) = (charged(2, faults), charged(66, faults));
        assert!(many < few + 64 * 1024, "{few} bytes, then {many}");
    }
}

/// A list looks past 32 panes at the most, so a long feed copies the page once for as many.
#[test]
fn a_list_goes_beneath_no_more_than_32_panes() {
    let small = |at: u32| {
        let (column, row) = (f64::from(at % 8), f64::from(at / 8));
        Rect::from_xywh(column * 80.0, row * 80.0, 70.0, 70.0)
    };
    let feed = |count: u32| {
        let mut scene = SceneBuilder::new();
        for area in (0..count).map(small) {
            scene.add_picture(picture(|canvas| {
                canvas.draw_rect(area, &Paint::fill(Color::rgb(240, 120, 40)));
            }));
            scene.add(glass(area.inflate(-25.0, -25.0), 2.0));
        }
        items_of(&scene.build())
    };
    let first = feed(33);
    assert_eq!(first[33..], ["pane", "segment"]);
    let past = feed(34);
    assert_eq!(past[33..], ["pane", "segment", "pane"]);
}
