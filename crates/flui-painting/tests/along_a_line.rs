//! A shaped paragraph set along a line, and its halo (ADR-0626).

use std::sync::Arc;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Point};
use flui_painting::typography::{TextSpan, TextStyle};
use flui_painting::{FontCollection, ShapedParagraph, TextContext, TextPainter};

fn word(text: &str) -> Arc<ShapedParagraph> {
    let style = TextStyle::new().with_font_size(20.0);
    let mut painter = TextPainter::new()
        .with_text(TextSpan::styled(text, style))
        .with_text_direction(TextDirection::Ltr);
    let mut text = TextContext::new(&FontCollection::new());
    (painter.layout(&mut text, 0.0, f64::INFINITY)).expect("a word has a size");
    painter.shaped()
}

fn angles(word: &ShapedParagraph) -> Vec<f32> {
    let turns = word
        .runs()
        .flat_map(|run| run.turns().expect("turned").to_vec());
    turns
        .map(|turn| {
            let (cos, sin) = turn.cos_sin();
            sin.atan2(cos).to_degrees()
        })
        .collect()
}

/// Down a street that turns a corner each letter goes the way the street does under it, and the one
/// at the corner goes between the two.
#[test]
fn letters_go_the_way_of_their_line() {
    let word = word("llllllll");
    let wide = word.size().width;
    let corner = Point::new(wide / 2.0, 0.0);
    let line = [Point::ZERO, corner, Point::new(corner.x, wide)];
    let (bent, _) = word.along(&line, 0.0, 10.0).expect("it fits");
    let angles = angles(&bent);
    assert_eq!(angles.len(), 8);
    assert!(
        angles[..3].iter().all(|angle| angle.abs() < 0.01),
        "{angles:?}"
    );
    assert!(
        angles[5..].iter().all(|angle| (angle - 90.0).abs() < 0.01),
        "{angles:?}"
    );
    assert!(angles.is_sorted(), "{angles:?}");
}

/// A mark over a letter is turned with it and about the same place, so it stays over the letter.
///
/// Red-check: a mark goes by its own place on the line.
/// ```diff
/// src/parley_text/shape/along.rs
/// -            letters[at] = base;
/// +            let _ = base;
/// ```
#[test]
fn a_mark_stays_on_its_letter() {
    let word = word("x\u{301}x\u{301}x\u{301}");
    let glyphs = |word: &ShapedParagraph| {
        let at = |run: flui_painting::ShapedRun<'_>| {
            let baseline = run.baseline();
            let glyphs = run.glyphs().iter();
            glyphs
                .map(move |it| (it.x, baseline + it.dy))
                .collect::<Vec<_>>()
        };
        word.runs().flat_map(at).collect::<Vec<_>>()
    };
    let upright = glyphs(&word);
    assert_eq!(upright.len(), 6, "each mark is a glyph of its own");
    let line: Vec<_> = (0..=40)
        .map(|step| {
            let (sin, cos) = (f64::from(step) * 0.08).sin_cos();
            Point::new(30.0 * cos, 30.0 * sin)
        })
        .collect();
    let (bent, _) = word.along(&line, 5.0, 10.0).expect("it fits");
    let (bent_at, angles) = (glyphs(&bent), angles(&bent));
    for at in [0, 2, 4] {
        assert_eq!(angles[at], angles[at + 1]);
        let away = |of: &[(f32, f32)]| (of[at].0 - of[at + 1].0).hypot(of[at].1 - of[at + 1].1);
        assert!((away(&upright) - away(&bent_at)).abs() < 0.01);
    }
    assert!(angles[4] - angles[0] > 20.0, "{angles:?}");
}

/// What has no room on the line, or no line, is not drawn.
#[test]
fn a_word_longer_than_its_line_is_refused() {
    let word = word("Rua Augusta");
    let wide = word.size().width;
    let line = |length: f64| [Point::new(3.0, 4.0), Point::new(3.0 + length, 4.0)];
    let along = |length: f64, start: f64| word.along(&line(length), start, 10.0).is_some();
    assert!(along(wide + 4.0, 2.0));
    assert!(!along(wide + 4.0, 6.0) && !along(wide + 4.0, -3.0) && !along(wide - 5.0, 0.0));
    assert!(!along(wide + 4.0, f64::NAN) && !along(f64::NAN, 0.0));
    assert!(word.along(&[], 0.0, 0.0).is_none());
    assert!(word.along(&[Point::ZERO], 0.0, 0.0).is_none());
    assert!(word.along(&[Point::ZERO; 3], 0.0, 0.0).is_none());
    let line = [Point::ZERO, Point::new(500.0, 0.0)];
    let (along, _) = word.along(&line, 0.0, 10.0).expect("it fits");
    assert!(along.along(&line, 0.0, 10.0).is_none(), "it has a line");
    assert!(along.letters().is_none());
}

/// On a line that is level the word is the one that was shaped, moved to where the line has it.
#[test]
fn a_level_line_moves_the_word() {
    let word = word("Rua Augusta");
    let line = [Point::new(100.0, 50.0), Point::new(400.0, 50.0)];
    let (level, at) = word.along(&line, 7.0, 12.0).expect("it fits");
    let pens = |word: &ShapedParagraph, by: Offset<f64>| {
        let mut pens = Vec::new();
        for run in word.runs() {
            for glyph in run.glyphs() {
                let down = f64::from(run.baseline() + glyph.dy);
                pens.push((f64::from(glyph.x) + by.dx, down + by.dy));
            }
        }
        pens
    };
    let upright = pens(&word, Offset::new(107.0, 50.0 - 12.0));
    for (one, other) in upright.iter().zip(pens(&level, at)) {
        assert!((one.0 - other.0).hypot(one.1 - other.1) < 0.001);
    }
    let ink = level.ink_bounds().expect("a face with bounds");
    assert!(ink.min_x().abs() < 0.01 && ink.min_y().abs() < 0.01);
    assert!((ink.width() - level.size().width).abs() < 0.01);
}

/// A halo asks for more room than its word by its width, on every side.
#[test]
fn a_halo_reaches_past_its_word() {
    let word = word("Rua");
    let (ink, halo) = (
        word.ink_bounds(),
        word.halo(2.0).expect("a width").ink_bounds(),
    );
    let (ink, halo) = (ink.expect("bounds"), halo.expect("bounds"));
    for by in [
        ink.min_x() - halo.min_x(),
        ink.min_y() - halo.min_y(),
        halo.max_x() - ink.max_x(),
        halo.max_y() - ink.max_y(),
    ] {
        assert!((by - 2.0).abs() < 0.02, "{by}");
    }
}

/// No width is no halo, and any other is one, however small: a glyph with none is the glyph itself.
#[test]
fn a_halo_has_a_width() {
    let word = word("Rua");
    assert!(
        ![0.0, -1.0, f64::NAN, f64::INFINITY]
            .map(|width| word.halo(width).is_some())
            .contains(&true)
    );
    assert!(word.halo(1e-6).is_some_and(|halo| halo.is_halo()));
    assert!(!word.is_halo());
}
