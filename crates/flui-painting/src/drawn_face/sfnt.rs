//! Writes the file of a drawn face: the tables a shaper reads, and `FLdr`.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use harfrust::{Buffer, BufferFlags, Direction, ShapeOptions, ShaperFont};
use rustc_hash::FxHashMap;

use super::table::{self, Block, GlyphText};
use crate::glyphs::HostGlyphStyle;

/// The units of an em of a drawn face: an advance is right to 1/4096 em, under a hundredth of a pixel
/// at the sizes text is read in.
pub(crate) const UNITS_PER_EM: u16 = 4096;

/// The line of a face, in parts of an em above the baseline and below it. A text takes its line from the
/// first family of its style, so this one stands only where the page has no face at all.
const ASCENT: f32 = 0.93;
const DESCENT: f32 = 0.25;

/// How far a glyph may ink outside its room, in ems: a mark over a letter, a swash.
const PAST_ITS_ROOM: f32 = 0.5;

/// Characters that follow one another and are equally wide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CharBlock {
    pub(crate) first: u32,
    pub(crate) count: u16,
    pub(crate) advance: f32,
}

/// Which of its neighbours in a word a letter is joined to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Joining {
    /// It stands alone.
    None,
    /// The one before it, as an alef.
    Before,
    /// Both of them, as a beh.
    Both,
}

impl Joining {
    /// The forms of a letter that joins so, each as what it joins (before, after): alone, then last in its
    /// word, in the middle of it and first.
    pub(crate) const fn forms(self) -> &'static [(bool, bool)] {
        match self {
            Self::None => &[(false, false)],
            Self::Before => &[(false, false), (true, false)],
            Self::Both => &[(false, false), (true, false), (true, true), (false, true)],
        }
    }
}

const LAST: u16 = 1;
const MIDDLE: u16 = 2;
const FIRST: u16 = 3;

/// What one glyph is drawn for: a grapheme cluster, or several that are drawn as one.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DrawnCluster {
    pub(crate) text: Box<str>,
    pub(crate) joining: Joining,
    /// The advance of each of [`Joining::forms`], in ems.
    pub(crate) advances: [f32; 4],
    pub(crate) in_colour: bool,
    /// Where the alef starts in a lam and an alef, which share the glyph of their place in a word.
    pub(crate) alef: Option<u8>,
}

/// A face that grows. The glyph of a character or a cluster has the same number in every file written of
/// it, so what was laid out or drawn from an earlier one is right by a later one.
#[derive(Debug)]
pub(crate) struct DrawnFace {
    style: HostGlyphStyle,
    /// One number for all the files of this face.
    lineage: u64,
    blocks: Vec<Block>,
    clusters: Vec<(DrawnCluster, Forms)>,
    by_text: FxHashMap<Box<str>, Forms>,
    substitutions: Substitutions,
    advances: Vec<u16>,
}

/// The glyphs of one cluster.
#[derive(Clone, Copy, Debug)]
struct Forms {
    first: u16,
    count: u16,
}

impl DrawnFace {
    /// The face of `style` that has each character of `blocks`.
    pub(crate) fn new(style: HostGlyphStyle, blocks: &[CharBlock]) -> Self {
        static LINEAGES: AtomicU64 = AtomicU64::new(1);

        let mut face = Self {
            style,
            lineage: LINEAGES.fetch_add(1, Ordering::Relaxed),
            blocks: Vec::new(),
            clusters: Vec::new(),
            by_text: FxHashMap::default(),
            substitutions: Substitutions::default(),
            // `.notdef` is an empty square.
            advances: vec![UNITS_PER_EM],
        };
        for block in blocks {
            let advance = std::iter::repeat_n(units(block.advance), usize::from(block.count));
            if let Some(first_glyph) = face.take(advance) {
                face.blocks.push(Block {
                    first_glyph,
                    count: block.count,
                    first_char: block.first,
                });
            }
        }
        face
    }

    /// Whether `cluster` has a glyph of its own.
    pub(crate) fn has(&self, cluster: &str) -> bool {
        let mut characters = cluster.chars().map(u32::from);
        let in_a_block = match (characters.next(), characters.next()) {
            (Some(only), None) => self.is_in_a_block(only),
            _ => false,
        };
        in_a_block || self.by_text.contains_key(cluster)
    }

    fn is_in_a_block(&self, character: u32) -> bool {
        (self.blocks.iter()).any(|block| {
            (character.checked_sub(block.first_char))
                .is_some_and(|nth| nth < u32::from(block.count))
        })
    }

    /// Numbers glyphs of `advances`; `None` where the face has no numbers left.
    fn take(&mut self, advances: impl ExactSizeIterator<Item = u16>) -> Option<u16> {
        let first = self.advances.len();
        u16::try_from(first + advances.len()).ok()?;
        self.advances.extend(advances);
        u16::try_from(first).ok()
    }

    /// Adds `clusters`. Each character of one that has several is there on its own, or comes with it. One
    /// the face has is left as it is, and so is one there is no number for.
    pub(crate) fn add(&mut self, clusters: Vec<DrawnCluster>) {
        let met = self.clusters.len();
        for cluster in clusters {
            if self.has(&cluster.text) {
                continue;
            }
            let forms = cluster.joining.forms().len();
            let advances = cluster.advances.map(units);
            let Some(first) = self.take(advances.into_iter().take(forms)) else {
                break;
            };
            #[expect(clippy::cast_possible_truncation, reason = "at most four")]
            let count = forms as u16;
            let forms = Forms { first, count };
            self.by_text.insert(cluster.text.clone(), forms);
            self.clusters.push((cluster, forms));
        }
        self.substitute(met);
    }

    /// Puts the glyphs of the clusters from `met` on, or of all where a character came, in place of what the shaper makes of them without.
    ///
    /// A shaper takes some characters apart, puts others together and sorts marks before it looks for a
    /// ligature. So what a cluster is a ligature of is what the shaper itself makes of it in this face
    /// without any. A character that came may be what it puts two others together to.
    fn substitute(&mut self, met: usize) {
        let has_a_character = (self.clusters[met..].iter()).any(|(one, _)| !has_several(&one.text));
        let met = if has_a_character { 0 } else { met };
        if met == 0 {
            self.substitutions = Substitutions::default();
        }
        let plain = (self.clusters[met..]
            .iter()
            .any(|(cluster, _)| has_several(&cluster.text)))
        .then(|| {
            Arc::new(self.write(&Substitutions::default())) as Arc<dyn AsRef<[u8]> + Send + Sync>
        });
        let plain = plain.and_then(|bytes| harfrust::Font::new(bytes, 0));
        let plain = plain.as_ref().map(ShaperFont::new);
        let mut buffer = Buffer::new();
        let found = &mut self.substitutions;
        for (cluster, forms) in &self.clusters[met..] {
            if let Some(alef) = cluster.alef {
                let parts = cluster.text.split_at_checked(usize::from(alef));
                let forms_of = |part| self.by_text.get(part).copied();
                let Some((Some(lam), Some(alef))) =
                    parts.map(|(lam, alef)| (forms_of(lam), forms_of(alef)))
                else {
                    continue;
                };
                if lam.count > FIRST && alef.count > LAST {
                    let then = alef.first + LAST;
                    add(&mut found.pairs, &[lam.first + FIRST, then], forms.first);
                    let middle = forms.first + LAST;
                    add(&mut found.pairs, &[lam.first + MIDDLE, then], middle);
                }
                continue;
            }
            if has_several(&cluster.text)
                && let Some(plain) = &plain
            {
                let parts = shaped_alone(plain, &mut buffer, &cluster.text);
                if parts.len() > 1 && !parts.contains(&0) {
                    add(&mut found.clusters, &parts, forms.first);
                }
            }
            let put = [
                (LAST, &mut found.last),
                (MIDDLE, &mut found.middle),
                (FIRST, &mut found.first),
            ];
            for (form, forms_of) in put {
                if form < forms.count {
                    forms_of.insert(forms.first, forms.first + form);
                }
            }
        }
    }

    /// The font file of the face as it is now.
    pub(crate) fn file(&self) -> Vec<u8> {
        self.write(&self.substitutions)
    }

    /// The first glyph that has a string.
    fn first_string(&self) -> u16 {
        let blocks = self.blocks.last();
        blocks.map_or(1, |block| block.first_glyph + block.count)
    }

    fn write(&self, substitutions: &Substitutions) -> Vec<u8> {
        let strings = self.clusters.iter().flat_map(|(cluster, _)| {
            (cluster.joining.forms().iter()).map(|(before, after)| GlyphText {
                cluster: &cluster.text,
                joins_before: *before,
                joins_after: *after,
                in_colour: cluster.in_colour,
            })
        });
        let strings: Vec<GlyphText<'_>> = strings.collect();
        let widest = self.advances.iter().copied().max().unwrap_or(0);
        let (written, hmtx) = hmtx(&self.advances);
        let drawn = table::Head {
            style: self.style,
            lineage: self.lineage,
            first_string: self.first_string(),
        };
        // In the order of their tags, as a reader may look for one by halves.
        sfnt(&[
            (table::TAG, table::write(drawn, &self.blocks, &strings)),
            (*b"GSUB", gsub(substitutions)),
            (*b"OS/2", os2(self.style)),
            (*b"cmap", self.cmap()),
            (*b"head", head(widest)),
            (*b"hhea", hhea(written)),
            (*b"hmtx", hmtx),
            (*b"maxp", maxp(short(self.advances.len()))),
            (*b"name", name()),
        ])
    }

    fn cmap(&self) -> Vec<u8> {
        let mut groups: Vec<[u32; 3]> = (self.blocks.iter())
            .map(|block| {
                let last = block.first_char + u32::from(block.count.saturating_sub(1));
                [block.first_char, last, u32::from(block.first_glyph)]
            })
            .collect();
        for (cluster, forms) in &self.clusters {
            let mut characters = cluster.text.chars().map(u32::from);
            if let (Some(only), None) = (characters.next(), characters.next()) {
                groups.push([only, only, u32::from(forms.first)]);
            }
        }
        groups.sort_unstable();
        let mut out = Bytes::default();
        // One encoding record: Unicode, every plane.
        out.u16s([0, 1, 3, 10]).u32s([12]);
        out.u16s([12, 0]);
        out.u32s([long(16 + groups.len() * 12), 0, long(groups.len())]);
        out.u32s(groups.into_iter().flatten());
        out.0
    }
}

/// Glyphs put in place of others: those of a ligature by what it is made of, and a form by its letter.
#[derive(Debug, Default)]
struct Substitutions {
    clusters: Ligatures,
    last: BTreeMap<u16, u16>,
    middle: BTreeMap<u16, u16>,
    first: BTreeMap<u16, u16>,
    pairs: Ligatures,
}

/// Ligatures by their first glyph: the glyphs that follow it, and the one in their place. The longest comes
/// first: the one that fits is the one meant.
type Ligatures = BTreeMap<u16, Vec<(Vec<u16>, u16)>>;

fn add(ligatures: &mut Ligatures, parts: &[u16], glyph: u16) {
    if let [first, rest @ ..] = parts {
        let of_one = ligatures.entry(*first).or_default();
        let at = of_one.partition_point(|(held, _)| held.len() >= rest.len());
        of_one.insert(at, (rest.to_vec(), glyph));
    }
}

/// The glyphs `font` sets `text` in, in the order of its characters.
fn shaped_alone(font: &ShaperFont<'_, '_>, buffer: &mut Buffer, text: &str) -> Vec<u16> {
    buffer.clear();
    buffer.push_str(text);
    buffer.guess_segment_properties();
    buffer.set_flags(BufferFlags::PRESERVE_DEFAULT_IGNORABLES);
    let backward = buffer.direction() == Direction::RightToLeft;
    if harfrust::shape(font, buffer, ShapeOptions::new()).is_err() {
        return Vec::new();
    }
    let glyphs = buffer.glyph_infos().iter();
    let glyphs = glyphs.map(|glyph| u16::try_from(glyph.glyph_id).unwrap_or(0));
    if backward {
        glyphs.rev().collect()
    } else {
        glyphs.collect()
    }
}

/// An advance of `ems`, in the units of the face.
fn units(ems: f32) -> u16 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to the range of u16; NaN is zero"
    )]
    let units = (ems * f32::from(UNITS_PER_EM))
        .round()
        .clamp(0.0, f32::from(u16::MAX)) as u16;
    units
}

/// Bytes written number by number, big-endian.
#[derive(Default)]
struct Bytes(Vec<u8>);

impl Bytes {
    fn u16s(&mut self, numbers: impl IntoIterator<Item = u16>) -> &mut Self {
        for number in numbers {
            self.0.extend(number.to_be_bytes());
        }
        self
    }

    fn u32s(&mut self, numbers: impl IntoIterator<Item = u32>) -> &mut Self {
        for number in numbers {
            self.0.extend(number.to_be_bytes());
        }
        self
    }

    /// `parts` after their offsets, which count from `base` bytes before the first offset.
    fn parts(&mut self, base: usize, parts: &[Vec<u8>]) -> &mut Self {
        let mut at = base + parts.len() * 2;
        for part in parts {
            self.u16s([short(at)]);
            at += part.len();
        }
        self.0.extend(parts.iter().flatten());
        self
    }
}

/// A count or an offset of a table. One past the end of `u16` points at nothing the file has: the caller
/// writes no face so large.
fn short(number: usize) -> u16 {
    debug_assert!(u16::try_from(number).is_ok(), "a table of a drawn face");
    u16::try_from(number).unwrap_or(u16::MAX)
}

fn long(number: usize) -> u32 {
    u32::try_from(number).unwrap_or(u32::MAX)
}

fn sfnt(tables: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let count = tables.len();
    let power = count.ilog2();
    let range = 16_usize << power;
    let mut out = Bytes::default();
    out.u32s([0x0001_0000]);
    let power = short(power as usize);
    out.u16s([short(count), short(range), power, short(count * 16 - range)]);
    let mut at = 12 + count * 16;
    for (tag, bytes) in tables {
        out.0.extend(tag);
        // No reader of FLUI's checks a sum.
        out.u32s([0, long(at), long(bytes.len())]);
        at += bytes.len().next_multiple_of(4);
    }
    for (_, bytes) in tables {
        out.0.extend(bytes);
        let end = out.0.len().next_multiple_of(4);
        out.0.resize(end, 0);
    }
    out.0
}

/// The table of `advances`, and how many of them it writes: one the last glyphs share is written once, and
/// a face of a whole script has one.
fn hmtx(advances: &[u16]) -> (usize, Vec<u8>) {
    let last = advances.last();
    let shared = advances.iter().rev().take_while(|one| Some(*one) == last);
    let rest = shared.count().saturating_sub(1);
    let written = advances.len() - rest;
    let mut out = Bytes::default();
    out.u16s(advances[..written].iter().flat_map(|advance| [*advance, 0]));
    // The side bearings of the rest.
    out.u16s(std::iter::repeat_n(0, rest));
    (written, out.0)
}

fn head(widest: u16) -> Vec<u8> {
    let mut out = Bytes::default();
    out.u32s([0x0001_0000, 0x0001_0000, 0, 0x5F0F_3CF5]);
    out.u16s([0, UNITS_PER_EM]);
    // Two dates, the box of all glyphs, style, smallest size, direction, the two formats.
    out.u32s([0; 4]);
    // A glyph may reach past its room by as much on every side.
    let (past, wide) = (
        units(PAST_ITS_ROOM),
        widest.saturating_add(units(PAST_ITS_ROOM)),
    );
    let high = units(1.0 + PAST_ITS_ROOM);
    out.u16s([
        past.wrapping_neg(),
        past.wrapping_neg(),
        wide.min(0x7fff),
        high,
        0,
        8,
        2,
        0,
        0,
    ]);
    out.0
}

fn hhea(advances: usize) -> Vec<u8> {
    let mut out = Bytes::default();
    out.u32s([0x0001_0000]);
    out.u16s([units(ASCENT), units(DESCENT).wrapping_neg(), 0]);
    out.u16s([
        UNITS_PER_EM,
        0,
        0,
        0,
        1,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        short(advances),
    ]);
    out.0
}

fn maxp(glyphs: u16) -> Vec<u8> {
    let mut out = Bytes::default();
    out.u32s([0x0000_5000]).u16s([glyphs]);
    out.0
}

fn os2(style: HostGlyphStyle) -> Vec<u8> {
    let weight = match style {
        HostGlyphStyle::BoldText => 700,
        HostGlyphStyle::Text | HostGlyphStyle::Emoji => 400,
    };
    let mut out = Bytes::default();
    out.u16s([4, UNITS_PER_EM, weight, 5, 0]);
    // Places of subscripts, superscripts and the line that strikes out; the family class; ten numbers of
    // its look.
    out.u16s([0; 11]);
    out.u16s([0; 5]);
    // Unicode ranges, the vendor.
    out.u32s([0; 5]);
    // Not slanted; the first and last characters.
    out.u16s([0x40, 0x20, 0xFFFF]);
    let (ascent, descent) = (units(ASCENT), units(DESCENT));
    out.u16s([ascent, descent.wrapping_neg(), 0, ascent, descent]);
    out.u32s([0; 2]);
    out.u16s([units(0.5), units(0.7), 0, 0x20, 0]);
    out.0
}

fn name() -> Vec<u8> {
    let text: Vec<u16> = "Drawn by the host".encode_utf16().collect();
    let mut out = Bytes::default();
    // One record: Windows, Unicode, American English, the family.
    out.u16s([0, 1, 18, 3, 1, 0x0409, 1, short(text.len() * 2), 0]);
    out.u16s(text);
    out.0
}

/// The most bytes of a subtable whose offsets are 16 bits wide.
const MAX_SUBTABLE: usize = 0xFFFF;

/// The kinds of lookup, as `GSUB` numbers them.
const SINGLE: u16 = 1;
const LIGATURE: u16 = 4;
const EXTENSION: u16 = 7;

fn gsub(substitutions: &Substitutions) -> Vec<u8> {
    let Substitutions {
        clusters,
        last,
        middle,
        first,
        pairs,
    } = substitutions;
    // In the order of their tags, each with the lookup of its place.
    const FEATURES: [([u8; 4], u16); 5] = [
        (*b"ccmp", 0),
        (*b"fina", 1),
        (*b"init", 3),
        (*b"medi", 2),
        (*b"rlig", 4),
    ];
    let lookups = [
        (LIGATURE, ligatures(clusters)),
        (SINGLE, singles(last)),
        (SINGLE, singles(middle)),
        (SINGLE, singles(first)),
        (LIGATURE, ligatures(pairs)),
    ];

    let mut out = Bytes::default();
    out.u32s([0x0001_0000]);
    let mut scripts = Bytes::default();
    // `DFLT` alone: with a tag of its own, a script of India would be shaped by rules of glyphs this face
    // has none of.
    scripts.u16s([1]).0.extend(b"DFLT");
    scripts.u16s([8, 4, 0, 0, 0xFFFF, 5, 0, 1, 2, 3, 4]);

    let mut features = Bytes::default();
    features.u16s([5]);
    for (at, (tag, _)) in FEATURES.iter().enumerate() {
        features.0.extend(tag);
        features.u16s([short(2 + 5 * 6 + at * 6)]);
    }
    for (_, lookup) in FEATURES {
        features.u16s([0, 1, lookup]);
    }
    let list = 10 + scripts.0.len() + features.0.len();
    out.u16s([10, short(10 + scripts.0.len()), short(list)]);
    out.0.extend(scripts.0);
    out.0.extend(features.0);

    // Each subtable is reached through an extension, whose offset is 32 bits wide: all of them lie past
    // the list of lookups.
    const HEAD: usize = 6;
    const REACH: usize = 8;
    let size = |subtables: &[Vec<u8>]| HEAD + subtables.len() * (2 + REACH);
    let mut at = 2 + 2 * lookups.len();
    out.u16s([short(lookups.len())]);
    for (_, subtables) in &lookups {
        out.u16s([short(at)]);
        at += size(subtables);
    }
    let mut data = list + at;
    for (kind, subtables) in &lookups {
        out.u16s([EXTENSION, 0, short(subtables.len())]);
        let first = HEAD + subtables.len() * 2;
        out.u16s((0..subtables.len()).map(|nth| short(first + nth * REACH)));
        for subtable in subtables {
            let offset = data - out.0.len();
            out.u16s([1, *kind]).u32s([long(offset)]);
            data += subtable.len();
        }
    }
    for (_, subtables) in &lookups {
        out.0.extend(subtables.iter().flatten());
    }
    out.0
}

fn coverage(glyphs: impl ExactSizeIterator<Item = u16>) -> Vec<u8> {
    let mut out = Bytes::default();
    out.u16s([1, short(glyphs.len())]).u16s(glyphs);
    out.0
}

/// The subtables that put one glyph in place of another. A letter has four, so a face has numbers for no
/// more than one subtable holds.
fn singles(glyphs: &BTreeMap<u16, u16>) -> Vec<Vec<u8>> {
    let mut out = Bytes::default();
    out.u16s([2, short(6 + glyphs.len() * 2), short(glyphs.len())]);
    out.u16s(glyphs.values().copied());
    out.0.extend(coverage(glyphs.keys().copied()));
    vec![out.0]
}

/// A first glyph and its ligatures: the glyphs after it, and the one in place of all.
type OfAFirst<'a> = (u16, &'a [(Vec<u16>, u16)]);

/// The subtables of `ligatures`, each no larger than its offsets reach. Those of one first glyph may be
/// in several, in their order: a shaper takes the first that fits.
fn ligatures(ligatures: &Ligatures) -> Vec<Vec<u8>> {
    /// What one first glyph takes beside its ligatures: in the offsets, in the coverage and in its set.
    const OF_A_FIRST: usize = 6;
    let taken = |rest: &[u16]| 2 + 4 + rest.len() * 2;
    let mut subtables = Vec::new();
    let mut sets: Vec<OfAFirst<'_>> = Vec::new();
    let mut size = 10;
    for (first, of_one) in ligatures {
        let mut from = 0;
        size += OF_A_FIRST;
        for (at, (rest, _)) in of_one.iter().enumerate() {
            if size + taken(rest) > MAX_SUBTABLE {
                if from < at {
                    sets.push((*first, &of_one[from..at]));
                }
                subtables.push(ligature_subtable(&sets));
                sets.clear();
                (from, size) = (at, 10 + OF_A_FIRST);
            }
            size += taken(rest);
        }
        sets.push((*first, &of_one[from..]));
    }
    subtables.push(ligature_subtable(&sets));
    subtables
}

fn ligature_subtable(ligatures: &[OfAFirst<'_>]) -> Vec<u8> {
    let covered = coverage(ligatures.iter().map(|(first, _)| *first));
    let sets = ligatures.iter().map(|(_, of_one)| {
        let each = of_one.iter().map(|(rest, glyph)| {
            let mut out = Bytes::default();
            out.u16s([*glyph, short(rest.len() + 1)]);
            out.u16s(rest.iter().copied());
            out.0
        });
        let each: Vec<Vec<u8>> = each.collect();
        let mut out = Bytes::default();
        out.u16s([short(each.len())]).parts(2, &each);
        out.0
    });
    let sets: Vec<Vec<u8>> = sets.collect();
    let mut out = Bytes::default();
    let head = 6 + sets.len() * 2;
    out.u16s([1, short(head), short(sets.len())]);
    // The coverage lies between the offsets and the sets.
    let mut at = head + covered.len();
    for set in &sets {
        out.u16s([short(at)]);
        at += set.len();
    }
    out.0.extend(covered);
    out.0.extend(sets.iter().flatten());
    out.0
}

fn has_several(cluster: &str) -> bool {
    cluster.chars().nth(1).is_some()
}
