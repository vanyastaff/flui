//! The pass whose occluders hide what lies beneath them takes every kind of draw that has a
//! twin for it (ADR-0427 §3), and shows what the ordered pass shows.

use super::{clip_frames::Stage, *};
use crate::tests::support::shaped_paragraph;
use flui_foundation::geometry::{Offset, Point, RRect, Radius};
use flui_painting::{
    FontCollection, ShapedParagraph,
    paint::{BlendMode, Clip, Image, Paint, Path, Shader, TileMode},
    styling::{Color, ColorRamp},
    typography::{TextSpan, TextStyle},
};

const SIZE: (u32, u32) = (256, 192);

type Draw = Box<dyn Fn(&mut FramePainter)>;

fn round(left: f64, top: f64, right: f64, bottom: f64, radius: f64) -> RRect {
    RRect::from_rect_circular(Rect::from_ltrb(left, top, right, bottom), radius)
}

fn fill(red: u8, green: u8, blue: u8) -> Paint {
    Paint::fill(Color::rgb(red, green, blue))
}

fn words(text: &str) -> Arc<ShapedParagraph> {
    let style = TextStyle::new().with_font_size(20.0);
    shaped_paragraph(&FontCollection::new(), TextSpan::styled(text, style))
}

/// A page and a card on it, which hide what is painted before them.
fn page(painter: &mut FramePainter) {
    let whole = Rect::from_ltrb(0.0, 0.0, 256.0, 192.0);
    painter.draw_rect(whole, &fill(240, 240, 240));
}

fn card(painter: &mut FramePainter) {
    painter.draw_rrect(round(40.0, 30.0, 200.0, 150.0, 14.0), &fill(250, 210, 40));
}

/// Every kind of draw the pass takes beside its own, each at `(0, 0)` in a box of about 60 by 40.
fn kinds() -> Vec<(&'static str, Draw)> {
    let area = Rect::from_ltrb(0.0, 0.0, 60.0, 40.0);
    let ramp = || ColorRamp::from([Color::rgba(200, 0, 40, 255), Color::rgba(0, 40, 200, 90)]);
    let radial = Shader::RadialGradient {
        center: Offset::new(30.0, 20.0),
        radius: 34.0,
        ramp: ramp(),
        tile_mode: TileMode::Clamp,
        focal: None,
        focal_radius: None,
    };
    let sweep = Shader::SweepGradient {
        center: Offset::new(30.0, 20.0),
        ramp: ramp(),
        tile_mode: TileMode::Clamp,
        start_angle: 0.0,
        end_angle: std::f64::consts::TAU,
    };
    let picture = |alpha: u8| Image::from_rgba8(8, 8, [30, 140, 90, alpha].repeat(64));
    let (opaque, translucent) = (picture(255), picture(120));
    let text = words("Turned");
    let elliptical = RRect::from_rect_and_corners(
        area,
        Radius::elliptical(30.0, 10.0),
        Radius::elliptical(8.0, 24.0),
        Radius::circular(16.0),
        Radius::ZERO,
    );
    let mut leaf = Path::new();
    leaf.move_to(Point::new(2.0, 20.0));
    leaf.quadratic_bezier_to(Point::new(30.0, -14.0), Point::new(58.0, 20.0));
    leaf.quadratic_bezier_to(Point::new(30.0, 54.0), Point::new(2.0, 20.0));
    leaf.close();
    vec![
        (
            "a turned box",
            Box::new(move |painter| {
                painter.rotate(0.3);
                painter.draw_rrect(RRect::from_rect_circular(area, 6.0), &fill(20, 90, 200));
            }),
        ),
        (
            "an elliptical box",
            Box::new(move |painter| painter.draw_rrect(elliptical, &fill(20, 90, 200))),
        ),
        (
            "an arc",
            Box::new(move |painter| painter.draw_arc(area, 0.4, 3.9, true, &fill(20, 90, 200))),
        ),
        (
            "a radial gradient",
            Box::new(move |painter| {
                painter.draw_rect(area, &Paint::default().with_shader(radial.clone()));
            }),
        ),
        (
            "a sweep gradient",
            Box::new(move |painter| {
                painter.draw_rect(area, &Paint::default().with_shader(sweep.clone()));
            }),
        ),
        (
            "an image",
            Box::new(move |painter| painter.draw_image(&opaque, area, BlendMode::SrcOver)),
        ),
        (
            "a translucent image",
            Box::new(move |painter| painter.draw_image(&translucent, area, BlendMode::SrcOver)),
        ),
        (
            "turned text",
            Box::new(move |painter| {
                painter.rotate(0.3);
                painter.draw_paragraph(&text, Point::new(0.0, 0.0), Color::BLACK);
            }),
        ),
        (
            "a path",
            Box::new(move |painter| painter.draw_path(&leaf, &fill(20, 90, 200))),
        ),
    ]
}

/// `draw` beneath the card, half beneath it, and on it, among text and under a rounded clip.
fn around_the_card(painter: &mut FramePainter, text: &Arc<ShapedParagraph>, draw: &Draw) {
    let at = |painter: &mut FramePainter, x: f32, y: f32| {
        painter.save();
        painter.translate(Offset::new(x.into(), y.into()));
        draw(painter);
        painter.restore();
    };
    page(painter);
    at(painter, 90.0, 60.0);
    at(painter, 10.0, 20.0);
    card(painter);
    painter.draw_paragraph(text, Point::new(50.0, 40.0), Color::BLACK);
    at(painter, 60.0, 70.0);
    painter.save();
    painter.clip_rrect(round(130.0, 80.0, 196.0, 140.0, 18.0), Clip::AntiAlias);
    painter.draw_rect(
        Rect::from_ltrb(120.0, 70.0, 210.0, 146.0),
        &fill(90, 90, 90),
    );
    at(painter, 128.0, 92.0);
    painter.restore();
    painter.draw_paragraph(text, Point::new(120.0, 120.0), Color::WHITE);
}

fn assert_same(what: &str, shared: &[u8], ordered: &[u8]) {
    let differing: Vec<_> = std::iter::zip(shared.as_chunks::<4>().0, ordered.as_chunks::<4>().0)
        .enumerate()
        .filter(|(_, (one, other))| one != other)
        .map(|(at, (one, other))| (at as u32 % SIZE.0, at as u32 / SIZE.0, *one, *other))
        .collect();
    assert!(
        differing.is_empty(),
        "{what}: {} pixels: {:?}",
        differing.len(),
        &differing[..8.min(differing.len())]
    );
}

/// Each kind of draw beside a card that hides some of it takes one pass with the card, and
/// leaves the pixels the ordered pass leaves.
///
/// Red-check: draw the ordinary steps at depth 0, and what lies beneath the card shows on it.
#[test]
fn every_kind_beside_a_card_is_drawn_in_its_pass_and_changes_no_pixel() {
    let text = words("On the card");
    for (what, draw) in kinds() {
        let mut stage = Stage::new(SIZE);
        let shared = stage
            .frame(|painter| around_the_card(painter, &text, &draw))
            .expect("the frame renders");
        assert_eq!(shared.early_z_passes, 1, "{what}");
        let ordered = stage.in_order(|painter| around_the_card(painter, &text, &draw));
        assert_eq!(ordered.early_z_passes, 0, "{what} in order");
        assert_same(what, &shared.pixels, &ordered.pixels);
    }
}

/// All the kinds at once, so that each follows another within one pass.
#[test]
fn the_kinds_follow_each_other_in_one_pass() {
    let text = words("On the card");
    let kinds = kinds();
    let all = |painter: &mut FramePainter| {
        for (_, draw) in &kinds {
            around_the_card(painter, &text, draw);
        }
    };
    let mut stage = Stage::new(SIZE);
    let shared = stage.frame(all).expect("the frame renders");
    assert_eq!(shared.early_z_passes, 1);
    let ordered = stage.in_order(all);
    assert_same("all kinds", &shared.pixels, &ordered.pixels);
}

/// A page whose cover is too small to pay for a depth stays in the ordered pass, and so does a
/// draw that has no twin.
#[test]
fn a_small_cover_and_a_draw_without_a_twin_stay_in_the_ordered_pass() {
    let picture = Image::from_rgba8(8, 8, [30, 140, 90, 255].repeat(64));
    let area = Rect::from_ltrb(50.0, 40.0, 90.0, 80.0);
    let mut stage = Stage::new(SIZE);
    let mut passes = |draw: &dyn Fn(&mut FramePainter)| {
        let frame = stage.frame(draw).expect("the frame renders");
        frame.early_z_passes
    };
    // A 32nd of the page is less than the 4096 pixels any page asks for.
    let cover = |side: f64| {
        let picture = &picture;
        move |painter: &mut FramePainter| {
            page(painter);
            painter.draw_image(picture, area, BlendMode::SrcOver);
            painter.draw_rect(
                Rect::from_ltrb(60.0, 50.0, 60.0 + side, 114.0),
                &fill(9, 9, 9),
            );
        }
    };
    assert_eq!(passes(&cover(63.0)), 0, "a cover of 4032 pixels");
    assert_eq!(passes(&cover(64.0)), 1, "a cover of 4096 pixels");
    let sharing_edges = |painter: &mut FramePainter| {
        page(painter);
        card(painter);
        let mut corner = Path::new();
        corner.move_to(Point::new(50.0, 40.0));
        corner.line_to(Point::new(90.0, 44.0));
        corner.line_to(Point::new(60.0, 80.0));
        corner.close();
        painter.draw_path(&corner, &fill(9, 9, 9).with_shared_edges(true));
    };
    assert_eq!(passes(&sharing_edges), 0, "a path at four samples");
}

/// Upright and turned boxes in turn, whose run would be a draw for each: past a few stretches it
/// is one, and its boxes hide what the runs before it painted, not each other.
///
/// Red-check: give the rectangles of such a run their depths after the run's own, and each hides
/// the turned box that lies on it.
#[test]
fn boxes_of_two_kinds_in_turn_are_one_draw_and_change_no_pixel() {
    let picture = Image::from_rgba8(8, 8, [30, 140, 90, 255].repeat(64));
    let rows = |rows: u32| {
        let picture = &picture;
        move |painter: &mut FramePainter| {
            page(painter);
            let whole = Rect::from_ltrb(0.0, 0.0, 256.0, 192.0);
            painter.draw_image(picture, whole, BlendMode::SrcOver);
            for row in 0..rows {
                let top = f64::from(row) * 20.0;
                painter.draw_rrect(round(4.0, top, 200.0, top + 60.0, 5.0), &fill(200, 30, 30));
                painter.save();
                painter.translate(Offset::new(30.0, top + 10.0));
                painter.rotate(0.2);
                painter.draw_rect(Rect::from_ltrb(0.0, 0.0, 70.0, 12.0), &fill(20, 90, 200));
                painter.restore();
            }
        }
    };
    let mut stage = Stage::new(SIZE);
    let [four, six] = [4, 6].map(|count| {
        let shared = stage.frame(rows(count)).expect("the frame renders");
        assert_eq!(shared.early_z_passes, 1, "{count} rows");
        let ordered = stage.in_order(rows(count));
        assert_same("boxes in turn", &shared.pixels, &ordered.pixels);
        shared.work.draws
    });
    assert_eq!(four, six, "four rows and six take the same calls");
}
