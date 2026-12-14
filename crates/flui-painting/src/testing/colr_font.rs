//! A generated `COLRv1` font for the colour-glyph paths of a consumer's tests.

/// Builds a minimal spec-valid OpenType font with a `COLRv1` `PaintLinearGradient`
/// glyph for `'A'` (Red at the left edge to Blue at the right edge) and `' '`,
/// family name `ColrTest`. No host carries it, so a consumer registers it on a
/// collection to draw a colour glyph whatever fonts the host has.
#[must_use]
pub fn colrv1_gradient_font() -> Vec<u8> {
    fn be_u16(out: &mut Vec<u8>, v: u16) {
        out.extend_from_slice(&v.to_be_bytes());
    }
    fn be_i16(out: &mut Vec<u8>, v: i16) {
        out.extend_from_slice(&v.to_be_bytes());
    }
    fn be_u24(out: &mut Vec<u8>, v: u32) {
        let b = v.to_be_bytes();
        out.extend_from_slice(&[b[1], b[2], b[3]]);
    }
    fn be_u32(out: &mut Vec<u8>, v: u32) {
        out.extend_from_slice(&v.to_be_bytes());
    }

    // 1. glyf: glyph 0 empty, glyph 1 square (50,0)..(850,800), glyph 2 empty.
    let mut glyf1 = Vec::new();
    be_i16(&mut glyf1, 1); // numberOfContours
    be_i16(&mut glyf1, 50); // xMin
    be_i16(&mut glyf1, 0); // yMin
    be_i16(&mut glyf1, 850); // xMax
    be_i16(&mut glyf1, 800); // yMax
    be_u16(&mut glyf1, 3); // endPtsOfContours[0] = 3
    be_u16(&mut glyf1, 0); // instructionLength = 0
    // 4 on-curve points: (50,0), (50,800), (850,800), (850,0)
    // Flags: ON_CURVE_POINT (0x01) for all 4 points.
    glyf1.extend_from_slice(&[0x01, 0x01, 0x01, 0x01]);
    // X deltas: +50, 0, +800, 0 (16-bit signed since flag 0x02/0x10 are 0)
    be_i16(&mut glyf1, 50);
    be_i16(&mut glyf1, 0);
    be_i16(&mut glyf1, 800);
    be_i16(&mut glyf1, 0);
    // Y deltas: 0, +800, 0, -800
    be_i16(&mut glyf1, 0);
    be_i16(&mut glyf1, 800);
    be_i16(&mut glyf1, 0);
    be_i16(&mut glyf1, -800);
    while !glyf1.len().is_multiple_of(4) {
        glyf1.push(0);
    }
    let glyf_len = glyf1.len() as u32;

    let mut loca = Vec::new();
    be_u32(&mut loca, 0);
    be_u32(&mut loca, 0);
    be_u32(&mut loca, glyf_len);
    be_u32(&mut loca, glyf_len);

    // 2. head (54 bytes)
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

    // 3. hhea (36 bytes)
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
    be_u16(&mut hhea, 3); // numberOfHMetrics = 3

    // 4. hmtx (12 bytes)
    let mut hmtx = Vec::new();
    for (adv, lsb) in [(500u16, 0i16), (900, 50), (500, 0)] {
        be_u16(&mut hmtx, adv);
        be_i16(&mut hmtx, lsb);
    }

    // 5. maxp (32 bytes, v1.0)
    let mut maxp = Vec::new();
    be_u32(&mut maxp, 0x0001_0000);
    be_u16(&mut maxp, 3); // numGlyphs
    be_u16(&mut maxp, 4); // maxPoints
    be_u16(&mut maxp, 1); // maxContours
    maxp.extend_from_slice(&[0u8; 22]);

    // 6. OS/2 (78 bytes, v1)
    let mut os2 = Vec::new();
    be_u16(&mut os2, 1); // version
    be_i16(&mut os2, 600); // xAvgCharWidth
    be_u16(&mut os2, 400); // usWeightClass
    be_u16(&mut os2, 5); // usWidthClass
    be_u16(&mut os2, 0); // fsType
    os2.extend_from_slice(&[0u8; 52]);
    be_u16(&mut os2, 0x0020); // usFirstCharIndex
    be_u16(&mut os2, 0x0041); // usLastCharIndex
    be_i16(&mut os2, 800); // sTypoAscender
    be_i16(&mut os2, -200); // sTypoDescender
    be_i16(&mut os2, 0); // sTypoLineGap
    be_u16(&mut os2, 800); // usWinAscent
    be_u16(&mut os2, 200); // usWinDescent
    be_u32(&mut os2, 1); // ulCodePageRange1
    be_u32(&mut os2, 0); // ulCodePageRange2

    // 7. post (32 bytes, v3.0)
    let mut post = Vec::new();
    be_u32(&mut post, 0x0003_0000);
    post.extend_from_slice(&[0u8; 28]);

    // 8. name: family "ColrTest" (nameID 1) and subfamily "Regular" (nameID 2)
    let fam_utf16: Vec<u8> = "ColrTest"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    let sub_utf16: Vec<u8> = "Regular"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    let mut name = Vec::new();
    be_u16(&mut name, 0); // format
    be_u16(&mut name, 2); // count
    be_u16(&mut name, 6 + 2 * 12); // stringOffset
    // Record 0: nameID 1 ("ColrTest")
    be_u16(&mut name, 3); // platformID Windows
    be_u16(&mut name, 1); // encodingID Unicode BMP
    be_u16(&mut name, 0x0409);
    be_u16(&mut name, 1); // Family
    be_u16(&mut name, fam_utf16.len() as u16);
    be_u16(&mut name, 0);
    // Record 1: nameID 2 ("Regular")
    be_u16(&mut name, 3);
    be_u16(&mut name, 1);
    be_u16(&mut name, 0x0409);
    be_u16(&mut name, 2); // Subfamily
    be_u16(&mut name, sub_utf16.len() as u16);
    be_u16(&mut name, fam_utf16.len() as u16);
    name.extend_from_slice(&fam_utf16);
    name.extend_from_slice(&sub_utf16);

    // 9. cmap: format 4 mapping 0x0020 -> 2, 0x0041 -> 1, 0xFFFF -> 0 (segCount = 3)
    let mut cmap_sub = Vec::new();
    be_u16(&mut cmap_sub, 4); // format
    be_u16(&mut cmap_sub, 16 + 4 * 6); // length = 40
    be_u16(&mut cmap_sub, 0); // language
    be_u16(&mut cmap_sub, 6); // segCountX2 = 6
    be_u16(&mut cmap_sub, 4); // searchRange
    be_u16(&mut cmap_sub, 1); // entrySelector
    be_u16(&mut cmap_sub, 2); // rangeShift
    // endCode: 0x0020, 0x0041, 0xFFFF
    be_u16(&mut cmap_sub, 0x0020);
    be_u16(&mut cmap_sub, 0x0041);
    be_u16(&mut cmap_sub, 0xFFFF);
    be_u16(&mut cmap_sub, 0); // reservedPad
    // startCode: 0x0020, 0x0041, 0xFFFF
    be_u16(&mut cmap_sub, 0x0020);
    be_u16(&mut cmap_sub, 0x0041);
    be_u16(&mut cmap_sub, 0xFFFF);
    // idDelta: (2 - 0x0020), (1 - 0x0041), 1
    be_i16(&mut cmap_sub, 2 - 0x0020);
    be_i16(&mut cmap_sub, 1 - 0x0041);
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

    // 10. CPAL: 1 palette with 2 BGRA entries: [0,0,255,255] (Red), [255,0,0,255] (Blue)
    let mut cpal = Vec::new();
    be_u16(&mut cpal, 0); // version
    be_u16(&mut cpal, 2); // numPaletteEntries
    be_u16(&mut cpal, 1); // numPalettes
    be_u16(&mut cpal, 2); // numColorRecords
    be_u32(&mut cpal, 14); // colorRecordsArrayOffset
    be_u16(&mut cpal, 0); // colorRecordIndices[0] = 0
    cpal.extend_from_slice(&[0, 0, 255, 255]); // entry 0: Red (BGRA)
    cpal.extend_from_slice(&[255, 0, 0, 255]); // entry 1: Blue (BGRA)

    // 11. COLR version 1: glyph 1 -> PaintGlyph(glyph=1) -> PaintLinearGradient((50,0)..(850,0))
    let mut colr = Vec::new();
    be_u16(&mut colr, 1); // version 1
    be_u16(&mut colr, 0); // numBaseGlyphRecords
    be_u32(&mut colr, 0); // baseGlyphRecordsOffset
    be_u32(&mut colr, 0); // layerRecordsOffset
    be_u16(&mut colr, 0); // numLayerRecords
    be_u32(&mut colr, 34); // baseGlyphListOffset
    be_u32(&mut colr, 0); // layerListOffset
    be_u32(&mut colr, 0); // clipListOffset
    be_u32(&mut colr, 0); // varIndexMapOffset
    be_u32(&mut colr, 0); // itemVariationStoreOffset
    assert_eq!(colr.len(), 34);
    // BaseGlyphList at offset 34 (10 bytes)
    be_u32(&mut colr, 1); // numBaseGlyphPaintRecords
    be_u16(&mut colr, 1); // glyphID = 1 ('A')
    be_u32(&mut colr, 10); // paintOffset relative to BaseGlyphList (34 + 10 = 44)
    assert_eq!(colr.len(), 44);
    // PaintGlyph (Format 10, 6 bytes) at offset 44
    colr.push(10); // format = PaintGlyph
    be_u24(&mut colr, 6); // paintOffset relative to PaintGlyph (44 + 6 = 50)
    be_u16(&mut colr, 1); // glyphID = 1
    assert_eq!(colr.len(), 50);
    // PaintLinearGradient (Format 4, 16 bytes) at offset 50
    colr.push(4); // format = PaintLinearGradient
    be_u24(&mut colr, 16); // colorLineOffset relative to PaintLinearGradient (50 + 16 = 66)
    be_i16(&mut colr, 50); // x0
    be_i16(&mut colr, 0); // y0
    be_i16(&mut colr, 850); // x1
    be_i16(&mut colr, 0); // y1
    be_i16(&mut colr, 50); // x2
    be_i16(&mut colr, 100); // y2
    assert_eq!(colr.len(), 66);
    // ColorLine at offset 66
    colr.push(0); // extend = Pad
    be_u16(&mut colr, 2); // numStops = 2
    // Stop 0: offset 0.0 (0x0000), paletteIndex 0 (Red), alpha 1.0 (0x4000)
    be_i16(&mut colr, 0x0000);
    be_u16(&mut colr, 0);
    be_i16(&mut colr, 0x4000);
    // Stop 1: offset 1.0 (0x4000), paletteIndex 1 (Blue), alpha 1.0 (0x4000)
    be_i16(&mut colr, 0x4000);
    be_u16(&mut colr, 1);
    be_i16(&mut colr, 0x4000);

    // Assemble SFNT directory in sorted tag order!
    let mut tables: Vec<([u8; 4], Vec<u8>)> = vec![
        (*b"COLR", colr),
        (*b"CPAL", cpal),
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
        let len = data.len() as u32;
        sfnt.extend_from_slice(tag);
        be_u32(&mut sfnt, 0); // checksum
        be_u32(&mut sfnt, offset as u32);
        be_u32(&mut sfnt, len);
        body.extend_from_slice(data);
        while !body.len().is_multiple_of(4) {
            body.push(0);
        }
        offset = dir_end + body.len();
    }
    sfnt.extend_from_slice(&body);
    sfnt
}
