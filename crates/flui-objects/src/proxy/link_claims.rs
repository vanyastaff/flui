//! [`LinkClaims`]: which of several leaders a [`RenderFollowerLayer`](super::follower::RenderFollowerLayer)
//! stands by, chosen anew when one of them comes or goes.

use std::cell::RefCell;
use std::fmt;
use std::mem::DropGuard;
use std::rc::Rc;

use flui_foundation::{ChangeNotifier, ListenerCallback, Subscription};
use flui_layer::LayerLink;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::layout::Source;
use flui_rendering::pipeline::LocalRenderInvalidationHandle;
use smallvec::SmallVec;

/// The leaders that claim one name, the newest of which is followed (ADR-0553 §1).
///
/// Each leader publishes under a link of its own, so two that claim the name at once, as the two
/// sides of a cross-fade do, never publish under one link, and when the newer goes the older that
/// still stands is followed again. Clones are one value.
#[derive(Clone)]
pub struct LinkClaims(Rc<Claims>);

struct Claims {
    /// Followed while nothing claims the name: no leader publishes under it.
    vacant: LayerLink,
    /// The links of the claims that stand, the newest last.
    standing: RefCell<SmallVec<[LayerLink; 2]>>,
    changed: ChangeNotifier,
}

impl Claims {
    /// Ends the claim of `link`, and tells nobody.
    fn withdraw(&self, link: LayerLink) {
        self.standing
            .borrow_mut()
            .retain(|standing| *standing != link);
    }
}

impl LinkClaims {
    /// A name nothing claims yet.
    #[must_use]
    #[expect(
        clippy::new_without_default,
        reason = "a Default that made another name per call would read as the zero value"
    )]
    pub fn new() -> Self {
        Self(Rc::new(Claims {
            vacant: LayerLink::new(),
            standing: RefCell::default(),
            changed: ChangeNotifier::new(),
        }))
    }

    /// A claim newer than every other, with a link of its own, which stands until it is dropped.
    ///
    /// # Panics
    ///
    /// With the first panic of a listener of the change, once each has run. Nothing claims the name
    /// then that did not before.
    #[must_use = "the claim stands until it is dropped"]
    pub fn claim(&self) -> LinkClaim {
        let link = LayerLink::new();
        self.0.standing.borrow_mut().push(link);
        // A listener's panic takes the link back without a second round, whose panic would abort:
        // each listener has noted the change, and reads the name after it.
        let unheard = DropGuard::new(link, |link| self.0.withdraw(link));
        self.0.changed.notify_listeners();
        LinkClaim {
            claims: self.clone(),
            link: DropGuard::dismiss(unheard),
        }
    }

    /// The link of the newest claim, or one no leader publishes under while nothing claims.
    #[must_use]
    pub fn followed(&self) -> LayerLink {
        let standing = self.0.standing.borrow();
        standing.last().copied().unwrap_or(self.0.vacant)
    }

    /// Whether `other` is a clone of this value.
    #[must_use]
    pub fn is_same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    /// Runs `listener` when a claim is made or dropped, until the subscription is dropped.
    ///
    /// A claim changes while a tree is built, so the listener does no more than note it: what reads
    /// the scene or runs code of an application waits for the frame's post-frame lane.
    #[must_use = "dropping the subscription ends it"]
    pub fn listen(&self, listener: ListenerCallback) -> Subscription {
        self.0.changed.listen(listener)
    }
}

impl fmt::Debug for LinkClaims {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LinkClaims")
            .field("standing", &self.0.standing.borrow())
            .finish_non_exhaustive()
    }
}

impl Source for LinkClaims {
    fn is_same(&self, other: &Self) -> bool {
        Self::is_same(self, other)
    }

    fn mark_on_change(
        &self,
        node: &LocalRenderInvalidationHandle,
        impact: RenderUpdateImpact,
    ) -> Subscription {
        self.0.changed.mark_on_change(node, impact)
    }
}

/// One leader's claim to a name ([`LinkClaims::claim`]). It is withdrawn when it is dropped.
#[derive(Debug)]
pub struct LinkClaim {
    claims: LinkClaims,
    link: LayerLink,
}

impl LinkClaim {
    /// The link the leader publishes under.
    #[must_use]
    pub const fn link(&self) -> LayerLink {
        self.link
    }

    /// The name that is claimed.
    #[must_use]
    pub const fn claims(&self) -> &LinkClaims {
        &self.claims
    }
}

impl Drop for LinkClaim {
    fn drop(&mut self) {
        let claims = &self.claims.0;
        claims.withdraw(self.link);
        claims.changed.notify_listeners();
    }
}
