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

/// A `COLR` version 1 table up to its paint: glyph 1 (`'A'`) is a
/// `PaintGlyph` of glyph 1 whose child paint starts at offset 50, where the
/// caller writes it.
fn colrv1_glyph_header() -> Vec<u8> {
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
    colr
}
