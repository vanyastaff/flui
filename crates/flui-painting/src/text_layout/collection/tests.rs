use std::sync::Arc;

use parley::fontique::{FallbackKey, GenericFamily, Script};

use super::host_face_cache::CacheState;
use super::host_faces::{HeldFamily, Registration, read_faces};
use super::{FontCollection, FontCollectionInner, HostFaceCache};
use crate::parley_text::ParagraphSpec;
use crate::text_layout::TextContext;
use crate::text_layout::fallback_chain::FallbackChain;
use crate::text_layout::host::{HostData, HostFaces, HostSource};
use crate::typography::{SharedText, TextOverflow, TextStyle};
use flui_foundation::TextDirection;

const ROBOTO: &[u8] = include_bytes!("../../../assets/fonts/Roboto-Regular.ttf");
const PROBE_MONO: &[u8] = include_bytes!("../../../assets/fonts/probe-mono-100.ttf");

/// A collection holding no face and binding no generic: what
/// `FontCollection::new` builds without `bundled-fonts`, which this
/// crate's own tests always enable.
fn unbundled() -> FontCollection {
    use parley::fontique::{Collection, CollectionOptions};

    let collection = Collection::new(CollectionOptions {
        shared: false,
        system_fonts: false,
    });
    FontCollection::over(collection)
}

/// On a collection that starts with no face, text naming no family
/// measures in the first registered family that can set Latin text: it
/// measures nothing before the registration and four of the probe's
/// one-em `A`s after it. An icon font registered first binds nothing, so
/// Roboto registered after it still takes the generics and unstyled
/// `home` measures in Roboto, not as the icon font's ligature. Fails if
/// registration leaves the generics unbound, or binds them to whichever
/// family came first.
mod unbound_generics {
    use super::{
        FontCollection, PROBE_MONO, ParagraphSpec, ROBOTO, SharedText, TextContext, TextDirection,
        TextStyle, unbundled,
    };

    const MATERIAL_ICONS: &[u8] = include_bytes!("../../../assets/fonts/MaterialIcons-Regular.ttf");

    fn width(fonts: &FontCollection, text: &str) -> f64 {
        let spans: Vec<(SharedText, Option<TextStyle>)> = vec![(text.into(), None)];
        TextContext::new(fonts)
            .shape(&ParagraphSpec {
                font_weight_adjustment: 0,
                spans: &spans,
                inline_boxes: &[],
                default_style: None,
                font_size: 20.0,
                max_width: None,
                min_width: 0.0,
                text_align: crate::typography::TextAlign::Start,
                line_height: None,
                language: None,
                direction: TextDirection::Ltr,
                max_lines: None,
                wrap: crate::typography::TextWrap::Wrap,
                overflow: crate::typography::TextOverflow::Visible,
                hyphens: crate::typography::Hyphens::Manual,
                word_break: crate::typography::WordBreak::Normal,
                indent: crate::typography::TextIndent::None,
                max_height: None,
            })
            .expect("valid fixture shapes")
            .metrics()
            .width
    }

    fn a_registered_text_family_serves_the_generics() {
        let fonts = unbundled();
        assert!(
            width(&fonts, "AAAA").abs() < 1e-3,
            "no face measures nothing, got {}",
            width(&fonts, "AAAA")
        );

        fonts
            .register_font(PROBE_MONO)
            .expect("the probe face loads");
        assert!(
            (width(&fonts, "AAAA") - 80.0).abs() < 1e-3,
            "unstyled text measures in the probe, got {}",
            width(&fonts, "AAAA")
        );
    }

    fn an_icon_font_registered_first_leaves_the_generics_to_a_text_face() {
        let fonts = unbundled();
        fonts
            .register_font(MATERIAL_ICONS)
            .expect("the icon face loads");
        fonts.register_font(ROBOTO).expect("Roboto loads");
        let roboto_only = unbundled();
        roboto_only.register_font(ROBOTO).expect("Roboto loads");
        let (got, roboto) = (width(&fonts, "home"), width(&roboto_only, "home"));
        assert!(
            roboto > 1.0 && (got - roboto).abs() < 1e-3,
            "unstyled text measures in Roboto ({roboto}), not the icon font, got {got}"
        );
    }

    #[test]
    fn unbound_generics() {
        let cases: &[(&str, fn())] = &[
            (
                "a_registered_text_family_serves_the_generics",
                a_registered_text_family_serves_the_generics,
            ),
            (
                "an_icon_font_registered_first_leaves_the_generics_to_a_text_face",
                an_icon_font_registered_first_leaves_the_generics_to_a_text_face,
            ),
        ];
        let failed: Vec<&str> = cases
            .iter()
            .filter(|(_, case)| std::panic::catch_unwind(*case).is_err())
            .map(|(name, _)| *name)
            .collect();
        assert!(
            failed.is_empty(),
            "unbound_generics: failing cases: {failed:?}"
        );
    }
}

const MATERIAL_ICONS: &[u8] = include_bytes!("../../../assets/fonts/MaterialIcons-Regular.ttf");
const PROBE_SANS: &[u8] = include_bytes!("../../../assets/fonts/probe-sans-400.ttf");

/// A font's bytes with the family names (name IDs 1 and 16) rewritten to
/// `family` and, when given, the `OS/2` weight class set to `weight`.
/// Checksums are left stale, which neither fontique nor skrifa checks.
fn renamed(bytes: &[u8], family: &str, weight: Option<u16>) -> Vec<u8> {
    let mut out = bytes.to_vec();
    let be16 = |data: &[u8], at: usize| usize::from(u16::from_be_bytes([data[at], data[at + 1]]));
    let table = |data: &[u8], tag: &[u8; 4]| {
        (0..be16(data, 4))
            .map(|index| 12 + index * 16)
            .find(|&record| &data[record..record + 4] == tag)
            .map(|record| {
                u32::from_be_bytes([
                    data[record + 8],
                    data[record + 9],
                    data[record + 10],
                    data[record + 11],
                ]) as usize
            })
            .expect("the probe face has the table")
    };
    let name = table(&out, b"name");
    let storage = name + be16(&out, name + 4);
    for index in 0..be16(&out, name + 2) {
        let record = name + 6 + index * 12;
        if !matches!(be16(&out, record + 6), 1 | 16) {
            continue;
        }
        let encoded: Vec<u8> = if be16(&out, record) == 1 {
            family.bytes().collect()
        } else {
            family.encode_utf16().flat_map(u16::to_be_bytes).collect()
        };
        assert!(encoded.len() <= be16(&out, record + 8), "the new name fits");
        let at = storage + be16(&out, record + 10);
        out[at..at + encoded.len()].copy_from_slice(&encoded);
        let length = u16::try_from(encoded.len()).expect("a short name");
        out[record + 8..record + 10].copy_from_slice(&length.to_be_bytes());
    }
    if let Some(weight) = weight {
        let os2 = table(&out, b"OS/2");
        out[os2 + 4..os2 + 6].copy_from_slice(&weight.to_be_bytes());
    }
    out
}

/// `bytes` marked italic, as fontique reads a face's style: bit 0 of the
/// OS/2 table's `fsSelection` set, its regular bit 6 cleared.
fn italicized(mut bytes: Vec<u8>) -> Vec<u8> {
    let os2 = os2_table(&bytes);
    let selection = u16::from_be_bytes([bytes[os2 + 62], bytes[os2 + 63]]);
    let italic = (selection | 0x0001) & !0x0040;
    bytes[os2 + 62..os2 + 64].copy_from_slice(&italic.to_be_bytes());
    bytes
}

/// `bytes` set to the condensed width, as fontique reads a face's width:
/// the OS/2 table's `usWidthClass` set to 3.
fn condensed(mut bytes: Vec<u8>) -> Vec<u8> {
    let os2 = os2_table(&bytes);
    bytes[os2 + 6..os2 + 8].copy_from_slice(&3_u16.to_be_bytes());
    bytes
}

/// The offset of the OS/2 table in `bytes`.
fn os2_table(bytes: &[u8]) -> usize {
    let be16 = |data: &[u8], at: usize| usize::from(u16::from_be_bytes([data[at], data[at + 1]]));
    (0..be16(bytes, 4))
        .map(|index| 12 + index * 16)
        .find(|&record| &bytes[record..record + 4] == b"OS/2")
        .map(|record| {
            u32::from_be_bytes([
                bytes[record + 8],
                bytes[record + 9],
                bytes[record + 10],
                bytes[record + 11],
            ]) as usize
        })
        .expect("the probe face has an OS/2 table")
}

/// A font file that is gone by the time the collection reads it is
/// skipped, and the feed still completes: the other sources are added,
/// the generics the collection already binds (the bundled Roboto) keep
/// their binding though the host names another family for them, and the
/// host's fallback order is installed, ending in the sans-serif family.
/// Fails if the feed rebinds a bound generic, stops at the missing file,
/// or skips the fallback order.
#[test]
fn a_missing_path_is_skipped_and_the_feed_completes() {
    const PROBE: &str = "FLUI Probe Mono";
    let host = HostFaces {
        sources: vec![
            HostSource {
                data: HostData::Path("no/such/dir/ghost-face.ttf".into()),
                families: vec!["Ghost Family".to_owned()],
            },
            HostSource {
                data: HostData::Blob(Arc::new(PROBE_MONO)),
                families: vec![PROBE.to_owned()],
            },
        ],
        sans_serif: PROBE.to_owned(),
        serif: "Ghost Family".to_owned(),
        monospace: PROBE.to_owned(),
        cursive: PROBE.to_owned(),
        fantasy: PROBE.to_owned(),
        chain: FallbackChain::from_lists(&[PROBE], &[]),
        system: crate::SystemFallback::none("en-US"),
    };
    let mut collection = FontCollectionInner::build(Some(&host), Registration::Direct).collection;

    let probe = collection
        .family_id(PROBE)
        .expect("the readable source is fed");
    let roboto = collection.family_id("Roboto").expect("Roboto is bundled");
    assert!(collection.family_id("Ghost Family").is_none());
    for generic in [
        GenericFamily::SansSerif,
        GenericFamily::SystemUi,
        GenericFamily::Monospace,
        GenericFamily::Serif,
    ] {
        assert_eq!(
            collection.generic_families(generic).collect::<Vec<_>>(),
            [roboto],
            "{generic:?} keeps the bundled Roboto"
        );
    }
    assert_eq!(
        collection
            .fallback_families(FallbackKey::new(Script::from_bytes(*b"Latn"), None))
            .collect::<Vec<_>>(),
        [probe, roboto],
        "the host's order is installed, ending in the sans-serif family"
    );
    assert_eq!(
        collection
            .generic_families(GenericFamily::Emoji)
            .collect::<Vec<_>>(),
        [probe]
    );
}

/// A host source that panics when read is skipped by the off-thread
/// feed, which goes on: the source after it is fed, the generation rises
/// once, a context still shapes and a later registration succeeds; a
/// restart's collection built from the same sources skips it too.
/// Fails without the trial read: the panic then happens under fontique's
/// shared lock, which it poisons, so the feed stops there and every
/// later query or registration on the collection panics, and a restart's
/// rebuild panics every time. The panic's payload is dropped under containment: its own
/// destructor panics here, and would end the feed.
#[test]
fn a_source_that_panics_is_skipped_and_the_collection_stays_usable() {
    struct Unreadable;
    struct Payload;

    impl Drop for Payload {
        #[expect(clippy::panic, reason = "a payload that panics is part of the failure")]
        fn drop(&mut self) {
            panic!("a payload that panics when dropped")
        }
    }

    impl AsRef<[u8]> for Unreadable {
        #[expect(
            clippy::panic,
            reason = "a source that panics is the failure under test"
        )]
        fn as_ref(&self) -> &[u8] {
            std::panic::panic_any(Payload)
        }
    }

    const PROBE: &str = "FLUI Probe Mono";
    let host = HostFaces {
        sources: vec![
            HostSource {
                data: HostData::Blob(Arc::new(Unreadable)),
                families: vec!["Unreadable Family".to_owned()],
            },
            HostSource {
                data: HostData::Blob(Arc::new(PROBE_MONO)),
                families: vec![PROBE.to_owned()],
            },
        ],
        sans_serif: PROBE.to_owned(),
        serif: PROBE.to_owned(),
        monospace: PROBE.to_owned(),
        cursive: PROBE.to_owned(),
        fantasy: PROBE.to_owned(),
        chain: FallbackChain::from_lists(&[PROBE], &[]),
        system: crate::SystemFallback::none("en-US"),
    };
    let (fonts, _unused) = FontCollection::with_host_feed();
    let before = fonts.generation();

    let fed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| fonts.feed_shared(&host)));

    assert!(fed.is_ok(), "the feed contains the source's panic");
    assert!(fonts.holds(PROBE), "the source after it is fed");
    assert_eq!(fonts.generation(), before + 1);
    let spans: Vec<(SharedText, Option<TextStyle>)> = vec![("Shaped".into(), None)];
    let width = TextContext::new(&fonts)
        .shape(&ParagraphSpec {
            font_weight_adjustment: 0,
            spans: &spans,
            inline_boxes: &[],
            default_style: None,
            font_size: 20.0,
            max_width: None,
            min_width: 0.0,
            text_align: crate::typography::TextAlign::Start,
            line_height: None,
            language: None,
            direction: TextDirection::Ltr,
            max_lines: None,
            wrap: crate::typography::TextWrap::Wrap,
            overflow: TextOverflow::Visible,
            hyphens: crate::typography::Hyphens::Manual,
            word_break: crate::typography::WordBreak::Normal,
            indent: crate::typography::TextIndent::None,
            max_height: None,
        })
        .expect("valid fixture shapes")
        .metrics()
        .width;
    assert!(width > 1.0, "a context still shapes, got {width}");
    assert_eq!(fonts.register_font(ROBOTO), Ok(()));

    // A restart's collection is built from the same sources, the one the
    // feed skipped included, and skips it too.
    let cache = HostFaceCache::holding(CacheState::Delivered {
        faces: Arc::new(host),
        locale: "en-US".to_owned(),
        answer: None,
    });
    let rebuilt = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cache.collection()));
    let (fresh, _order) = rebuilt.expect("the rebuild skips the source that panics");
    assert!(fresh.holds(PROBE), "the source after it is held");
}

/// A collection from the cache holds the host's answer the feed kept
/// (without the bundled faces the feed asks for it after it fed the
/// faces), and installing it writes the answer's locale. Fails if the
/// cache drops the answer, so a restart's order loses the host's
/// fallback.
#[test]
fn a_collection_from_the_cache_holds_the_hosts_answer() {
    const ANSWERED: &str = "x-flui-probe";
    let host = HostFaces {
        sources: Vec::new(),
        sans_serif: String::new(),
        serif: String::new(),
        monospace: String::new(),
        cursive: String::new(),
        fantasy: String::new(),
        chain: FallbackChain::from_lists(&[], &[]),
        system: crate::SystemFallback::none("en-US"),
    };
    let cache = HostFaceCache::holding(CacheState::Delivered {
        faces: Arc::new(host),
        locale: "en-US".to_owned(),
        answer: None,
    });
    cache.answered(crate::SystemFallback::none(ANSWERED));

    let (_fresh, order) = cache.collection();

    let order = order.expect("a delivered cache hands its order on");
    assert_eq!(order.locale(), ANSWERED);
}

/// A host never supplies an icon family FLUI embeds, whether this build
/// holds that face or not: its "Material Icons" and "CupertinoIcons" are
/// left out, and a text family beside them is fed. Without the feature
/// the family is then absent; with it, it holds the embedded face alone.
/// The families are spelled here, not taken from the feed's own list, so
/// a name dropped from or misspelt in that list fails its row.
#[test]
fn a_host_never_supplies_an_icon_family_flui_embeds() {
    const PROBE: &str = "FLUI Probe Sans";
    const ICONS: [(&str, bool); 2] = [
        ("Material Icons", cfg!(feature = "material-icons")),
        ("CupertinoIcons", cfg!(feature = "cupertino-icons")),
    ];
    let source = |family: &str| HostSource {
        data: HostData::Blob(Arc::new(renamed(PROBE_SANS, family, None))),
        families: vec![family.to_owned()],
    };
    let host = HostFaces {
        sources: ICONS
            .iter()
            .map(|&(family, _)| source(family))
            .chain(std::iter::once(source(PROBE)))
            .collect(),
        sans_serif: PROBE.to_owned(),
        serif: PROBE.to_owned(),
        monospace: PROBE.to_owned(),
        cursive: PROBE.to_owned(),
        fantasy: PROBE.to_owned(),
        chain: FallbackChain::from_lists(&[PROBE], &[]),
        system: crate::SystemFallback::none("en-US"),
    };
    let faces_of = |fonts: &FontCollection, family: &str| {
        let mut collection = fonts.0.collection.clone();
        collection
            .family_id(family)
            .and_then(|id| collection.family(id))
            .map_or(0, |family| family.fonts().len())
    };
    let fed = FontCollection(Arc::new(FontCollectionInner::build(
        Some(&host),
        Registration::Direct,
    )));
    assert_eq!(faces_of(&fed, PROBE), 1, "the text family is fed");
    for (family, embeds) in ICONS {
        assert_eq!(
            faces_of(&fed, family),
            usize::from(embeds),
            "`{family}` holds the face this build embeds and no host copy"
        );
    }
}

/// A host face joins a held family only when every face of it is one
/// this build embeds: the bundled Roboto at 400 takes a host Bold, and a
/// "Roboto" at 400 from other bytes, as an application registers one,
/// takes none. Fails if a family the application registered opens: the
/// host's Bold then replaces the application's emboldened Regular.
#[cfg(feature = "bundled-fonts")]
#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the feed's table type, keyed by family names that come from font files"
)]
fn only_a_family_this_build_embeds_takes_a_host_face() {
    use parley::fontique::Blob;

    let held_as = |blob: Blob<u8>| {
        let mut scratch = parley::fontique::Collection::new(parley::fontique::CollectionOptions {
            shared: false,
            system_fonts: false,
        });
        scratch.register_fonts(blob, None);
        let family = scratch
            .family_by_name("Roboto")
            .expect("the face registers as Roboto");
        std::collections::HashMap::from([("roboto".to_owned(), HeldFamily::of(family.fonts()))])
    };
    let bold = read_faces(&HostData::Blob(Arc::new(renamed(
        PROBE_SANS,
        "Roboto",
        Some(700),
    ))))
    .expect("the renamed face reads");
    assert_eq!(bold.len(), 1, "the probe holds one face");
    assert!(
        bold[0].joins(
            &held_as(Blob::new(Arc::new(crate::fonts::ROBOTO_REGULAR))),
            &[]
        ),
        "a host Bold did not join the embedded Roboto"
    );
    assert!(
        !bold[0].joins(
            &held_as(Blob::new(Arc::new(renamed(PROBE_SANS, "Roboto", None)))),
            &[]
        ),
        "a host Bold joined a Roboto the application registered"
    );
}

/// A host face joins the bundled Roboto only in a width and style the bundle has, and
/// only once per source: a host Bold Italic or Bold Condensed stays out, since fontique
/// matches width and style before weight and would paint every such request in it,
/// and a Bold that a face before it in its source already brings stays out.
/// Fails if a face of another width or style joins, or if a collection file that
/// holds one weight twice joins.
#[cfg(feature = "bundled-fonts")]
#[test]
#[expect(
    clippy::disallowed_types,
    reason = "the feed's table type, keyed by family names that come from font files"
)]
fn a_host_face_joins_the_bundled_roboto_in_its_style_and_once() {
    use parley::fontique::Blob;

    let mut scratch = parley::fontique::Collection::new(parley::fontique::CollectionOptions {
        shared: false,
        system_fonts: false,
    });
    scratch.register_fonts(Blob::new(Arc::new(crate::fonts::ROBOTO_REGULAR)), None);
    let family = scratch
        .family_by_name("Roboto")
        .expect("the bundled face registers as Roboto");
    let held =
        std::collections::HashMap::from([("roboto".to_owned(), HeldFamily::of(family.fonts()))]);
    let face = |bytes: Vec<u8>| {
        let mut faces =
            read_faces(&HostData::Blob(Arc::new(bytes))).expect("the renamed face reads");
        assert_eq!(faces.len(), 1, "the probe holds one face");
        faces.remove(0)
    };
    let bold = face(renamed(PROBE_SANS, "Roboto", Some(700)));
    let bold_italic = face(italicized(renamed(PROBE_SANS, "Roboto", Some(700))));
    let bold_condensed = face(condensed(renamed(PROBE_SANS, "Roboto", Some(700))));
    assert_eq!(
        (
            bold_italic.attributes.style,
            bold_condensed.attributes.width
        ),
        (
            parley::fontique::FontStyle::Italic,
            parley::fontique::FontWidth::CONDENSED
        ),
        "fontique reads the patched faces as italic and as condensed"
    );
    assert!(
        !bold_condensed.joins(&held, &[]),
        "a host Bold Condensed joined the bundled Roboto, which holds no condensed face"
    );
    assert!(
        bold.joins(&held, &[]),
        "a host Bold did not join the bundled Roboto"
    );
    assert!(
        !bold_italic.joins(&held, &[]),
        "a host Bold Italic joined the bundled Roboto, which holds no italic"
    );
    let again = face(renamed(PROBE_SANS, "Roboto", Some(700)));
    assert!(
        !again.joins(&held, std::slice::from_ref(&bold)),
        "a second Bold in one source joined"
    );
}

/// A TrueType collection (`ttcf`, version 1.0) of `fonts`, each a single
/// TrueType face: their tables follow the header in order, each moved to a
/// four-byte boundary, and every table record points at its table's new place.
#[cfg(feature = "bundled-fonts")]
fn collection_file(fonts: &[Vec<u8>]) -> Vec<u8> {
    let be16 = |data: &[u8], at: usize| usize::from(u16::from_be_bytes([data[at], data[at + 1]]));
    let be32 = |data: &[u8], at: usize| {
        u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]) as usize
    };
    let count = u32::try_from(fonts.len()).expect("a few faces");
    let header = 12 + 4 * fonts.len();
    let directories: Vec<usize> = fonts.iter().map(|font| 12 + 16 * be16(font, 4)).collect();
    let mut out = Vec::new();
    out.extend_from_slice(b"ttcf");
    out.extend_from_slice(&0x0001_0000_u32.to_be_bytes());
    out.extend_from_slice(&count.to_be_bytes());
    let mut at = header;
    for directory in &directories {
        out.extend_from_slice(&u32::try_from(at).expect("a small file").to_be_bytes());
        at += directory;
    }
    for (font, directory) in fonts.iter().zip(&directories) {
        out.extend_from_slice(&font[..*directory]);
    }
    for (index, font) in fonts.iter().enumerate() {
        let start = header + directories[..index].iter().sum::<usize>();
        for table in 0..be16(font, 4) {
            let record = 12 + table * 16;
            let (offset, length) = (be32(font, record + 8), be32(font, record + 12));
            while out.len() % 4 != 0 {
                out.push(0);
            }
            let moved = u32::try_from(out.len()).expect("a small file");
            out[start + record + 8..start + record + 12].copy_from_slice(&moved.to_be_bytes());
            out.extend_from_slice(&font[offset..offset + length]);
        }
    }
    out
}

/// What [`a_host_face_joins_the_bundled_roboto_in_its_style_and_once`] asks of
/// a face alone, asked of the feed: a collection file holding two Bold faces,
/// and a host Bold Italic, each named Roboto, join neither collection
/// registration builds. "Roboto" measures "ABoo" at 700 as the bundled
/// Regular emboldened, and italic at 400 as on a bundled-only collection.
/// Fails if the feed judges a face against no earlier face of its source
/// (the file's first Bold then joins, and 700 measures in it), or if a Bold
/// Italic joins (fontique matches the style first, and italic 400 measures
/// in it).
#[cfg(feature = "bundled-fonts")]
#[test]
fn a_host_file_of_two_bolds_and_a_bold_italic_join_no_bundled_family() {
    use crate::typography::{FontStyle, FontWeight};

    let two_bolds = collection_file(&[
        renamed(PROBE_SANS, "Roboto", Some(700)),
        renamed(PROBE_MONO, "Roboto", Some(700)),
    ]);
    assert_eq!(
        read_faces(&HostData::Blob(Arc::new(two_bolds.clone())))
            .expect("the collection file reads")
            .len(),
        2,
        "fontique reads both faces of the collection file"
    );
    let source = |bytes: Vec<u8>| HostSource {
        data: HostData::Blob(Arc::new(bytes)),
        families: vec!["Roboto".to_owned()],
    };
    let host = HostFaces {
        sources: vec![
            source(two_bolds),
            source(italicized(renamed(PROBE_SANS, "Roboto", Some(700)))),
        ],
        sans_serif: "Roboto".to_owned(),
        serif: "Roboto".to_owned(),
        monospace: "Roboto".to_owned(),
        cursive: "Roboto".to_owned(),
        fantasy: "Roboto".to_owned(),
        chain: FallbackChain::from_lists(&["Roboto"], &[]),
        system: crate::SystemFallback::none("en-US"),
    };
    let bundled = FontCollection::new();
    let width = |fonts: &FontCollection, weight: FontWeight, style: FontStyle| {
        let style = TextStyle::new()
            .with_font_family_or_inherit(Some("Roboto".into()))
            .with_font_weight(weight)
            .with_font_style(style);
        let spans: Vec<(SharedText, Option<TextStyle>)> = vec![("ABoo".into(), Some(style))];
        TextContext::new(fonts)
            .shape(&ParagraphSpec {
                font_weight_adjustment: 0,
                spans: &spans,
                inline_boxes: &[],
                default_style: None,
                font_size: 20.0,
                max_width: None,
                min_width: 0.0,
                text_align: crate::typography::TextAlign::Start,
                line_height: None,
                language: None,
                direction: TextDirection::Ltr,
                max_lines: None,
                wrap: crate::typography::TextWrap::Wrap,
                overflow: TextOverflow::Visible,
                hyphens: crate::typography::Hyphens::Manual,
                word_break: crate::typography::WordBreak::Normal,
                indent: crate::typography::TextIndent::None,
                max_height: None,
            })
            .expect("valid fixture shapes")
            .metrics()
            .width
    };
    let mut failures = Vec::new();
    for registration in [Registration::Direct, Registration::TrialRead] {
        let fed = FontCollection(Arc::new(FontCollectionInner::build(
            Some(&host),
            registration,
        )));
        for (weight, style) in [
            (FontWeight::W700, FontStyle::Normal),
            (FontWeight::W400, FontStyle::Italic),
        ] {
            let (got, want) = (width(&fed, weight, style), width(&bundled, weight, style));
            if (got - want).abs() > 1e-6 {
                failures.push(format!(
                    "{registration:?} {style:?} at {weight:?}: {got} wide, bundled {want}"
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// A host face joins the bundled Roboto only at SemiBold or heavier with
/// a weight the bundle lacks, and only once per weight: a host whose
/// "Roboto" is another face at 300, 400, 500, 700 (twice, from two
/// files) and as a variable face is fed. "Roboto", sans-serif and a style
/// naming no family measure "ABoo" (the probe's letters) at 300, 400 and
/// 500 as on a bundled-only collection, and at 700 on the first host Bold,
/// not emboldened. Fails if a host face below SemiBold or the variable
/// copy joins (the light rows then measure in the host face), if the 700
/// face is skipped (700 then paints the bundled Regular emboldened), or if
/// the second Bold joins too (it is matched first and 700 measures in it).
#[cfg(feature = "bundled-fonts")]
#[test]
fn a_host_face_joins_a_bundled_family_with_a_weight_it_lacks() {
    use crate::typography::FontWeight;

    const PROBE_VARIABLE: &[u8] = include_bytes!("../../../assets/fonts/probe-variable-wght.ttf");
    let host = |sources: Vec<Vec<u8>>| HostFaces {
        sources: sources
            .into_iter()
            .map(|bytes| HostSource {
                data: HostData::Blob(Arc::new(bytes)),
                families: vec!["Roboto".to_owned()],
            })
            .collect(),
        sans_serif: "Roboto".to_owned(),
        serif: "Roboto".to_owned(),
        monospace: "Roboto".to_owned(),
        cursive: "Roboto".to_owned(),
        fantasy: "Roboto".to_owned(),
        chain: FallbackChain::from_lists(&["Roboto"], &[]),
        system: crate::SystemFallback::none("en-US"),
    };
    let every = host(vec![
        renamed(PROBE_SANS, "Roboto", Some(300)),
        renamed(PROBE_SANS, "Roboto", None),
        renamed(PROBE_SANS, "Roboto", Some(500)),
        renamed(PROBE_SANS, "Roboto", Some(700)),
        renamed(PROBE_MONO, "Roboto", Some(700)),
        renamed(PROBE_VARIABLE, "Roboto", None),
    ]);
    let first_bold = host(vec![renamed(PROBE_SANS, "Roboto", Some(700))]);
    let bundled = FontCollection::new();
    // (width, the weight synthetic bold adds to each run)
    let shape = |fonts: &FontCollection, family: Option<&str>, weight: FontWeight| {
        let style = TextStyle::new()
            .with_font_family_or_inherit(family.map(Into::into))
            .with_font_weight(weight);
        let spans: Vec<(SharedText, Option<TextStyle>)> = vec![("ABoo".into(), Some(style))];
        let layout = TextContext::new(fonts)
            .shape(&ParagraphSpec {
                font_weight_adjustment: 0,
                spans: &spans,
                inline_boxes: &[],
                default_style: None,
                font_size: 20.0,
                max_width: None,
                min_width: 0.0,
                text_align: crate::typography::TextAlign::Start,
                line_height: None,
                language: None,
                direction: TextDirection::Ltr,
                max_lines: None,
                wrap: crate::typography::TextWrap::Wrap,
                overflow: TextOverflow::Visible,
                hyphens: crate::typography::Hyphens::Manual,
                word_break: crate::typography::WordBreak::Normal,
                indent: crate::typography::TextIndent::None,
                max_height: None,
            })
            .expect("valid fixture shapes");
        let emboldened: Vec<u16> = layout
            .to_shaped()
            .runs()
            .map(|run| run.synthesis().embolden_weight)
            .collect();
        (layout.metrics().width, emboldened)
    };
    let mut failures = Vec::new();
    for registration in [Registration::Direct, Registration::TrialRead] {
        let build = |faces: &HostFaces| {
            FontCollection(Arc::new(FontCollectionInner::build(
                Some(faces),
                registration,
            )))
        };
        let (fed, one_bold) = (build(&every), build(&first_bold));
        for family in [Some("Roboto"), Some("sans-serif"), None] {
            for weight in [FontWeight::W300, FontWeight::W400, FontWeight::W500] {
                let (got, want) = (shape(&fed, family, weight), shape(&bundled, family, weight));
                if (got.0 - want.0).abs() > 1e-6 {
                    failures.push(format!(
                        "{registration:?} {family:?} at {weight:?}: {} wide, bundled {}",
                        got.0, want.0
                    ));
                }
            }
            let (host_bold, first, bundled_bold) = (
                shape(&fed, family, FontWeight::W700),
                shape(&one_bold, family, FontWeight::W700),
                shape(&bundled, family, FontWeight::W700),
            );
            if host_bold.1 != [0]
                || (host_bold.0 - first.0).abs() > 1e-6
                || (host_bold.0 - bundled_bold.0).abs() < 1e-3
            {
                failures.push(format!(
                    "{registration:?} {family:?} at 700: {} wide, emboldened by {:?}; \
                     the first host Bold is {} wide, the bundled Regular emboldened {}",
                    host_bold.0, host_bold.1, first.0, bundled_bold.0
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// Registration adds a face to the collection alone: measurement, paint
/// and carets all read the layout shaped on it. Driven on a host scan of
/// the test's own, over a database holding Roboto alone.
mod registration_contract {
    use super::FontCollection;
    use super::{PROBE_MONO, ROBOTO};
    use crate::text_layout::host::HostFonts;

    const PROBE: &str = "FLUI Probe Mono";

    fn host() -> HostFonts {
        let mut db = fontdb::Database::new();
        db.load_font_data(ROBOTO.to_vec());
        HostFonts::from_database(db, "en-US")
    }

    /// A face registered on a collection fed from a host scan reaches
    /// the collection, whose generation rises by one. Fails if
    /// registration skips the collection.
    fn a_registration_reaches_the_collection() {
        let fonts = FontCollection::with_host_fonts(&host());
        let before = fonts.generation();
        assert!(!fonts.holds(PROBE));

        assert_eq!(
            fonts.register_font(PROBE_MONO),
            Ok(()),
            "the probe face loads"
        );

        assert!(fonts.holds(PROBE), "the collection holds the face");
        assert_eq!(fonts.generation(), before + 1);
    }

    /// Bytes with no face are refused and move nothing. Fails if a
    /// refused registration bumps the generation, which would lay out
    /// every UI runtime's text again for nothing.
    fn bytes_with_no_face_are_refused() {
        let fonts = FontCollection::with_host_fonts(&host());
        let before = fonts.generation();

        for bytes in [&b"not a font"[..], &[]] {
            assert!(fonts.register_font(bytes).is_err());
            assert!(FontCollection::check_font(bytes).is_err());
        }

        assert_eq!(fonts.generation(), before);
    }

    /// The probe face with its `cmap` table hidden (its tag renamed in
    /// the table directory): it parses as a font, but fontique finds no
    /// family in it.
    fn probe_without_cmap() -> Vec<u8> {
        let mut bytes = PROBE_MONO.to_vec();
        let tables = usize::from(u16::from_be_bytes([bytes[4], bytes[5]]));
        let record = (0..tables)
            .map(|table| 12 + table * 16)
            .find(|&record| &bytes[record..record + 4] == b"cmap");
        assert!(record.is_some(), "the probe face has a cmap table");
        if let Some(record) = record {
            bytes[record] = b'z';
        }
        bytes
    }

    /// Bytes that parse as a font but hold no family the collection can
    /// measure are refused, by `check_font` too, and move nothing.
    fn bytes_with_no_family_are_refused() {
        let fonts = FontCollection::with_host_fonts(&host());
        let before = fonts.generation();
        let bytes = probe_without_cmap();

        assert!(FontCollection::check_font(&bytes).is_err());
        assert!(fonts.register_font(bytes).is_err());

        assert!(!fonts.holds(PROBE));
        assert_eq!(fonts.generation(), before);
    }

    /// A collection fed from no host scan registers too.
    fn a_bundled_only_collection_registers() {
        let fonts = FontCollection::new();

        assert_eq!(
            fonts.register_font(PROBE_MONO),
            Ok(()),
            "the probe face loads"
        );

        assert!(fonts.holds(PROBE));
        assert_eq!(fonts.generation(), 1);
    }

    #[test]
    fn registration_contract() {
        let cases: &[(&str, fn())] = &[
            (
                "a_registration_reaches_the_collection",
                a_registration_reaches_the_collection,
            ),
            (
                "bytes_with_no_face_are_refused",
                bytes_with_no_face_are_refused,
            ),
            (
                "bytes_with_no_family_are_refused",
                bytes_with_no_family_are_refused,
            ),
            (
                "a_bundled_only_collection_registers",
                a_bundled_only_collection_registers,
            ),
        ];
        let failed: Vec<&str> = cases
            .iter()
            .filter(|(_, case)| std::panic::catch_unwind(*case).is_err())
            .map(|(name, _)| *name)
            .collect();
        assert!(
            failed.is_empty(),
            "registration_contract: failing cases: {failed:?}"
        );
    }
}

/// The family rule (`resolve_families`) over what a collection holds,
/// and what it keeps out of a shaped run (ADR-0505).
mod family_resolution {
    use std::sync::Arc;

    use parley::fontique::{Blob, Collection, CollectionOptions};

    use super::ROBOTO;
    use super::{FontCollection, FontCollectionInner, Registration, TextContext};
    use crate::parley_text::{ParagraphSpec, holds_exactly};
    use crate::text_layout::fallback_chain::FallbackChain;
    use crate::text_layout::font_resolve::{Family, resolve_families};
    use crate::text_layout::host::{HostData, HostFaces, HostSource};
    use crate::typography::{FontFamilyName, SharedText, TextStyle};
    use flui_foundation::TextDirection;

    const MATERIAL_ICONS: &[u8] = include_bytes!("../../../assets/fonts/MaterialIcons-Regular.ttf");
    /// Maps only `U+0020`, at 1.3 em, as family `FLUI Decoy Emoji` with
    /// "Emoji" in its PostScript name (`tools/decoy-face/generate.py`).
    const DECOY_WIDE_SPACE: &[u8] = include_bytes!("../../../assets/fonts/decoy-wide-space.ttf");

    /// A collection holding exactly `faces`.
    fn holding(faces: &[&'static [u8]]) -> Collection {
        let mut collection = Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        });
        for bytes in faces {
            collection.register_fonts(Blob::new(Arc::new(*bytes)), None);
        }
        collection
    }

    fn chained(family: &str, chain: &[&str]) -> TextStyle {
        TextStyle::new()
            .with_font_family(family)
            .with_font_family_fallback(chain)
    }

    /// The families each style is shaped with, in order: those of its own name and its chain
    /// that are held or generic. A held family that sets no Latin (Material Icons) keeps its
    /// chain behind it, and so does a generic; absent names, and a held family spelled in
    /// another case, are left out. A style of which nothing is held has the sans-serif
    /// generic, and one that names no family has it ahead of its chain.
    fn a_style_resolves_by_the_family_rule() {
        let mut collection = holding(&[ROBOTO, MATERIAL_ICONS]);
        let (roboto, icons) = (
            FontFamilyName::from("Roboto"),
            FontFamilyName::from("Material Icons"),
        );
        let (roboto, icons) = (Family::Name(&roboto), Family::Name(&icons));
        let unnamed = TextStyle::new().with_font_family_fallback(["Absent", "Material Icons"]);
        let rows: [(TextStyle, &[Family<'_>]); 11] = [
            (TextStyle::default(), &[Family::SansSerif]),
            (unnamed, &[Family::SansSerif, icons]),
            (chained("Roboto", &[]), &[roboto]),
            (chained("roboto", &[]), &[Family::SansSerif]),
            (chained("material icons", &["Material Icons"]), &[icons]),
            (
                chained("CupertinoSystemText", &["-apple-system", "Material Icons"]),
                &[icons],
            ),
            (
                chained(
                    "CupertinoSystemText",
                    &["-apple-system", "monospace", "Roboto"],
                ),
                &[Family::Monospace, roboto],
            ),
            (
                chained("Nothing Carries This", &["system-ui"]),
                &[Family::SansSerif],
            ),
            (chained("Material Icons", &["Roboto"]), &[icons, roboto]),
            (
                chained("serif", &["Material Icons"]),
                &[Family::Serif, icons],
            ),
            (chained("Nothing Carries This", &["Roboto"]), &[roboto]),
        ];
        for (style, expected) in rows {
            let got: Vec<_> = resolve_families(
                style.font_family(),
                style.font_family_fallback().as_slice(),
                |name| holds_exactly(&mut collection, name),
            )
            .collect();
            assert_eq!(got, expected, "{style:?}");
        }
    }

    /// A style naming a family the collection lacks never takes its space
    /// from an emoji face (issue #927). On a collection fed from a host
    /// whose only listed fallback family is its emoji face (the host
    /// shape of issue #927), ahead of Roboto, `"Ao Bo"`
    /// styled `CupertinoSystemText` shapes letters and space in one face,
    /// the space under half an em. Fails if the family reaches Parley
    /// unresolved: Parley then walks the fallback order per cluster, and
    /// the space, which the decoy maps, lands in it at 1.3 em while the
    /// letters fall through to Roboto.
    fn a_missing_family_never_takes_its_space_from_an_emoji_face() {
        const SIZE: f32 = 32.0;
        let host = HostFaces {
            sources: vec![
                HostSource {
                    data: HostData::Blob(Arc::new(ROBOTO)),
                    families: vec!["Roboto".to_owned()],
                },
                HostSource {
                    data: HostData::Blob(Arc::new(DECOY_WIDE_SPACE)),
                    families: vec!["FLUI Decoy Emoji".to_owned()],
                },
            ],
            sans_serif: "Roboto".to_owned(),
            serif: "Roboto".to_owned(),
            monospace: "Roboto".to_owned(),
            cursive: "Roboto".to_owned(),
            fantasy: "Roboto".to_owned(),
            chain: FallbackChain::from_lists(&["FLUI Decoy Emoji"], &[]),
            system: crate::SystemFallback::none("en-US"),
        };
        let fonts = FontCollection(Arc::new(FontCollectionInner::build(
            Some(&host),
            Registration::Direct,
        )));
        let style = TextStyle::new().with_font_family("CupertinoSystemText");
        let spans: Vec<(SharedText, Option<TextStyle>)> = vec![("Ao Bo".into(), Some(style))];
        let paragraph = TextContext::new(&fonts)
            .shape(&ParagraphSpec {
                font_weight_adjustment: 0,
                spans: &spans,
                inline_boxes: &[],
                default_style: None,
                font_size: SIZE,
                max_width: None,
                min_width: 0.0,
                text_align: crate::typography::TextAlign::Start,
                line_height: None,
                language: None,
                direction: TextDirection::Ltr,
                max_lines: None,
                wrap: crate::typography::TextWrap::Wrap,
                overflow: crate::typography::TextOverflow::Visible,
                hyphens: crate::typography::Hyphens::Manual,
                word_break: crate::typography::WordBreak::Normal,
                indent: crate::typography::TextIndent::None,
                max_height: None,
            })
            .expect("valid fixture shapes")
            .to_shaped();
        let glyphs: Vec<_> = paragraph
            .runs()
            .flat_map(|run| {
                let face = run.face().key();
                run.glyphs().iter().map(move |glyph| (face, *glyph))
            })
            .collect();
        assert_eq!(glyphs.len(), 5, "one glyph per character: {glyphs:?}");
        assert!(
            glyphs
                .iter()
                .all(|(face, glyph)| glyph.id != 0 && *face == glyphs[0].0),
            "letters and space shape in one face, none as .notdef: {glyphs:?}"
        );
        let space_em = (glyphs[3].1.x - glyphs[2].1.x) / SIZE;
        assert!(
            space_em < 0.5,
            "a space of {space_em} em is a foreign face's advance, not a text face's"
        );
    }

    #[test]
    fn family_resolution() {
        let cases: &[(&str, fn())] = &[
            (
                "a_style_resolves_by_the_family_rule",
                a_style_resolves_by_the_family_rule,
            ),
            (
                "a_missing_family_never_takes_its_space_from_an_emoji_face",
                a_missing_family_never_takes_its_space_from_an_emoji_face,
            ),
        ];
        let failed: Vec<&str> = cases
            .iter()
            .filter(|(_, case)| std::panic::catch_unwind(*case).is_err())
            .map(|(name, _)| *name)
            .collect();
        assert!(
            failed.is_empty(),
            "family_resolution: failing cases: {failed:?}"
        );
    }
}

/// A Han character is drawn in a face of its text's language, and in the host's where the text says
/// none or what it says leaves it to the host, however the collection learned of the host: built from
/// it, fed from it, or told later that it changed.
#[test]
fn a_han_character_is_drawn_in_a_face_of_its_language() {
    use crate::testing::font_file::font_drawing;
    use crate::text_layout::fallback_tables::{HOST, Han, han};
    use crate::text_layout::host::HostFonts;
    use crate::text_layout::system_fallback::SystemFallback;
    use crate::typography::TextLanguage;

    const COUNTRY: char = '\u{56fd}';
    let family = |language: Han| {
        *han(HOST, language)
            .first()
            .expect("the platform tests run on names Han faces")
    };
    let host = |locale: &str| {
        let mut db = fontdb::Database::new();
        for language in Han::ALL {
            db.load_font_data(font_drawing(COUNTRY, family(language), Vec::new()));
        }
        HostFonts::from_database(db, locale)
    };
    let face = |fonts: &FontCollection, language: Option<&str>, named: Option<Han>| {
        let named = named.map(|named| TextStyle::new().with_font_family(family(named)));
        let spans = [(SharedText::from(COUNTRY.to_string()), named)];
        let language = language.map(|tag| tag.parse::<TextLanguage>().expect("a valid tag"));
        let spec = ParagraphSpec::new(&spans, 16.0, TextDirection::Ltr).language(language);
        let laid = TextContext::new(fonts).shape(&spec).expect("shapes");
        let shaped = laid.to_shaped();
        let run = shaped.runs().next().expect("one run");
        assert_ne!(run.glyphs()[0].id, 0, "{language:?} draws the character");
        run.face().key()
    };
    let check = |name: &str, fonts: &FontCollection, own: Han, rows: &[(Option<&str>, Han)]| {
        for (tag, expected) in [(None, own), (Some("en"), own), (Some("fr-CA"), own)]
            .iter()
            .chain(rows)
        {
            let of = |named| face(fonts, None, Some(named));
            let drawn = face(fonts, *tag, None);
            let found = Han::ALL.into_iter().find(|named| of(*named) == drawn);
            assert_eq!(found, Some(*expected), "{name}: {tag:?}");
        }
    };
    let in_taiwan = [
        (Some("ja-JP"), Han::Jp),
        (Some("ko"), Han::Kr),
        (Some("zh"), Han::Tw),
        (Some("zh-Hant"), Han::Tw),
        (Some("zh-CN"), Han::Sc),
        (Some("zh-HK"), Han::Hk),
    ];
    let built = FontCollection::with_host_fonts(&host("zh-TW"));
    check("built", &built, Han::Tw, &in_taiwan);

    let (fonts, feed) = FontCollection::with_host_feed();
    let mut order = feed.with_host(host("zh-TW")).run();
    check("fed", &fonts, Han::Tw, &in_taiwan);

    for (locale, own, chinese, traditional) in [
        ("de-DE", Han::Sc, Han::Sc, Han::Tw),
        ("zh-HK", Han::Hk, Han::Hk, Han::Hk),
        ("ja-JP", Han::Jp, Han::Sc, Han::Tw),
        ("zh-TW", Han::Tw, Han::Tw, Han::Tw),
    ] {
        assert!(order.set_system_fallback(&SystemFallback::none(locale)));
        let rows = [
            (Some("ja"), Han::Jp),
            (Some("zh"), chinese),
            (Some("zh-Hant"), traditional),
            (Some("zh-Hans"), Han::Sc),
        ];
        check(locale, &fonts, own, &rows);
    }
}

/// Tables that make a font a colour one: any of them does.
fn colour_tables() -> Vec<([u8; 4], Vec<u8>)> {
    vec![(*b"COLR", vec![0; 14]), (*b"CPAL", vec![0; 12])]
}

/// The glyph and the face `character` is drawn with in a text of `language`, whose style names
/// `family` alone, or none.
fn drawn_with(
    fonts: &FontCollection,
    character: char,
    family: Option<&str>,
    language: Option<&str>,
) -> (u16, crate::glyphs::FaceKey) {
    let style = family.map(|family| TextStyle::new().with_font_family(family));
    let spans = [(SharedText::from(character.to_string()), style)];
    let language = language.map(|tag| {
        tag.parse::<crate::typography::TextLanguage>()
            .expect("a valid tag")
    });
    let spec = ParagraphSpec::new(&spans, 16.0, TextDirection::Ltr).language(language);
    let laid = TextContext::new(fonts).shape(&spec).expect("shapes");
    let shaped = laid.to_shaped();
    let run = shaped.runs().next().expect("one run");
    (run.glyphs()[0].id, run.face().key())
}

/// A character no other face has is drawn in the face an application registered, in a text that
/// names no family and in any language, whether the host's faces came before it or after, and
/// once the order was written for another locale. So is an emoji that is text unless a selector
/// follows it, in a colour face. A private character is drawn only for a text that names its face.
#[test]
fn a_registered_face_draws_what_no_other_has() {
    use crate::testing::font_file::font_drawing;
    use crate::text_layout::host::HostFonts;
    use crate::text_layout::system_fallback::SystemFallback;

    const HAN: char = '\u{56fd}';
    const THAI: char = '\u{e01}';
    const ARABIC: char = '\u{628}';
    const EMOJI: char = '\u{2728}';
    const TEXT_EMOJI: char = '\u{2708}';
    const ICON: char = '\u{e87d}';
    const COLOUR_ICON: char = '\u{e001}';
    let register = |fonts: &FontCollection| {
        for (character, extra) in [
            (HAN, Vec::new()),
            (THAI, Vec::new()),
            (ARABIC, Vec::new()),
            (EMOJI, colour_tables()),
            (TEXT_EMOJI, colour_tables()),
        ] {
            let family = format!("Shipped {}", u32::from(character));
            fonts
                .register_font(font_drawing(character, &family, extra))
                .expect("a face");
        }
        fonts.register_font(MATERIAL_ICONS).expect("a face");
        fonts
            .register_font(font_drawing(COLOUR_ICON, "Colour Icon", colour_tables()))
            .expect("a face");
    };
    let check = |fonts: &FontCollection, name: &str| {
        for language in [None, Some("ja"), Some("zh-TW"), Some("fa")] {
            for character in [HAN, THAI, ARABIC, EMOJI, TEXT_EMOJI] {
                let (glyph, _) = drawn_with(fonts, character, None, language);
                assert_ne!(glyph, 0, "{name}: {character:?} in {language:?}");
            }
            for (icon, family) in [(ICON, "Material Icons"), (COLOUR_ICON, "Colour Icon")] {
                let (glyph, _) = drawn_with(fonts, icon, None, language);
                assert_eq!(glyph, 0, "{name}: an icon is asked for by its family");
                let (glyph, _) = drawn_with(fonts, icon, Some(family), language);
                assert_ne!(glyph, 0, "{name}: {family} draws its icon");
            }
        }
    };
    let host = |locale: &str| HostFonts::from_database(fontdb::Database::new(), locale);

    let fonts = FontCollection::new();
    for character in [HAN, THAI, ARABIC, EMOJI, TEXT_EMOJI] {
        let (glyph, _) = drawn_with(&fonts, character, None, None);
        assert_eq!(glyph, 0, "premise: no bundled face has {character:?}");
    }
    register(&fonts);
    check(&fonts, "bundled");

    let (fonts, feed) = FontCollection::with_host_feed();
    register(&fonts);
    let mut order = feed.with_host(host("en-US")).run();
    check(&fonts, "registered, then fed");
    order.set_system_fallback(&SystemFallback::none("ja-JP"));
    check(&fonts, "another locale");

    let fonts = FontCollection::with_host_fonts(&host("en-US"));
    register(&fonts);
    check(&fonts, "fed, then registered");
}

/// A colour face is walked first for an emoji and after every other registered face for a text,
/// whichever was registered first: an emoji font has the digits too.
#[test]
fn a_registered_colour_face_leads_for_emoji_alone() {
    use crate::testing::font_file::font_drawing;

    const EMOJI: char = '\u{2728}';
    const HAN: char = '\u{56fd}';
    for colour_first in [true, false] {
        let fonts = FontCollection::new();
        for colour in [colour_first, !colour_first] {
            for character in [EMOJI, HAN] {
                let (family, extra) = if colour {
                    (format!("Colour {character}"), colour_tables())
                } else {
                    (format!("Plain {character}"), Vec::new())
                };
                fonts
                    .register_font(font_drawing(character, &family, extra))
                    .expect("a face");
            }
        }
        for (character, expected) in [(EMOJI, "Colour"), (HAN, "Plain")] {
            let expected = format!("{expected} {character}");
            assert_eq!(
                drawn_with(&fonts, character, None, None),
                drawn_with(&fonts, character, Some(&expected), None),
                "{expected}, the colour ones registered first: {colour_first}"
            );
        }
    }
}

/// The families of one file are walked in the order of its faces, on every run.
#[test]
fn a_file_of_several_families_is_walked_in_its_order() {
    use crate::testing::font_file::font_drawing;

    const HAN: char = '\u{56fd}';
    let families = ["One", "Two", "Three", "Four", "Five", "Six"];
    let file = collection_file(&families.map(|family| font_drawing(HAN, family, Vec::new())));
    for _ in 0..8 {
        let fonts = FontCollection::new();
        fonts.register_font(file.clone()).expect("faces");
        assert_eq!(
            drawn_with(&fonts, HAN, None, None),
            drawn_with(&fonts, HAN, Some("One"), None)
        );
    }
}

/// For an emoji a registered colour face comes after the host's colour faces and before the faces
/// of the common list, whichever came first and once the order is written again.
#[test]
fn a_registered_colour_face_is_walked_between_the_hosts_lists() {
    use crate::testing::font_file::font_drawing;
    use crate::text_layout::fallback_tables::{HOST, common, emoji};
    use crate::text_layout::host::HostFonts;
    use crate::text_layout::system_fallback::SystemFallback;

    const EMOJI: char = '\u{2728}';
    let colour = emoji(HOST).first().expect("a colour face of the platform");
    let plain = common(HOST)
        .iter()
        .find(|name| !emoji(HOST).contains(name))
        .expect("a common face of the platform");
    let register = |fonts: &FontCollection| {
        fonts
            .register_font(font_drawing(EMOJI, "Shipped", colour_tables()))
            .expect("a face");
    };
    for (hosts, expected) in [(vec![*plain], "Shipped"), (vec![*plain, *colour], *colour)] {
        let host = || {
            let mut db = fontdb::Database::new();
            for name in &hosts {
                let extra = if name == colour {
                    colour_tables()
                } else {
                    Vec::new()
                };
                db.load_font_data(font_drawing(EMOJI, name, extra));
            }
            HostFonts::from_database(db, "en-US")
        };
        let check = |fonts: &FontCollection, name: &str| {
            assert_eq!(
                drawn_with(fonts, EMOJI, None, None),
                drawn_with(fonts, EMOJI, Some(expected), None),
                "{hosts:?}, {name}"
            );
        };
        let (fonts, feed) = FontCollection::with_host_feed();
        register(&fonts);
        let mut order = feed.with_host(host()).run();
        check(&fonts, "registered, then fed");
        order.set_system_fallback(&SystemFallback::none("ja-JP"));
        check(&fonts, "another locale");
        let generation = fonts.generation();
        assert!(!order.set_system_fallback(&SystemFallback::none("ja-JP")));
        assert_eq!(fonts.generation(), generation, "the same order is no news");

        let fonts = FontCollection::with_host_fonts(&host());
        register(&fonts);
        check(&fonts, "fed, then registered");
    }
}

/// The host's face for a character is tried before a registered one, whichever came first.
#[test]
fn a_registered_face_is_walked_after_the_hosts() {
    use crate::testing::font_file::font_drawing;
    use crate::text_layout::fallback_tables::{HOST, Han, han};
    use crate::text_layout::host::HostFonts;

    const HAN: char = '\u{56fd}';
    let hosts = *han(HOST, Han::Sc)
        .first()
        .expect("the platform tests run on names Han faces");
    let host = || {
        let mut db = fontdb::Database::new();
        db.load_font_data(font_drawing(HAN, hosts, Vec::new()));
        HostFonts::from_database(db, "en-US")
    };
    let shipped = || font_drawing(HAN, "Shipped", Vec::new());
    let face = |fonts: &FontCollection, family: Option<&str>| {
        let style = family.map(|family| TextStyle::new().with_font_family(family));
        let spans = [(SharedText::from(HAN.to_string()), style)];
        let spec = ParagraphSpec::new(&spans, 16.0, TextDirection::Ltr);
        let laid = TextContext::new(fonts).shape(&spec).expect("shapes");
        let shaped = laid.to_shaped();
        shaped.runs().next().expect("one run").face().key()
    };

    let (registered_first, feed) = FontCollection::with_host_feed();
    registered_first.register_font(shipped()).expect("a face");
    let own = face(&registered_first, None);
    assert_eq!(own, face(&registered_first, Some("Shipped")));
    feed.with_host(host()).run();
    let fed_first = FontCollection::with_host_fonts(&host());
    fed_first.register_font(shipped()).expect("a face");

    for fonts in [registered_first, fed_first] {
        assert_eq!(face(&fonts, None), face(&fonts, Some(hosts)));
        assert_ne!(face(&fonts, None), face(&fonts, Some("Shipped")));
    }
}
