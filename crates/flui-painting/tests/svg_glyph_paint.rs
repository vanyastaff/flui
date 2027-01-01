//! What each branch of the `SVG ` subset interpreter draws (ADR-0476 §1),
//! read pixel by pixel: gradients and their units, spread and `href`
//! chains, strokes, the basic shapes, the root's `viewBox`, a `<use>`'s
//! offset under its transform, `evenodd`, `style`, percentages, a rotation,
//! a palette entry's alpha and a group's opacity.

use flui_painting::glyphs::{GlyphContent, GlyphImage};
use flui_painting::testing::{SvgDocument, svg_glyph_font};

use crate::svg_glyph::{SQUARE, document, draw, near, rasterizer};

/// The size the rows draw at: 40 px per em, so a pixel is 25 font units and
/// the square (50,0)..(850,800) is the pixels 2..34 across and 0..32 up.
const SIZE: f32 = 40.0;
const UNITS_PER_PIXEL: f32 = 25.0;

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const CLEAR: [u8; 4] = [0, 0, 0, 0];

/// The texel of the pixel `px` right of the pen and `py` above the baseline
/// (the pixel whose lower-left corner that is), straight alpha; transparent
/// outside the image.
fn probe(image: &GlyphImage, px: i32, py: i32) -> [u8; 4] {
    let column = px - image.left();
    let row = image.top() - 1 - py;
    let (Ok(column), Ok(row)) = (u32::try_from(column), u32::try_from(row)) else {
        return CLEAR;
    };
    if column >= image.width() || row >= image.height() {
        return CLEAR;
    }
    let at = ((row * image.width() + column) * 4) as usize;
    let data = image.data();
    [data[at], data[at + 1], data[at + 2], data[at + 3]]
}

/// Red to blue at `t`, clamped to `0..=1`, interpolated unpremultiplied.
fn ramp(t: f32) -> [u8; 4] {
    let t = t.clamp(0.0, 1.0);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a channel of 0..=255"
    )]
    let channel = |value: f32| (value * 255.0).round() as u8;
    [channel(1.0 - t), 0, channel(t), 255]
}

/// The centre of the pixel `(px, py)` as a fraction of the square across and
/// down: the square's `objectBoundingBox` units.
fn in_square(px: i32, py: i32) -> (f32, f32) {
    #[expect(clippy::cast_precision_loss, reason = "a pixel index below 2^24")]
    let (x, y) = (
        (px as f32 + 0.5) * UNITS_PER_PIXEL,
        -(py as f32 + 0.5) * UNITS_PER_PIXEL,
    );
    ((x - 50.0) / 800.0, (y + 800.0) / 800.0)
}

/// A linear red-to-blue gradient `id` with `attributes`, over two stops.
fn linear(id: &str, attributes: &str) -> String {
    format!(
        r##"<linearGradient id="{id}" {attributes}><stop offset="0" stop-color="#f00"/><stop offset="1" stop-color="#00f"/></linearGradient>"##
    )
}

/// The square, glyph 1, filled by the paint server `id`.
fn square_of(id: &str) -> String {
    format!(r#"<rect id="glyph1" {SQUARE} fill="url(#{id})"/>"#)
}

/// One row: what glyph 1 of `text` with the palette `palette` draws at each
/// probe, within its tolerance per channel.
struct Row {
    name: &'static str,
    text: String,
    palette: Vec<[u8; 4]>,
    probes: Vec<(i32, i32, [u8; 4], u8)>,
}

fn row(name: &'static str, body: &str, probes: Vec<(i32, i32, [u8; 4], u8)>) -> Row {
    Row {
        name,
        text: document(body),
        palette: Vec::new(),
        probes,
    }
}

/// Each branch of the interpreter draws what SVG specifies, within 3/255 per
/// channel on a gradient and 1/255 on a flat colour; each row's probes tell
/// the branch from the one it would fall back to.
#[test]
pub(crate) fn each_branch_of_the_subset_draws_what_svg_specifies() {
    let linear_t = |px: i32| in_square(px, 16).0;
    let radial_t = |px: i32, py: i32| {
        let (x, y) = in_square(px, py);
        (x - 0.5).hypot(y - 0.5) / 0.5
    };
    // A spread gradient a quarter of the square long: pixel 11 lies at
    // t = 1.1875 past its end, pixel 4 inside it.
    let spread_t = |px: i32| linear_t(px) / 0.25;
    let spread = |method: &str| {
        format!(
            "{}{}",
            linear("g", &format!(r#"x2="0.25" spreadMethod="{method}""#)),
            square_of("g")
        )
    };
    let rows = vec![
        row(
            "a linear gradient in objectBoundingBox units",
            &format!("{}{}", linear("g", ""), square_of("g")),
            vec![
                (2, 16, ramp(linear_t(2)), 3),
                (18, 16, ramp(linear_t(18)), 3),
                (33, 16, ramp(linear_t(33)), 3),
            ],
        ),
        row(
            "a gradient spread by pad",
            &spread("pad"),
            vec![(4, 16, ramp(spread_t(4)), 3), (11, 16, BLUE, 3)],
        ),
        row(
            "a gradient spread by reflect",
            &spread("reflect"),
            vec![
                (4, 16, ramp(spread_t(4)), 3),
                (11, 16, ramp(2.0 - spread_t(11)), 3),
            ],
        ),
        row(
            "a gradient spread by repeat",
            &spread("repeat"),
            vec![
                (4, 16, ramp(spread_t(4)), 3),
                (11, 16, ramp(spread_t(11) - 1.0), 3),
            ],
        ),
        row(
            "a radial gradient in objectBoundingBox units",
            &format!(
                r##"<radialGradient id="g"><stop offset="0" stop-color="#f00"/><stop offset="1" stop-color="#00f"/></radialGradient>{}"##,
                square_of("g")
            ),
            vec![
                (18, 16, ramp(radial_t(18, 16)), 3),
                (18, 28, ramp(radial_t(18, 28)), 3),
                (2, 1, BLUE, 3),
            ],
        ),
        row(
            "a gradient reached through an href chain",
            &format!(
                r##"{}<linearGradient id="reversed" href="#base" x1="1" x2="0"/><linearGradient id="g" href="#reversed"/>{}"##,
                linear("base", ""),
                square_of("g")
            ),
            vec![
                (2, 16, ramp(1.0 - linear_t(2)), 3),
                (33, 16, ramp(1.0 - linear_t(33)), 3),
            ],
        ),
        row(
            "a stroke",
            r##"<rect id="glyph1" x="250" y="-550" width="300" height="300" fill="none" stroke="#f00" stroke-width="100"/>"##,
            vec![(10, 16, RED, 1), (16, 16, CLEAR, 1)],
        ),
        row(
            "a circle",
            r##"<circle id="glyph1" cx="450" cy="-400" r="400" fill="#f00"/>"##,
            vec![(18, 16, RED, 1), (2, 1, CLEAR, 1)],
        ),
        row(
            "an ellipse",
            r##"<ellipse id="glyph1" cx="450" cy="-400" rx="400" ry="200" fill="#f00"/>"##,
            vec![(18, 16, RED, 1), (3, 16, RED, 1), (18, 25, CLEAR, 1)],
        ),
        row(
            "a line",
            r##"<line id="glyph1" x1="50" y1="-400" x2="850" y2="-400" stroke="#f00" stroke-width="100"/>"##,
            vec![(18, 15, RED, 1), (18, 20, CLEAR, 1)],
        ),
        row(
            "a polyline",
            r##"<polyline id="glyph1" points="50,0 850,0 450,-800" fill="#f00"/>"##,
            vec![(18, 2, RED, 1), (3, 28, CLEAR, 1)],
        ),
        row(
            "a polygon",
            r##"<polygon id="glyph1" points="50,0 850,0 450,-800" fill="#f00"/>"##,
            vec![(18, 2, RED, 1), (3, 28, CLEAR, 1)],
        ),
        row(
            "a use offset by x and y inside its transform",
            r##"<defs><rect id="r" width="400" height="400" fill="#f00"/></defs><use id="glyph1" href="#r" y="-400" transform="translate(50 0) scale(2)"/>"##,
            vec![(3, 30, RED, 1), (18, 16, RED, 1)],
        ),
        row(
            "a path filled evenodd",
            r##"<path id="glyph1" fill-rule="evenodd" fill="#f00" d="M50 -800 h800 v800 h-800 z M250 -600 h400 v400 h-400 z"/>"##,
            vec![(4, 16, RED, 1), (18, 16, CLEAR, 1)],
        ),
        row(
            "a style attribute over a presentation attribute",
            &format!(r##"<rect id="glyph1" {SQUARE} fill="#f00" style="fill: #00f"/>"##),
            vec![(18, 16, BLUE, 1)],
        ),
        row(
            "lengths in percentages of the em",
            r##"<rect id="glyph1" x="5%" y="-80%" width="80%" height="80%" fill="#f00"/>"##,
            vec![(2, 16, RED, 1), (33, 16, RED, 1), (1, 16, CLEAR, 1)],
        ),
        row(
            "a rotation",
            r##"<rect id="glyph1" x="-200" y="-200" width="400" height="400" fill="#f00" transform="translate(450 -400) rotate(45)"/>"##,
            vec![(18, 25, RED, 1), (10, 23, CLEAR, 1)],
        ),
        row(
            "a group's opacity",
            &format!(r##"<g id="glyph1" opacity="0.5"><rect {SQUARE} fill="#f00"/></g>"##),
            vec![(18, 16, [255, 0, 0, 128], 1)],
        ),
        Row {
            name: "the root's viewBox",
            text: r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><rect id="glyph1" x="5" y="-80" width="80" height="80" fill="#f00"/></svg>"##
                .to_owned(),
            palette: Vec::new(),
            probes: vec![(3, 16, RED, 1), (18, 16, RED, 1), (35, 16, CLEAR, 1)],
        },
        Row {
            name: "a palette entry's alpha",
            text: document(&format!(
                r#"<rect id="glyph1" {SQUARE} fill="var(--color0, #0f0)"/>"#
            )),
            palette: vec![[255, 0, 0, 128]],
            probes: vec![(18, 16, [255, 0, 0, 128], 1)],
        },
    ];
    let mut failed = Vec::new();
    for Row {
        name,
        text,
        palette,
        probes,
    } in rows
    {
        let mut raster = rasterizer(svg_glyph_font(
            &[SvgDocument::plain(1..=1, &text)],
            &palette,
        ));
        let image = draw(&mut raster, 1, SIZE);
        if image.content() != GlyphContent::Color {
            failed.push(format!("{name}: drew {:?}", image.content()));
            continue;
        }
        for (px, py, want, tolerance) in probes {
            let got = probe(&image, px, py);
            if !near(got, want, tolerance) {
                failed.push(format!("{name} at ({px}, {py}): {got:?}, want {want:?}"));
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
