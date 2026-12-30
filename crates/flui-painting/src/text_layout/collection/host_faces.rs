//! Which of a host's faces join a collection, and how each source is read.

use std::sync::Arc;

use flui_foundation::panic::catch;

use super::embedded::EMBEDDED_ICON_FAMILIES;
use crate::text_layout::fallback_chain::{install_into, resolve};
use crate::text_layout::host::{HostData, HostFaces};
use crate::text_layout::registered_faces::RegisteredFaces;

/// How [`feed_host_faces`] registers each source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Registration {
    /// Each source is registered directly.
    Direct,
    /// Each source is first read on a scratch collection, where a panic
    /// poisons nothing, and is skipped if that read panics or finds no
    /// family: on the shared collection, under fontique's lock, and on a
    /// restart's collection, built from sources a feed may have skipped.
    TrialRead,
}

/// Adds `host`'s faces, generics and fallback order to `collection`.
///
/// A source that names a family the collection holds when the feed starts,
/// and under [`Registration::TrialRead`] every source,
/// is read on a scratch collection and joins only when each of its faces
/// does: a face of the embedded Roboto joins at SemiBold or heavier with a
/// width, style and weight the bundle lacks (ADR-0451), and a face of a
/// family the application registered never joins. A source of an icon
/// family FLUI embeds
/// ([`EMBEDDED_ICON_FAMILIES`]) is left out
/// whether or not this build holds that face: an icon's glyph comes from the
/// face FLUI pins or from the application's `register_font`, never from a
/// copy the host happens to have (ADR-0397 §2).
/// Each source is registered on its own, so on a shared collection
/// fontique's lock is held for one file at a time. A generic the collection
/// already binds keeps its binding (with `bundled-fonts`, Roboto keeps every
/// one); an unbound generic binds to the host's family for it when the
/// collection then holds that family.
///
/// Returns whether the collection changed: a source was registered, a
/// generic bound, or a fallback list rewritten with a different order.
#[tracing::instrument(skip_all, fields(sources = host.sources.len()))]
#[expect(
    clippy::disallowed_types,
    reason = "keyed by names or paths that come from font files and font directories, so the table keeps SipHash's random seed against chosen collisions"
)]
pub(super) fn feed_host_faces(
    collection: &mut parley::fontique::Collection,
    host: &HostFaces,
    registration: Registration,
    registered: &RegisteredFaces,
) -> bool {
    use std::collections::HashMap;

    use parley::fontique::GenericFamily;

    let mut held: HashMap<String, HeldFamily> = HashMap::new();
    let names: Vec<String> = collection.family_names().map(str::to_owned).collect();
    for name in names {
        let family = collection
            .family_by_name(&name)
            .map_or(HeldFamily::Closed, |family| HeldFamily::of(family.fonts()));
        held.insert(name.to_lowercase(), family);
    }
    for name in EMBEDDED_ICON_FAMILIES {
        held.insert(name.to_lowercase(), HeldFamily::Closed);
    }
    let mut fed = 0_usize;
    let mut bound = false;
    for source in &host.sources {
        let names_held = source
            .families
            .iter()
            .any(|family| held.contains_key(&family.to_lowercase()));
        // A trial read, and the read of a source the scan names under a held
        // family, gives the faces fontique itself finds: a face that names a
        // held family only there is judged too.
        let faces = if names_held || registration == Registration::TrialRead {
            match read_faces(&source.data) {
                Some(faces) if !faces.is_empty() => Some(faces),
                Some(_) => {
                    tracing::debug!(source = ?source.data, "a host font source holds no family; skipped");
                    continue;
                }
                None => continue,
            }
        } else {
            None
        };
        // A face is judged against the faces before it in its source too: a
        // collection file that holds one weight of the bundled family twice
        // is skipped, as a second file holding it is.
        if let Some(faces) = &faces
            && !faces
                .iter()
                .enumerate()
                .all(|(index, face)| face.joins(&held, &faces[..index]))
        {
            continue;
        }
        register_source(collection, &source.data);
        fed += 1;
        for face in faces.iter().flatten() {
            if let Some(HeldFamily::Embedded(attributes)) = held.get_mut(&face.family) {
                attributes.push(face.attributes);
            }
        }
    }

    for (generic, name) in [
        (GenericFamily::SansSerif, &host.sans_serif),
        (GenericFamily::SystemUi, &host.sans_serif),
        (GenericFamily::Serif, &host.serif),
        (GenericFamily::Monospace, &host.monospace),
        (GenericFamily::Cursive, &host.cursive),
        (GenericFamily::Fantasy, &host.fantasy),
    ] {
        if collection.generic_families(generic).next().is_some() {
            continue;
        }
        if let Some(id) = collection.family_id(name) {
            collection.set_generic_families(generic, std::iter::once(id));
            bound = true;
        }
    }
    let order = resolve(&host.system, collection);
    let reordered = install_into(&host.chain, &order, collection, registered);
    // The span above records how long the feed took; no clock is read here,
    // since `std::time::Instant` panics on wasm32-unknown-unknown.
    tracing::debug!(
        sources = fed,
        "fed the host's faces into the font collection"
    );
    fed > 0 || bound || reordered
}

/// Registers one source's faces on `collection`. A file that cannot be read
/// adds nothing.
fn register_source(collection: &mut parley::fontique::Collection, data: &HostData) {
    use parley::fontique::Blob;

    match data {
        HostData::Path(path) => collection.load_fonts_from_paths([path.as_path()]),
        HostData::Blob(bytes) => {
            collection.register_fonts(Blob::new(Arc::clone(bytes)), None);
        }
    }
}

/// What a family the collection holds when a feed starts already serves, for
/// a host face of the same family to join it.
pub(super) enum HeldFamily {
    /// Every face is a text face this build embeds (the bundled Roboto):
    /// a host face joins when it is SemiBold (600) or heavier, a face of the
    /// family has its width and style, and none has its width, style and
    /// weight (a variable face's default instance's). A weight synthetic bold
    /// would otherwise draw takes the host's designed face, and text below
    /// SemiBold stays the bundle's on every host (ADR-0451). fontique matches
    /// width and style before weight, so a face of a width or style the family
    /// lacks would serve every request of it: a host Bold Italic would paint
    /// Regular italic text bold.
    Embedded(Vec<parley::fontique::Attributes>),
    /// A family with a face the application registered, which keeps the
    /// faces it chose, or an icon family FLUI embeds: no host face joins. A
    /// family is judged when the feed starts: one the application registers
    /// after the feed landed joins the faces already fed.
    Closed,
}

impl HeldFamily {
    pub(super) fn of(fonts: &[parley::fontique::FontInfo]) -> Self {
        let embedded = |font: &parley::fontique::FontInfo| is_embedded_text_face(font.source());
        if fonts.is_empty() || !fonts.iter().all(embedded) {
            return Self::Closed;
        }
        Self::Embedded(fonts.iter().map(attributes_of).collect())
    }
}

/// Whether `source` holds the bytes of a text face this build embeds,
/// compared by content: a `const`'s address is not one address.
fn is_embedded_text_face(source: &parley::fontique::SourceInfo) -> bool {
    #[cfg(feature = "bundled-fonts")]
    if let parley::fontique::SourceKind::Memory(blob) = source.kind() {
        return blob.data() == crate::fonts::ROBOTO_REGULAR;
    }
    let _ = source;
    false
}

/// One face a host source holds, as a scratch read found it.
pub(super) struct HostFace {
    /// The face's family name, lowercased as the feed's table keys it.
    family: String,
    pub(super) attributes: parley::fontique::Attributes,
}

impl HostFace {
    /// Whether this face may join `held`: its family is not held, or is a
    /// [`HeldFamily::Embedded`] it adds a SemiBold or heavier face to, which
    /// neither the family nor a face `earlier` in its source already has.
    #[expect(
        clippy::disallowed_types,
        reason = "the feed's table, keyed by family names that come from font files"
    )]
    pub(super) fn joins(
        &self,
        held: &std::collections::HashMap<String, HeldFamily>,
        earlier: &[HostFace],
    ) -> bool {
        match held.get(&self.family) {
            None => true,
            Some(HeldFamily::Closed) => false,
            Some(HeldFamily::Embedded(attributes)) => {
                let own = self.attributes;
                own.weight.value() >= crate::glyphs::Synthesis::BOLD_THRESHOLD
                    && attributes
                        .iter()
                        .any(|held| held.width == own.width && held.style == own.style)
                    && !attributes.contains(&own)
                    && !earlier
                        .iter()
                        .any(|face| face.family == self.family && face.attributes == own)
            }
        }
    }
}

fn attributes_of(font: &parley::fontique::FontInfo) -> parley::fontique::Attributes {
    parley::fontique::Attributes::new(font.width(), font.style(), font.weight())
}

/// The faces `data` holds, read on a scratch collection that shares nothing.
/// A read that panics answers `None`: under the shared collection's lock the
/// same panic would poison it, and every UI runtime would panic at its next
/// query.
pub(super) fn read_faces(data: &HostData) -> Option<Vec<HostFace>> {
    let read = catch(|| {
        let mut scratch = parley::fontique::Collection::new(parley::fontique::CollectionOptions {
            shared: false,
            system_fonts: false,
        });
        register_source(&mut scratch, data);
        let names: Vec<String> = scratch.family_names().map(str::to_owned).collect();
        let mut faces = Vec::new();
        for name in names {
            let Some(family) = scratch.family_by_name(&name) else {
                continue;
            };
            faces.extend(family.fonts().iter().map(|font| HostFace {
                family: name.to_lowercase(),
                attributes: attributes_of(font),
            }));
        }
        faces
    });
    if let Err(panic) = &read {
        tracing::warn!(
            source = ?data,
            panic = panic.text(),
            "a host font source panicked when read; skipped"
        );
    }
    read.ok()
}
