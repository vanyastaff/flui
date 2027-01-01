//! The drawn faces of a collection: written as texts need characters no face of the page has
//! (ADR-0644 §3).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use icu_properties::props::{
    DefaultIgnorableCodePoint, EmojiPresentation, GeneralCategory, JoiningType, Script,
};
use icu_properties::{CodePointMapData, CodePointSetData};
use parley::fontique::{
    Blob, Collection, FamilyId, FontInfoOverride, FontStyle, FontWeight, FontWidth,
};
use rustc_hash::FxHashSet;
use skrifa::MetadataProvider;

#[expect(
    clippy::disallowed_types,
    reason = "two contexts may meet new characters at once and write one list; taken only when a text holds some (ADR-0644 §3)"
)]
use flui_foundation::sync::CrossThreadMutex;

use super::registered_faces::RegisteredFaces;
use crate::drawn_face::{CharBlock, DrawnCluster, DrawnFace, Joining, MAX_CLUSTER, table};
use crate::glyphs::{HostGlyph, HostGlyphMetrics, HostGlyphStyle, HostGlyphs};
use crate::text_boundaries::graphemes;

/// Below it lie the letters of Latin, Greek and Cyrillic with their marks. A text of them alone is not
/// looked at: a page has a face for them or has no text.
const FIRST_ASKED: char = '\u{530}';

/// The most clusters a collection holds: a text of random characters ends here, and the rest of them are
/// drawn as a page without drawn faces draws them.
const MAX_IN_COLLECTION: usize = 20_000;

/// The most clusters a context remembers to have looked at.
const MAX_SEEN: usize = 8192;

/// A script whose characters are written whole as the first of them is met, since each is as wide as the
/// next.
struct WholeScript {
    script: Script,
    /// The one measured for all.
    sample: &'static str,
    ranges: &'static [(u32, u32)],
}

const WHOLE: [WholeScript; 2] = [
    // The unified ideographs, extension A, and those of compatibility.
    WholeScript {
        script: Script::Han,
        sample: "\u{4e00}",
        ranges: &[(0x3400, 0x4dbf), (0x4e00, 0x9fff), (0xf900, 0xfaff)],
    },
    // The syllables.
    WholeScript {
        script: Script::Hangul,
        sample: "\u{ac00}",
        ranges: &[(0xac00, 0xd7a3)],
    },
];

/// The drawn faces of a collection, and who draws them.
#[expect(
    clippy::disallowed_types,
    reason = "taken only when a text holds characters no face was written for"
)]
#[derive(Default)]
pub(super) struct DrawnFaces {
    host: OnceLock<Arc<dyn HostGlyphs>>,
    /// Whether a face of text, and a bold one, holds each of [`WHOLE`].
    whole: [[AtomicBool; 2]; WHOLE.len()],
    written: CrossThreadMutex<Written>,
}

/// The families written so far, one for each script and one for emoji.
///
/// The characters of a cluster have to be in one face, and a shaper takes the first face that has them
/// all: two faces of one script would part what either holds together.
#[derive(Default)]
struct Written {
    families: Vec<WrittenFamily>,
    /// How many clusters they hold.
    clusters: usize,
}

/// What the faces of one family have in common.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Group {
    Text(Script),
    Emoji,
}

struct WrittenFamily {
    group: Group,
    /// The face of each weight, and its file.
    weights: Vec<(DrawnFace, HostGlyphStyle, Blob<u8>)>,
    /// What the collection has it as.
    family: Option<FamilyId>,
    /// Which of its two names that has.
    is_second: bool,
}

/// What a context remembers of the clusters it met, so that a text it has seen the like of asks nobody.
#[derive(Default)]
pub(super) struct SeenClusters {
    /// Those looked for at the regular weight, and at the bold one.
    clusters: [FxHashSet<Box<str>>; 2],
    /// The characters a face of the page has, and no emoji.
    of_the_page: FxHashSet<char>,
    /// The collection's generation they were looked at in.
    generation: u64,
}

/// A cluster that no face of the page draws.
#[derive(Debug, PartialEq, Eq)]
struct Missing {
    text: Box<str>,
    group: Group,
    alef: Option<u8>,
}

impl DrawnFaces {
    /// Has `host` draw what no face of the page has. The first one stays.
    pub(super) fn set_host(&self, host: Arc<dyn HostGlyphs>) {
        if self.host.set(host).is_err() {
            tracing::warn!("the collection has a host that draws glyphs; another is not taken");
        }
    }

    /// Writes faces for what `text`, bold or not, holds and no face of `collection` draws.
    pub(super) fn cover(
        &self,
        text: &str,
        is_bold: bool,
        seen: &mut SeenClusters,
        generation: u64,
        collection: &mut Collection,
        registered: &RegisteredFaces,
    ) {
        let Some(host) = self.host.get() else {
            return;
        };
        if seen.generation != generation {
            *seen = SeenClusters {
                generation,
                ..SeenClusters::default()
            };
        }
        let of_the_page = &seen.of_the_page;
        if (text.chars()).all(|c| c < FIRST_ASKED || of_the_page.contains(&c)) {
            return;
        }
        if seen.clusters[usize::from(is_bold)].len() > MAX_SEEN {
            seen.clusters[usize::from(is_bold)].clear();
        }
        let missing = self.missing(text, is_bold, seen, collection);
        if missing.is_empty() {
            return;
        }
        let style = if is_bold {
            HostGlyphStyle::BoldText
        } else {
            HostGlyphStyle::Text
        };
        // The host is asked before the lock is taken: it is not FLUI's code. Where it panics these are not seen,
        // and the next text asks for them again.
        let looked_at = std::mem::take(&mut seen.clusters[usize::from(is_bold)]);
        let mut by_group: Vec<(Group, Vec<DrawnCluster>)> = Vec::new();
        for one in with_their_characters(missing) {
            let at = by_group.iter().position(|(held, _)| *held == one.group);
            let at = at.unwrap_or_else(|| {
                by_group.push((one.group, Vec::new()));
                by_group.len() - 1
            });
            let mut characters = one.text.chars();
            let is_whole = match (characters.next(), characters.next()) {
                (Some(only), None) => WHOLE.iter().any(|script| script.has(only)),
                _ => false,
            };
            if !is_whole {
                by_group[at].1.extend(measured(&**host, &one, style));
            }
        }
        for (group, clusters) in by_group {
            let whole = WHOLE
                .iter()
                .position(|one| group == Group::Text(one.script));
            let blocks = whole.map_or_else(Vec::new, |at| blocks_of(&WHOLE[at], &**host, style));
            let style = match group {
                Group::Emoji => HostGlyphStyle::Emoji,
                Group::Text(_) => style,
            };
            let mut written = self.written.lock();
            written.add(group, style, &blocks, clusters, collection, registered);
            if let Some(at) = whole {
                // Last: who reads it finds the face.
                self.whole[at][usize::from(is_bold)].store(true, Ordering::Release);
            }
        }
        seen.clusters[usize::from(is_bold)] = looked_at;
    }

    /// What of `text` has to be drawn by the host and was not seen before.
    fn missing(
        &self,
        text: &str,
        is_bold: bool,
        seen: &mut SeenClusters,
        collection: &mut Collection,
    ) -> Vec<Missing> {
        let mut missing = Vec::new();
        let SeenClusters {
            clusters: seen,
            of_the_page,
            ..
        } = seen;
        let seen = &mut seen[usize::from(is_bold)];
        let mut look_for = |cluster: &str, alef: Option<u8>| {
            if seen.contains(cluster) {
                return;
            }
            seen.insert(cluster.into());
            let Some(first) = cluster.chars().next() else {
                return;
            };
            let is_emoji = is_emoji(cluster);
            if is_private_or_blank(first) || a_face_draws(collection, cluster, is_emoji) {
                if first.len_utf8() == cluster.len() && !is_emoji {
                    of_the_page.insert(first);
                }
                return;
            }
            let group = if is_emoji {
                Group::Emoji
            } else {
                Group::Text(script_of(cluster))
            };
            missing.push(Missing {
                text: cluster.into(),
                group,
                alef,
            });
        };
        let mut before: Option<&str> = None;
        for cluster in drawn_as_one(text) {
            let last = before.replace(cluster);
            let (Some(first), true) = (
                cluster.chars().next(),
                cluster.chars().any(|c| c >= FIRST_ASKED),
            ) else {
                continue;
            };
            if cluster.len() == first.len_utf8()
                && let Some(at) = WHOLE.iter().position(|script| script.has(first))
                && self.whole[at][usize::from(is_bold)].load(Ordering::Acquire)
            {
                continue;
            }
            look_for(cluster, None);
            if let Some(lam) = last
                && is_lam_with_alef(lam, first)
            {
                look_for(&format!("{lam}{cluster}"), u8::try_from(lam.len()).ok());
            }
        }
        missing
    }
}

impl WholeScript {
    fn has(&self, character: char) -> bool {
        let code = u32::from(character);
        (self.ranges.iter()).any(|(from, to)| (*from..=*to).contains(&code))
    }
}

/// The characters of `script` in `style`, all as wide as its sample; none where the host cannot tell.
fn blocks_of(script: &WholeScript, host: &dyn HostGlyphs, style: HostGlyphStyle) -> Vec<CharBlock> {
    let Some(sample) = metrics_of(host, &HostGlyph::new(script.sample, style)) else {
        return Vec::new();
    };
    let blocks = script.ranges.iter().filter_map(|(from, to)| {
        Some(CharBlock {
            first: *from,
            count: u16::try_from(to - from + 1).ok()?,
            advance: sample.advance,
        })
    });
    blocks.collect()
}

impl Written {
    /// Adds `clusters` to the face of `group` in `style`, which starts with `blocks`, and registers its
    /// family anew.
    fn add(
        &mut self,
        group: Group,
        style: HostGlyphStyle,
        blocks: &[CharBlock],
        clusters: Vec<DrawnCluster>,
        collection: &mut Collection,
        registered: &RegisteredFaces,
    ) {
        let at = (self
            .families
            .iter()
            .position(|family| family.group == group))
        .unwrap_or_else(|| {
            self.families.push(WrittenFamily {
                group,
                weights: Vec::new(),
                family: None,
                is_second: false,
            });
            self.families.len() - 1
        });
        let family = &mut self.families[at];
        let weight = family
            .weights
            .iter()
            .position(|(_, held, _)| *held == style);
        let mut is_new = false;
        let weight = weight.unwrap_or_else(|| {
            is_new = true;
            let face = DrawnFace::new(style, blocks);
            family.weights.push((face, style, Blob::new(Arc::new([]))));
            family.weights.len() - 1
        });
        let (face, _, file) = &mut family.weights[weight];
        // Another context may have met some of them first.
        let fresh: Vec<DrawnCluster> = (clusters.into_iter())
            .filter(|cluster| !face.has(&cluster.text))
            .take(MAX_IN_COLLECTION.saturating_sub(self.clusters))
            .collect();
        if fresh.is_empty() && !is_new {
            return;
        }
        self.clusters += fresh.len();
        face.add(fresh);
        *file = Blob::new(Arc::new(face.file()));
        // No style names it: a font's own name holds no such character. fontique forgets no name it was told, so
        // a family has two, and takes them in turn.
        family.is_second = !family.is_second;
        let turn = u8::from(family.is_second);
        let name = format!("\u{0}drawn by the host {at} {turn}");
        // A family of another name, so that the earlier one answers until this one is in the lists.
        let mut registered_as = None;
        for (_, _, file) in &family.weights {
            let named = FontInfoOverride {
                family_name: Some(&name),
                ..FontInfoOverride::default()
            };
            let families = collection.register_fonts(file.clone(), Some(named));
            registered_as = families.first().map(|(id, _)| *id);
        }
        let earlier = std::mem::replace(&mut family.family, registered_as);
        self.put_in_order(collection, registered);
        if let Some(earlier) = earlier {
            for weight in [FontWeight::NORMAL, FontWeight::BOLD] {
                collection.unregister_font(earlier, FontWidth::NORMAL, FontStyle::Normal, weight);
            }
        }
    }

    /// Ends the lists every text comes to with the faces there are now.
    fn put_in_order(&self, collection: &mut Collection, registered: &RegisteredFaces) {
        let of = |is_wanted: fn(&Group) -> bool| {
            let wanted = self
                .families
                .iter()
                .filter(|family| is_wanted(&family.group));
            wanted.filter_map(|family| family.family).collect()
        };
        registered.set_drawn(
            collection,
            of(|group| *group != Group::Emoji),
            of(|group| *group == Group::Emoji),
        );
    }
}

/// The clusters of `text`, those that are drawn as one put together: a letter whose vowel is taken away
/// may take the next one's shape into its own, and Unicode does not say so of every script.
fn drawn_as_one(text: &str) -> impl Iterator<Item = &str> {
    let mut clusters = graphemes(text).peekable();
    std::iter::from_fn(move || {
        let mut range = clusters.next()?;
        while let Some(next) =
            clusters.next_if(|next| joins_the_next(&text[range.clone()], &text[next.clone()]))
        {
            range.end = next.end;
        }
        Some(&text[range])
    })
}

/// The signs that take the vowel of a letter away and join it to the next one. Those that are only seen, as the
/// asat of Burmese, join nothing.
const JOINING_VIRAMAS: &[char] = &[
    '\u{94d}',
    '\u{9cd}',
    '\u{a4d}',
    '\u{acd}',
    '\u{b4d}',
    TAMIL_VIRAMA,
    '\u{c4d}',
    '\u{ccd}',
    '\u{d4d}',
    SINHALA_VIRAMA,
    '\u{1039}',
    '\u{17d2}',
    '\u{1a60}',
    '\u{1b44}',
    '\u{1bab}',
    '\u{a806}',
    '\u{a8c4}',
    '\u{a9c0}',
    '\u{aaf6}',
    '\u{11046}',
    '\u{110b9}',
    '\u{11133}',
    '\u{111c0}',
    '\u{11235}',
    '\u{1134d}',
    '\u{11442}',
    '\u{114c2}',
    '\u{115bf}',
    '\u{1163f}',
    '\u{11839}',
    '\u{1193e}',
    '\u{119e0}',
    '\u{10a3f}',
    '\u{116b6}',
    '\u{11f42}',
    '\u{11a47}',
    '\u{11a99}',
    '\u{11c3f}',
    '\u{11d45}',
    '\u{11d97}',
];
const TAMIL_VIRAMA: char = '\u{bcd}';
const SINHALA_VIRAMA: char = '\u{dca}';

/// Whether the letter `last` ends with and what `next` starts with are drawn as one: two letters of a conjunct, or a
/// letter and a vowel sign after it, which Unicode keeps apart in Burmese and which alone is a broken syllable.
fn joins_the_next(last: &str, next: &str) -> bool {
    let categories = CodePointMapData::<GeneralCategory>::new();
    let scripts = CodePointMapData::<Script>::new();
    if let (Some(before), Some(sign)) = (last.chars().next_back(), next.chars().next())
        && categories.get(sign) == GeneralCategory::SpacingMark
    {
        return last.len() + next.len() <= MAX_CLUSTER && scripts.get(before) == scripts.get(sign);
    }
    let mut from_the_end = last.chars().rev().filter(|c| *c != '\u{200d}');
    let (Some(virama), Some(next_letter)) = (from_the_end.next(), next.chars().next()) else {
        return false;
    };
    if last.len() + next.len() > MAX_CLUSTER
        || last.ends_with('\u{200c}')
        || !JOINING_VIRAMAS.contains(&virama)
        // Sinhala joins two letters where the writer asks for it.
        || virama == SINHALA_VIRAMA && !last.ends_with('\u{200d}')
    {
        return false;
    }
    if virama == TAMIL_VIRAMA {
        // Tamil writes its vowelless letters with a dot, and has two conjuncts: ksha and shri.
        let letter = from_the_end.next();
        return matches!(
            (letter, next_letter),
            (Some('\u{b95}'), '\u{bb7}') | (Some('\u{bb6}' | '\u{bb8}'), '\u{bb0}')
        );
    }
    let is_letter = categories.get(next_letter) == GeneralCategory::OtherLetter;
    is_letter && scripts.get(virama) == scripts.get(next_letter)
}

/// The script `cluster` is written in: that of its first character that has one.
fn script_of(cluster: &str) -> Script {
    let scripts = CodePointMapData::<Script>::new();
    (cluster.chars().map(|c| scripts.get(c)))
        .find(|script| !matches!(*script, Script::Common | Script::Inherited))
        .unwrap_or(Script::Common)
}

/// `missing`, and before each cluster of several characters what it falls apart into where a line ends in it:
/// the clusters of Unicode and each character, which the face needs on its own
/// too. Of one longer than a face holds there are only these.
fn with_their_characters(missing: Vec<Missing>) -> Vec<Missing> {
    let mut all: Vec<Missing> = Vec::new();
    for one in missing {
        let has_several = one.text.chars().nth(1).is_some();
        if has_several {
            for part in one.text.chars().flat_map(parts_of) {
                all.push(Missing {
                    text: String::from(part).into(),
                    group: one.group,
                    alef: None,
                });
            }
            let parts = graphemes(&one.text).map(|part| &one.text[part]);
            for part in
                parts.filter(|part| part.len() < one.text.len() && part.len() <= MAX_CLUSTER)
            {
                all.push(Missing {
                    text: part.into(),
                    group: one.group,
                    alef: None,
                });
            }
        }
        if one.text.len() <= MAX_CLUSTER {
            all.push(one);
        }
    }
    let mut known = FxHashSet::default();
    all.retain(|one| known.insert((one.text.clone(), one.group == Group::Emoji)));
    all
}

/// `character`, and the two a shaper takes it apart into though Unicode keeps it whole: the vowel am of
/// Thai and of Lao, whose ring is set over the letter before it.
fn parts_of(character: char) -> impl Iterator<Item = char> {
    let parts = match character {
        '\u{e33}' => Some(['\u{e4d}', '\u{e32}']),
        '\u{eb3}' => Some(['\u{ecd}', '\u{eb2}']),
        _ => None,
    };
    std::iter::once(character).chain(parts.into_iter().flatten())
}

/// `one` in `style`, or that of emoji, as `host` measures it; `None` where it cannot.
fn measured(host: &dyn HostGlyphs, one: &Missing, style: HostGlyphStyle) -> Option<DrawnCluster> {
    let style = match one.group {
        Group::Emoji => HostGlyphStyle::Emoji,
        Group::Text(_) => style,
    };
    let joining = joining_of(one);
    let mut advances = [0.0; 4];
    let mut in_colour = false;
    for (advance, (before, after)) in advances.iter_mut().zip(joining.forms()) {
        let glyph = HostGlyph::new(&one.text, style).joined(*before, *after);
        let metrics = metrics_of(host, &glyph)?;
        *advance = metrics.advance;
        in_colour |= metrics.in_colour;
    }
    Some(DrawnCluster {
        text: one.text.clone(),
        joining,
        advances,
        in_colour,
        alef: one.alef,
    })
}

/// What `host` says of `glyph`. Nothing is drawn for a character that only tells others how to look, and
/// it takes no room.
fn metrics_of(host: &dyn HostGlyphs, glyph: &HostGlyph<'_>) -> Option<HostGlyphMetrics> {
    if glyph.cluster.chars().all(is_ignorable) {
        return Some(HostGlyphMetrics::new(0.0, false));
    }
    host.measure(glyph)
        .filter(|metrics| (0.0..=16.0).contains(&metrics.advance))
}

/// How a letter joins the ones beside it, where its forms are drawn apart.
fn joining_of(one: &Missing) -> Joining {
    // A lam with its alef ends as the alef does.
    if one.alef.is_some() {
        return Joining::Before;
    }
    let first = (one.text.chars().next()).filter(|_| one.group != Group::Emoji);
    // The shaper gives letters of these blocks their forms: Arabic, its supplement and extension A.
    let is_arabic =
        |c: &char| matches!(u32::from(*c), 0x600..=0x6ff | 0x750..=0x77f | 0x8a0..=0x8ff);
    match first
        .filter(is_arabic)
        .map(|c| CodePointMapData::<JoiningType>::new().get(c))
    {
        Some(JoiningType::DualJoining) => Joining::Both,
        Some(JoiningType::RightJoining) => Joining::Before,
        _ => Joining::None,
    }
}

/// Whether `lam`, the cluster of that letter, and the next one, which starts with `next`, are drawn as one.
fn is_lam_with_alef(lam: &str, next: char) -> bool {
    matches!(next, '\u{622}' | '\u{623}' | '\u{625}' | '\u{627}') && lam.starts_with('\u{644}')
}

fn is_ignorable(character: char) -> bool {
    CodePointSetData::new::<DefaultIgnorableCodePoint>().contains(character)
}

/// Whether Unicode shows `cluster` as an emoji: it says so, or one of its characters is one where nothing
/// is said.
fn is_emoji(cluster: &str) -> bool {
    !cluster.contains('\u{fe0e}')
        && (cluster.contains('\u{fe0f}')
            || cluster
                .chars()
                .any(|c| CodePointSetData::new::<EmojiPresentation>().contains(c)))
}

/// Whether a cluster that starts with `first` is not the host's to draw: an icon of a face the page is
/// missing, which the host has another picture for or none, or nothing that is seen.
fn is_private_or_blank(first: char) -> bool {
    use GeneralCategory as Category;

    first.is_whitespace()
        || is_ignorable(first)
        || matches!(
            CodePointMapData::<Category>::new().get(first),
            Category::PrivateUse
                | Category::Unassigned
                | Category::Control
                | Category::Format
                | Category::Surrogate
        )
}

/// Whether a face of `collection` that is a file of glyphs has every character of `cluster`; for an emoji,
/// one that draws in colour.
fn a_face_draws(collection: &mut Collection, cluster: &str, is_emoji: bool) -> bool {
    #[expect(
        clippy::needless_collect,
        reason = "the ids borrow the collection, and a family is asked of it mutably"
    )]
    let families: Vec<FamilyId> = collection.family_ids().collect();
    families.into_iter().any(|id| {
        let Some(family) = collection.family(id) else {
            return false;
        };
        let Some(face) = family.default_font() else {
            return false;
        };
        let Some(bytes) = face.load(None) else {
            return false;
        };
        let Ok(font) = skrifa::FontRef::from_index(bytes.as_ref(), face.index()) else {
            return false;
        };
        // A drawn face has the characters of a cluster each on its own, whether or not the cluster.
        if font.table_data(skrifa::Tag::new(&table::TAG)).is_some() {
            return false;
        }
        let charmap = font.charmap();
        let has = |c: char| {
            charmap
                .map(c)
                .is_some_and(|glyph| glyph != skrifa::GlyphId::NOTDEF)
        };
        (cluster.chars().filter(|c| !is_ignorable(*c))).all(has)
            && (!is_emoji || super::fallback_chain::has_colour_tables(face))
    })
}

#[cfg(test)]
mod tests {
    use parley::fontique::CollectionOptions;

    use super::*;

    struct AllAsWide;

    impl HostGlyphs for AllAsWide {
        fn measure(&self, _: &HostGlyph<'_>) -> Option<HostGlyphMetrics> {
            Some(HostGlyphMetrics::new(1.0, false))
        }

        fn draw(
            &self,
            _: &HostGlyph<'_>,
            _: f32,
            _: f32,
            _: i8,
        ) -> Option<crate::glyphs::GlyphImage> {
            None
        }
    }

    #[test]
    fn a_face_that_grows_leaves_no_families_behind() {
        let faces = DrawnFaces::default();
        faces.set_host(Arc::new(AllAsWide));
        let mut collection = Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        });
        let registered = RegisteredFaces::default();
        let mut seen = SeenClusters::default();
        for letter in 'あ'..='ん' {
            let text = letter.to_string();
            faces.cover(&text, false, &mut seen, 0, &mut collection, &registered);
        }
        let families: Vec<FamilyId> = collection.family_ids().collect();
        assert_eq!(families.len(), 2);
        let mut of_each = |id| {
            collection
                .family(id)
                .map_or(0, |family| family.fonts().len())
        };
        assert_eq!(families.into_iter().map(&mut of_each).sum::<usize>(), 1);
    }
}
