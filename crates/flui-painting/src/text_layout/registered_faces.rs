//! The faces an application registered, last in the walk past a style's families.

use parley::fontique::{
    Blob, Collection, FallbackKey, FamilyId, FontInfo, FontInfoOverride, GenericFamily, Script,
    UnicodeRangeSet,
};

#[expect(
    clippy::disallowed_types,
    reason = "the feed's thread and the thread that registers a face write one list; on the text path only for characters no face was written for (ADR-0644 §3)"
)]
use flui_foundation::sync::CrossThreadMutex;

use super::fallback_chain::{HANI, extend_once, has_colour_tables, set_fallbacks};

/// The one writer of the two lists of a collection every walk comes to, the default one of Han
/// characters and the emoji generic: what the platform and FLUI's tables put in them, and the
/// families an application registered. So a text of any language draws a character nothing before
/// them has in one of these.
///
/// fontique walks the default list of Han characters after the list of any other script
/// (`Query::set_fallbacks`), so one list stands for the 170 of its scripts. That is a workaround
/// of its own for punctuation, not a promise; `a_registered_face_draws_what_no_other_has` fails
/// where an upgrade ends it.
#[expect(
    clippy::disallowed_types,
    reason = "taken by a registration, by an install of the fallback order, and by a text that holds characters no face was written for (ADR-0644 §3)"
)]
#[derive(Debug, Default)]
pub(crate) struct RegisteredFaces(CrossThreadMutex<Lists>);

/// What the two lists are made of. The lock is held as one is written: an install and a
/// registration that meet leave a list with both.
#[derive(Debug, Default)]
struct Lists {
    /// The registered families without colour glyph tables, in the order of registration.
    text: Vec<FamilyId>,
    /// Those with them, likewise.
    colour: Vec<FamilyId>,
    /// The default Han list without the registered families, once one of the two is known.
    han: Option<Vec<FamilyId>>,
    emoji: Option<Emoji>,
    /// The faces the host draws (ADR-0644), past all others: of text, and of emoji.
    drawn_text: Vec<FamilyId>,
    drawn_emoji: Vec<FamilyId>,
}

/// The emoji generic without the registered families.
#[derive(Debug, Default)]
struct Emoji {
    /// The platform's colour faces.
    colour: Vec<FamilyId>,
    /// The faces walked after every colour face: a text face may draw an emoji in one colour.
    common: Vec<FamilyId>,
}

impl RegisteredFaces {
    /// Adds the families a registration of `font` put into `collection`, with their faces, as the
    /// last to draw what no other family has.
    pub(crate) fn add(
        &self,
        collection: &mut Collection,
        font: Blob<u8>,
        families: Vec<(FamilyId, Vec<FontInfo>)>,
    ) {
        let families = without_private_characters(collection, font, families);
        let mut lists = self.0.lock();
        let lists = &mut *lists;
        for (family, faces) in &families {
            let is_colour = faces.iter().any(has_colour_tables);
            let list = if is_colour {
                &mut lists.colour
            } else {
                &mut lists.text
            };
            extend_once(list, [family]);
        }
        lists.know_the_order(collection);
        lists.write_han(collection);
        lists.write_emoji(collection);
    }

    /// Makes `text` and `emoji` the faces the host draws, after all but the emoji in one colour of a text face.
    pub(crate) fn set_drawn(
        &self,
        collection: &mut Collection,
        text: Vec<FamilyId>,
        emoji: Vec<FamilyId>,
    ) {
        let mut lists = self.0.lock();
        let lists = &mut *lists;
        lists.know_the_order(collection);
        lists.drawn_text = text;
        lists.drawn_emoji = emoji;
        lists.write_han(collection);
        lists.write_emoji(collection);
    }

    /// Makes `families` the default list of `script`, and returns whether that was another.
    pub(crate) fn set_default(
        &self,
        collection: &mut Collection,
        script: Script,
        families: &[FamilyId],
    ) -> bool {
        if script != HANI {
            return set_fallbacks(collection, FallbackKey::new(script, None), families);
        }
        let mut lists = self.0.lock();
        lists.han = Some(families.to_vec());
        lists.write_han(collection)
    }

    /// Makes the emoji generic the colour faces `colour`, then `common`, and returns whether that
    /// was another.
    pub(crate) fn set_emoji(
        &self,
        collection: &mut Collection,
        colour: Vec<FamilyId>,
        common: Vec<FamilyId>,
    ) -> bool {
        let mut lists = self.0.lock();
        lists.emoji = Some(Emoji { colour, common });
        lists.write_emoji(collection)
    }
}

impl Lists {
    /// Takes the two lists as `collection` has them, where nothing has told what they are.
    fn know_the_order(&mut self, collection: &mut Collection) {
        self.han.get_or_insert_with(|| {
            let key = FallbackKey::new(HANI, None);
            collection.fallback_families(key).collect::<Vec<FamilyId>>()
        });
        self.emoji.get_or_insert_with(|| Emoji {
            colour: Vec::new(),
            common: collection.generic_families(GenericFamily::Emoji).collect(),
        });
    }

    /// A colour face comes after every other, since it may have the spaces and digits of a text;
    /// it draws the emoji that are text where no variation selector says otherwise.
    fn write_han(&self, collection: &mut Collection) -> bool {
        let mut families = self.han.clone().unwrap_or_default();
        let registered = self.text.iter().chain(&self.colour);
        let drawn = self.drawn_text.iter().chain(&self.drawn_emoji);
        extend_once(&mut families, registered.chain(drawn));
        set_fallbacks(collection, FallbackKey::new(HANI, None), &families)
    }

    fn write_emoji(&self, collection: &mut Collection) -> bool {
        let generic = GenericFamily::Emoji;
        let Some(Emoji { colour, common }) = &self.emoji else {
            return false;
        };
        let mut families = colour.clone();
        let drawn = self.drawn_emoji.iter();
        extend_once(&mut families, self.colour.iter().chain(drawn).chain(common));
        let is_another = !collection
            .generic_families(generic)
            .eq(families.iter().copied());
        if is_another {
            collection.set_generic_families(generic, families.into_iter());
        }
        is_another
    }
}

/// The families to walk past a style's own for `families`, all those `font` has: the same faces, not
/// to be chosen for a private character.
///
/// Such a character means something in the face that defines it alone. An icon whose face is absent
/// stays `.notdef` (ADR-0397), where another registered icon face would draw a picture of its own.
/// A family the text names draws them, so the range is of a second family of the same faces.
fn without_private_characters(
    collection: &mut Collection,
    font: Blob<u8>,
    mut families: Vec<(FamilyId, Vec<FontInfo>)>,
) -> Vec<(FamilyId, Vec<FontInfo>)> {
    if let [(family, _)] = families.as_slice()
        && let Some(name) = collection.family_name(*family)
    {
        // No style names it: a font's own name holds no such character.
        let name = format!("{name}\u{0} past a style's families");
        let named = UnicodeRangeSet::new([0..=0xdfff, 0xf900..=0xe_ffff]);
        let second = FontInfoOverride {
            family_name: Some(&name),
            unicode_range: Some(&named),
            ..FontInfoOverride::default()
        };
        return collection.register_fonts(font, Some(second));
    }
    // Under one name, a family of the file without the weight a text asks for would give way to one
    // that has it. fontique tells the families in no order, so they go by their faces.
    families.sort_by_key(|(_, faces)| faces.iter().map(FontInfo::index).min());
    families
}
