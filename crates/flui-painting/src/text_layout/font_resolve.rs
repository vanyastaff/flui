//! Choosing the font families a `TextStyle` is shaped with, so the shaper is
//! never handed a family the collection does not hold.
//!
//! # The failure this prevents
//!
//! An emoji face ends up shaping the SPACE of an otherwise ordinary Latin run,
//! at roughly 1.24 em instead of 0.25 — letters correct, word gaps four times
//! too wide. A family the collection lacks sends every cluster down the
//! collection's fallback order; the letters are absent from an emoji face
//! listed early in it and move on, the space is present in it and stays.
//!
//! Two rules close it:
//!
//! * [`resolve_families`] leaves out a named family the collection lacks, and
//!   degrades a style none of whose names is held to [`Family::SansSerif`]: the
//!   Parley path is handed held families and generics, never an absent name.
//!   This is the Cupertino path, whose roles all name `CupertinoSystemText`
//!   — a family the platform aliases to San Francisco and that exists
//!   nowhere else.
//! * [`bind_generic_families`] points the five generic names of a host scan
//!   at families it found that can set Latin text, so that degrade lands on
//!   a text face. A generic already naming a found family is kept.

use crate::typography::FontFamilyName;

use super::fallback_tables;

/// A family a style resolves to: a name the collection holds, or a CSS
/// generic, whose binding in the collection applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Family<'a> {
    /// A family the style names and the collection holds, spelled as both spell it: the
    /// style's own name, so a span shaped in it shares that name instead of copying it.
    Name(&'a FontFamilyName),
    /// The `serif` generic.
    Serif,
    /// The `sans-serif` generic.
    SansSerif,
    /// The `cursive` generic.
    Cursive,
    /// The `fantasy` generic.
    Fantasy,
    /// The `monospace` generic.
    Monospace,
}

/// Maps a family name written in a `TextStyle` to a CSS generic, if it names
/// one.
fn generic_family(name: &str) -> Option<Family<'static>> {
    match name {
        "serif" | "Serif" => Some(Family::Serif),
        "sans-serif" | "SansSerif" | "sans" => Some(Family::SansSerif),
        "monospace" | "Monospace" | "mono" => Some(Family::Monospace),
        "cursive" | "Cursive" => Some(Family::Cursive),
        "fantasy" | "Fantasy" => Some(Family::Fantasy),
        _ => None,
    }
}

/// Whether any face in `db` carries `family` as one of its family names.
fn database_carries(db: &fontdb::Database, family: &str) -> bool {
    db.faces()
        .any(|face| face.families.iter().any(|(name, _)| name == family))
}

/// Points every generic family name of a host scan at a family it carries.
///
/// Idempotent and monotone: a generic whose configured name is already
/// carried is left alone, so a generic that points somewhere valid is never
/// moved.
///
/// Binds nothing when the database holds no face that can render Latin at
/// all — an empty database, or one carrying only, say, Khmer serif faces.
/// The generics then keep naming families the database does not have, and
/// the collection's own binding stands.
///
/// # Where the candidates come from
///
/// Sans and monospace draw from the platform's common fallback list
/// (`fallback_tables::common`), split by each face's `monospaced` flag
/// rather than by guessing from names. Serif, cursive and fantasy have no
/// entry in that list on any platform, so they degrade to the sans-serif
/// choice.
///
/// Average and worst case O(faces × candidates): one pass per generic, and
/// both counts are bounded by the installed font set.
pub(crate) fn bind_generic_families(db: &mut fontdb::Database) {
    use fontdb::Family as Generic;

    let sans = pick_family(db, false);
    let mono = pick_family(db, true).or_else(|| sans.clone());

    // `set_*_family` takes the name by value, and each generic needs its own
    // copy, so the clones are the API's price rather than avoidable churn.
    if let Some(sans) = sans {
        if !database_carries(db, db.family_name(&Generic::SansSerif)) {
            db.set_sans_serif_family(sans.clone());
        }
        if !database_carries(db, db.family_name(&Generic::Serif)) {
            db.set_serif_family(sans.clone());
        }
        if !database_carries(db, db.family_name(&Generic::Cursive)) {
            db.set_cursive_family(sans.clone());
        }
        if !database_carries(db, db.family_name(&Generic::Fantasy)) {
            db.set_fantasy_family(sans);
        }
    }
    if let Some(mono) = mono
        && !database_carries(db, db.family_name(&Generic::Monospace))
    {
        db.set_monospace_family(mono);
    }
}

/// Whether `id` can render basic Latin text — the property a generic family
/// has to have, tested by asking the face rather than by matching its name.
///
/// This is what keeps an emoji, symbols or icon face out of the generic
/// bindings: no name pattern identifies an application's private icon font,
/// and coverage of `'A'` and `' '` is the actual requirement.
///
/// Reached only while binding the generics, never per shaped run — but it is
/// not cheap: `fontdb::with_face_data` opens, maps and parses the file on
/// every call with no cache of its own, and the cost is candidates × faces.
/// That is why [`pick_family`] puts every cheaper discriminator ahead of it.
fn can_render_latin(db: &fontdb::Database, id: fontdb::ID) -> bool {
    use skrifa::MetadataProvider;

    db.with_face_data(id, |data, index| {
        let font = skrifa::FontRef::from_index(data, index).ok()?;
        let charmap = font.charmap();
        let maps = |ch: char| {
            charmap
                .map(ch)
                .is_some_and(|gid| gid != skrifa::GlyphId::NOTDEF)
        };
        Some(maps('A') && maps(' '))
    }) == Some(Some(true))
}

/// The family a generic should point at: the first entry of the platform's
/// common list `db` carries that matches `want_monospace` **and can render
/// Latin text**, else any such family in the database.
///
/// # Why the Latin check is not optional
///
/// The common list is a *glyph-coverage* list, not a table of generic
/// families — its unix tail is `Noto Sans Symbols`, `Noto Sans Symbols2`,
/// `Noto Color Emoji`. Taking its first carried entry verbatim binds
/// monospace to Noto Color Emoji, which reports `monospaced == true`, and
/// sans-serif to a symbols font. Both were measured.
///
/// The coverage test excludes the faces that produce the *space* defect — the
/// ones carrying `' '` but no letters. It does **not** rank typefaces:
/// `Noto Sans Symbols` carries both `'A'` and `' '`, so a database holding it
/// and no earlier list entry still binds sans-serif to it even when a better
/// text family sits alongside. The consequence there is an odd but readable
/// typeface, not the defect.
///
/// # Where the last resort applies
///
/// The common list is empty on Android and wasm, so there the last-resort
/// branch is the only path: the first face in database order that can
/// render Latin — arbitrary, but bounded to a face that can draw text.
fn pick_family(db: &fontdb::Database, want_monospace: bool) -> Option<String> {
    // Predicate order is load-bearing, not just tidy: `can_render_latin` opens,
    // maps and parses the face file on every call and `fontdb` caches none of
    // it, so it runs LAST — after the `monospaced` flag, and in the candidate
    // loop after the family-name compare. Measured against a 466-face
    // database, testing coverage before the name cost 201 face parses and
    // 1.3 ms where the same result takes 2 parses and 16 µs.
    let usable = |face: &fontdb::FaceInfo| {
        face.monospaced == want_monospace && can_render_latin(db, face.id)
    };

    fallback_tables::common(fallback_tables::HOST)
        .iter()
        .copied()
        .find(|candidate| {
            db.faces().any(|face| {
                face.families.iter().any(|(name, _)| name == *candidate) && usable(face)
            })
        })
        .map(str::to_owned)
        .or_else(|| {
            db.faces()
                .find(|face| usable(face))
                .and_then(|face| face.families.first().map(|(name, _)| name.clone()))
        })
}

/// The families a glyph of text is looked for in, in order: the `requested` one, then its
/// `fallback` families, those of them that are a generic or that `carries` says the collection
/// holds. Text that names no family starts at [`Family::SansSerif`], and text of whose names
/// none is held has that alone. A generic is returned *as a generic*, so the collection's
/// binding for it applies.
///
/// A name the collection lacks is left out rather than handed on: past the families of a text the
/// collection's own fallback order (`fallback_chain`) is walked for each cluster, and an emoji
/// face early in it would give an ordinary run its space.
///
/// The Parley path asks it with the families its collection holds, spelled exactly (ADR-0505). What
/// it returns borrows the names, so it allocates nothing, and asks for no family before it is
/// reached.
pub(crate) fn resolve_families<'a>(
    requested: Option<&'a FontFamilyName>,
    fallback: &'a [FontFamilyName],
    mut carries: impl FnMut(&str) -> bool,
) -> impl Iterator<Item = Family<'a>> {
    let unnamed = requested.is_none().then_some(Family::SansSerif);
    let named = requested
        .into_iter()
        .chain(fallback)
        .filter_map(move |name| {
            generic_family(name).or_else(|| carries(name).then_some(Family::Name(name)))
        });
    let mut families = unnamed.into_iter().chain(named).peekable();
    let none_held = families.peek().is_none().then_some(Family::SansSerif);
    families.chain(none_held)
}
