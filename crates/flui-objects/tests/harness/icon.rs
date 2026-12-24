//! Rows of `RenderIcon`: what an update of its style asks of the frame.

use std::sync::Arc;

use flui_objects::RenderIcon;
use flui_painting::styling::Color;
use flui_painting::typography::{FontWeight, TextFill, TextStyle};
use flui_painting::{DrawOp, ShapedParagraph};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::testing::{BoxQueryRun as _, FrameRun, Probe as _, RenderTester, box_node};
use flui_rendering::traits::TextBaseline;

use super::loose;

/// The glyph `run` painted last, and its colour.
fn painted(run: &FrameRun) -> (Arc<ShapedParagraph>, Color) {
    let list = run.draw_list();
    let mut glyphs = list.iter().filter_map(|command| match &command.op {
        DrawOp::Paragraph {
            paragraph, fill, ..
        } => Some((
            Arc::clone(paragraph),
            fill.color().expect("an icon has one colour"),
        )),
        _ => None,
    });
    let glyph = glyphs.next().expect("the glyph is painted");
    assert!(glyphs.next().is_none(), "one glyph is painted");
    glyph
}

/// An icon takes another colour as a repaint of the glyph it has shaped, and what shapes the glyph
/// another way as a layout.
pub(super) fn harness_icon_takes_a_colour_over_the_glyph_it_has() {
    let style = |color| TextStyle::new().with_color(color);
    let mut run = RenderTester::mount(box_node(RenderIcon::new(
        20.0,
        Some('A'),
        style(Color::BLACK),
    )))
    .with_constraints(loose(80.0))
    .run_frame();
    let root = run.root();
    let update = |run: &mut FrameRun, side, glyph, style: TextStyle, weight| {
        let mut impact = RenderUpdateImpact::NONE;
        flui_rendering::testing::update_render_object::<RenderIcon>(
            run.owner_mut(),
            root,
            |icon| {
                impact = icon.update(side, Some(glyph), style, None, weight);
                impact
            },
        );
        run.pump();
        impact
    };
    let (shaped, color) = painted(&run);
    assert_eq!(color, Color::BLACK);

    let red = style(Color::RED);
    let tint = update(&mut run, 20.0, 'A', red.clone(), 0);
    assert_eq!(tint, RenderUpdateImpact::PAINT);
    let (tinted, color) = painted(&run);
    assert_eq!(color, Color::RED);
    assert!(
        Arc::ptr_eq(&tinted, &shaped),
        "the glyph is not shaped again"
    );
    let same = update(&mut run, 20.0, 'A', red.clone(), 0);
    assert_eq!(same, RenderUpdateImpact::NONE);

    let bold = red.with_font_weight(FontWeight::BOLD);
    for (what, side, glyph, style, weight) in [
        ("its weight", 20.0, 'A', bold.clone(), 0),
        ("the weight of all text", 20.0, 'A', bold.clone(), 100),
        ("its side", 30.0, 'A', bold.clone(), 100),
        ("its glyph", 30.0, 'B', bold.clone(), 100),
        (
            "its side and colour",
            20.0,
            'B',
            bold.with_color(Color::BLUE),
            100,
        ),
    ] {
        let impact = update(&mut run, side, glyph, style.clone(), weight);
        assert_eq!(impact, RenderUpdateImpact::LAYOUT, "{what}");
        assert_eq!(run.box_geometry(root).width, side, "{what}");
        let (glyph, color) = painted(&run);
        assert_eq!(Some(TextFill::Color(color)), style.fill, "{what}");
        assert!(!Arc::ptr_eq(&glyph, &shaped), "{what}");
    }
}

/// An icon that only a listed family has stands where it does as an icon of that family, though
/// the line it is laid out on is the first family's.
pub(super) fn harness_icon_of_a_listed_family_stands_as_one_of_its_own() {
    let icon = |family: &'static str, listed: &[&'static str]| {
        let style = TextStyle {
            font_family: Some(family.into()),
            font_family_fallback: listed.iter().copied().collect(),
            ..TextStyle::new().with_color(Color::BLACK)
        };
        let mut run = RenderTester::mount(box_node(RenderIcon::new(24.0, Some('\u{e88a}'), style)))
            .with_constraints(loose(80.0))
            .run_frame();
        run.check_predictions()
            .expect("a box lays its glyph out where it said it would");
        let root = run.root();
        let foot = run
            .dry_baseline(root, loose(80.0), TextBaseline::Ideographic)
            .expect("an icon has the foot of its line");
        let list = run.draw_list();
        let painted = list.iter().find_map(|command| match &command.op {
            DrawOp::Paragraph {
                paragraph, offset, ..
            } => {
                let glyphs = paragraph.runs().next().expect("the glyph is shaped");
                let baseline = f64::from(glyphs.baseline());
                let face = glyphs.face().blob().bytes();
                Some((Arc::clone(face), baseline, offset.dy + baseline, foot))
            }
            _ => None,
        });
        painted.expect("the glyph is painted")
    };
    let (face, of_line, stands, foot) = icon("Material Icons", &[]);
    let (listed_face, of_first, listed, listed_foot) = icon("Roboto", &["Material Icons"]);
    assert_eq!((*listed_face).as_ref(), (*face).as_ref());
    assert_eq!(
        stands, of_line,
        "the line of an icon's own family is its own"
    );
    assert!(of_line - of_first > 1.0, "premise: the lines differ");
    assert!((listed - stands).abs() < 1e-3, "{listed} for {stands}");
    assert!(
        (listed_foot - foot).abs() < 1e-3,
        "{listed_foot} for {foot}"
    );
}
