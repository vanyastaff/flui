//! The faces a build embeds (`crate::fonts`), the generic families they serve and the icon
//! families a host never supplies (ADR-0397).

use std::sync::atomic::Ordering;

use super::FontCollection;

/// Every generic family a style can name, `system-ui` included.
const GENERICS: [parley::fontique::GenericFamily; 6] = {
    use parley::fontique::GenericFamily;
    [
        GenericFamily::SansSerif,
        GenericFamily::Serif,
        GenericFamily::Monospace,
        GenericFamily::Cursive,
        GenericFamily::Fantasy,
        GenericFamily::SystemUi,
    ]
};

/// Binds `family` to every generic family of `collection` that is bound to
/// nothing.
pub(super) fn bind_unbound_generics(
    collection: &mut parley::fontique::Collection,
    family: parley::fontique::FamilyId,
) {
    for generic in GENERICS {
        if collection.generic_families(generic).next().is_none() {
            collection.set_generic_families(generic, std::iter::once(family));
        }
    }
}

/// The families of the icon faces FLUI embeds under `material-icons` and
/// `cupertino-icons`. A host feed never supplies one (ADR-0397 §2), so without
/// its feature the family is the application's to register.
pub(super) const EMBEDDED_ICON_FAMILIES: [&str; 2] =
    [EMBEDDED_ICON_FACES[0].0, EMBEDDED_ICON_FACES[1].0];

/// Each embedded icon family with the facade feature that brings its face
/// (ADR-0397 §3).
const EMBEDDED_ICON_FACES: [(&str, &str); 2] = [
    ("Material Icons", "material-icons"),
    ("CupertinoIcons", "cupertino-icons"),
];

impl FontCollection {
    /// Reports, once per collection and family, that a style names an icon
    /// family FLUI embeds under a feature this collection does not hold,
    /// naming the feature. `holds` says whether the collection has `family`;
    /// it is asked only until the family has been reported.
    ///
    /// Any other family is not this method's to judge: a collection does not
    /// know which faces an application registered by name.
    pub(crate) fn report_missing_icon_face(&self, family: &str, holds: impl FnOnce() -> bool) {
        let Some(index) = EMBEDDED_ICON_FACES
            .iter()
            .position(|(icon_family, _)| *icon_family == family)
        else {
            return;
        };
        let bit = 1_u8 << index;
        if self.0.reported_icon_faces.load(Ordering::Relaxed) & bit != 0 || holds() {
            return;
        }
        if self.0.reported_icon_faces.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
            let feature = EMBEDDED_ICON_FACES[index].1;
            tracing::warn!(
                family,
                feature,
                "no face for the icon family {family:?} in this font collection: an icon no other family \
                 of its style has draws as .notdef; \
                 turn on the `{feature}` feature, or register the face with `register_font`"
            );
        }
    }
}

/// Registers the faces this build embeds (`crate::fonts`).
///
/// With `bundled-fonts` it also binds every generic family to Roboto and
/// makes Roboto every script's fallback: fontique has no last resort past a
/// style's families and its script's fallbacks, so without the fallback a
/// glyph the style's family lacks (a Cyrillic letter in an icon font) would
/// measure and paint as `.notdef`. A host feed replaces the fallbacks with
/// the host's order, which ends in Roboto too (`install_into`).
#[cfg(any(
    feature = "bundled-fonts",
    feature = "material-icons",
    feature = "cupertino-icons"
))]
pub(super) fn register_embedded_faces(collection: &mut parley::fontique::Collection) {
    use parley::fontique::Blob;
    use std::sync::Arc;

    let mut register =
        |bytes: &'static [u8]| collection.register_fonts(Blob::new(Arc::new(bytes)), None);
    #[cfg(feature = "bundled-fonts")]
    let roboto: Vec<_> = register(crate::fonts::ROBOTO_REGULAR)
        .into_iter()
        .map(|(family, _)| family)
        .collect();
    #[cfg(feature = "material-icons")]
    register(crate::fonts::MATERIAL_ICONS_REGULAR);
    #[cfg(feature = "cupertino-icons")]
    register(crate::fonts::CUPERTINO_ICONS);
    #[cfg(feature = "bundled-fonts")]
    {
        use parley::fontique::FallbackKey;

        for generic in GENERICS {
            collection.set_generic_families(generic, roboto.iter().copied());
        }
        for script in crate::text_layout::fallback_chain::fontique_scripts() {
            collection.set_fallbacks(FallbackKey::new(script, None), roboto.iter().copied());
        }
    }
}
