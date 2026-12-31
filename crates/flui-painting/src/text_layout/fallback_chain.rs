//! The fallback order a host-fed collection walks past a style's family
//! (ADR-0416 §7).
//!
//! Parley tries the collection's fallback families for the item's script,
//! then the Han fallback (fontique's `Query::set_fallbacks`), and adds the
//! emoji generic after the style's families for an emoji cluster. A
//! [`FallbackChain`] holds FLUI's lists for the host (`fallback_tables`) and
//! [`install_into`] writes them into a fontique collection: per script, the
//! script's list, then the common list, then the family the collection's
//! sans-serif generic names; the emoji generic is the platform's colour
//! emoji faces, then the common list. The families an application registered
//! ([`RegisteredFaces`]) end the Han fallback, and its colour ones stand
//! before the common list in the emoji generic. There is no walk over every
//! other face, so a character none of these covers shapes as `.notdef`
//! (flui-painting `ARCHITECTURE.md`, mapping decision 17).

use std::sync::atomic::{AtomicU8, Ordering};

use parley::fontique::{Collection, FallbackKey, FamilyId, Language, Script};

pub(crate) use super::fallback_tables::Han;
use super::fallback_tables::{self, Platform};
use super::registered_faces::RegisteredFaces;
use super::system_fallback::{FaceRef, SystemFallback};
use crate::typography::TextLanguage;

/// The fallback lists a host feed installs: a common list, the colour emoji
/// faces, and a list per script, chosen for one locale.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FallbackChain {
    common: Vec<&'static str>,
    emoji: Vec<&'static str>,
    scripts: Vec<(Script, &'static [&'static str])>,
    /// The faces of each language that has Han faces of its own.
    han: Vec<(Han, &'static [&'static str])>,
    /// The one of them the lists are for, where their locale names one.
    own_han: Option<Han>,
}

impl FallbackChain {
    /// This platform's lists, with the Han list picked for `locale`.
    pub(crate) fn platform(locale: &str) -> Self {
        Self::of(fallback_tables::HOST, locale)
    }

    /// `platform`'s lists, with the Han list picked for `locale`: an entry
    /// for every script fontique names that has a list of its own.
    fn of(platform: Platform, locale: &str) -> Self {
        Self {
            common: fallback_tables::common(platform).to_vec(),
            emoji: fallback_tables::emoji(platform).to_vec(),
            scripts: fontique_scripts()
                .filter_map(|script| {
                    let list = fallback_tables::script(platform, script.as_str(), locale);
                    (!list.is_empty()).then_some((script, list))
                })
                .collect(),
            han: Han::ALL
                .into_iter()
                .map(|han| (han, fallback_tables::han(platform, han)))
                .collect(),
            own_han: Han::named(locale),
        }
    }

    /// A chain over the given lists and no emoji faces, for a test.
    #[cfg(test)]
    pub(crate) fn from_lists(
        common: &[&'static str],
        scripts: &[(Script, &'static [&'static str])],
    ) -> Self {
        Self {
            common: common.to_vec(),
            emoji: Vec::new(),
            scripts: scripts.to_vec(),
            han: Vec::new(),
            own_han: None,
        }
    }

    /// This chain with `emoji` as its colour emoji faces, for a test.
    #[cfg(test)]
    pub(crate) fn with_emoji(mut self, emoji: &[&'static str]) -> Self {
        self.emoji = emoji.to_vec();
        self
    }

    /// This chain with `han` as the Han faces of some languages, for a host whose own is `own`.
    #[cfg(test)]
    fn with_han(mut self, own: Option<Han>, han: &[(Han, &'static [&'static str])]) -> Self {
        self.own_han = own;
        self.han = han.to_vec();
        self
    }

    /// The one language with Han faces of its own the locale of the lists names.
    pub(crate) fn own_han(&self) -> Option<Han> {
        self.own_han
    }

    /// The Han faces of the language `tag`, where they are not the ones the lists start with.
    fn faces_of(&self, tag: &str) -> Option<(Han, &'static [&'static str])> {
        let named = Han::named(tag).filter(|han| self.own_han != Some(*han))?;
        self.han.iter().copied().find(|(han, _)| *han == named)
    }

    /// The families tried after a script's own list, in order.
    pub(crate) fn common(&self) -> &[&'static str] {
        &self.common
    }

    /// The colour emoji faces an emoji cluster tries before the common list.
    pub(crate) fn emoji(&self) -> &[&'static str] {
        &self.emoji
    }

    /// The families tried first for `script`, in order.
    pub(crate) fn script(&self, script: Script) -> &[&'static str] {
        self.scripts
            .iter()
            .find(|(held, _)| *held == script)
            .map_or(&[], |(_, list)| list)
    }
}

/// The script of Han characters.
pub(super) const HANI: Script = Script::from_bytes(*b"Hani");

/// Every script fontique names, and the Common, Inherited and Unknown
/// scripts: the keys a collection's fallbacks are set under.
pub(crate) fn fontique_scripts() -> impl Iterator<Item = Script> {
    use parley::fontique::ScriptExt as _;

    Script::all_samples()
        .iter()
        .map(|(script, _)| *script)
        .chain([Script::COMMON, Script::INHERITED, Script::UNKNOWN])
}

/// The host's own fallback answer (ADR-0271), resolved to families the
/// collection holds: what [`install_into`] puts ahead of the chain.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct HostOrder {
    /// Per script, the host's families for it, best first.
    pub(crate) scripts: Vec<(Script, Vec<FamilyId>)>,
    /// The host's colour emoji families, best first.
    pub(crate) emoji: Vec<FamilyId>,
    /// The host's common families, best first.
    pub(crate) common: Vec<FamilyId>,
}

impl HostOrder {
    /// The host's faces for the script `han` is written with beside Han characters. The host was
    /// asked in its own locale, so this is all it says of another language.
    fn beside_han(&self, han: Han) -> &[FamilyId] {
        match han {
            Han::Jp => self.script(HIRAGANA),
            Han::Kr => self.script(HANGUL),
            Han::Hk | Han::Tw | Han::Sc => &[],
        }
    }

    /// The host's families for `script`, empty when it named none.
    fn script(&self, script: Script) -> &[FamilyId] {
        self.scripts
            .iter()
            .find(|(held, _)| *held == script)
            .map_or(&[], |(_, families)| families)
    }
}

/// The scripts written among Han characters in one language alone, whose faces have that
/// language's characters too.
const HIRAGANA: Script = Script::from_bytes(*b"Hira");
const HANGUL: Script = Script::from_bytes(*b"Hang");

/// `system` resolved against `collection`: each named face replaced by the
/// family the collection holds it under, each family once per list, in the
/// host's order.
///
/// A [`FaceRef::File`] is matched by its file and face index (both sides
/// canonicalised, so a path through a symlink still matches), a
/// [`FaceRef::Family`] by the collection's family name. A face the
/// collection does not hold is left out. A face with colour glyph tables
/// (`COLR`, `SVG `, `CBDT`, `sbix`) is left out of the script and common lists: in a
/// text list it would shape the spaces and digits of ordinary text (the
/// defect `font_resolve` exists for). It goes to the emoji list instead,
/// after the faces the host named there, so a host that does not tell its
/// emoji face apart (Android 6's untagged `NotoColorEmoji.ttf`) still has it
/// drawn.
pub(crate) fn resolve(system: &SystemFallback, collection: &mut Collection) -> HostOrder {
    let mut faces = FaceIndex::default();
    let mut moved: Vec<FamilyId> = Vec::new();
    let mut text_list = |faces: &mut FaceIndex, refs: &[FaceRef]| {
        let mut ids = Vec::new();
        for face in refs {
            match faces.resolve(face, collection) {
                Some((id, true)) if !moved.contains(&id) => moved.push(id),
                Some((id, false)) if !ids.contains(&id) => ids.push(id),
                _ => {}
            }
        }
        ids
    };
    let scripts: Vec<(Script, Vec<FamilyId>)> = system
        .scripts
        .iter()
        .map(|(script, refs)| (script.to_fontique(), text_list(&mut faces, refs)))
        .filter(|(_, ids)| !ids.is_empty())
        .collect();
    let common = text_list(&mut faces, &system.common);
    let mut emoji = Vec::new();
    for face in &system.emoji {
        if let Some((id, _)) = faces.resolve(face, collection)
            && !emoji.contains(&id)
        {
            emoji.push(id);
        }
    }
    for id in moved {
        if !emoji.contains(&id) {
            emoji.push(id);
        }
    }
    let order = HostOrder {
        scripts,
        emoji,
        common,
    };
    if faces.unresolved > 0 {
        tracing::debug!(
            unresolved = faces.unresolved,
            "faces the host named for fallback are not in the font collection"
        );
    }
    order
}

/// The collection's file-backed faces by canonical file and index, built on
/// the first [`FaceRef::File`] it is asked about.
#[derive(Default)]
#[expect(
    clippy::disallowed_types,
    reason = "keyed by names or paths that come from font files and font directories, so the table keeps SipHash's random seed against chosen collisions"
)]
struct FaceIndex {
    files: Option<std::collections::HashMap<(std::path::PathBuf, u32), FamilyId>>,
    unresolved: usize,
}

impl FaceIndex {
    /// The family `face` is held under, and whether that face has colour
    /// glyph tables.
    fn resolve(&mut self, face: &FaceRef, collection: &mut Collection) -> Option<(FamilyId, bool)> {
        let found = match face {
            FaceRef::Family(name) => collection.family_id(name).and_then(|id| {
                let family = collection.family(id)?;
                let colour = family.default_font().is_some_and(has_colour_tables);
                Some((id, colour))
            }),
            FaceRef::File { path, index } => {
                let files = self.files.get_or_insert_with(|| file_index(collection));
                let path = canonical(path);
                let id = files.get(&(path.clone(), *index)).copied();
                id.and_then(|id| {
                    let family = collection.family(id)?;
                    let colour = family
                        .fonts()
                        .iter()
                        .find(|font| {
                            font.index() == *index
                                && font_path(font).is_some_and(|file| canonical(file) == path)
                        })
                        .is_some_and(has_colour_tables);
                    Some((id, colour))
                })
            }
        };
        if found.is_none() {
            self.unresolved += 1;
        }
        found
    }
}

/// Every file-backed face of `collection`, by canonical file and index.
#[expect(
    clippy::disallowed_types,
    reason = "keyed by names or paths that come from font files and font directories, so the table keeps SipHash's random seed against chosen collisions"
)]
fn file_index(
    collection: &mut Collection,
) -> std::collections::HashMap<(std::path::PathBuf, u32), FamilyId> {
    let names: Vec<String> = collection.family_names().map(str::to_owned).collect();
    let mut files = std::collections::HashMap::new();
    for name in names {
        let Some(family) = collection.family_by_name(&name) else {
            continue;
        };
        for font in family.fonts() {
            if let Some(path) = font_path(font) {
                files
                    .entry((canonical(path), font.index()))
                    .or_insert(family.id());
            }
        }
    }
    files
}

/// The file `font` is read from, if it is file-backed.
fn font_path(font: &parley::fontique::FontInfo) -> Option<&std::path::Path> {
    match font.source().kind() {
        parley::fontique::SourceKind::Path(path) => Some(path),
        parley::fontique::SourceKind::Memory(_) => None,
    }
}

/// `path` with symlinks resolved, or as given where it cannot be.
fn canonical(path: &std::path::Path) -> std::path::PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Whether `font` has colour glyph tables. A face that cannot be read
/// answers no.
pub(super) fn has_colour_tables(font: &parley::fontique::FontInfo) -> bool {
    let Some(blob) = font.load(None) else {
        return false;
    };
    skrifa::FontRef::from_index(blob.as_ref(), font.index()).is_ok_and(|face| {
        [b"COLR", b"SVG ", b"CBDT", b"sbix"]
            .into_iter()
            .any(|tag| face.table_data(skrifa::Tag::new(tag)).is_some())
    })
}

/// Writes `host` and `chain` into `collection`: for every script fontique
/// names, its fallback families are the host's list for that script, then
/// the chain's, then the host's common list, then the chain's, then the
/// family the collection's sans-serif generic names; the emoji generic is
/// the host's colour emoji faces, then the chain's, then the host's and the
/// chain's common lists (ADR-0271 §2). The Han list of a language that is
/// not the host's is that language's faces of the chain, then the script's
/// own list (ADR-0574 §3).
///
/// Only families the collection holds are written, in that order, each
/// once. The trailing sans-serif family gives a glyph no listed family has the
/// face the collection's sans-serif generic names (a host whose common list
/// is empty, as on Android, falls back there alone). The families of
/// `registered` follow it in the default Han list, which fontique walks after
/// every other, and its colour ones follow the chain's emoji faces. Every
/// list is replaced, an empty one too, so an answer that names fewer faces
/// than the one before it withdraws the rest.
///
/// Returns whether any list it wrote differs from the one the collection
/// had; a list equal to the one already there is not written again.
pub(crate) fn install_into(
    chain: &FallbackChain,
    host: &HostOrder,
    collection: &mut Collection,
    registered: &RegisteredFaces,
) -> bool {
    use parley::fontique::GenericFamily;

    let mut changed = false;
    let common = held(collection, chain.common(), host.common.clone());
    let sans_serif: Vec<_> = collection
        .generic_families(GenericFamily::SansSerif)
        .collect();
    for script in fontique_scripts() {
        let mut families = held(
            collection,
            chain.script(script),
            host.script(script).to_vec(),
        );
        extend_once(&mut families, common.iter().chain(&sans_serif));
        changed |= registered.set_default(collection, script, &families);
        for tag in language_lists(script) {
            let faces = (script == HANI).then(|| chain.faces_of(tag)).flatten();
            let of_language = faces.map(|(han, faces)| {
                let mut of_language = held(collection, faces, Vec::new());
                extend_once(&mut of_language, host.beside_han(han));
                extend_once(&mut of_language, &families);
                of_language
            });
            let list = of_language.as_ref().unwrap_or(&families);
            changed |= set_fallbacks(collection, (script, *tag).into(), list);
        }
    }
    let emoji = held(collection, chain.emoji(), host.emoji.clone());
    registered.set_emoji(collection, emoji, common) || changed
}

/// Makes `families` the fallback of `script` in every language, and returns whether some list
/// was another.
///
/// fontique keeps a list of its own for some languages of a script, and where such a list was not
/// written it answers with no faces, not with the script's.
#[cfg(feature = "bundled-fonts")]
pub(crate) fn set_script_fallbacks(
    collection: &mut Collection,
    script: Script,
    families: &[FamilyId],
) -> bool {
    let mut changed = set_fallbacks(collection, FallbackKey::new(script, None), families);
    for tag in language_lists(script) {
        changed |= set_fallbacks(collection, (script, *tag).into(), families);
    }
    changed
}

pub(super) fn set_fallbacks(
    collection: &mut Collection,
    key: FallbackKey,
    families: &[FamilyId],
) -> bool {
    if collection
        .fallback_families(key)
        .eq(families.iter().copied())
    {
        return false;
    }
    collection.set_fallbacks(key, families.iter().copied())
}

/// The languages fontique keeps a fallback list of `script` for, beside the script's default one.
fn language_lists(script: Script) -> &'static [&'static str] {
    match &script.to_bytes() {
        b"Arab" => &[
            "ar-IR", "fa", "ks", "ku-IQ", "ku-IR", "la", "ota", "pa-PK", "ps-AF", "ps-PK", "sd",
            "ug", "ur",
        ],
        b"Beng" => &["as", "mni"],
        b"Deva" => &[
            "bh", "bho", "bne", "brx", "doi", "hne", "kok", "mai", "mr", "sa", "sat",
        ],
        b"Ethi" => &["am", "byn", "sid", "ti-ER", "ti-ET", "tig", "wal"],
        b"Hani" => &["ja", "ko", "zh-HK", "zh-MO", "zh-SG", "zh-TW"],
        b"Hebr" => &["yi"],
        b"Tibt" => &["dz"],
        _ => &[],
    }
}

/// Whose Han faces a collection's default lists start with, for the shaper to read: `None` until a
/// host feed ran, and where the host's locale names no such language.
#[derive(Debug, Default)]
pub(crate) struct HostHan(AtomicU8);

impl HostHan {
    /// Returns whether it was another.
    pub(crate) fn set(&self, han: Option<Han>) -> bool {
        let place = han.and_then(|han| Han::ALL.into_iter().zip(1..).find(|(own, _)| *own == han));
        let place = place.map_or(0, |(_, place)| place);
        self.0.swap(place, Ordering::AcqRel) != place
    }

    pub(crate) fn get(&self) -> Option<Han> {
        let place = usize::from(self.0.load(Ordering::Acquire));
        Han::ALL.get(place.checked_sub(1)?).copied()
    }
}

/// `language` as the shaper is told it: a language with Han faces of its own by the tag their list
/// is under, any other as it is. `host` is the collection's [`HostHan`].
///
/// `zh` and `zh-CN` stand for the script's default list in fontique, which is the host's, and it
/// reads the region of `zh-Hans-HK` before its script. So Simplified Chinese goes by the one other
/// tag whose glyph forms are its own.
///
/// `zh` says neither Simplified nor Traditional, and `zh-Hant` not whose: an application translated
/// into one of them shows it to a reader in Hong Kong and in Taiwan, whose system says which they read.
#[expect(
    clippy::expect_used,
    reason = "the parsed tags are the literals of the match above it"
)]
pub(crate) fn shaping_language(language: TextLanguage, host: Option<Han>) -> Language {
    let own = language.to_parley();
    let named = match host {
        Some(Han::Hk | Han::Tw) if says_no_place(&own) => host,
        _ => Han::named(own.as_str()),
    };
    let tag = match named {
        None => return own,
        Some(Han::Jp) => "ja",
        Some(Han::Kr) => "ko",
        Some(Han::Hk) if own.region() == Some("MO") => "zh-MO",
        Some(Han::Hk) => "zh-HK",
        Some(Han::Tw) => "zh-TW",
        Some(Han::Sc) => "zh-SG",
    };
    Language::parse(tag).expect("BUG: a tag of the Han lists is a language tag")
}

/// Whether `language` is Chinese that may be written in Hong Kong and in Taiwan.
fn says_no_place(language: &Language) -> bool {
    language.language() == "zh"
        && language.region().is_none()
        && matches!(language.script(), None | Some("Hant"))
}

/// `families` with those of `more` it lacks, in order.
pub(super) fn extend_once<'a>(
    families: &mut Vec<FamilyId>,
    more: impl IntoIterator<Item = &'a FamilyId>,
) {
    for id in more {
        if !families.contains(id) {
            families.push(*id);
        }
    }
}

/// `into` extended with the ids of the `names` `collection` holds, in
/// order, skipping any already present.
fn held(collection: &mut Collection, names: &[&str], mut into: Vec<FamilyId>) -> Vec<FamilyId> {
    for name in names {
        if let Some(id) = collection.family_id(name)
            && !into.contains(&id)
        {
            into.push(id);
        }
    }
    into
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use parley::fontique::{
        Blob, Collection, CollectionOptions, FallbackKey, FamilyId, GenericFamily, Script,
    };

    use super::super::fallback_tables::Platform;
    use super::super::registered_faces::RegisteredFaces;
    use super::{FallbackChain, HostOrder, fontique_scripts, install_into, language_lists};

    const ROBOTO: &[u8] = include_bytes!("../../assets/fonts/Roboto-Regular.ttf");
    const MATERIAL_ICONS: &[u8] = include_bytes!("../../assets/fonts/MaterialIcons-Regular.ttf");
    const CUPERTINO_ICONS: &[u8] = include_bytes!("../../assets/fonts/CupertinoIcons.ttf");

    /// [`install_into`] a collection no application registered a face on.
    fn install(chain: &FallbackChain, host: &HostOrder, collection: &mut Collection) -> bool {
        install_into(chain, host, collection, &RegisteredFaces::default())
    }

    /// Han gets Material Icons, then Roboto (also in the common list);
    /// every other script gets nothing of its own; the common list starts
    /// with a family nothing carries.
    fn fixture() -> FallbackChain {
        FallbackChain::from_lists(
            &["Nothing Carries This", "Roboto", "CupertinoIcons"],
            &[(Script::from_bytes(*b"Hani"), &["Material Icons", "Roboto"])],
        )
    }

    fn fixture_collection() -> Collection {
        let mut collection = Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        });
        for bytes in [ROBOTO, MATERIAL_ICONS, CUPERTINO_ICONS] {
            collection.register_fonts(Blob::new(Arc::new(bytes)), None);
        }
        collection
    }

    fn ids(collection: &mut Collection, names: &[&str]) -> Vec<FamilyId> {
        let ids: Vec<_> = names
            .iter()
            .filter_map(|name| collection.family_id(name))
            .collect();
        assert_eq!(
            ids.len(),
            names.len(),
            "the fixture registers every family it names"
        );
        ids
    }

    /// Han's fallback is the chain's Han list, then the common list, held
    /// families only, each once, in order; Latin (no list of its own) and
    /// Common are the common list alone.
    #[test]
    fn fontique_fallbacks_follow_the_chain_in_order() {
        let mut collection = fixture_collection();
        install(&fixture(), &HostOrder::default(), &mut collection);

        let han: Vec<_> = collection
            .fallback_families(FallbackKey::new(Script::from_bytes(*b"Hani"), None))
            .collect();
        assert_eq!(
            han,
            ids(
                &mut collection,
                &["Material Icons", "Roboto", "CupertinoIcons"]
            ),
            "Han: the script list, then the common list"
        );
        let common = ids(&mut collection, &["Roboto", "CupertinoIcons"]);
        for script in [Script::from_bytes(*b"Latn"), Script::COMMON] {
            let families: Vec<_> = collection
                .fallback_families(FallbackKey::new(script, None))
                .collect();
            assert_eq!(families, common, "{script:?}: the common list alone");
        }
    }

    /// Past the chain's lists, every script falls back to the family the
    /// collection's sans-serif generic names, once.
    #[test]
    fn the_sans_serif_family_ends_every_script_fallback() {
        let chain =
            FallbackChain::from_lists(&["Nothing Carries This", "Roboto", "CupertinoIcons"], &[]);
        let mut collection = fixture_collection();
        let icons = ids(&mut collection, &["Material Icons"]);
        collection.set_generic_families(GenericFamily::SansSerif, icons.into_iter());
        install(&chain, &HostOrder::default(), &mut collection);

        for tag in ["Latn", "Hani"] {
            let families: Vec<_> = collection
                .fallback_families(FallbackKey::new(
                    Script::parse(tag).expect("a script tag"),
                    None,
                ))
                .collect();
            assert_eq!(
                families,
                ids(
                    &mut collection,
                    &["Roboto", "CupertinoIcons", "Material Icons"]
                ),
                "{tag}: the common list, then the sans-serif family once"
            );
        }
    }

    /// An emoji cluster walks the style's family, then the emoji generic:
    /// the chain's colour emoji faces the collection holds, then the common
    /// list, each once, in order. A chain with no emoji faces leaves the
    /// common list alone.
    #[test]
    fn the_emoji_generic_starts_with_the_colour_faces() {
        let cases: [(&str, &[&'static str], &[&str]); 3] = [
            ("no emoji faces", &[], &["Roboto", "CupertinoIcons"]),
            (
                "a held emoji face leads",
                &["Nothing Carries This", "CupertinoIcons"],
                &["CupertinoIcons", "Roboto"],
            ),
            (
                "no emoji face held",
                &["Nothing Carries This"],
                &["Roboto", "CupertinoIcons"],
            ),
        ];
        for (name, emoji_faces, expected) in cases {
            let mut collection = fixture_collection();
            install(
                &fixture().with_emoji(emoji_faces),
                &HostOrder::default(),
                &mut collection,
            );

            let emoji: Vec<_> = collection.generic_families(GenericFamily::Emoji).collect();
            assert_eq!(emoji, ids(&mut collection, expected), "{name}");
        }
    }

    /// Each platform's emoji generic starts with its own colour face: a
    /// common list that reaches a monochrome text face first (unix's DejaVu
    /// Sans) would otherwise set emoji in black and white.
    #[test]
    fn each_platform_names_its_colour_emoji_face_first() {
        for (platform, face) in [
            (Platform::Unix, Some("Noto Color Emoji")),
            (Platform::Windows, Some("Segoe UI Emoji")),
            (Platform::MacOs, Some("Apple Color Emoji")),
            (Platform::Other, None),
        ] {
            assert_eq!(
                FallbackChain::of(platform, "en-US")
                    .emoji()
                    .first()
                    .copied(),
                face,
                "{platform:?}"
            );
        }
    }

    /// Every platform's tables hold what cosmic-text 0.19's did
    /// (`fallback_recorded`, recorded from it before it left the workspace):
    /// the common list, and for every recorded locale every script's list,
    /// a script it names no list for included. Every table is checked on any
    /// host, so a transcription slip in a platform CI never runs fails here.
    ///
    /// One deliberate divergence: cosmic-text matched the locale whole, so
    /// its `ja-JP` lists were its Simplified Chinese ones. FLUI reads the
    /// language subtag, so `ja-JP` is checked against the recorded `ja` lists.
    #[test]
    fn platform_tables_match_the_recorded_lists() {
        use super::super::fallback_recorded::RECORDED;
        use super::super::fallback_tables::{common, script};

        let mut failures = Vec::new();
        for (name, recorded_common, locales) in RECORDED {
            let platform = match name {
                "windows" => Platform::Windows,
                "unix" => Platform::Unix,
                "macos" => Platform::MacOs,
                _ => Platform::Other,
            };
            if common(platform) != recorded_common {
                failures.push(format!("{name}: common list"));
            }
            for (locale, _) in locales {
                let reference = if *locale == "ja-JP" { "ja" } else { *locale };
                let (_, lists) = locales
                    .iter()
                    .find(|(held, _)| *held == reference)
                    .expect("BUG: the recording holds every bare locale it diverges to");
                let tags = lists
                    .iter()
                    .map(|(tag, _)| (*tag).to_owned())
                    .chain(fontique_scripts().map(|script| script.as_str().to_owned()));
                for tag in tags {
                    let recorded = lists
                        .iter()
                        .find(|(held, _)| *held == tag)
                        .map_or(&[][..], |(_, list)| *list);
                    if script(platform, &tag, locale) != recorded {
                        failures.push(format!("{name} {locale} {tag}"));
                    }
                }
            }
        }
        assert!(
            failures.is_empty(),
            "differ from the recording: {failures:?}"
        );
    }

    /// A host chain keeps a list only for a script fontique names, and the
    /// locale picks the Han list by its language, script and region subtags:
    /// a host reports a full tag (`sys_locale` gives `ja-JP`, never `ja`), so
    /// a Japanese, Korean, Hong Kong or Taiwan host gets its own faces, and a
    /// locale naming none of them takes the Simplified Chinese ones.
    #[test]
    fn a_platform_chain_picks_han_by_locale() {
        let hani = Script::from_bytes(*b"Hani");
        let ja = FallbackChain::of(Platform::Unix, "ja");
        let us = FallbackChain::of(Platform::Unix, "en-US");
        assert_eq!(ja.script(hani), ["Noto Sans CJK JP"]);
        assert_eq!(us.script(hani), ["Noto Sans CJK SC"]);
        assert_eq!(
            ja.script(Script::from_bytes(*b"Kana")),
            ["Noto Sans CJK JP"]
        );
        assert_eq!(us.script(Script::from_bytes(*b"Latn")), [] as [&str; 0]);
        assert_eq!(us.common().first(), Some(&"Noto Sans"));
        for (platform, locale, expected) in [
            (Platform::Unix, "ja-JP", "Noto Sans CJK JP"),
            (Platform::Unix, "ja_JP.UTF-8", "Noto Sans CJK JP"),
            (Platform::Unix, "ko-KR", "Noto Sans CJK KR"),
            (Platform::Unix, "zh-TW", "Noto Sans CJK TC"),
            (Platform::Unix, "zh-Hant", "Noto Sans CJK TC"),
            (Platform::Unix, "zh-Hant-HK", "Noto Sans CJK HK"),
            (Platform::Unix, "zh-MO", "Noto Sans CJK HK"),
            (Platform::Unix, "zh-Hans-TW", "Noto Sans CJK SC"),
            (Platform::Unix, "zh-CN", "Noto Sans CJK SC"),
            (Platform::Unix, "JA", "Noto Sans CJK JP"),
            (Platform::Windows, "ja-JP", "Yu Gothic"),
            (Platform::Windows, "zh-HK", "MingLiU_HKSCS"),
            (Platform::MacOs, "ko-KR", "Apple SD Gothic Neo"),
            (Platform::MacOs, "zh-Hant-TW", "PingFang TC"),
        ] {
            assert_eq!(
                FallbackChain::of(platform, locale).script(hani),
                [expected],
                "{platform:?} {locale}"
            );
        }
    }

    /// `bytes` with its first table renamed `COLR`: a face that reads as
    /// one with colour glyph tables.
    fn with_colour_table(bytes: &[u8]) -> Vec<u8> {
        with_first_table_named(bytes, *b"COLR")
    }

    /// `bytes` with its first table, `OS/2`, renamed `tag`. The directory
    /// stays sorted while `tag` sorts before the lowercase tag that follows.
    fn with_first_table_named(bytes: &[u8], tag: [u8; 4]) -> Vec<u8> {
        let mut out = bytes.to_vec();
        assert_eq!(&out[12..16], b"OS/2", "the fixture's first table");
        out[12..16].copy_from_slice(&tag);
        out
    }

    /// The host's answer goes ahead of the chain (ADR-0271 §2): per script,
    /// the host's list, the chain's list, the host's common list, the
    /// chain's common list; the emoji generic starts with the host's emoji
    /// faces. A face named by a path through `..` resolves to the file the
    /// collection read; a face the collection lacks is left out; a colour
    /// face is kept out of every text list and stays in the emoji generic.
    /// Fails if the merge drops or reorders the host's answer, matches files
    /// by spelling, or lets a colour face into a script's list.
    #[test]
    fn the_host_answer_precedes_the_tables() {
        use std::path::Path;

        use super::super::system_fallback::{FaceRef, ScriptCode, SystemFallback};
        use super::resolve;

        const DECOY: &[u8] = include_bytes!("../../assets/fonts/decoy-wide-space.ttf");
        let fonts = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/fonts");
        let mut collection = fixture_collection();
        collection.load_fonts_from_paths([fonts.join("probe-arabic-ligature.ttf")]);
        collection.register_fonts(Blob::new(Arc::new(with_colour_table(DECOY))), None);

        let family = |name: &str| FaceRef::Family(name.to_owned());
        let system = SystemFallback::none("en-US")
            .with_script(
                ScriptCode::from_bytes(*b"Arab"),
                vec![
                    FaceRef::File {
                        path: fonts.join("../fonts/probe-arabic-ligature.ttf"),
                        index: 0,
                    },
                    family("FLUI Decoy Emoji"),
                    family("Not Installed"),
                ],
            )
            .with_script(
                ScriptCode::from_bytes(*b"Hani"),
                vec![family("CupertinoIcons")],
            )
            .with_emoji(vec![family("FLUI Decoy Emoji")])
            .with_common(vec![family("FLUI Decoy Emoji"), family("Material Icons")]);
        let order = resolve(&system, &mut collection);
        install(&fixture(), &order, &mut collection);

        let mut fallbacks = |script: &str| -> Vec<FamilyId> {
            collection
                .fallback_families(FallbackKey::new(
                    Script::parse(script).expect("a script tag"),
                    None,
                ))
                .collect()
        };
        let arab = fallbacks("Arab");
        let hani = fallbacks("Hani");
        let latn = fallbacks("Latn");
        let emoji: Vec<_> = collection.generic_families(GenericFamily::Emoji).collect();
        let common = ids(
            &mut collection,
            &["Material Icons", "Roboto", "CupertinoIcons"],
        );
        let arabic = ids(&mut collection, &["FLUI Probe Arabic"]);
        let decoy = ids(&mut collection, &["FLUI Decoy Emoji"]);

        assert_eq!(arab, [arabic, common.clone()].concat());
        assert_eq!(
            hani,
            ids(
                &mut collection,
                &["CupertinoIcons", "Material Icons", "Roboto"]
            )
        );
        assert_eq!(latn, common);
        assert_eq!(emoji, [decoy, common].concat());
    }

    /// A colour face the host names only in a text list, as Android 6 does
    /// with its untagged emoji family, leads the emoji generic and stays out
    /// of every text list, whichever colour table it carries. Fails if the
    /// face is dropped instead of moved, or if a table is not read as colour.
    #[test]
    fn a_colour_face_in_a_text_list_moves_to_the_emoji_generic() {
        for tag in [*b"COLR", *b"SVG "] {
            a_colour_face_moves_to_the_emoji_generic(tag);
        }
    }

    fn a_colour_face_moves_to_the_emoji_generic(tag: [u8; 4]) {
        use super::super::system_fallback::{FaceRef, ScriptCode, SystemFallback};
        use super::resolve;

        const DECOY: &[u8] = include_bytes!("../../assets/fonts/decoy-wide-space.ttf");
        let mut collection = fixture_collection();
        collection.register_fonts(
            Blob::new(Arc::new(with_first_table_named(DECOY, tag))),
            None,
        );

        let family = |name: &str| FaceRef::Family(name.to_owned());
        let system = SystemFallback::none("en-US")
            .with_script(
                ScriptCode::from_bytes(*b"Hani"),
                vec![family("FLUI Decoy Emoji")],
            )
            .with_common(vec![family("FLUI Decoy Emoji"), family("Material Icons")]);
        let order = resolve(&system, &mut collection);
        install(&fixture(), &order, &mut collection);

        let hani: Vec<FamilyId> = collection
            .fallback_families(FallbackKey::new(Script::from_bytes(*b"Hani"), None))
            .collect();
        let emoji: Vec<_> = collection.generic_families(GenericFamily::Emoji).collect();
        let common = ids(
            &mut collection,
            &["Material Icons", "Roboto", "CupertinoIcons"],
        );
        let decoy = ids(&mut collection, &["FLUI Decoy Emoji"]);

        let tag = String::from_utf8_lossy(&tag);
        assert!(!hani.contains(&decoy[0]), "{tag}: Hani: {hani:?}");
        assert_eq!(emoji, [decoy, common].concat(), "{tag}");
    }

    /// The faces a query for `script` in `language` tries, by name.
    fn faces_for(collection: &mut Collection, script: &[u8; 4], language: &str) -> Vec<String> {
        let key = FallbackKey::from((Script::from_bytes(*script), language));
        let found: Vec<FamilyId> = collection.fallback_families(key).collect();
        let mut names = Vec::new();
        for id in found {
            names.extend(collection.family_name(id).map(str::to_owned));
        }
        names
    }

    /// fontique's lists a script has beside its default one are those FLUI writes: one it does not
    /// know of would answer a text of that language with no faces of its script.
    #[test]
    fn every_language_fontique_tells_apart_is_written() {
        let scripts = fontique_scripts().collect::<Vec<_>>();
        let letters = || (b'a'..=b'z').map(char::from);
        let pairs = || letters().flat_map(move |a| letters().map(move |b| format!("{a}{b}")));
        let regions = pairs()
            .map(|region| region.to_uppercase())
            .collect::<Vec<_>>();
        let mut tags = pairs().collect::<Vec<_>>();
        tags.extend(pairs().flat_map(|two| letters().map(move |third| format!("{two}{third}"))));
        tags.extend(pairs().flat_map(|language| {
            let of_region = |region: &String| format!("{language}-{region}");
            regions.iter().map(of_region).collect::<Vec<_>>()
        }));

        let mut told_apart = std::collections::BTreeSet::new();
        for tag in &tags {
            let Ok(language) = parley::fontique::Language::parse(tag) else {
                continue;
            };
            for script in &scripts {
                let key = FallbackKey::new(*script, Some(&language));
                if let (false, Some(locale)) = (key.is_default(), key.locale_str()) {
                    told_apart.insert((script.to_bytes(), locale.to_owned()));
                }
            }
        }
        let written = scripts.iter().flat_map(|script| {
            let tags = language_lists(*script).iter();
            tags.map(|tag| (script.to_bytes(), (*tag).to_owned()))
        });
        assert_eq!(
            told_apart,
            written.collect::<std::collections::BTreeSet<_>>()
        );
    }

    /// A text of a language with no faces of its own keeps its script's: Persian the Arabic ones.
    /// The host's answer changes them with the script's.
    #[test]
    fn a_language_with_no_faces_of_its_own_keeps_its_scripts() {
        let mut collection = fixture_collection();
        for host in [&[][..], &["Material Icons"]] {
            let order = HostOrder {
                scripts: vec![(Script::from_bytes(*b"Arab"), ids(&mut collection, host))],
                ..HostOrder::default()
            };
            install(&fixture(), &order, &mut collection);
            for (script, language) in [(b"Arab", "fa"), (b"Deva", "mr"), (b"Hebr", "yi")] {
                let of_script = faces_for(&mut collection, script, "");
                assert!(!of_script.is_empty(), "{language}");
                let of_language = faces_for(&mut collection, script, language);
                assert_eq!(of_language, of_script, "{language} on a host with {host:?}");
            }
        }
    }

    /// Han characters of a language start with its faces, then the ones the host draws the script
    /// beside them with, then the host's own list. The host's own language is the host's answer as
    /// it is, and one no list names faces for is too.
    #[test]
    fn han_of_a_language_starts_with_its_faces() {
        use super::Han;

        let own: &[(Han, &'static [&'static str])] = &[
            (Han::Sc, &["CupertinoIcons"]),
            (Han::Jp, &["Nothing Carries This", "CupertinoIcons"]),
            (Han::Kr, &["Nothing Carries This"]),
            (Han::Hk, &["CupertinoIcons"]),
        ];
        let mut collection = fixture_collection();
        let sans = ids(&mut collection, &["Roboto"]);
        collection.set_generic_families(GenericFamily::SansSerif, sans.into_iter());
        let list = |scripts: &[(&[u8; 4], Vec<FamilyId>)]| HostOrder {
            scripts: scripts
                .iter()
                .map(|(script, faces)| (Script::from_bytes(**script), faces.clone()))
                .collect(),
            ..HostOrder::default()
        };
        let roboto = ids(&mut collection, &["Roboto"]);
        let host = list(&[(b"Hira", roboto.clone()), (b"Hang", roboto)]);
        let hani: &'static [&'static str] = &["Material Icons"];
        let chain =
            |own_han| FallbackChain::from_lists(&[], &[(super::HANI, hani)]).with_han(own_han, own);
        let read = |collection: &mut Collection| {
            ["ja", "ko", "zh-HK", "zh-MO", "zh-TW", "zh-SG", "zh-CN"]
                .map(|tag| faces_for(collection, b"Hani", tag))
        };

        assert!(install(&chain(Some(Han::Sc)), &host, &mut collection));
        let hosts = ["Material Icons", "Roboto"].map(str::to_owned).to_vec();
        let of_hong_kong = ["CupertinoIcons", "Material Icons", "Roboto"]
            .map(str::to_owned)
            .to_vec();
        let japanese = ["CupertinoIcons", "Roboto", "Material Icons"]
            .map(str::to_owned)
            .to_vec();
        let korean = ["Roboto", "Material Icons"].map(str::to_owned).to_vec();
        assert_eq!(
            read(&mut collection),
            [
                japanese,
                korean.clone(),
                of_hong_kong.clone(),
                of_hong_kong.clone(),
                hosts.clone(),
                hosts.clone(),
                hosts.clone(),
            ]
        );
        assert!(
            !install(&chain(Some(Han::Sc)), &host, &mut collection),
            "the same lists again change nothing"
        );

        assert!(install(&chain(Some(Han::Jp)), &host, &mut collection));
        assert_eq!(
            read(&mut collection),
            [
                hosts.clone(),
                korean,
                of_hong_kong.clone(),
                of_hong_kong.clone(),
                hosts.clone(),
                of_hong_kong,
                hosts,
            ],
            "a host that turned Japanese"
        );
    }

    /// The shaper is told the tag of the list a language's Han faces are in.
    #[test]
    fn a_language_is_shaped_under_the_tag_of_its_faces() {
        use super::Han;

        for (tag, host, shaped) in [
            ("ja-JP", None, "ja"),
            ("ko", None, "ko"),
            ("zh", None, "zh-SG"),
            ("zh", Some(Han::Jp), "zh-SG"),
            ("zh", Some(Han::Tw), "zh-TW"),
            ("zh", Some(Han::Hk), "zh-HK"),
            ("zh-CN", Some(Han::Tw), "zh-SG"),
            ("zh-Hans", Some(Han::Hk), "zh-SG"),
            ("zh-Hans-HK", None, "zh-SG"),
            ("zh-Hant", None, "zh-TW"),
            ("zh-Hant", Some(Han::Hk), "zh-HK"),
            ("zh-Hant", Some(Han::Sc), "zh-TW"),
            ("zh-Hant-TW", Some(Han::Hk), "zh-TW"),
            ("zh-Hant-HK", None, "zh-HK"),
            ("zh-MO", None, "zh-MO"),
            ("yue", None, "zh-HK"),
            ("yue-Hans", None, "zh-SG"),
            ("yue-CN", None, "zh-SG"),
            ("yue-Hant-CN", None, "zh-HK"),
            ("yue-TW", None, "zh-TW"),
            ("zh-Latn", Some(Han::Hk), "zh-Latn"),
            ("zh-Latn", None, "zh-Latn"),
            ("fa-IR", None, "fa-IR"),
            ("en", Some(Han::Tw), "en"),
        ] {
            let language = tag.parse::<crate::typography::TextLanguage>();
            let language = language.expect("a valid tag");
            let told = super::shaping_language(language, host);
            assert_eq!(told.as_str(), shaped, "{tag} on a host of {host:?}");
        }
    }

    /// Every host's language is read back as it was set, and a set of the same one is no change.
    #[test]
    fn the_hosts_han_is_read_as_set() {
        use super::{Han, HostHan};

        let host = HostHan::default();
        assert_eq!(host.get(), None);
        for han in Han::ALL.into_iter().map(Some).chain([None]) {
            assert!(host.set(han), "{han:?}");
            assert!(!host.set(han), "{han:?} again");
            assert_eq!(host.get(), han);
        }
    }

    /// Every platform has faces for every language with Han characters of its own, and a chain
    /// knows which of them its locale names.
    #[test]
    fn a_platform_chain_has_every_languages_han() {
        use super::Han;

        for platform in [Platform::Unix, Platform::Windows, Platform::MacOs] {
            let chain = FallbackChain::of(platform, "ja-JP");
            assert_eq!(chain.own_han(), Some(Han::Jp), "{platform:?}");
            assert_eq!(chain.han.len(), Han::ALL.len(), "{platform:?}");
            for (han, faces) in &chain.han {
                assert!(!faces.is_empty(), "{platform:?} {han:?}");
            }
            assert_eq!(FallbackChain::of(platform, "en-US").own_han(), None);
        }
    }
}
