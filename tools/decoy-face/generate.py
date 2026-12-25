#!/usr/bin/env python3
"""Generate the synthetic font fixtures under `crates/flui-painting/assets/fonts`.

Why it exists
-------------
`a_missing_family_never_takes_its_space_from_an_emoji_face` reproduces issue #927's actual
symptom: an emoji face shaping the SPACE of a Latin run at ~1.24 em while the
letters shape elsewhere. Reproducing it needs a face that carries `U+0020` and
no letters. Neither shipped icon font qualifies — both map neither — so the
test used to build its fixture from the HOST's emoji font, which made a
merge-blocking assertion depend on a distro package's space advance: a Noto
Color Emoji metrics change would turn CI red on a font update (issue #932).

This face is generated, not copied, so it carries no third-party licence, and
its space advance is fixed at 1.3 em by construction rather than by whatever
the host happens to ship.

Its PostScript name deliberately contains "Emoji": that substring is the
heuristic cosmic-text itself uses to decide `not_emoji`
(`font/system.rs:35`), which is what puts emoji faces FIRST in its unfiltered
fallback tail (issue #930). A fixture that the shaper classifies the same way a
real emoji font is classified is what lets a hermetic test reach that path.

The same machinery supplies three weight fixtures: the original runtime fonts
were single-weight, non-monospaced, static faces, so three arms of
`font_resolve`'s weight resolution had nothing that could tell a correct
implementation from a broken one. The ordinary sans fixture separately
provides complete coverage for the Ao Bo family-selection probe. `FACES` at the bottom of this file lists what each fixture exists to
discriminate.

Run: `python3 tools/decoy-face/generate.py` (no dependencies). Output is
deterministic: regenerating over an unchanged `FACES` reproduces every file
byte for byte.
"""

import argparse
import struct
from dataclasses import dataclass
from pathlib import Path

UNITS_PER_EM = 1000


@dataclass(frozen=True)
class FaceSpec:
    """One generated face. Every field is something a test asserts on."""

    family: str
    postscript: str
    subfamily: str
    out: str
    #: `hmtx` advance for U+0020, in font units.
    space_advance: int = 1000
    #: Map U+0041 as well, so `can_render_latin` accepts the face and the
    #: generic binding can choose it. The outline stays empty — coverage is
    #: what every probe in `font_resolve` actually reads.
    letters: bool = False
    #: Explicit BMP coverage for the fixture with non-monospaced metadata.
    codepoints: tuple[int, ...] = ()
    #: `OS/2.usWeightClass`, which is what fontdb reports as `face.weight`.
    weight: int = 400
    #: `post.isFixedPitch`, which is what fontdb reports as `face.monospaced`.
    monospaced: bool = False
    #: `(min, default, max)` for an `fvar` `wght` axis, or `None` for a static
    #: face. Present so a test can reach the variable-weight arm of
    #: `family_accepts_weight`, which no static fixture can.
    variable_wght: tuple[int, int, int] | None = None
    #: `hmtx` advance per entry of `codepoints`, in font units; empty gives
    #: every letter `space_advance`.
    advances: tuple[int, ...] = ()
    #: `(first, second, advance)`: a `GSUB` `rlig` ligature under script
    #: `arab` that turns the glyphs of the two codepoints, in logical order,
    #: into one glyph of that advance, unmapped in `cmap`.
    ligature: tuple[int, int, int] | None = None
    #: `(first, second, extra)`: a `GPOS` `kern` pair that widens the glyph of
    #: `second` by `extra` where it follows the glyph of `first`.
    pair: tuple[int, int, int] | None = None

    @property
    def mapped_letters(self) -> tuple[int, ...]:
        return (0x0041,) if self.letters else self.codepoints

    def letter_advance(self, index: int) -> int:
        return self.advances[index] if self.advances else self.space_advance

    def glyph_of(self, code: int) -> int:
        return 1 if code == 0x0020 else 2 + self.mapped_letters.index(code)

    @property
    def num_glyphs(self) -> int:
        # .notdef, space, explicit letters, then the ligature glyph.
        return 2 + len(self.mapped_letters) + (1 if self.ligature else 0)


def pad4(data: bytes) -> bytes:
    return data + b"\0" * (-len(data) % 4)


def checksum(data: bytes) -> int:
    data = pad4(data)
    return sum(struct.unpack(f">{len(data) // 4}I", data)) & 0xFFFFFFFF


def head_table() -> bytes:
    return struct.pack(
        ">IIIIHHqqhhhhHHhhh",
        0x00010000,  # version
        0x00010000,  # fontRevision
        0,  # checkSumAdjustment — patched after assembly
        0x5F0F3CF5,  # magicNumber
        0b0000_0000_0000_0011,  # flags
        UNITS_PER_EM,
        0,  # created
        0,  # modified
        0, 0, 0, 0,  # xMin yMin xMax yMax — empty outlines
        0,  # macStyle
        8,  # lowestRecPPEM
        2,  # fontDirectionHint
        0,  # indexToLocFormat: short
        0,  # glyphDataFormat
    )


def hhea_table(spec: FaceSpec) -> bytes:
    return struct.pack(
        ">IhhhHhhhhhhhhhhhH",
        0x00010000,
        800,   # ascender
        -200,  # descender
        0,     # lineGap
        max((spec.space_advance, *spec.advances)),  # advanceWidthMax
        0, 0, 0,  # minLeft/minRight/xMaxExtent
        1, 0,     # caretSlopeRise/Run
        0,        # caretOffset
        0, 0, 0, 0,  # reserved
        0,        # metricDataFormat
        spec.num_glyphs,  # numberOfHMetrics
    )


def maxp_table(spec: FaceSpec) -> bytes:
    return struct.pack(">IH", 0x00010000, spec.num_glyphs) + b"\0" * 26


def hmtx_table(spec: FaceSpec) -> bytes:
    # One longHorMetric per glyph (numberOfHMetrics == numGlyphs).
    metrics = struct.pack(">Hh", 0, 0) + struct.pack(">Hh", spec.space_advance, 0)
    for index, _ in enumerate(spec.mapped_letters):
        metrics += struct.pack(">Hh", spec.letter_advance(index), 0)
    if spec.ligature:
        metrics += struct.pack(">Hh", spec.ligature[2], 0)
    return metrics


def loca_table(spec: FaceSpec) -> bytes:
    # Short format: offsets/2. Every glyph is empty, so every offset is 0.
    return struct.pack(f">{spec.num_glyphs + 1}H", *([0] * (spec.num_glyphs + 1)))


def glyf_table() -> bytes:
    return b""


def cmap_table(spec: FaceSpec) -> bytes:
    # Format 4: one segment per mapped codepoint, plus the required 0xFFFF
    # terminator segment.
    codes = [(0x0020, 1)] + [(code, glyph) for glyph, code in enumerate(spec.mapped_letters, start=2)]
    end_codes = [code for code, _ in codes] + [0xFFFF]
    start_codes = list(end_codes)
    # idDelta maps `code` to `glyph`: (code + delta) & 0xFFFF == glyph
    id_deltas = [(glyph - code) & 0xFFFF for code, glyph in codes] + [1]
    seg_count = len(end_codes)
    id_range_offsets = [0] * seg_count

    entry_selector = seg_count.bit_length() - 1
    search_range = 2 * (2 ** entry_selector)
    subtable = struct.pack(
        ">HHHHHHH",
        4,  # format
        16 + 8 * seg_count,  # length
        0,  # language
        seg_count * 2,
        search_range,
        entry_selector,
        seg_count * 2 - search_range,  # rangeShift
    )
    subtable += struct.pack(f">{seg_count}H", *end_codes)
    subtable += struct.pack(">H", 0)  # reservedPad
    subtable += struct.pack(f">{seg_count}H", *start_codes)
    subtable += struct.pack(f">{seg_count}h", *[d - 0x10000 if d > 0x7FFF else d for d in id_deltas])
    subtable += struct.pack(f">{seg_count}H", *id_range_offsets)

    header = struct.pack(">HHHHI", 0, 1, 3, 1, 12)  # version, numTables, (3,1) -> offset 12
    return header + subtable


def name_table(spec: FaceSpec) -> bytes:
    # Windows platform (3), Unicode BMP (1), English US (0x409), UTF-16BE.
    records = [
        (1, spec.family),                              # family
        (2, spec.subfamily),                           # subfamily
        (4, f"{spec.family} {spec.subfamily}".strip()  # full name
            if spec.subfamily != "Regular" else spec.family),
        (6, spec.postscript),  # PostScript name — the field cosmic-text reads
    ]
    storage = b""
    entries = b""
    for name_id, value in records:
        encoded = value.encode("utf-16-be")
        entries += struct.pack(">HHHHHH", 3, 1, 0x0409, name_id, len(encoded), len(storage))
        storage += encoded
    header = struct.pack(">HHH", 0, len(records), 6 + 12 * len(records))
    return header + entries + storage


def os2_table(spec: FaceSpec) -> bytes:
    """OS/2 version 4, 96 bytes, written field by field.

    fontdb reads weight/width/style from here; everything else is the
    minimum a validating parser expects to find.
    """
    parts = [
        struct.pack(">H", 4),               # version
        struct.pack(">h", spec.space_advance),  # xAvgCharWidth
        struct.pack(">H", spec.weight),         # usWeightClass
        struct.pack(">H", 5),               # usWidthClass
        struct.pack(">H", 0),               # fsType
        struct.pack(">10h", *([0] * 10)),   # sub/superscript + strikeout
        struct.pack(">h", 0),               # sFamilyClass
        b"\0" * 10,                         # panose
        struct.pack(">4I", 0, 0, 0, 0),     # ulUnicodeRange1..4
        b"FLUI",                            # achVendID
        struct.pack(">H", 0x0040),          # fsSelection: REGULAR
        struct.pack(">H", 0x0020),          # usFirstCharIndex
        struct.pack(">H", max((0x0020, *spec.mapped_letters))),  # usLastCharIndex
        struct.pack(">h", 800),             # sTypoAscender
        struct.pack(">h", -200),            # sTypoDescender
        struct.pack(">h", 0),               # sTypoLineGap
        struct.pack(">H", 1000),            # usWinAscent
        struct.pack(">H", 200),             # usWinDescent
        struct.pack(">2I", 0, 0),           # ulCodePageRange1..2
        struct.pack(">h", 0),               # sxHeight
        struct.pack(">h", 0),               # sCapHeight
        struct.pack(">H", 0x0020),          # usDefaultChar
        struct.pack(">H", 0x0020),          # usBreakChar
        struct.pack(">H", 1),               # usMaxContext
    ]
    table = b"".join(parts)
    assert len(table) == 96, f"OS/2 v4 must be 96 bytes, got {len(table)}"
    return table


def fvar_table(spec: FaceSpec) -> bytes:
    """A one-axis `fvar` naming `wght`.

    Enough for `skrifa`'s `font.axes().get_by_tag(b"wght")`, which is all
    `variable_weight_covers` — and cosmic-text's own `variable_weight_match`
    — actually read. No `gvar`: nothing here rasterises an instance, and a
    deltaless variable face is still a variable face to both probes.
    """
    minimum, default, maximum = spec.variable_wght
    fixed = lambda v: struct.pack(">i", int(v * 65536))
    header = struct.pack(
        ">HHHHHHHH",
        1, 0,   # version major/minor
        16,     # axesArrayOffset
        2,      # reserved (countSizePairs)
        1,      # axisCount
        20,     # axisSize
        0,      # instanceCount
        8,      # instanceSize (4 + axisCount * 4)
    )
    axis = (
        b"wght"
        + fixed(minimum)
        + fixed(default)
        + fixed(maximum)
        + struct.pack(">HH", 0, 256)  # flags, axisNameID
    )
    return header + axis


def gsub_table(spec: FaceSpec) -> bytes:
    """A `GSUB` holding one `rlig` ligature under script `arab`.

    One script (`arab`, default language system only), one feature (`rlig`,
    which an Arabic shaper applies to every glyph), one lookup: a type 4
    ligature substitution of `spec.ligature`'s two glyphs, in logical order.
    """
    first, second, _ = spec.ligature
    first_glyph, second_glyph = spec.glyph_of(first), spec.glyph_of(second)
    ligature_glyph = spec.num_glyphs - 1

    # Script list: one record, a Script with a default LangSys naming feature 0.
    lang_sys = struct.pack(">HHHH", 0, 0xFFFF, 1, 0)
    script = struct.pack(">HH", 4, 0) + lang_sys
    script_list = struct.pack(">H4sH", 1, b"arab", 8) + script
    # Feature list: one record, `rlig`, naming lookup 0.
    feature = struct.pack(">HHH", 0, 1, 0)
    feature_list = struct.pack(">H4sH", 1, b"rlig", 8) + feature
    # Lookup list: one type 4 lookup with one LigatureSubstFormat1 subtable:
    # its coverage (the first glyph), one LigatureSet, one Ligature.
    ligature = struct.pack(">HHH", ligature_glyph, 2, second_glyph)
    ligature_set = struct.pack(">HH", 1, 4) + ligature
    coverage = struct.pack(">HHH", 1, 1, first_glyph)
    subst_header = 8  # substFormat, coverageOffset, ligatureSetCount, one offset
    subtable = (
        struct.pack(">HHHH", 1, subst_header, 1, subst_header + len(coverage))
        + coverage
        + ligature_set
    )
    lookup = struct.pack(">HHHH", 4, 0, 1, 8) + subtable
    lookup_list = struct.pack(">HH", 1, 4) + lookup

    header = 10
    return (
        struct.pack(
            ">HHHHH",
            1, 0,
            header,
            header + len(script_list),
            header + len(script_list) + len(feature_list),
        )
        + script_list
        + feature_list
        + lookup_list
    )


def gpos_table(spec: FaceSpec) -> bytes:
    """A `GPOS` holding the one `kern` pair of `spec.pair` under script `DFLT`.

    A type 2 lookup with one PairPosFormat1 subtable, whose value belongs to
    the second glyph of the pair (`valueFormat2`), its advance alone.
    """
    first, second, extra = spec.pair

    lang_sys = struct.pack(">HHHH", 0, 0xFFFF, 1, 0)
    script = struct.pack(">HH", 4, 0) + lang_sys
    script_list = struct.pack(">H4sH", 1, b"DFLT", 8) + script
    feature = struct.pack(">HHH", 0, 1, 0)
    feature_list = struct.pack(">H4sH", 1, b"kern", 8) + feature
    coverage = struct.pack(">HHH", 1, 1, spec.glyph_of(first))
    pair_set = struct.pack(">HHh", 1, spec.glyph_of(second), extra)
    # posFormat, coverageOffset, valueFormat1, valueFormat2 (X_ADVANCE),
    # pairSetCount, one offset
    pos_header = 12
    subtable = (
        struct.pack(">HHHHHH", 1, pos_header, 0, 0x0004, 1, pos_header + len(coverage))
        + coverage
        + pair_set
    )
    lookup = struct.pack(">HHHH", 2, 0, 1, 8) + subtable
    lookup_list = struct.pack(">HH", 1, 4) + lookup

    header = 10
    return (
        struct.pack(
            ">HHHHH",
            1, 0,
            header,
            header + len(script_list),
            header + len(script_list) + len(feature_list),
        )
        + script_list
        + feature_list
        + lookup_list
    )


def tables_for(spec: FaceSpec) -> dict[bytes, bytes]:
    tables = {
        b"OS/2": os2_table(spec),
        b"cmap": cmap_table(spec),
        b"glyf": glyf_table(),
        b"head": head_table(),
        b"hhea": hhea_table(spec),
        b"hmtx": hmtx_table(spec),
        b"loca": loca_table(spec),
        b"maxp": maxp_table(spec),
        b"name": name_table(spec),
        # `post` v3.0; `isFixedPitch` is the field fontdb reports as
        # `face.monospaced`.
        b"post": struct.pack(
            ">IIhhIIIII", 0x00030000, 0, 0, 0, int(spec.monospaced), 0, 0, 0, 0
        ),
    }
    if spec.variable_wght is not None:
        tables[b"fvar"] = fvar_table(spec)
    if spec.ligature is not None:
        tables[b"GSUB"] = gsub_table(spec)
    if spec.pair is not None:
        tables[b"GPOS"] = gpos_table(spec)
    return tables


def build(spec: FaceSpec) -> bytes:
    TABLES = tables_for(spec)
    tags = sorted(TABLES)
    num_tables = len(tags)
    search_range = 16 * (2 ** (num_tables.bit_length() - 1))
    entry_selector = num_tables.bit_length() - 1
    offset = 12 + 16 * num_tables

    records = b""
    body = b""
    for tag in tags:
        data = TABLES[tag]
        records += struct.pack(">4sIII", tag, checksum(data), offset + len(body), len(data))
        body += pad4(data)

    header = struct.pack(
        ">IHHHH", 0x00010000, num_tables, search_range, entry_selector,
        num_tables * 16 - search_range,
    )
    font = header + records + body

    # head.checkSumAdjustment = 0xB1B0AFBA - checksum(whole font)
    head_offset = None
    for i, tag in enumerate(tags):
        if tag == b"head":
            head_offset = struct.unpack(">I", font[12 + 16 * i + 8: 12 + 16 * i + 12])[0]
    adjustment = (0xB1B0AFBA - checksum(font)) & 0xFFFFFFFF
    font = font[: head_offset + 8] + struct.pack(">I", adjustment) + font[head_offset + 12:]
    return font


#: Every generated fixture, and the property each one exists to give a test.
FACES = [
    # A second ordinary family for load-order and fallback probes. Empty
    # outlines suffice: these tests shape Ao Bo and inspect glyph IDs/advances,
    # not rasterized ink. No host or third-party font supplies these bytes.
    FaceSpec(
        family="FLUI Probe Sans",
        postscript="FLUIProbeSans",
        subfamily="Regular",
        out="probe-sans-400.ttf",
        codepoints=(0x0041, 0x0042, 0x006F),
        space_advance=500,
    ),
    # The oversized space of issue #927, with "Emoji" in the PostScript name so
    # cosmic-text classifies it the way it classifies a real emoji font.
    FaceSpec(
        family="FLUI Decoy Emoji",
        postscript="FLUIDecoyEmoji",
        subfamily="Regular",
        out="decoy-wide-space.ttf",
        space_advance=1300,  # 1.3 em — deliberately wide, the symptom.
    ),
    # One family at two weights, monospaced, carrying letters: a face tests
    # register and measure in, and one the generic binding can actually
    # choose, which means `can_render_latin` coverage. (The weight-snap probes
    # it was made for left with cosmic-text shaping, ADR-0092 §10 step 5.)
    FaceSpec(
        family="FLUI Probe Mono",
        postscript="FLUIProbeMono-Thin",
        subfamily="Thin",
        out="probe-mono-100.ttf",
        letters=True,
        weight=100,
        monospaced=True,
    ),
    FaceSpec(
        family="FLUI Probe Mono",
        postscript="FLUIProbeMono-SemiBold",
        subfamily="SemiBold",
        out="probe-mono-600.ttf",
        letters=True,
        weight=600,
        monospaced=True,
    ),
    # A variable face whose `wght` axis spans 100..900 while `usWeightClass`
    # says 400 — the only fixture that reaches the variable-weight arm of
    # `family_accepts_weight`, which every static face leaves untouched.
    FaceSpec(
        family="FLUI Probe Variable",
        postscript="FLUIProbeVariable",
        subfamily="Regular",
        out="probe-variable-wght.ttf",
        letters=True,
        weight=400,
        variable_wght=(100, 400, 900),
    ),
    # Arabic letters of distinct advances and a lam-alef ligature (`rlig`):
    # the face a caret test shapes `الاسم` in, to pin that a ligature is one
    # glyph and one caret stop per scalar. Alef 300, seen 400, lam 500,
    # meem 450; lam + alef is one glyph of 650.
    FaceSpec(
        family="FLUI Probe Arabic",
        postscript="FLUIProbeArabic",
        subfamily="Regular",
        out="probe-arabic-ligature.ttf",
        codepoints=(0x0627, 0x0633, 0x0644, 0x0645),
        advances=(300, 400, 500, 450),
        space_advance=250,
        ligature=(0x0644, 0x0627, 650),
    ),
    # A letter that is wider after a space: an `A` takes 500, and 700 where a
    # space stands before it, so a word that starts with one is narrower at
    # the start of a line than inside it. The face a test of line widths added
    # up word by word lays out.
    FaceSpec(
        family="FLUI Probe Edge",
        postscript="FLUIProbeEdge",
        subfamily="Regular",
        out="probe-kern-past-space.ttf",
        codepoints=(0x0041, 0x0042, 0x006F),
        space_advance=500,
        pair=(0x0020, 0x0041, 200),
    ),
]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", type=Path, default=Path(__file__).resolve().parents[2] / "crates/flui-painting/assets/fonts")
    assets = parser.parse_args().output_dir
    assets.mkdir(parents=True, exist_ok=True)
    for spec in FACES:
        data = build(spec)
        out = assets / spec.out
        out.write_bytes(data)
        print(f"wrote {out} ({len(data)} bytes)")
