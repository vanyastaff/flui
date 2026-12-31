//! Letters set along a line, and the halo of a word (ADR-0626).

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Offset, Point};
use flui_layer::{SceneBuilder, TransformLayer};
use flui_painting::styling::Color;
use flui_painting::typography::{TextSpan, TextStyle};
use flui_painting::{Canvas, FontCollection, ShapedParagraph};

use crate::headless::HeadlessRenderer;
use crate::tests::support::{renderer_or_skip, shaped_paragraph};

const SIDE: u32 = 200;

fn word(text: &str) -> Arc<ShapedParagraph> {
    let style = TextStyle::new().with_font_size(24.0);
    shaped_paragraph(&FontCollection::new(), TextSpan::styled(text, style))
}

/// The darkness of each pixel of what `draw` draws under `matrix`, 0 for the white ground.
fn darkness(
    renderer: &HeadlessRenderer,
    matrix: Matrix4,
    draw: impl FnOnce(&mut Canvas),
) -> Vec<u8> {
    let mut canvas = Canvas::new();
    draw(&mut canvas);
    let mut builder = SceneBuilder::new();
    builder.push_transform(TransformLayer::at_rest(matrix));
    builder.add_picture(canvas.finish());
    builder.pop();
    let mut capture = (renderer.retained_capture((SIDE, SIDE))).expect("a target");
    capture.render_unmanaged(&builder.build()).expect("a frame");
    let pixels = capture.read_rgba().expect("its pixels");
    let pixels = pixels.as_chunks::<4>().0.iter();
    pixels.map(|pixel| 255 - pixel[1]).collect()
}

/// A word along a straight line that is not level is the word drawn under that turn, letter by letter,
/// under a further transform too.
///
/// Red-check: a letter stands where it should and upright.
/// ```diff
/// src/record/batches/text/recorder.rs
/// -        let (cos, sin) = turn.cos_sin();
/// +        let (cos, sin) = (turn.cos_sin().0.signum(), 0.0);
/// ```
#[test]
fn a_word_along_a_straight_line_is_the_word_turned() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let word = word("Augusta");
    let (from, angle) = (Point::new(30.0, 25.0), 0.7_f64);
    let to = Point::new(from.x + 200.0 * angle.cos(), from.y + 200.0 * angle.sin());
    let (along, at) = word.along(&[from, to], 10.0, 20.0).expect("it fits");
    let along = Arc::new(along);
    for matrix in [Matrix4::IDENTITY, Matrix4::scaling(1.3, 1.3, 1.0)] {
        let set = darkness(&renderer, matrix, |canvas| {
            canvas.draw_paragraph(&along, at, Color::BLACK);
        });
        let turned = darkness(&renderer, matrix, |canvas| {
            canvas.translate(from.x, from.y);
            canvas.rotate(angle);
            canvas.draw_paragraph(&word, Offset::new(10.0, -20.0), Color::BLACK);
        });
        assert!(set.iter().any(|dark| *dark > 200), "a word is drawn");
        let apart = set.iter().zip(&turned).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(apart <= Some(6), "{apart:?} levels apart");
    }
}

/// The halo of a word covers all of it and reaches as far past it as it was told, on the device's grid,
/// where a letter is a mask, and off it, where it is a field.
///
/// Red-check: a field is that of the letter.
/// ```diff
/// src/record/batches/text/recorder.rs
/// -            .with_synthesis(run.synthesis())
/// +            .with_synthesis(flui_painting::glyphs::Synthesis::default())
/// ```
#[test]
fn a_halo_goes_round_its_word() {
    const WIDTH: f64 = 3.0;
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let word = word("Rio");
    let halo = Arc::new(word.halo(WIDTH).expect("a width"));
    let turned = Matrix4::translation(60.0, 30.0, 0.0) * Matrix4::rotation_z(0.6);
    for matrix in [Matrix4::translation(30.0, 40.0, 0.0), turned] {
        let mut drawn = [&word, &halo].map(|paragraph| {
            darkness(&renderer, matrix, |canvas| {
                canvas.draw_paragraph(paragraph, Offset::ZERO, Color::BLACK);
            })
        });
        let side = SIDE as usize;
        let inked: Vec<_> = (0..side * side)
            .filter(|&at| drawn[0][at] >= 128)
            .map(|at| ((at % side) as f64, (at / side) as f64))
            .collect();
        assert!(inked.len() > 100, "a word is drawn");
        let [word, halo] = &mut drawn;
        for at in 0..side * side {
            assert!(halo[at].saturating_add(8) >= word[at], "a hole at {at}");
            let (x, y) = ((at % side) as f64, (at / side) as f64);
            let away = (inked.iter())
                .map(|(to_x, to_y)| (x - to_x).hypot(y - to_y))
                .fold(f64::INFINITY, f64::min);
            // An inked pixel may begin half a pixel within its letter, or half past it.
            if away < WIDTH - 1.1 {
                assert!(halo[at] > 200, "{} at {away} from the word", halo[at]);
            }
            if away > WIDTH + 1.6 {
                assert!(halo[at] < 30, "{} at {away} from the word", halo[at]);
            }
        }
    }
}
