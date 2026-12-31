//! An OpenType file assembled table by table, for the generated fonts of
//! this kit: one square glyph mapped from `'A'`, a space, and whatever
//! colour tables a font adds.

pub(super) fn be_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_be_bytes());
}

pub(super) fn be_i16(out: &mut Vec<u8>, v: i16) {
    out.extend_from_slice(&v.to_be_bytes());
}

pub(super) fn be_u24(out: &mut Vec<u8>, v: u32) {
    let b = v.to_be_bytes();
    out.extend_from_slice(&[b[1], b[2], b[3]]);
}

pub(super) fn be_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_be_bytes());
}

/// How many glyphs [`square_glyph_font`] holds: `.notdef` (0), the square
/// mapped from `'A'` (1) and the space (2).
pub(super) const GLYPH_COUNT: u16 = 3;

/// A spec-valid font of family `family`, 1000 units per em: glyph 1 is the
/// square (50,0)..(850,800) mapped from `'A'`, glyph 2 the empty space, and
/// `extra` the tables a caller adds (a `COLR` and its `CPAL`, an `sbix`).
pub(super) fn square_glyph_font(family: &str, extra: Vec<([u8; 4], Vec<u8>)>) -> Vec<u8> {
    font_drawing('A', family, extra)
}

/// The font [`square_glyph_font`] is, with its square mapped from `character` of the first plane.
pub(crate) fn font_drawing(
    character: char,
    family: &str,
    extra: Vec<([u8; 4], Vec<u8>)>,
) -> Vec<u8> {
    let square = [(50, 0), (50, 800), (850, 800), (850, 0)];
    font_of_corners(character, family, square, extra)
}

/// The font [`font_drawing`] is, with a glyph of the `corners` given clockwise, the leftmost of them at 50.
#[expect(
    clippy::expect_used,
    reason = "a fixture for a character the font cannot map is a mistake of the test"
)]
pub(super) fn font_of_corners(
    character: char,
    family: &str,
    corners: [(i16, i16); 4],
    extra: Vec<([u8; 4], Vec<u8>)>,
) -> Vec<u8> {
    let character =
        u16::try_from(u32::from(character)).expect("the fixture's character is in the first plane");
    // glyf: glyph 0 empty, glyph 1 of the corners, glyph 2 empty.
    let mut glyf1 = Vec::new();
    be_i16(&mut glyf1, 1); // numberOfContours
    let [first, second, third, fourth] = corners;
    let past = |one: (i16, i16), other: (i16, i16), pick: fn(i16, i16) -> i16| {
        (pick(one.0, other.0), pick(one.1, other.1))
    };
    let least = past(
        past(first, second, i16::min),
        past(third, fourth, i16::min),
        i16::min,
    );
    let most = past(
        past(first, second, i16::max),
        past(third, fourth, i16::max),
        i16::max,
    );
    be_i16(&mut glyf1, least.0); // xMin
    be_i16(&mut glyf1, least.1); // yMin
    be_i16(&mut glyf1, most.0); // xMax
    be_i16(&mut glyf1, most.1); // yMax
    be_u16(&mut glyf1, 3); // endPtsOfContours[0] = 3
    be_u16(&mut glyf1, 0); // instructionLength = 0
    // Flags: ON_CURVE_POINT (0x01) for all 4 points.
    glyf1.extend_from_slice(&[0x01, 0x01, 0x01, 0x01]);
    // The steps from corner to corner, 16-bit signed since flags 0x02 and 0x10 are 0.
    for part in [|at: (i16, i16)| at.0, |at: (i16, i16)| at.1] {
        let mut last = 0;
        for corner in corners {
            be_i16(&mut glyf1, part(corner) - last);
            last = part(corner);
        }
    }
    while !glyf1.len().is_multiple_of(4) {
        glyf1.push(0);
    }
    let glyf_len = glyf1.len() as u32;

    let mut loca = Vec::new();
    be_u32(&mut loca, 0);
    be_u32(&mut loca, 0);
    be_u32(&mut loca, glyf_len);
    be_u32(&mut loca, glyf_len);

    // head (54 bytes)
    let mut head = Vec::new();
    be_u32(&mut head, 0x0001_0000); // version 1.0
    be_u32(&mut head, 0x0001_0000); // fontRevision
    be_u32(&mut head, 0); // checksumAdjustment
    be_u32(&mut head, 0x5F0F_3CF5); // magicNumber
    be_u16(&mut head, 0x000B); // flags
    be_u16(&mut head, 1000); // unitsPerEm
    head.extend_from_slice(&[0u8; 16]); // created, modified
    be_i16(&mut head, 0);
    be_i16(&mut head, 0);
    be_i16(&mut head, 900);
    be_i16(&mut head, 800);
    be_u16(&mut head, 0); // macStyle
    be_u16(&mut head, 8); // lowestRecPPEM
    be_i16(&mut head, 2); // fontDirectionHint
    be_i16(&mut head, 1); // indexToLocFormat = long (u32)
    be_i16(&mut head, 0); // glyphDataFormat

    // hhea (36 bytes)
    let mut hhea = Vec::new();
    be_u32(&mut hhea, 0x0001_0000);
    be_i16(&mut hhea, 800); // ascent
    be_i16(&mut hhea, -200); // descent
    be_i16(&mut hhea, 0); // lineGap
    be_u16(&mut hhea, 900); // advanceWidthMax
    be_i16(&mut hhea, 0);
    be_i16(&mut hhea, 0);
    be_i16(&mut hhea, 850);
    be_i16(&mut hhea, 1);
    be_i16(&mut hhea, 0);
    be_i16(&mut hhea, 0);
    hhea.extend_from_slice(&[0u8; 10]);
    be_u16(&mut hhea, GLYPH_COUNT); // numberOfHMetrics

    // hmtx (12 bytes)
    let mut hmtx = Vec::new();
    for (adv, lsb) in [(500u16, 0i16), (900, 50), (500, 0)] {
        be_u16(&mut hmtx, adv);
        be_i16(&mut hmtx, lsb);
    }

    // maxp (32 bytes, v1.0)
    let mut maxp = Vec::new();
    be_u32(&mut maxp, 0x0001_0000);
    be_u16(&mut maxp, GLYPH_COUNT); // numGlyphs
    be_u16(&mut maxp, 4); // maxPoints
    be_u16(&mut maxp, 1); // maxContours
    maxp.extend_from_slice(&[0u8; 22]);

    // OS/2 (78 bytes, v1)
    let mut os2 = Vec::new();
    be_u16(&mut os2, 1); // version
    be_i16(&mut os2, 600); // xAvgCharWidth
    be_u16(&mut os2, 400); // usWeightClass
    be_u16(&mut os2, 5); // usWidthClass
    be_u16(&mut os2, 0); // fsType
    os2.extend_from_slice(&[0u8; 52]);
    be_u16(&mut os2, 0x0020); // usFirstCharIndex
    be_u16(&mut os2, character); // usLastCharIndex
    be_i16(&mut os2, 800); // sTypoAscender
    be_i16(&mut os2, -200); // sTypoDescender
    be_i16(&mut os2, 0); // sTypoLineGap
    be_u16(&mut os2, 800); // usWinAscent
    be_u16(&mut os2, 200); // usWinDescent
    be_u32(&mut os2, 1); // ulCodePageRange1
    be_u32(&mut os2, 0); // ulCodePageRange2

    // post (32 bytes, v3.0)
    let mut post = Vec::new();
    be_u32(&mut post, 0x0003_0000);
    post.extend_from_slice(&[0u8; 28]);

    // name: family (nameID 1), subfamily "Regular" (nameID 2) and the family once more as the
    // PostScript name (nameID 6), without which `fontdb` takes no face
    let fam_utf16: Vec<u8> = family.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let sub_utf16: Vec<u8> = "Regular"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    let fam_len = fam_utf16.len() as u16;
    let sub_len = sub_utf16.len() as u16;
    let mut name = Vec::new();
    be_u16(&mut name, 0); // format
    be_u16(&mut name, 3); // count
    be_u16(&mut name, 6 + 3 * 12); // stringOffset
    // Record 0: nameID 1 (the family)
    be_u16(&mut name, 3); // platformID Windows
    be_u16(&mut name, 1); // encodingID Unicode BMP
    be_u16(&mut name, 0x0409);
    be_u16(&mut name, 1); // Family
    be_u16(&mut name, fam_len);
    be_u16(&mut name, 0);
    // Record 1: nameID 2 ("Regular")
    be_u16(&mut name, 3);
    be_u16(&mut name, 1);
    be_u16(&mut name, 0x0409);
    be_u16(&mut name, 2); // Subfamily
    be_u16(&mut name, sub_len);
    be_u16(&mut name, fam_len);
    // Record 2: nameID 6 (PostScript)
    be_u16(&mut name, 3);
    be_u16(&mut name, 1);
    be_u16(&mut name, 0x0409);
    be_u16(&mut name, 6); // PostScript
    be_u16(&mut name, fam_len);
    be_u16(&mut name, 0);
    name.extend_from_slice(&fam_utf16);
    name.extend_from_slice(&sub_utf16);

    // cmap: format 4 mapping 0x0020 -> 2, the character -> 1, 0xFFFF -> 0 (segCount = 3)
    let mut cmap_sub = Vec::new();
    be_u16(&mut cmap_sub, 4); // format
    be_u16(&mut cmap_sub, 16 + 4 * 6); // length = 40
    be_u16(&mut cmap_sub, 0); // language
    be_u16(&mut cmap_sub, 6); // segCountX2 = 6
    be_u16(&mut cmap_sub, 4); // searchRange
    be_u16(&mut cmap_sub, 1); // entrySelector
    be_u16(&mut cmap_sub, 2); // rangeShift
    // endCode: 0x0020, the character, 0xFFFF
    be_u16(&mut cmap_sub, 0x0020);
    be_u16(&mut cmap_sub, character);
    be_u16(&mut cmap_sub, 0xFFFF);
    be_u16(&mut cmap_sub, 0); // reservedPad
    // startCode: 0x0020, the character, 0xFFFF
    be_u16(&mut cmap_sub, 0x0020);
    be_u16(&mut cmap_sub, character);
    be_u16(&mut cmap_sub, 0xFFFF);
    // idDelta: (2 - 0x0020), (1 - the character), 1
    be_i16(&mut cmap_sub, 2 - 0x0020);
    be_u16(&mut cmap_sub, 1u16.wrapping_sub(character));
    be_i16(&mut cmap_sub, 1);
    // idRangeOffset: 0, 0, 0
    be_u16(&mut cmap_sub, 0);
    be_u16(&mut cmap_sub, 0);
    be_u16(&mut cmap_sub, 0);

    let mut cmap = Vec::new();
    be_u16(&mut cmap, 0); // version
    be_u16(&mut cmap, 1); // numTables
    be_u16(&mut cmap, 3); // platformID Windows
    be_u16(&mut cmap, 1); // encodingID Unicode BMP
    be_u32(&mut cmap, 12); // subtable offset
    cmap.extend_from_slice(&cmap_sub);

    // The table directory lists tables in sorted tag order.
    let mut tables: Vec<([u8; 4], Vec<u8>)> = vec![
        (*b"OS/2", os2),
        (*b"cmap", cmap),
        (*b"glyf", glyf1),
        (*b"head", head),
        (*b"hhea", hhea),
        (*b"hmtx", hmtx),
        (*b"loca", loca),
        (*b"maxp", maxp),
        (*b"name", name),
        (*b"post", post),
    ];
    tables.extend(extra);
    tables.sort_by_key(|(tag, _)| *tag);

    let num_tables = tables.len() as u16;
    let max_pow2 = 1u16 << num_tables.ilog2();
    let search_range = max_pow2 * 16;
    let entry_selector = num_tables.ilog2() as u16;
    let range_shift = num_tables * 16 - search_range;

    let mut sfnt = Vec::new();
    be_u32(&mut sfnt, 0x0001_0000);
    be_u16(&mut sfnt, num_tables);
    be_u16(&mut sfnt, search_range);
    be_u16(&mut sfnt, entry_selector);
    be_u16(&mut sfnt, range_shift);

    let dir_end = 12 + (tables.len() * 16);
    let mut offset = dir_end;
    let mut body = Vec::new();
    for (tag, data) in &tables {
        sfnt.extend_from_slice(tag);
        be_u32(&mut sfnt, 0); // checksum
        be_u32(&mut sfnt, offset as u32);
        be_u32(&mut sfnt, data.len() as u32);
        body.extend_from_slice(data);
        while !body.len().is_multiple_of(4) {
            body.push(0);
        }
        offset = dir_end + body.len();
    }
    sfnt.extend_from_slice(&body);
    sfnt
}
