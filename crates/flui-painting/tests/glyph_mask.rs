//! Every non-colour glyph mask `FontRasterizer` draws has one coverage channel
//! (`GlyphContent::Mask`, one byte per texel), while hinting stays on the
//! horizontal grid (ADR-0528).

use std::sync::Arc;

use flui_painting::glyphs::{
    ColorImage, FaceKey, FontBytes, FontRasterizer, GlyphContent, GlyphImage, GlyphKey,
    GlyphRasterizer, SubpixelBin, Synthesis,
};
use flui_painting::testing::{
    SvgDocument, colrv1_foreground_font, colrv1_large_font, svg_glyph_font,
};
use skrifa::MetadataProvider;

const ROBOTO: &[u8] = include_bytes!("../assets/fonts/Roboto-Regular.ttf");
const MATERIAL_ICONS: &[u8] = include_bytes!("../assets/fonts/MaterialIcons-Regular.ttf");
const CUPERTINO_ICONS: &[u8] = include_bytes!("../assets/fonts/CupertinoIcons.ttf");
const PROBE_VARIABLE_WGHT: &[u8] = include_bytes!("../assets/fonts/probe-variable-wght.ttf");

const RESTING_HINTED_SIZES: [f32; 5] = [10.0, 14.0, 24.0, 48.0, 64.0];
const LARGE_OUTLINE_SIZES: [f32; 3] = [96.0, 128.0, 256.0];
const SUBPIXEL_PHASES: [SubpixelBin; 4] = [
    SubpixelBin::Zero,
    SubpixelBin::One,
    SubpixelBin::Two,
    SubpixelBin::Three,
];

fn be_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_be_bytes());
}

fn be_i16(out: &mut Vec<u8>, v: i16) {
    out.extend_from_slice(&v.to_be_bytes());
}

fn be_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_be_bytes());
}

/// Builds a two-axis variable TrueType face (`wght` 100..400..900, `wdth`
/// 75..100..125) whose glyph 1 (`'A'`) is an outline rectangle `(100, 0)` to
/// `(700, 700)` with `gvar` deltas on both axes, and glyph 2 (`' '`) is empty.
fn variable_weight_width_outline_font() -> Vec<u8> {
    const GLYPH_COUNT: u16 = 3;

    // glyf: glyph 0 empty, glyph 1 rectangle (100, 0)..(700, 700), glyph 2 empty.
    let mut glyf1 = Vec::new();
    be_i16(&mut glyf1, 1); // numberOfContours
    be_i16(&mut glyf1, 100); // xMin
    be_i16(&mut glyf1, 0); // yMin
    be_i16(&mut glyf1, 700); // xMax
    be_i16(&mut glyf1, 700); // yMax
    be_u16(&mut glyf1, 3); // endPtsOfContours[0] = 3
    be_u16(&mut glyf1, 0); // instructionLength = 0
    glyf1.extend_from_slice(&[0x01, 0x01, 0x01, 0x01]);
    // X deltas: +100, 0, +600, 0 -> (100, 0), (100, 700), (700, 700), (700, 0)
    for dx in [100_i16, 0, 600, 0] {
        be_i16(&mut glyf1, dx);
    }
    for dy in [0_i16, 700, 0, -700] {
        be_i16(&mut glyf1, dy);
    }
    while !glyf1.len().is_multiple_of(4) {
        glyf1.push(0);
    }
    let glyf_len = u32::try_from(glyf1.len()).expect("glyf length fits u32");

    let mut loca = Vec::new();
    for offset in [0_u32, 0, glyf_len, glyf_len] {
        be_u32(&mut loca, offset);
    }

    let mut head = Vec::new();
    be_u32(&mut head, 0x0001_0000);
    be_u32(&mut head, 0x0001_0000);
    be_u32(&mut head, 0);
    be_u32(&mut head, 0x5F0F_3CF5);
    be_u16(&mut head, 0x000B);
    be_u16(&mut head, 1000); // unitsPerEm
    head.extend_from_slice(&[0_u8; 16]);
    for bound in [0_i16, 0, 900, 800] {
        be_i16(&mut head, bound);
    }
    be_u16(&mut head, 0);
    be_u16(&mut head, 8);
    be_i16(&mut head, 2);
    be_i16(&mut head, 1); // long loca
    be_i16(&mut head, 0);

    let mut hhea = Vec::new();
    be_u32(&mut hhea, 0x0001_0000);
    be_i16(&mut hhea, 800);
    be_i16(&mut hhea, -200);
    be_i16(&mut hhea, 0);
    be_u16(&mut hhea, 900);
    for field in [0_i16, 0, 700, 1, 0, 0] {
        be_i16(&mut hhea, field);
    }
    hhea.extend_from_slice(&[0_u8; 10]);
    be_u16(&mut hhea, GLYPH_COUNT);

    let mut hmtx = Vec::new();
    for (adv, lsb) in [(500_u16, 0_i16), (800, 100), (500, 0)] {
        be_u16(&mut hmtx, adv);
        be_i16(&mut hmtx, lsb);
    }

    let mut maxp = Vec::new();
    be_u32(&mut maxp, 0x0001_0000);
    be_u16(&mut maxp, GLYPH_COUNT);
    be_u16(&mut maxp, 4);
    be_u16(&mut maxp, 1);
    maxp.extend_from_slice(&[0_u8; 22]);

    let mut os2 = Vec::new();
    be_u16(&mut os2, 1);
    be_i16(&mut os2, 600);
    be_u16(&mut os2, 400);
    be_u16(&mut os2, 5);
    be_u16(&mut os2, 0);
    os2.extend_from_slice(&[0_u8; 52]);
    be_u16(&mut os2, 0x0020);
    be_u16(&mut os2, 0x0041);
    be_i16(&mut os2, 800);
    be_i16(&mut os2, -200);
    be_i16(&mut os2, 0);
    be_u16(&mut os2, 800);
    be_u16(&mut os2, 200);
    be_u32(&mut os2, 1);
    be_u32(&mut os2, 0);

    let mut post = Vec::new();
    be_u32(&mut post, 0x0003_0000);
    post.extend_from_slice(&[0_u8; 28]);

    let fam_utf16: Vec<u8> = "VarOutline"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    let sub_utf16: Vec<u8> = "Regular"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    let fam_len = u16::try_from(fam_utf16.len()).expect("family length fits u16");
    let sub_len = u16::try_from(sub_utf16.len()).expect("subfamily length fits u16");
    let mut name = Vec::new();
    be_u16(&mut name, 0);
    be_u16(&mut name, 2);
    be_u16(&mut name, 30);
    for (name_id, len, off) in [(1_u16, fam_len, 0_u16), (2, sub_len, fam_len)] {
        be_u16(&mut name, 3);
        be_u16(&mut name, 1);
        be_u16(&mut name, 0x0409);
        be_u16(&mut name, name_id);
        be_u16(&mut name, len);
        be_u16(&mut name, off);
    }
    name.extend_from_slice(&fam_utf16);
    name.extend_from_slice(&sub_utf16);

    let mut cmap_sub = Vec::new();
    for v in [4_u16, 40, 0, 6, 4, 1, 2, 0x0020, 0x0041, 0xFFFF, 0] {
        be_u16(&mut cmap_sub, v);
    }
    for v in [0x0020_u16, 0x0041, 0xFFFF] {
        be_u16(&mut cmap_sub, v);
    }
    for delta in [2_i16 - 0x0020, 1 - 0x0041, 1] {
        be_i16(&mut cmap_sub, delta);
    }
    for _ in 0..3 {
        be_u16(&mut cmap_sub, 0);
    }
    let mut cmap = Vec::new();
    for v in [0_u16, 1, 3, 1] {
        be_u16(&mut cmap, v);
    }
    be_u32(&mut cmap, 12);
    cmap.extend_from_slice(&cmap_sub);

    // fvar: two axes, `wght` 100..400..900 and `wdth` 75..100..125.
    let mut fvar = Vec::new();
    be_u16(&mut fvar, 1);
    be_u16(&mut fvar, 0);
    be_u16(&mut fvar, 16); // axesArrayOffset
    be_u16(&mut fvar, 2);
    be_u16(&mut fvar, 2); // axisCount = 2
    be_u16(&mut fvar, 20); // axisSize
    be_u16(&mut fvar, 0); // instanceCount
    be_u16(&mut fvar, 12); // instanceSize (4 + 2 * 4)
    for (tag, min_v, def_v, max_v, name_id) in [
        (*b"wght", 100_u32, 400_u32, 900_u32, 256_u16),
        (*b"wdth", 75, 100, 125, 257),
    ] {
        fvar.extend_from_slice(&tag);
        be_u32(&mut fvar, min_v << 16);
        be_u32(&mut fvar, def_v << 16);
        be_u32(&mut fvar, max_v << 16);
        be_u16(&mut fvar, 0);
        be_u16(&mut fvar, name_id);
    }

    // gvar: 4 tuples on glyph 1 (4 outline points + 4 phantom points = 8 points).
    // Shared point numbers (`0x8000` in tupleVariationCount, `0x00` = all 8 points).
    let pack_deltas = |xs: [i8; 8], ys: [i8; 8]| -> Vec<u8> {
        let mut packed = Vec::with_capacity(18);
        packed.push(0x07); // 8 signed byte X deltas
        packed.extend(xs.map(|v| v as u8));
        packed.push(0x07); // 8 signed byte Y deltas
        packed.extend(ys.map(|v| v as u8));
        packed
    };
    let tuples: [([i16; 2], Vec<u8>); 4] = [
        (
            [-0x4000, 0], // light wght
            pack_deltas([20, 20, -20, -20, 0, 0, 0, 0], [0, -40, -40, 0, 0, 0, 0, 0]),
        ),
        (
            [0x4000, 0], // heavy wght
            pack_deltas([-45, -45, 45, 45, 0, 0, 0, 0], [0, 70, 70, 0, 0, 0, 0, 0]),
        ),
        (
            [0, -0x4000], // condensed wdth
            pack_deltas([0, 0, -120, -120, 0, -120, 0, 0], [0; 8]),
        ),
        (
            [0, 0x4000], // expanded wdth
            pack_deltas([0, 0, 120, 120, 0, 120, 0, 0], [0; 8]),
        ),
    ];
    let mut glyph1_var = Vec::new();
    let tuple_count = u16::try_from(tuples.len()).expect("tuple count fits u16");
    be_u16(&mut glyph1_var, 0x8000 | tuple_count);
    // Header is 4 bytes; each embedded-peak 2-axis TupleVariationHeader is 8 bytes.
    be_u16(&mut glyph1_var, 4 + tuple_count * 8);
    for (peak, data) in &tuples {
        be_u16(
            &mut glyph1_var,
            u16::try_from(data.len()).expect("delta length fits u16"),
        );
        be_u16(&mut glyph1_var, 0x8000); // EMBEDDED_PEAK_TUPLE, uses shared points
        be_i16(&mut glyph1_var, peak[0]);
        be_i16(&mut glyph1_var, peak[1]);
    }
    glyph1_var.push(0x00); // shared point numbers: all points
    for (_, data) in &tuples {
        glyph1_var.extend_from_slice(data);
    }
    if !glyph1_var.len().is_multiple_of(2) {
        glyph1_var.push(0);
    }
    let glyph1_var_len = u32::try_from(glyph1_var.len()).expect("glyph1 gvar fits u32");

    let mut gvar = Vec::new();
    be_u16(&mut gvar, 1); // majorVersion
    be_u16(&mut gvar, 0); // minorVersion
    be_u16(&mut gvar, 2); // axisCount
    be_u16(&mut gvar, 0); // sharedTupleCount
    be_u32(&mut gvar, 36); // sharedTuplesOffset
    be_u16(&mut gvar, GLYPH_COUNT);
    be_u16(&mut gvar, 1); // flags: long u32 offsets
    be_u32(&mut gvar, 36); // glyphVariationDataArrayOffset (20 + 4 * 4)
    for offset in [0_u32, 0, glyph1_var_len, glyph1_var_len] {
        be_u32(&mut gvar, offset);
    }
    gvar.extend_from_slice(&glyph1_var);

    let mut tables: Vec<([u8; 4], Vec<u8>)> = vec![
        (*b"OS/2", os2),
        (*b"cmap", cmap),
        (*b"fvar", fvar),
        (*b"glyf", glyf1),
        (*b"gvar", gvar),
        (*b"head", head),
        (*b"hhea", hhea),
        (*b"hmtx", hmtx),
        (*b"loca", loca),
        (*b"maxp", maxp),
        (*b"name", name),
        (*b"post", post),
    ];
    tables.sort_by_key(|(tag, _)| *tag);

    let num_tables = u16::try_from(tables.len()).expect("table count fits u16");
    let max_pow2 = 1_u16 << num_tables.ilog2();
    let search_range = max_pow2 * 16;
    let entry_selector = u16::try_from(num_tables.ilog2()).expect("ilog2 fits u16");
    let range_shift = num_tables * 16 - search_range;

    let mut sfnt = Vec::new();
    be_u32(&mut sfnt, 0x0001_0000);
    be_u16(&mut sfnt, num_tables);
    be_u16(&mut sfnt, search_range);
    be_u16(&mut sfnt, entry_selector);
    be_u16(&mut sfnt, range_shift);

    let dir_end = 12 + tables.len() * 16;
    let mut offset = dir_end;
    let mut body = Vec::new();
    for (tag, data) in &tables {
        sfnt.extend_from_slice(tag);
        be_u32(&mut sfnt, 0);
        be_u32(&mut sfnt, u32::try_from(offset).expect("offset fits u32"));
        be_u32(&mut sfnt, u32::try_from(data.len()).expect("len fits u32"));
        body.extend_from_slice(data);
        while !body.len().is_multiple_of(4) {
            body.push(0);
        }
        offset = dir_end + body.len();
    }
    sfnt.extend_from_slice(&body);
    sfnt
}

fn glyph_id(bytes: &[u8], ch: char) -> u16 {
    let font = skrifa::FontRef::new(bytes).expect("valid font face");
    let id = font
        .charmap()
        .map(ch)
        .unwrap_or_else(|| panic!("face maps {ch:?}"));
    u16::try_from(id.to_u32()).expect("BMP test glyph id fits u16")
}

fn first_visible_glyph_id(bytes: &[u8]) -> u16 {
    struct HasSegments(bool);
    impl skrifa::outline::OutlinePen for HasSegments {
        fn move_to(&mut self, _x: f32, _y: f32) {}
        fn line_to(&mut self, _x: f32, _y: f32) {
            self.0 = true;
        }
        fn quad_to(&mut self, _cx0: f32, _cy0: f32, _x: f32, _y: f32) {
            self.0 = true;
        }
        fn curve_to(&mut self, _cx0: f32, _cy0: f32, _cx1: f32, _cy1: f32, _x: f32, _y: f32) {
            self.0 = true;
        }
        fn close(&mut self) {}
    }

    let font = skrifa::FontRef::new(bytes).expect("valid font face");
    let outlines = font.outline_glyphs();
    for (_, gid) in font.charmap().mappings() {
        let Ok(raw) = u16::try_from(gid.to_u32()) else {
            continue;
        };
        let Some(outline) = outlines.get(gid) else {
            continue;
        };
        let mut pen = HasSegments(false);
        let settings = skrifa::outline::DrawSettings::unhinted(
            skrifa::instance::Size::unscaled(),
            skrifa::instance::LocationRef::default(),
        );
        if outline.draw(settings, &mut pen).is_ok() && pen.0 {
            return raw;
        }
    }
    panic!("face carries at least one mapped outline glyph with segments");
}

fn check_one_channel_mask(
    raster: &mut FontRasterizer,
    key: GlyphKey,
    expect_visible: bool,
    label: &str,
    failed: &mut Vec<String>,
) -> Option<(u32, u32, u64, Vec<u8>)> {
    if key.msdf() {
        failed.push(format!("{label}: mask check received an MSDF key"));
        return None;
    }
    let Some(image) = raster.rasterize(key) else {
        failed.push(format!("{label}: rasterizer returned None"));
        return None;
    };
    if image.content() != GlyphContent::Mask {
        failed.push(format!(
            "{label}: content {:?}, want GlyphContent::Mask",
            image.content()
        ));
        return None;
    }
    if image.content().bytes_per_texel() != 1 {
        failed.push(format!(
            "{label}: bytes_per_texel {}, want 1",
            image.content().bytes_per_texel()
        ));
        return None;
    }
    let width = usize::try_from(image.width()).expect("u32 fits usize");
    let height = usize::try_from(image.height()).expect("u32 fits usize");
    let expected_len = width
        .checked_mul(height)
        .expect("mask dimensions fit usize");
    if image.data().len() != expected_len {
        failed.push(format!(
            "{label}: data.len() {}, want width * height = {expected_len} ({}x{})",
            image.data().len(),
            image.width(),
            image.height()
        ));
        return None;
    }
    let ink_sum: u64 = image.data().iter().map(|&alpha| u64::from(alpha)).sum();
    if expect_visible {
        if image.width() == 0 || image.height() == 0 {
            failed.push(format!(
                "{label}: visible glyph has empty dimensions {}x{}",
                image.width(),
                image.height()
            ));
        }
        if ink_sum == 0 {
            failed.push(format!("{label}: visible glyph has zero coverage"));
        }
    } else if !image.data().is_empty() {
        failed.push(format!(
            "{label}: empty glyph carries {} bytes, want 0",
            image.data().len()
        ));
    }
    if let Err(difference) = green_is(raster, key, &image) {
        failed.push(format!("{label}: {difference}"));
    }
    Some((
        image.width(),
        image.height(),
        ink_sum,
        image.data().to_vec(),
    ))
}

/// Whether green of `key`'s glyph with stripes is `mask`, its glyph without, and
/// nothing outside its box (ADR-0528 §1).
fn green_is(raster: &mut FontRasterizer, key: GlyphKey, mask: &GlyphImage) -> Result<(), String> {
    let striped = raster
        .rasterize(key.with_subpixels(true))
        .ok_or("no glyph with stripes")?;
    if striped.content() != GlyphContent::Subpixel {
        return Err(format!("{:?} in place of stripes", striped.content()));
    }
    let coverage = |column: i32, row: i32| {
        let at = |start: i32, side: u32| u32::try_from(start).ok().filter(|at| *at < side);
        at(column - mask.left(), mask.width())
            .zip(at(mask.top() - row, mask.height()))
            .map_or(0, |(x, y)| mask.data()[(y * mask.width() + x) as usize])
    };
    let mut green = 0_u64;
    for (index, texel) in striped.data().as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = (
            index as i32 % striped.width() as i32,
            index as i32 / striped.width() as i32,
        );
        let expected = coverage(striped.left() + x, striped.top() - y);
        if texel[1] != expected || texel[3] != 0 {
            return Err(format!("{texel:?} at ({x}, {y}), want green {expected}"));
        }
        green += u64::from(texel[1]);
    }
    let whole: u64 = mask
        .data()
        .iter()
        .map(|coverage| u64::from(*coverage))
        .sum();
    if green != whole {
        return Err(format!("the box holds {green} of {whole}"));
    }
    Ok(())
}

/// Every non-colour glyph mask `FontRasterizer` produces is one-channel
/// grayscale (`GlyphContent::Mask`, `data.len() == width * height`) across
/// resting hinted sizes, large outline sizes above 64 px, all four horizontal
/// subpixel phases, synthetic bold and oblique styles, variable font weight and
/// width axes, and outline fallbacks on colour-table faces, for a key that asks
/// for no stripes; the same key with stripes holds it in green (ADR-0528 §1).
pub(crate) fn glyph_masks_are_one_channel() {
    assert_eq!(
        SUBPIXEL_PHASES.map(SubpixelBin::offset),
        [0.0, 0.25, 0.5, 0.75],
        "the four horizontal subpixel phases cover 0.0, 0.25, 0.5 and 0.75"
    );
    assert_eq!(
        GlyphContent::MSDF_CANONICAL_SIZE.to_bits(),
        48.0_f32.to_bits(),
        "48 px in RESTING_HINTED_SIZES is also the canonical field size"
    );

    // Bundled variable test font exposes `wght` 100..900.
    let bundled_var_ref =
        skrifa::FontRef::new(PROBE_VARIABLE_WGHT).expect("probe-variable-wght.ttf is a face");
    let bundled_axes: Vec<_> = bundled_var_ref
        .axes()
        .iter()
        .map(|axis| (axis.tag(), axis.min_value(), axis.max_value()))
        .collect();
    assert_eq!(
        bundled_axes,
        [(skrifa::Tag::new(b"wght"), 100.0, 900.0)],
        "bundled probe-variable-wght.ttf carries the wght axis"
    );

    let var_outline_bytes = variable_weight_width_outline_font();
    let var_outline_ref =
        skrifa::FontRef::new(&var_outline_bytes).expect("variable outline face parses");
    let var_outline_axes: Vec<_> = var_outline_ref
        .axes()
        .iter()
        .map(|axis| (axis.tag(), axis.min_value(), axis.max_value()))
        .collect();
    assert_eq!(
        var_outline_axes,
        [
            (skrifa::Tag::new(b"wght"), 100.0, 900.0),
            (skrifa::Tag::new(b"wdth"), 75.0, 125.0),
        ],
        "variable outline face carries both wght and wdth axes"
    );

    // An SVG face whose glyph 1 uses `<filter>`, so the subset refuses it and
    // draws glyph 1's non-colour outline instead.
    let refused_svg_bytes = svg_glyph_font(
        &[SvgDocument::plain(
            1..=1,
            r#"<svg xmlns="http://www.w3.org/2000/svg"><g id="glyph1"><filter id="f"/><rect width="800" height="800"/></g></svg>"#,
        )],
        &[],
    );

    let roboto_face = FaceKey {
        blob_id: 1,
        index: 0,
    };
    let material_face = FaceKey {
        blob_id: 2,
        index: 0,
    };
    let cupertino_face = FaceKey {
        blob_id: 3,
        index: 0,
    };
    let probe_var_face = FaceKey {
        blob_id: 4,
        index: 0,
    };
    let var_outline_face = FaceKey {
        blob_id: 5,
        index: 0,
    };
    let colr_fg_face = FaceKey {
        blob_id: 6,
        index: 0,
    };
    let colr_large_face = FaceKey {
        blob_id: 7,
        index: 0,
    };
    let refused_svg_face = FaceKey {
        blob_id: 8,
        index: 0,
    };

    let mut raster = FontRasterizer::new();
    for (face, bytes) in [
        (roboto_face, Arc::new(ROBOTO) as FontBytes),
        (material_face, Arc::new(MATERIAL_ICONS) as FontBytes),
        (cupertino_face, Arc::new(CUPERTINO_ICONS) as FontBytes),
        (probe_var_face, Arc::new(PROBE_VARIABLE_WGHT) as FontBytes),
        (
            var_outline_face,
            Arc::new(var_outline_bytes.clone()) as FontBytes,
        ),
        (
            colr_fg_face,
            Arc::new(colrv1_foreground_font()) as FontBytes,
        ),
        (colr_large_face, Arc::new(colrv1_large_font()) as FontBytes),
        (refused_svg_face, Arc::new(refused_svg_bytes) as FontBytes),
    ] {
        raster
            .fonts_mut()
            .register_face(face, bytes)
            .expect("test face registers");
    }

    let syntheses = [
        ("plain", Synthesis::default()),
        (
            "synthetic bold",
            Synthesis::new(Synthesis::FULL_EMBOLDEN_WEIGHT, 0),
        ),
        (
            "max synthetic bold",
            Synthesis::new(Synthesis::MAX_EMBOLDEN_WEIGHT, 0),
        ),
        ("synthetic oblique", Synthesis::new(0, 14)),
        ("reverse synthetic oblique", Synthesis::new(0, -14)),
        (
            "synthetic bold oblique",
            Synthesis::new(Synthesis::FULL_EMBOLDEN_WEIGHT, 14),
        ),
    ];

    let all_sizes: Vec<f32> = RESTING_HINTED_SIZES
        .into_iter()
        .chain(LARGE_OUTLINE_SIZES)
        .collect();

    let mut failed = Vec::new();
    let mut saw_partial_coverage = false;

    // 1. Bundled Roboto outlines across resting hinted sizes (10, 14, 24, 48, 64 px),
    //    large outline sizes (> 64 px: 96, 128, 256 px), all 4 horizontal subpixel
    //    phases, and synthetic bold/oblique styles.
    let roboto_visible: Vec<(char, u16)> = ['A', 'H', 'O', 'g', 'm', '7', 'Ж', 'Ω']
        .into_iter()
        .map(|ch| (ch, glyph_id(ROBOTO, ch)))
        .collect();
    let roboto_space = glyph_id(ROBOTO, ' ');
    for &(ch, gid) in &roboto_visible {
        assert!(
            !raster.fonts_mut().is_color_glyph(roboto_face, gid),
            "Roboto {ch:?} is a non-colour glyph"
        );
    }

    for &size in &all_sizes {
        for &bin in &SUBPIXEL_PHASES {
            // Empty space glyph stays a 0-byte 1-channel Mask.
            let space_key = GlyphKey::new(roboto_face, roboto_space, size, bin);
            check_one_channel_mask(
                &mut raster,
                space_key,
                false,
                &format!("Roboto space {size}px {bin:?}"),
                &mut failed,
            );

            for &(ch, gid) in &roboto_visible {
                for &(style_name, synthesis) in &syntheses {
                    let key = GlyphKey::new(roboto_face, gid, size, bin).with_synthesis(synthesis);
                    assert!(key.hinted(), "non-MSDF key stays hinted");
                    if let Some((_, _, _, bytes)) = check_one_channel_mask(
                        &mut raster,
                        key,
                        true,
                        &format!("Roboto {ch:?} {size}px {bin:?} {style_name}"),
                        &mut failed,
                    ) && bytes.iter().any(|&alpha| alpha > 0 && alpha < u8::MAX)
                    {
                        saw_partial_coverage = true;
                    }
                }
            }
        }
    }

    // Bundled icon faces across resting hinted and > 64 px sizes and all 4 phases.
    let material_home = glyph_id(MATERIAL_ICONS, '\u{e88a}');
    let cupertino_glyph = first_visible_glyph_id(CUPERTINO_ICONS);
    for (face_name, face, gid) in [
        ("MaterialIcons", material_face, material_home),
        ("CupertinoIcons", cupertino_face, cupertino_glyph),
    ] {
        assert!(
            !raster.fonts_mut().is_color_glyph(face, gid),
            "{face_name} glyph is non-colour"
        );
        for &size in &[14.0_f32, 24.0, 64.0, 128.0] {
            for &bin in &SUBPIXEL_PHASES {
                let key = GlyphKey::new(face, gid, size, bin);
                check_one_channel_mask(
                    &mut raster,
                    key,
                    true,
                    &format!("{face_name} glyph {gid} {size}px {bin:?}"),
                    &mut failed,
                );
            }
        }
    }

    // 2. Variable font weight and width axes: both the bundled `probe-variable-wght.ttf`
    //    face (empty probe outlines) and the two-axis `wght` + `wdth` visible outline face.
    let probe_var_a = glyph_id(PROBE_VARIABLE_WGHT, 'A');
    let var_outline_a = glyph_id(&var_outline_bytes, 'A');
    let axis_locations: [(&str, &[i16]); 7] = [
        ("default (0, 0)", &[]),
        ("light condensed (-1, -1)", &[-0x4000, -0x4000]),
        ("light normal (-1, 0)", &[-0x4000, 0]),
        ("medium expanded (0.5, 0.5)", &[0x2000, 0x2000]),
        ("heavy condensed (1, -1)", &[0x4000, -0x4000]),
        ("normal expanded (0, 1)", &[0, 0x4000]),
        ("heavy expanded (1, 1)", &[0x4000, 0x4000]),
    ];

    for (loc_name, coords) in axis_locations {
        let variation = raster.fonts_mut().intern_variation(coords);
        for &size in &all_sizes {
            for &bin in &SUBPIXEL_PHASES {
                let probe_key =
                    GlyphKey::new(probe_var_face, probe_var_a, size, bin).with_variation(variation);
                check_one_channel_mask(
                    &mut raster,
                    probe_key,
                    false,
                    &format!("probe-variable-wght 'A' {loc_name} {size}px {bin:?}"),
                    &mut failed,
                );

                for &(style_name, synthesis) in &[syntheses[0], syntheses[1], syntheses[3]] {
                    let var_key = GlyphKey::new(var_outline_face, var_outline_a, size, bin)
                        .with_variation(variation)
                        .with_synthesis(synthesis);
                    check_one_channel_mask(
                        &mut raster,
                        var_key,
                        true,
                        &format!("VarOutline 'A' {loc_name} {size}px {bin:?} {style_name}"),
                        &mut failed,
                    );

                    // Coordinates on a static face also key and draw 1-channel grayscale.
                    let static_with_var =
                        GlyphKey::new(roboto_face, roboto_visible[0].1, size, bin)
                            .with_variation(variation)
                            .with_synthesis(synthesis);
                    check_one_channel_mask(
                        &mut raster,
                        static_with_var,
                        true,
                        &format!("Roboto 'A' with {loc_name} {size}px {bin:?} {style_name}"),
                        &mut failed,
                    );
                }
            }
        }
    }

    // 3. Non-colour outline paths on colour-table faces:
    //    - an uncoloured glyph on a `COLR` face;
    //    - a refused `SVG ` glyph drawn from its outline;
    //    - an oversized `COLR` glyph at 256 px (> 64 px) falling back to its outline.
    assert!(
        !raster.fonts_mut().is_color_glyph(colr_fg_face, 2),
        "glyph 2 of colrv1_foreground_font has no colour paint"
    );
    check_one_channel_mask(
        &mut raster,
        GlyphKey::new(colr_fg_face, 2, 24.0, SubpixelBin::Zero),
        false,
        "COLR face outline-only space glyph",
        &mut failed,
    );

    assert!(
        !raster.fonts_mut().is_color_glyph(refused_svg_face, 1),
        "refused SVG glyph is classified as non-colour"
    );
    for &size in &[14.0_f32, 48.0, 128.0] {
        for &bin in &SUBPIXEL_PHASES {
            check_one_channel_mask(
                &mut raster,
                GlyphKey::new(refused_svg_face, 1, size, bin),
                true,
                &format!("refused SVG fallback outline {size}px {bin:?}"),
                &mut failed,
            );
        }
    }

    let oversized_colr_key = GlyphKey::new(colr_large_face, 1, 256.0, SubpixelBin::One);
    assert!(
        matches!(
            raster.color_image(oversized_colr_key),
            Some(ColorImage::Oversized { .. })
        ),
        "colrv1_large_font at 256 px exceeds the colour compositor bound"
    );
    check_one_channel_mask(
        &mut raster,
        oversized_colr_key,
        true,
        "oversized COLR fallback outline at 256px",
        &mut failed,
    );

    // 4. Non-degeneracy checks: subpixel phases, synthesis and variation axes
    //    each reach the outline rasterizer and change the 1-channel mask.
    let roboto_h = roboto_visible[1].1;
    let phase_zero = raster
        .rasterize(GlyphKey::new(
            roboto_face,
            roboto_h,
            14.0,
            SubpixelBin::Zero,
        ))
        .expect("Roboto 'H' at phase 0.0");
    let phase_half = raster
        .rasterize(GlyphKey::new(roboto_face, roboto_h, 14.0, SubpixelBin::Two))
        .expect("Roboto 'H' at phase 0.5");
    if phase_zero.data() == phase_half.data() && phase_zero.left() == phase_half.left() {
        failed.push("precondition: subpixel phase 0.5 did not move 'H' coverage".to_owned());
    }

    let plain_h = raster
        .rasterize(GlyphKey::new(
            roboto_face,
            roboto_h,
            24.0,
            SubpixelBin::Zero,
        ))
        .expect("plain Roboto 'H'");
    let bold_h = raster
        .rasterize(
            GlyphKey::new(roboto_face, roboto_h, 24.0, SubpixelBin::Zero)
                .with_synthesis(syntheses[1].1),
        )
        .expect("bold Roboto 'H'");
    let oblique_h = raster
        .rasterize(
            GlyphKey::new(roboto_face, roboto_h, 24.0, SubpixelBin::Zero)
                .with_synthesis(syntheses[3].1),
        )
        .expect("oblique Roboto 'H'");
    let sum = |bytes: &[u8]| -> u64 { bytes.iter().map(|&b| u64::from(b)).sum() };
    if sum(bold_h.data()) <= sum(plain_h.data()) {
        failed.push("precondition: synthetic bold did not add coverage to 'H'".to_owned());
    }
    if oblique_h.width() <= plain_h.width() && oblique_h.data() == plain_h.data() {
        failed.push("precondition: synthetic oblique did not shear 'H'".to_owned());
    }

    let light_var = raster.fonts_mut().intern_variation(&[-0x4000, 0]);
    let heavy_var = raster.fonts_mut().intern_variation(&[0x4000, 0]);
    let condensed_var = raster.fonts_mut().intern_variation(&[0, -0x4000]);
    let expanded_var = raster.fonts_mut().intern_variation(&[0, 0x4000]);
    let light_img = raster
        .rasterize(
            GlyphKey::new(var_outline_face, var_outline_a, 48.0, SubpixelBin::Zero)
                .with_variation(light_var),
        )
        .expect("light variable 'A'");
    let heavy_img = raster
        .rasterize(
            GlyphKey::new(var_outline_face, var_outline_a, 48.0, SubpixelBin::Zero)
                .with_variation(heavy_var),
        )
        .expect("heavy variable 'A'");
    let condensed_img = raster
        .rasterize(
            GlyphKey::new(var_outline_face, var_outline_a, 48.0, SubpixelBin::Zero)
                .with_variation(condensed_var),
        )
        .expect("condensed variable 'A'");
    let expanded_img = raster
        .rasterize(
            GlyphKey::new(var_outline_face, var_outline_a, 48.0, SubpixelBin::Zero)
                .with_variation(expanded_var),
        )
        .expect("expanded variable 'A'");
    if sum(heavy_img.data()) <= sum(light_img.data()) {
        failed.push("precondition: wght axis did not grow coverage".to_owned());
    }
    if expanded_img.width() <= condensed_img.width() {
        failed.push(format!(
            "precondition: wdth axis did not widen mask ({} vs {})",
            expanded_img.width(),
            condensed_img.width()
        ));
    }
    if !saw_partial_coverage {
        failed.push("precondition: no anti-aliased grayscale coverage value observed".to_owned());
    }

    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A box whose right edge covers the left third of its last pixel lights the left
/// stripe first and the right one hardly at all, and its left edge the other way
/// round: each stripe is the coverage of a box a pixel wide about it.
pub(crate) fn the_left_stripe_covers_what_lies_left() {
    // The box reaches from 1.05 to 7.35 pixels at this size.
    const SIZE: f32 = 10.5;
    let bytes = variable_weight_width_outline_font();
    let glyph = glyph_id(&bytes, 'A');
    let face = FaceKey {
        blob_id: 1,
        index: 0,
    };
    let mut raster = FontRasterizer::new();
    raster
        .fonts_mut()
        .register_face(face, Arc::new(bytes))
        .expect("test face registers");
    let key = GlyphKey::new(face, glyph, SIZE, SubpixelBin::Zero).with_subpixels(true);
    let image = raster.rasterize(key).expect("a box is drawn");

    let row = image.height() as usize / 2;
    let covered = |column: i32| -> [f32; 3] {
        let at = (row * image.width() as usize + (column - image.left()) as usize) * 4;
        [0, 1, 2].map(|channel| f32::from(image.data()[at + channel]) / 255.0)
    };
    let third = 1.0 / 3.0;
    let share = |column: f32, from: f32, to: f32| {
        [-third, 0.0, third].map(|stripe| {
            let left = column + stripe;
            ((left + 1.0).min(to) - left.max(from)).clamp(0.0, 1.0)
        })
    };
    for column in 1..=7 {
        let (got, want) = (covered(column), share(column as f32, 1.05, 7.35));
        assert!(
            got.iter()
                .zip(want)
                .all(|(got, want)| (got - want).abs() < 0.02),
            "column {column}: {got:?}, want {want:?}"
        );
    }
    let [left, middle, right] = covered(7);
    assert!(
        left > middle + 0.3 && middle > right + 0.3,
        "{left} {middle} {right}"
    );
}

/// A halo is its glyph and all that is nearer to it than the width asked for, a counter smaller than
/// that too. It has one channel where the glyph has stripes, and a picture has none.
///
/// Red-check: a pixel is as full as the glyph's own is.
/// ```diff
/// src/glyphs/msdf.rs
/// -    let field = field_of(outline, FieldFineness::Once, 1.0, halo)?.image;
/// +    let field = field_of(outline, FieldFineness::Once, 1.0, halo * 0.0)?.image;
/// ```
#[test]
fn a_halo_holds_its_glyph_and_no_hole() {
    let [face, picture] = [0xAAAA_0001, 0xAAAA_0002].map(|blob_id| FaceKey { blob_id, index: 0 });
    let mut raster = FontRasterizer::new();
    for (face, bytes) in [(face, ROBOTO.to_vec()), (picture, colrv1_large_font())] {
        let registered = raster.fonts_mut().register_face(face, Arc::new(bytes));
        registered.expect("test face registers");
    }
    let halo_of = |halo| {
        let mut synthesis = Synthesis::new(0, 0);
        synthesis.halo = halo;
        synthesis
    };
    for letter in ['O', '%', '°'] {
        for (size, halo) in [(14.0_f32, 96), (48.0, 48), (48.0, 96), (64.0, 144)] {
            let around = halo_of(halo);
            let width = f64::from(around.halo_width(size));
            let key = GlyphKey::new(face, glyph_id(ROBOTO, letter), size, SubpixelBin::One);
            let glyph = raster.rasterize(key).expect("a glyph");
            let halo = key.with_synthesis(around).with_subpixels(true);
            let halo = raster.rasterize(halo).expect("its halo");
            assert_eq!(halo.content(), GlyphContent::Mask);
            let (left, up) = (glyph.left() - halo.left(), halo.top() - glyph.top());
            let row = glyph.width() as usize;
            let inked: Vec<_> = (glyph.data().iter().enumerate())
                .filter(|(_, covered)| **covered >= 128)
                .map(|(at, _)| (at % row, at / row))
                .map(|(x, y)| (x as f64 + f64::from(left), y as f64 + f64::from(up)))
                .collect();
            for (at, covered) in halo.data().iter().enumerate() {
                let row = halo.width() as usize;
                let (x, y) = ((at % row) as f64, (at / row) as f64);
                let away = (inked.iter())
                    .map(|(to_x, to_y)| (x - to_x).hypot(y - to_y))
                    .fold(f64::INFINITY, f64::min);
                let place = format!("{letter} at {size}, {away} of {width}");
                // The middle of an inked pixel lies up to half a pixel past its edge or within.
                assert!(away > width - 1.0 || *covered > 200, "{covered}: {place}");
                assert!(away < width + 1.5 || *covered < 30, "{covered}: {place}");
            }
        }
    }
    let key = GlyphKey::new(picture, 1, 24.0, SubpixelBin::Zero);
    let drawn = raster.rasterize(key).expect("a picture");
    assert_ne!(drawn.content(), GlyphContent::Mask);
    let none = raster
        .rasterize(key.with_synthesis(halo_of(32)))
        .expect("no halo");
    assert_eq!((none.width(), none.height()), (0, 0));
}
