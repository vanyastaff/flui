//! Places in a text that an application follows and reads (ADR-0553).
//!
//! A [`TextAnchor`] names one place. The text it is given to publishes the place as a leader in the
//! scene; a [`TextFollower`] stands by that leader, and a [`TextAnchorObserver`] reports where it
//! is.

mod follower;
mod observer;

pub use follower::TextFollower;
pub use observer::{TextAnchorGeometry, TextAnchorObserver, TextAnchorObserverState};

use std::fmt;
use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_objects::{AnchoredText, LinkClaim, LinkClaims, TextLeader};
#[cfg(doc)]
use flui_view::StatefulView;

/// The name of one place in one text.
///
/// Make it in [`create_state`](StatefulView::create_state), give it to a text with `anchor`
/// ([`Text::anchor`](crate::Text::anchor), [`EditableText::anchor`](crate::EditableText::anchor)),
/// and hand a clone to whatever follows the place: a [`TextFollower`] beside it, a
/// [`TextAnchorObserver`] that hears where it is. Clones are one anchor.
///
/// Where two mounted texts hold one anchor, as the two sides of a cross-fade do, the one it was
/// given to last is followed, and the other again once that one goes. An anchor in no text has no
/// place: its followers are hidden, and its observers hear `None` where they had heard of one.
///
/// ```rust
/// use flui_painting::styling::Color;
/// use flui_widgets::prelude::*;
/// use flui_widgets::{AnchoredText, TextAnchor, TextFollower};
///
/// let word = TextAnchor::new();
/// let _text = Text::new("Read the terms").anchor(&word, AnchoredText::Range(9..14));
/// // In an `Overlay` over the text:
/// let _marker = TextFollower::new(&word, ColoredBox::new(Color::RED));
/// ```
#[derive(Clone)]
pub struct TextAnchor {
    claims: LinkClaims,
    /// Names the anchor in the report of a window that never settles.
    site: CreationSite,
}

impl TextAnchor {
    /// An anchor that is in no text yet.
    #[must_use]
    #[track_caller]
    #[expect(
        clippy::new_without_default,
        reason = "a Default that made another anchor per call would read as the zero value"
    )]
    pub fn new() -> Self {
        Self {
            claims: LinkClaims::new(),
            site: CreationSite::here(),
        }
    }
}

/// Clones of one anchor are equal, and nothing else is.
impl PartialEq for TextAnchor {
    fn eq(&self, other: &Self) -> bool {
        self.claims.is_same(&other.claims)
    }
}

impl Eq for TextAnchor {}

impl fmt::Debug for TextAnchor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextAnchor")
            .field("claims", &self.claims)
            .field("site", &self.site)
            .finish()
    }
}

/// The places a text's view anchors. A view without any holds one empty pointer.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct AnchoredPlaces(Option<Rc<Vec<(TextAnchor, AnchoredText)>>>);

impl AnchoredPlaces {
    /// Adds `place` under `anchor`, in place of the one it marked before.
    pub(crate) fn add(&mut self, anchor: &TextAnchor, place: AnchoredText) {
        let places = Rc::make_mut(self.0.get_or_insert_default());
        match places.iter_mut().find(|(held, _)| held == anchor) {
            Some((_, held)) => *held = place,
            None => places.push((anchor.clone(), place)),
        }
    }

    fn iter(&self) -> impl ExactSizeIterator<Item = &(TextAnchor, AnchoredText)> {
        self.0.as_ref().map_or(&[][..], |places| places).iter()
    }
}

/// The claims a mounted text makes to the anchors of its view, in the order the view lists them. It
/// is changed with the view ([`Self::follow`]).
#[derive(Debug, Default)]
pub(crate) struct AnchorClaims(Box<[LinkClaim]>);

impl AnchorClaims {
    /// The claims of a text that mounts with `places`.
    pub(crate) fn of(places: &AnchoredPlaces) -> Self {
        Self(
            places
                .iter()
                .map(|(anchor, _)| anchor.claims.claim())
                .collect(),
        )
    }

    /// Claims the anchors that `places` adds and withdraws from those it leaves out. A claim that
    /// stays keeps its link and its age.
    pub(crate) fn follow(&mut self, places: &AnchoredPlaces) {
        let same = self.0.len() == places.iter().len()
            && self
                .0
                .iter()
                .zip(places.iter())
                .all(|(claim, (anchor, _))| claim.claims().is_same(&anchor.claims));
        if same {
            return;
        }
        let mut held = std::mem::take(&mut self.0).into_vec();
        self.0 = places
            .iter()
            .map(|(anchor, _)| {
                held.iter()
                    .position(|claim| claim.claims().is_same(&anchor.claims))
                    .map_or_else(
                        || anchor.claims.claim(),
                        |standing| held.swap_remove(standing),
                    )
            })
            .collect();
    }

    /// Withdraws every claim: the text is unmounted.
    pub(crate) fn withdraw(&mut self) {
        self.0 = Box::default();
    }

    /// What the text publishes for `places`, those of the view these claims follow.
    pub(crate) fn leaders(&self, places: &AnchoredPlaces) -> impl Iterator<Item = TextLeader> {
        self.0
            .iter()
            .zip(places.iter())
            .map(|(claim, (_, place))| TextLeader::new(claim.link(), place.clone()))
    }
}
