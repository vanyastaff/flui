//! Path shadows and filtered subtrees a segment shows look as those that are composited on their own.

use super::{
    clip_frames::{Rendered, Stage},
    frame_graph::lowered_onto,
    held_draws::{SIZE, farthest},
    *,
};
use crate::{
    record::command_ir::{DrawItem, ExternalSource, ImageFilterSpec},
    tests::support::Numbers,
};
use flui_foundation::geometry::{Point, RRect, Vec2};
use flui_layer::BackdropGroupKey;
use flui_painting::{
    paint::{
        BlendMode, BlurStyle, Clip, FilterLength, GlassLens, ImageFilter, MaskFilter, Paint, Path,
        TileMode,
    },
    styling::Color,
};

const WINDOW: (u32, u32) = (640, 480);

/// A bubble with a tail, which no shadow of a box fits.
fn bubble(area: Rect<f64>) -> Path {
    let mut path = Path::new();
    let (left, right) = (area.left(), area.right());
    let (top, bottom) = (area.top(), area.bottom() - 6.0);
    path.move_to(Point::new(left, top));
    path.line_to(Point::new(right, top + 2.0));
    path.line_to(Point::new(right - 3.0, bottom));
    path.line_to(Point::new(left + 12.0, bottom));
    path.line_to(Point::new(left + 4.0, area.bottom()));
    path.line_to(Point::new(left + 5.0, bottom));
    path.close();
    path
}

pub(super) fn blurred(
    painter: &mut FramePainter,
    sigma: f64,
    draw: impl FnOnce(&mut FramePainter),
) {
    painter.save_layer_with_image_filter(ImageFilterSpec::Blur {
        sigma_x: sigma as f32,
        sigma_y: sigma as f32,
        correlation: 0.0,
        tile_mode: TileMode::Decal,
    });
    draw(painter);
    painter.restore_layer();
}

/// One frame by the route that composites each content on its own, or by the other.
pub(super) fn frame(
    stage: &mut Stage,
    apart: bool,
    draw: impl FnOnce(&mut FramePainter),
) -> Rendered {
    let drawn = stage.frame(|painter| {
        let graph = painter.replay_resources.frame_graph_mut();
        graph.keeps_composites_apart = apart;
        draw(painter);
    });
    drawn.expect("the frame renders")
}

/// Frames of path shadows of every style, filters and panes of glass on each other, under clips and
/// maps, are drawn alike by both routes and in fewer passes.
///
/// Red-check: let a blur read past its tile (`coverageOf` of `path_shadow.wgsl`), leave the scissor of
/// the mask pass out (`ShadowPasses::draw_sheet`), or drop `SheetTile::at` from `TexelMap::uv`.
///
/// ```diff
/// src/shaders/effects/path_shadow.wgsl
/// -if (any(at < tile.xy) || any(at >= tile.xy + tile.zw)) {
/// -return 0.0;
/// -}
/// ```
///
/// ```diff
/// src/replay/path_shadow.rs
///  if let Some(rect) = TexelRect::try_new(left, top, width, height) {
/// -pass.set_scissor(rect);
/// ```
///
/// ```diff
/// src/record/texel_map.rs
/// -let texel = (edge - self.corner[axis]) / self.texel[axis] + f64::from(self.first[axis]);
/// +let texel = (edge - self.corner[axis]) / self.texel[axis];
/// ```
#[test]
fn contents_shown_by_a_segment_look_as_on_their_own() {
    const SIZE: (u32, u32) = (160, 120);
    let mut stage = Stage::new(SIZE);
    let (mut own_passes, mut shown_passes) = (0, 0);
    for seed in 1..=60 {
        let has_lens = std::cell::Cell::new(false);
        let draw = |painter: &mut FramePainter| {
            let mut random = Numbers::new(seed);
            let group = BackdropGroupKey::new();
            let ground = Rect::from_xywh(0.0, 0.0, 110.0, 70.0);
            painter.draw_rect(ground, &Paint::fill(Color::rgb(40, 120, 220)));
            for _ in 0..12 {
                let mut place = |bound: u32| f64::from(random.below(bound * 2)) / 2.0;
                let (left, top) = (place(150) - 10.0, place(110) - 10.0);
                let (width, height) = (16.0 + place(28), 16.0 + place(28));
                let area = Rect::from_xywh(left, top, width, height);
                let byte = random.below(256) as u8;
                let color = Color::rgba(byte, 60, 200, [255, 150][random.below(2) as usize]);
                painter.save();
                match random.below(6) {
                    0 => painter.clip_rect(area.inflate(-1.5, 3.0), Clip::AntiAlias),
                    1 => painter.clip_rrect(RRect::from_rect_circular(area, 6.0), Clip::AntiAlias),
                    2 => painter.rotate(0.05),
                    3 => painter.scale(1.0, 0.6),
                    _ => {}
                }
                match random.below(6) {
                    0 | 1 => {
                        painter.draw_shadow(&bubble(area), color, 1.0 + random.below(12) as f32);
                    }
                    2 | 3 => {
                        let styles = [
                            BlurStyle::Normal,
                            BlurStyle::Solid,
                            BlurStyle::Outer,
                            BlurStyle::Inner,
                        ];
                        let sigma = [0.6, 3.0, 11.0][random.below(3) as usize];
                        let blur = MaskFilter::blur(styles[random.below(4) as usize], sigma);
                        let mode = [BlendMode::SrcOver, BlendMode::Multiply]
                            [usize::from(random.below(8) == 0)];
                        let paint = Paint::fill(color)
                            .with_mask_filter(blur.expect("a finite sigma"))
                            .with_blend_mode(mode);
                        painter.draw_path(&bubble(area), &paint);
                    }
                    4 => blurred(painter, [2.0, 6.0][random.below(2) as usize], |painter| {
                        painter.draw_shadow(&bubble(area), Color::BLACK, 4.0);
                        painter.draw_rect(area.inflate(-3.0, -3.0), &Paint::fill(color));
                    }),
                    _ => {
                        let blur = ImageFilter::blur(FilterLength::new(3.0));
                        let is_bent = random.below(2) == 0;
                        has_lens.set(has_lens.get() || is_bent);
                        let lens =
                            is_bent.then(|| GlassLens::new(6.0).depth(FilterLength::new(5.0)));
                        painter
                            .record_backdrop_filter(
                                area,
                                &blur,
                                BlendMode::SrcOver,
                                Some(&group),
                                lens.as_ref(),
                            )
                            .expect("the backdrop records");
                    }
                }
                painter.draw_rect(area.inflate(-7.0, -7.0), &Paint::fill(color));
                painter.restore();
            }
        };
        let own = frame(&mut stage, true, draw);
        let shown = frame(&mut stage, false, draw);
        let worst = farthest(&own.pixels, &shown.pixels);
        // The rim of a lens squeezes its backdrop, and with it what the two quads round apart in the
        // place they read.
        let near = if has_lens.get() { 2 } else { 1 };
        assert!(worst.0 <= near, "seed {seed}: {worst:?} levels off, x, y");
        assert!(
            shown.work.render_passes <= own.work.render_passes,
            "seed {seed}"
        );
        own_passes += own.work.render_passes;
        shown_passes += shown.work.render_passes;
    }
    assert!(
        shown_passes * 2 < own_passes,
        "{shown_passes} passes where {own_passes} were"
    );
}

/// The card `at` of a page of rows of six.
fn card(at: u32) -> Rect<f64> {
    let (column, row) = (f64::from(at % 6), f64::from(at / 6));
    Rect::from_xywh(40.0 + column * 90.0, 40.0 + row * 90.0, 50.0, 50.0)
}

fn label(painter: &mut FramePainter, area: Rect<f64>) {
    painter.draw_rect(
        area.inflate(-9.0, -9.0),
        &Paint::fill(Color::rgb(40, 120, 220)),
    );
}

fn shadowed(painter: &mut FramePainter, area: Rect<f64>, color: Color) {
    painter.draw_shadow(&bubble(area), color, 6.0);
    label(painter, area);
}

/// The path shadows, the tiles they are drawn as, and the sheets those lie in, of a frame `draw`
/// records; and how many segments draw it.
fn sheets_of(draw: impl FnOnce(&mut FramePainter)) -> [usize; 4] {
    let (mut painter, items) = lowered_onto(WINDOW, draw);
    let graph = painter.replay_resources.frame_graph();
    let attachment = (crate::pixel_space::AttachmentOrigin::ROOT, WINDOW);
    let [mut shadows, mut tiles, mut sheets, mut segments] = [0; 4];
    for item in &items {
        match item {
            DrawItem::PathShadow(op) => {
                shadows += 1;
                if op.stage.is_some() {
                    let drawn = graph.path_shadows(op.stage, attachment);
                    tiles += drawn.0.len();
                    sheets += drawn.1.len();
                }
            }
            DrawItem::Segment(_) => segments += 1,
            _ => {}
        }
    }
    painter.release_frame_graph_for_test();
    [shadows, tiles, sheets, segments]
}

/// The shadows of a page lie in one sheet and are shown by the segment that draws the page. Those of
/// one shape, blurred alike from the same place in a pixel, are one tile, whatever their colours.
#[test]
fn a_page_of_path_shadows_is_one_sheet() {
    let page = |shift: f64| {
        sheets_of(|painter| {
            for at in 0..24 {
                let area = card(at).translate(Vec2::new(shift * f64::from(at % 4), 0.0));
                shadowed(painter, area, Color::rgba(at as u8 * 9, 0, 0, 200));
            }
        })
    };
    assert_eq!(page(1.0), [24, 1, 1, 1]);
    assert_eq!(page(0.25), [24, 4, 1, 1]);
    let sizes = sheets_of(|painter| {
        for at in 0..24 {
            let area = card(at).inflate(-f64::from(at) / 2.0, 0.0);
            shadowed(painter, area, Color::BLACK);
        }
    });
    assert_eq!(sizes, [24, 24, 1, 1]);
}

/// A shadow that no pixel shows takes no tile and no part of a segment, wherever it stands among
/// those that do.
#[test]
fn a_shadow_out_of_sight_takes_no_tile() {
    let away = Rect::from_xywh(2000.0, 0.0, 70.0, 70.0);
    for unseen in 0..3 {
        let drawn = sheets_of(|painter| {
            for at in 0..3 {
                let area = if at == unseen { away } else { card(at) };
                painter.draw_shadow(&bubble(area), Color::BLACK, 6.0);
            }
        });
        assert_eq!(drawn, [3, 1, 1, 1], "the shadow {unseen} is away");
    }
    let alone = sheets_of(|painter| painter.draw_shadow(&bubble(away), Color::BLACK, 6.0));
    assert_eq!(alone, [1, 0, 0, 0]);
}

/// Shadows whose tiles are more texels than the window are drawn in sheets one after another, each
/// before the segment that shows it.
#[test]
fn shadows_of_many_texels_take_a_sheet_after_another() {
    let [shadows, tiles, sheets, segments] = sheets_of(|painter| {
        for at in 0..8 {
            let edge = 10.0 * f64::from(at);
            let area = Rect::from_ltrb(20.0 + edge, 20.0, 600.0, 460.0 - edge);
            shadowed(painter, area, Color::rgba(0, 0, 0, 90));
        }
    });
    assert_eq!([shadows, tiles], [8, 8]);
    assert!(
        sheets > 1 && sheets == segments,
        "{sheets} sheets of {segments} segments"
    );
}

/// A page of path shadows costs the three passes of one, and the page, and one of blurred cards the content, a
/// halving and two Gaussians of one, for the page's draw enlarges what they leave.
#[test]
fn a_page_of_contents_costs_one_pass_of_the_page() {
    let mut stage = Stage::new(WINDOW);
    let shadows = |painter: &mut FramePainter| {
        (0..24).for_each(|at| {
            shadowed(
                painter,
                card(at).inflate(-f64::from(at) / 2.0, 0.0),
                Color::BLACK,
            );
        });
    };
    assert_eq!(frame(&mut stage, false, shadows).work.render_passes, 4);
    let mut blurs = |count: u32| {
        let drawn = frame(&mut stage, false, |painter| {
            label(painter, Rect::from_xywh(0.0, 0.0, 640.0, 480.0));
            for at in 0..count {
                blurred(painter, 6.0, |painter| label(painter, card(at)));
                label(painter, card(at).inflate(-15.0, -15.0));
            }
        });
        drawn.work.render_passes
    };
    assert_eq!(blurs(24), 4 + 1);
}

/// A blur holds the texels it leaves, a quarter of the pixels it shows, until its segment draws it: four
/// blurs whose pixels are more than the window has are shown by one pass.
#[test]
fn a_blur_is_held_as_the_texels_it_leaves() {
    let mut stage = Stage::new(WINDOW);
    let drawn = frame(&mut stage, false, |painter| {
        for at in 0..4 {
            let area = Rect::from_xywh(20.0 + f64::from(at) * 20.0, 20.0, 400.0, 300.0);
            blurred(painter, 6.0, |painter| label(painter, area));
        }
    });
    // Two of them are blurred at once, what they hold being most of the window: a pass for the input of both and
    // three for their blurs.
    assert_eq!(drawn.work.render_passes, 2 * (1 + 3) + 1);
}

/// The last segment of a frame shows contents of each kind from one texture each: the shadows from
/// one.
#[test]
fn shadows_of_a_segment_name_one_texture() {
    let (mut painter, items) = lowered_onto(WINDOW, |painter| {
        for at in 0..6 {
            shadowed(
                painter,
                card(at).inflate(-f64::from(at) / 2.0, 0.0),
                Color::BLACK,
            );
        }
    });
    let graph = painter.replay_resources.frame_graph();
    let Some(DrawItem::Segment(segment)) = items.last() else {
        panic!("a segment shows the shadows");
    };
    let mut textures: Vec<_> = (segment.external_images.iter())
        .filter(|image| matches!(image.texture, ExternalSource::Content(..)))
        .map(|image| graph.shown(&image.texture).expect("a texture").0.texture())
        .collect();
    assert_eq!(textures.len(), 6);
    textures.dedup();
    assert_eq!(textures.len(), 1);
    painter.release_frame_graph_for_test();
}

/// Shadows that one tile serves look as those of their own do, in their own colours: beside each other,
/// at parts of a pixel, and cut by the window or a clip, where a tile is smaller and serves its like.
///
/// Red-check: give `SheetTile::shown_as` the corner of the tile it shows.
///
/// ```diff
/// src/record/shadow_sheet.rs
/// -corner: tile.corner,
/// +corner: self.tile.corner,
/// ```
#[test]
fn shadows_of_one_tile_look_as_on_their_own() {
    let draw = |painter: &mut FramePainter| {
        for at in 0..36_u8 {
            let (column, row) = (f64::from(at % 6), f64::from(at / 6));
            let shift = [0.0, 0.25, 0.5][usize::from(at % 3)];
            let corner = (column * 113.0 - 20.0 + shift, row * 81.0 - 12.0);
            let area = Rect::from_xywh(corner.0, corner.1, 70.0, 60.0);
            painter.save();
            if row > 3.0 {
                painter.clip_rect(area.inflate(-9.0, 12.0), Clip::AntiAlias);
            }
            let color = Color::rgba(at * 7, 250 - at * 6, 90, 220);
            painter.draw_shadow(&bubble(area), color, 6.0);
            painter.restore();
        }
    };
    let [shadows, tiles, ..] = sheets_of(draw);
    assert!(
        shadows == 36 && tiles < 24,
        "{tiles} tiles of {shadows} shadows"
    );
    let mut stage = Stage::new(WINDOW);
    let own = frame(&mut stage, true, draw);
    let shown = frame(&mut stage, false, draw);
    let worst = farthest(&own.pixels, &shown.pixels);
    assert!(worst.0 <= 1, "{worst:?} levels off, x, y");
}

/// The tiles held together are no more texels than the window has pixels, where a segment has no room
/// for the clip of the next shadow as well.
///
/// Red-check: count the tile of that shadow alone in `Order::is_shown_by_the_open`.
///
/// ```diff
/// src/record/content_place.rs
/// -if self.sheet.is_none() && self.filters.is_none() {
/// +if self.filters.is_none() {
/// ```
#[test]
fn shadows_past_the_table_of_clips_are_counted_with_their_sheet() {
    let (mut painter, items) = lowered_onto(WINDOW, |painter| {
        for at in 0..400_u32 {
            let (column, row) = (f64::from(at % 25), f64::from(at / 25));
            let width = 14.0 + f64::from(at) / 32.0;
            let area = Rect::from_xywh(column * 24.0, row * 27.0, width, 20.0);
            painter.save();
            let around = RRect::from_rect_circular(area.inflate(2.0, 2.0), 5.0);
            painter.clip_rrect(around, Clip::AntiAlias);
            painter.draw_shadow(&bubble(area), Color::BLACK, 2.0);
            painter.restore();
        }
    });
    let graph = painter.replay_resources.frame_graph();
    let attachment = (crate::pixel_space::AttachmentOrigin::ROOT, WINDOW);
    let mut held = Vec::new();
    for item in &items {
        if let DrawItem::PathShadow(op) = item
            && op.stage.is_some()
        {
            let (tiles, _) = graph.path_shadows(op.stage, attachment);
            let texels = tiles.iter().map(|tile| tile.tile.extent);
            held.push(texels.map(|(width, height)| width * height).sum::<u32>());
        }
    }
    painter.release_frame_graph_for_test();
    let segments = (items.iter()).filter(|item| matches!(item, DrawItem::Segment(_)));
    assert!(
        segments.count() > 2,
        "the clips fill the table of a segment"
    );
    assert!(
        held.iter().all(|texels| *texels <= WINDOW.0 * WINDOW.1)
            && held.iter().sum::<u32>() > WINDOW.0 * WINDOW.1,
        "{held:?}"
    );
}

/// A shadow out of sight builds no pipeline: it draws nothing with one.
#[test]
fn a_shadow_out_of_sight_builds_nothing() {
    let mut stage = Stage::new(WINDOW);
    let page = |painter: &mut FramePainter| label(painter, card(0));
    frame(&mut stage, false, page);
    let _ = stage.take_pipeline_builds();
    let builds_with = |stage: &mut Stage, left: f64| {
        frame(stage, false, |painter| {
            page(painter);
            let area = Rect::from_xywh(left, 0.0, 70.0, 70.0);
            painter.draw_shadow(&bubble(area), Color::BLACK, 6.0);
        });
        stage.take_pipeline_builds()
    };
    assert_eq!(builds_with(&mut stage, 2000.0), 0);
    assert!(builds_with(&mut stage, 20.0) > 0, "one that shows needs it");
}

/// What covers a part of a pixel, the blur of a shadow or the smooth clip of a layer, chooses between what is there and
/// the mixture, under every mode and on a device with one blend source and with two: over an opaque ground, a
/// translucent one and none. What `Color::blend` answers is the mixture.
///
/// Red-check: take the alpha of a shadow for that of its colour, on the host or in the shader, or mix by another
/// formula.
/// ```diff
/// src/record/command_ir/external.rs
/// -let is_coverage = is_coverage && coverage_must_not_fold(blend);
/// +let is_coverage = is_coverage && false;
/// ```
/// ```diff
/// src/shaders/texture_reading.wgsl
/// -if (in.far.z != 0.0) {
/// +if (in.far.z > 1.0) {
/// ```
/// ```diff
/// src/shaders/texture_reading.wgsl
/// -return mix(beneath, mixed, imageCoverage(in, in.position.xy));
/// +return mix(beneath, mixed, step(0.5, imageCoverage(in, in.position.xy)));
/// ```
#[test]
fn what_covers_a_part_of_a_pixel_mixes_that_part_under_every_mode() {
    let source = Color::rgba(200, 90, 40, 210);
    // From the left: opaque, translucent and nothing at all.
    let grounds = [
        Color::rgb(90, 160, 220),
        Color::rgba(20, 180, 50, 120),
        Color::TRANSPARENT,
    ];
    let band = (f64::from(SIZE.0) / 3.0).floor();
    let shape = bubble(Rect::from_xywh(20.0, 14.0, 116.0, 80.0));
    let shadow = |painter: &mut FramePainter, color: Color, mode: BlendMode| {
        let blur = MaskFilter::blur(BlurStyle::Normal, 4.0).expect("a finite sigma");
        let paint = Paint::fill(color).with_mask_filter(blur);
        painter.draw_path(&shape, &paint.with_blend_mode(mode));
    };
    let cut_layer = |painter: &mut FramePainter, color: Color, mode: BlendMode| {
        let whole = Rect::from_xywh(0.0, 0.0, f64::from(SIZE.0), f64::from(SIZE.1));
        painter.save();
        let within = crate::record::clip_chain::ClipOp::Intersect;
        painter.clip_path_operation(&shape, Clip::AntiAlias, within);
        let paint = Paint::fill(Color::BLACK).with_blend_mode(mode);
        painter.save_layer(Some(whole), &paint);
        painter.draw_rect(whole, &Paint::fill(color));
        painter.restore_layer();
        painter.restore();
    };
    type Draws<'a> = &'a dyn Fn(&mut FramePainter, Color, BlendMode);
    let contents: [(&str, Draws<'_>); 2] = [("a shadow", &shadow), ("a cut layer", &cut_layer)];
    for two in [false, true] {
        let Some(mut stage) = Stage::with_two_blend_sources(two, SIZE) else {
            continue;
        };
        for (kind, draw) in contents {
            let covered = frame(&mut stage, false, |painter| {
                draw(painter, Color::WHITE, BlendMode::SrcOver);
            });
            let parts: Vec<f32> = (covered.pixels.chunks(4))
                .map(|pixel| f32::from(pixel[0]) / 255.0)
                .collect();
            assert!(parts.iter().any(|part| (0.3..0.7).contains(part)), "{kind}");
            for &mode in flui_painting::testing::EVERY_BLEND_MODE {
                let mixtures = grounds.map(|ground| {
                    [ground, source.blend(ground, mode)].map(|color| {
                        let [red, green, blue, alpha] = color.to_rgba_f32_array();
                        [red * alpha, green * alpha, blue * alpha, alpha]
                    })
                });
                let drawn = frame(&mut stage, false, |painter| {
                    for (at, ground) in (0_u32..).zip(grounds) {
                        let left = f64::from(at) * band;
                        let area = Rect::from_xywh(left, 0.0, band + 2.0, f64::from(SIZE.1));
                        let paint = Paint::fill(ground).with_blend_mode(BlendMode::Src);
                        painter.draw_rect(area, &paint);
                    }
                    draw(painter, source, mode);
                });
                // The colour of a shadow is kept in eight bits, and these two divide by it.
                let bound = match mode {
                    BlendMode::ColorBurn | BlendMode::ColorDodge => 4.5,
                    _ => 2.0,
                };
                for (at, (pixel, part)) in drawn.pixels.chunks(4).zip(&parts).enumerate() {
                    let (x, y) = (at % SIZE.0 as usize, at / SIZE.0 as usize);
                    let [beneath, mixed] = mixtures[(x / band as usize).min(2)];
                    for channel in 0..4 {
                        let expected =
                            255.0 * (beneath[channel] * (1.0 - part) + mixed[channel] * part);
                        let off = (f32::from(pixel[channel]) - expected).abs();
                        assert!(
                            off <= bound,
                            "{kind} under {mode:?}, two sources {two}: channel {channel} at {x}, {y} \
                             is {}, not {expected}",
                            pixel[channel]
                        );
                    }
                }
            }
        }
    }
}
