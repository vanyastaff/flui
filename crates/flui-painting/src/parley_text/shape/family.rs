//! The font families a span is shaped with, as Parley takes them.

use std::borrow::Cow;

use parley::fontique::{Collection, FamilyId};
use parley::style::{FontFamily, FontFamilyName, GenericFamily, StyleProperty};
use smallvec::SmallVec;

use super::Unpainted;
use crate::display_list::{GenericFamily as Generic, ShapedFamily};
use crate::text_layout::font_resolve::{Family, resolve_families};
use crate::typography::TextStyle;

/// The families text styled `style`, merged over its ancestors, is shaped with, in order
/// (`resolve_families`).
pub(super) fn families_of<'a, 'c>(
    collection: &'c mut Collection,
    style: Option<&'a TextStyle>,
) -> impl Iterator<Item = Family<'a>> + use<'a, 'c> {
    let requested = style.and_then(TextStyle::font_family);
    let fallback = style.map(|style| style.font_family_fallback().as_slice());
    resolve_families(requested, fallback.unwrap_or_default(), |name| {
        holds_exactly(collection, name)
    })
}

/// The families of [`families_of`] as Parley takes them: each cluster is set in the first that maps
/// it, so a listed family supplies the glyphs those before it lack, and only then in one of the
/// collection's fallback order, which a collection fed from the host takes from FLUI's lists for it
/// (`FontCollection::with_host_fonts`).
///
/// A family that adds no face is left out: a name given twice, or a generic bound to families
/// the list has.
pub(super) fn family<'a>(
    collection: &mut Collection,
    style: Option<&'a TextStyle>,
) -> StyleProperty<'a, Unpainted> {
    let families: SmallVec<[Family<'a>; 4]> = families_of(collection, style).collect();
    let mut faces: SmallVec<[FamilyId; 4]> = SmallVec::new();
    let mut names: SmallVec<[FontFamilyName<'a>; 1]> = SmallVec::new();
    for family in families {
        let held = faces.len();
        let name = match family {
            Family::Name(name) => {
                if let Some(id) = collection.family_id(name)
                    && !faces.contains(&id)
                {
                    faces.push(id);
                }
                FontFamilyName::Named(Cow::Borrowed(name.as_str()))
            }
            generic => {
                let generic = generic_of(&generic);
                for id in collection.generic_families(generic) {
                    if !faces.contains(&id) {
                        faces.push(id);
                    }
                }
                FontFamilyName::Generic(generic)
            }
        };
        if faces.len() > held || names.is_empty() {
            names.push(name);
        }
    }
    StyleProperty::FontFamily(match names.into_inner() {
        Ok([only]) => FontFamily::Single(only),
        Err(names) => FontFamily::List(Cow::Owned(names.into_vec())),
    })
}

/// `family` as Parley names a generic one.
pub(super) fn generic_of(family: &Family<'_>) -> GenericFamily {
    match family {
        Family::Serif => GenericFamily::Serif,
        Family::Cursive => GenericFamily::Cursive,
        Family::Fantasy => GenericFamily::Fantasy,
        Family::Monospace => GenericFamily::Monospace,
        Family::SansSerif | Family::Name(_) => GenericFamily::SansSerif,
    }
}

impl ShapedFamily {
    /// The first family text styled `style` is shaped with ([`families_of`]).
    pub(super) fn of(collection: &mut Collection, style: Option<&TextStyle>) -> Self {
        let first = families_of(collection, style).next();
        Self::Generic(match first.unwrap_or(Family::SansSerif) {
            Family::Name(name) => return Self::Named(name.clone()),
            Family::Serif => Generic::Serif,
            Family::SansSerif => Generic::SansSerif,
            Family::Cursive => Generic::Cursive,
            Family::Fantasy => Generic::Fantasy,
            Family::Monospace => Generic::Monospace,
        })
    }
}

/// Whether `collection` holds a family spelled exactly `name`.
///
/// fontique looks family names up without regard to case; the rule asks for
/// the exact spelling, as fontdb matches names, so a
/// style naming `"segoe ui"` degrades to the sans-serif generic rather than
/// shaping in Segoe UI on one host and in the generic's family on another.
pub(crate) fn holds_exactly(collection: &mut Collection, name: &str) -> bool {
    collection
        .family_id(name)
        .and_then(|id| collection.family_name(id))
        .is_some_and(|held| held == name)
}
