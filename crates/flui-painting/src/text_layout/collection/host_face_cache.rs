//! The host's faces a feed delivered, kept for the collection of a later application.

use std::fmt;
use std::sync::Arc;

#[expect(
    clippy::disallowed_types,
    reason = "the host face cache's lock, off the text path (ADR-0416 §3)"
)]
use flui_foundation::sync::CrossThreadMutex;

use super::host_faces::Registration;
use super::{FallbackOrder, FontCollection, FontCollectionInner};
use crate::text_layout::host::HostFaces;
use crate::text_layout::system_fallback::SystemFallback;

/// The host's faces as a [`HostFontFeed`](super::HostFontFeed) delivered them, kept so that a
/// later collection is built from them without scanning the host again.
///
/// A development restart builds a fresh collection for the later
/// application (ADR-0393 §4): the collection is add-only, so a face the
/// earlier application registered would otherwise stay resolvable. The
/// host's faces do not change across a restart, so the fresh one takes the
/// faces the feed found rather than a new scan, and shows the host's
/// families from its first frame.
///
/// A clone is the same cache. `Send` and `Sync`: the feed fills it on its
/// own thread.
#[derive(Clone)]
#[expect(
    clippy::disallowed_types,
    reason = "off the text path (ADR-0416 §3): taken by the host feed once as it lands and by a development restart, never while measuring, shaping or painting"
)]
pub struct HostFaceCache(Arc<CrossThreadMutex<CacheState>>);

pub(super) enum CacheState {
    /// The feed has not landed: it feeds this collection when it does.
    #[cfg_attr(
        not(feature = "bundled-fonts"),
        expect(
            dead_code,
            reason = "without bundled faces the feed lands before `with_host_feed` returns"
        )
    )]
    Waiting(FontCollection),
    /// What the feed delivered, and the locale its fallback order is for.
    Delivered {
        faces: Arc<HostFaces>,
        locale: String,
        /// The host's own fallback answer, where the feed asked for it only
        /// after the faces were fed (without `bundled-fonts`, the faces are
        /// fed before `with_host_feed` returns): a fresh collection installs
        /// it as the feed did. `None` where `faces` carries it.
        answer: Option<SystemFallback>,
    },
}

impl HostFaceCache {
    #[expect(
        clippy::disallowed_types,
        reason = "the cache's own lock, off the text path (ADR-0416 §3)"
    )]
    pub(super) fn holding(state: CacheState) -> Self {
        Self(Arc::new(CrossThreadMutex::new(state)))
    }

    #[cfg(feature = "bundled-fonts")]
    pub(super) fn waiting(fonts: FontCollection) -> Self {
        Self::holding(CacheState::Waiting(fonts))
    }

    #[cfg(not(feature = "bundled-fonts"))]
    pub(super) fn delivered(faces: Arc<HostFaces>, locale: String) -> Self {
        Self::holding(CacheState::Delivered {
            faces,
            locale,
            answer: None,
        })
    }

    /// Keeps the host's fallback answer the feed installed after the faces.
    #[cfg(any(test, not(feature = "bundled-fonts")))]
    pub(super) fn answered(&self, system: SystemFallback) {
        let mut state = self.0.lock();
        if let CacheState::Delivered { answer, .. } = &mut *state {
            *answer = Some(system);
        }
    }

    /// A fresh collection, and the fallback order that writes it.
    ///
    /// Once the feed has landed it holds [`FontCollection::new`]'s faces and
    /// then the host's faces, generics and fallback lists the feed delivered,
    /// as [`FontCollection::with_host_fonts`] adds them; the order returned
    /// is for the host's locale when the feed ran, and whoever served the
    /// earlier collection's order takes it on. That parses every font file
    /// the feed found again, without the scan.
    ///
    /// Before the feed has landed it is [`FontCollection::new`]'s
    /// collection, which the feed feeds instead of the collection it was
    /// built with: the order is then the one [`HostFontFeed::run`](super::HostFontFeed::run) returns,
    /// and `None` here.
    #[must_use]
    pub fn collection(&self) -> (FontCollection, Option<FallbackOrder>) {
        let delivered = {
            let mut state = self.0.lock();
            match &mut *state {
                CacheState::Waiting(target) => {
                    let fonts = FontCollection::new();
                    *target = fonts.clone();
                    return (fonts, None);
                }
                CacheState::Delivered {
                    faces,
                    locale,
                    answer,
                } => (Arc::clone(faces), locale.clone(), answer.clone()),
            }
        };
        let (faces, locale, answer) = delivered;
        let fonts = FontCollection(Arc::new(FontCollectionInner::build(
            Some(&faces),
            Registration::TrialRead,
        )));
        let mut order = FallbackOrder::new(fonts.clone(), locale);
        if let Some(answer) = answer {
            // Before anyone reads the collection: the generation it raises
            // announces nothing.
            let _changed = order.set_system_fallback(&answer);
        }
        (fonts, Some(order))
    }

    /// Keeps what the feed delivered, and returns the collection it feeds.
    pub(super) fn deliver(&self, faces: Arc<HostFaces>, locale: String) -> FontCollection {
        let mut state = self.0.lock();
        let delivered = CacheState::Delivered {
            faces,
            locale,
            answer: None,
        };
        match std::mem::replace(&mut *state, delivered) {
            CacheState::Waiting(target) => target,
            CacheState::Delivered { .. } => {
                unreachable!("BUG: a cache is delivered by the one feed it was built with")
            }
        }
    }
}

impl fmt::Debug for HostFaceCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let delivered = matches!(*self.0.lock(), CacheState::Delivered { .. });
        f.debug_struct("HostFaceCache")
            .field("delivered", &delivered)
            .finish()
    }
}
