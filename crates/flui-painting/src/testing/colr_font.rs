//! Generated `COLRv1` fonts for the colour-glyph paths of a consumer's tests.

use super::font_file::{be_i16, be_u16, be_u24, be_u32, square_glyph_font};

/// Builds a minimal spec-valid OpenType font with a `COLRv1` `PaintLinearGradient`
/// glyph for `'A'` (Red at the left edge to Blue at the right edge) and `' '`,
/// family name `ColrTest`. No host carries it, so a consumer registers it on a
/// collection to draw a colour glyph whatever fonts the host has.
#[must_use]
pub fn colrv1_gradient_font() -> Vec<u8> {
    // CPAL: 1 palette with 2 BGRA entries: [0,0,255,255] (Red), [255,0,0,255] (Blue)
    let mut cpal = Vec::new();
    be_u16(&mut cpal, 0); // version
    be_u16(&mut cpal, 2); // numPaletteEntries
    be_u16(&mut cpal, 1); // numPalettes
    be_u16(&mut cpal, 2); // numColorRecords
    be_u32(&mut cpal, 14); // colorRecordsArrayOffset
    be_u16(&mut cpal, 0); // colorRecordIndices[0] = 0
    cpal.extend_from_slice(&[0, 0, 255, 255]); // entry 0: Red (BGRA)
    cpal.extend_from_slice(&[255, 0, 0, 255]); // entry 1: Blue (BGRA)

    let mut colr = colrv1_glyph_header();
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

    square_glyph_font("ColrTest", vec![(*b"COLR", colr), (*b"CPAL", cpal)])
}

/// Builds a minimal spec-valid OpenType font whose `'A'` is a `COLRv1`
/// `PaintSolid` of `CPAL` index `0xFFFF`: the square filled with the
/// foreground colour, the colour the text that draws it is painted in. Family
/// name `ColrForeground`. A consumer's tests read the colour a renderer hands
/// a colour glyph as its foreground.
#[must_use]
pub fn colrv1_foreground_font() -> Vec<u8> {
    // CPAL: 1 palette with 1 BGRA entry the glyph never reads: [0,255,0,255] (Green)
    let mut cpal = Vec::new();
    be_u16(&mut cpal, 0); // version
    be_u16(&mut cpal, 1); // numPaletteEntries
    be_u16(&mut cpal, 1); // numPalettes
    be_u16(&mut cpal, 1); // numColorRecords
    be_u32(&mut cpal, 14); // colorRecordsArrayOffset
    be_u16(&mut cpal, 0); // colorRecordIndices[0] = 0
    cpal.extend_from_slice(&[0, 255, 0, 255]); // entry 0: Green (BGRA)

    let mut colr = colrv1_glyph_header();
    // PaintSolid (Format 2, 5 bytes) at offset 50
    colr.push(2); // format = PaintSolid
    be_u16(&mut colr, 0xFFFF); // paletteIndex = the foreground
    be_i16(&mut colr, 0x4000); // alpha 1.0

    square_glyph_font("ColrForeground", vec![(*b"COLR", colr), (*b"CPAL", cpal)])
}

/// Builds a minimal spec-valid OpenType font whose `'A'` is a `COLRv1`
/// `PaintSolid` red square scaled by 1.99 twice about the origin: an ink box
/// about 3.2 em wide and tall, so that at 256 pixels per em its image is
/// wider than the 512 pixels a colour glyph's compositor draws. Family name
/// `ColrLarge`. A consumer's tests read what a renderer draws for a colour
/// glyph too large to composite.
#[must_use]
pub fn colrv1_large_font() -> Vec<u8> {
    square_glyph_font("ColrLarge", large_red_square_tables())
}

/// The `COLR` and `CPAL` tables of [`colrv1_large_font`]: `'A'` a red square
/// scaled by 1.99 twice about the origin.
pub(super) fn large_red_square_tables() -> Vec<([u8; 4], Vec<u8>)> {
    let mut colr = colrv1_base_glyph_list();
    // Two PaintScale (Format 16, 8 bytes) at offsets 44 and 52.
    for _ in 0..2 {
        colr.push(16); // format = PaintScale
        be_u24(&mut colr, 8); // paintOffset: the next paint
        be_i16(&mut colr, 0x7F5C); // scaleX 1.99 (F2DOT14)
        be_i16(&mut colr, 0x7F5C); // scaleY 1.99
    }
    assert_eq!(colr.len(), 60);
    // PaintGlyph (Format 10, 6 bytes) at offset 60
    colr.push(10); // format = PaintGlyph
    be_u24(&mut colr, 6); // paintOffset (60 + 6 = 66)
    be_u16(&mut colr, 1); // glyphID = 1
    // PaintSolid (Format 2, 5 bytes) at offset 66
    colr.push(2); // format = PaintSolid
    be_u16(&mut colr, 0); // paletteIndex 0: red
    be_i16(&mut colr, 0x4000); // alpha 1.0

    vec![(*b"COLR", colr), (*b"CPAL", red_palette())]
}

/// Builds a minimal spec-valid variable OpenType font with one axis,
/// `wght` from 100 to 900, whose `'A'` is a `COLRv1` `PaintVarScale` of the
/// red square: scale 1 at the default instance, growing about the origin to
/// 1.125 at the heaviest (normalized coordinate 1), which stays inside the
/// twentieth of an em a paragraph's ink box allows a variation instance past
/// the face's `head` box. Family name `ColrVariable`. A consumer's tests read
/// that a renderer bounds a colour glyph at the variation instance it draws.
#[must_use]
pub fn colrv1_variable_font() -> Vec<u8> {
    let mut colr = colrv1_base_glyph_list();
    // PaintVarScale (Format 17, 12 bytes) at offset 44
    colr.push(17); // format = PaintVarScale
    be_u24(&mut colr, 12); // paintOffset (44 + 12 = 56)
    be_i16(&mut colr, 0x4000); // scaleX 1.0
    be_i16(&mut colr, 0x4000); // scaleY 1.0
    be_u32(&mut colr, 0); // varIndexBase: items 0 and 1 of data 0
    // PaintGlyph (Format 10, 6 bytes) at offset 56
    colr.push(10); // format = PaintGlyph
    be_u24(&mut colr, 6); // paintOffset (56 + 6 = 62)
    be_u16(&mut colr, 1); // glyphID = 1
    // PaintSolid (Format 2, 5 bytes) at offset 62
    colr.push(2); // format = PaintSolid
    be_u16(&mut colr, 0); // paletteIndex 0: red
    be_i16(&mut colr, 0x4000); // alpha 1.0
    assert_eq!(colr.len(), 67);
    colr.push(0); // pad to 68
    // itemVariationStoreOffset, in the header at offset 30
    colr[30..34].copy_from_slice(&68_u32.to_be_bytes());
    // ItemVariationStore at offset 68
    be_u16(&mut colr, 1); // format
    be_u32(&mut colr, 12); // variationRegionListOffset
    be_u16(&mut colr, 1); // itemVariationDataCount
    be_u32(&mut colr, 22); // itemVariationDataOffsets[0]
    // VariationRegionList at 68 + 12: one axis, one region peaking at 1
    be_u16(&mut colr, 1); // axisCount
    be_u16(&mut colr, 1); // regionCount
    be_i16(&mut colr, 0); // startCoord
    be_i16(&mut colr, 0x4000); // peakCoord
    be_i16(&mut colr, 0x4000); // endCoord
    // ItemVariationData at 68 + 22: scaleX and scaleY each +0.125 at the peak
    be_u16(&mut colr, 2); // itemCount
    be_u16(&mut colr, 1); // wordDeltaCount
    be_u16(&mut colr, 1); // regionIndexCount
    be_u16(&mut colr, 0); // regionIndexes[0]
    be_i16(&mut colr, 0x0800); // item 0 (scaleX): +0.125
    be_i16(&mut colr, 0x0800); // item 1 (scaleY): +0.125

    // fvar: one axis, wght 100..400..900, no named instances
    let mut fvar = Vec::new();
    be_u16(&mut fvar, 1); // majorVersion
    be_u16(&mut fvar, 0); // minorVersion
    be_u16(&mut fvar, 16); // axesArrayOffset
    be_u16(&mut fvar, 2); // reserved
    be_u16(&mut fvar, 1); // axisCount
    be_u16(&mut fvar, 20); // axisSize
    be_u16(&mut fvar, 0); // instanceCount
    be_u16(&mut fvar, 8); // instanceSize
    fvar.extend_from_slice(b"wght");
    be_u32(&mut fvar, 100 << 16); // minValue
    be_u32(&mut fvar, 400 << 16); // defaultValue
    be_u32(&mut fvar, 900 << 16); // maxValue
    be_u16(&mut fvar, 0); // flags
    be_u16(&mut fvar, 256); // axisNameID

    square_glyph_font(
        "ColrVariable",
        vec![
            (*b"COLR", colr),
            (*b"CPAL", red_palette()),
            (*b"fvar", fvar),
        ],
    )
}

/// A `CPAL` table of one palette with one entry, red.
fn red_palette() -> Vec<u8> {
    let mut cpal = Vec::new();
    be_u16(&mut cpal, 0); // version
    be_u16(&mut cpal, 1); // numPaletteEntries
    be_u16(&mut cpal, 1); // numPalettes
    be_u16(&mut cpal, 1); // numColorRecords
    be_u32(&mut cpal, 14); // colorRecordsArrayOffset
    be_u16(&mut cpal, 0); // colorRecordIndices[0] = 0
    cpal.extend_from_slice(&[0, 0, 255, 255]); // entry 0: Red (BGRA)
    cpal
}

/// A `COLR` version 1 table up to its first paint, for glyph 1 (`'A'`):
/// the paint starts at offset 44, where the caller writes it.
fn colrv1_base_glyph_list() -> Vec<u8> {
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
    colr
}

/// A `COLR` version 1 table up to its paint: glyph 1 (`'A'`) is a
/// `PaintGlyph` of glyph 1 whose child paint starts at offset 50, where the
/// caller writes it.
fn colrv1_glyph_header() -> Vec<u8> {
    let mut colr = colrv1_base_glyph_list();
    // PaintGlyph (Format 10, 6 bytes) at offset 44
    colr.push(10); // format = PaintGlyph
    be_u24(&mut colr, 6); // paintOffset relative to PaintGlyph (44 + 6 = 50)
    be_u16(&mut colr, 1); // glyphID = 1
    assert_eq!(colr.len(), 50);
    colr
}
