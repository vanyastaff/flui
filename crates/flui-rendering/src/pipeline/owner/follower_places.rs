//! Where the followers of the applied scene stand, for hit tests and input regions
//! (flui-rendering `ARCHITECTURE.md`, "A follower hit-tests at its last composited position").

use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Offset};
use flui_layer::{
    EntryAddress, MovedFollowers, SceneNodeId, SceneOwner, SceneVersion, SceneVersionId,
};
use rustc_hash::FxHashMap;

use super::paint::{RecordedFollowers, conjugate};

/// Where the last applied scene shows a follower.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum FollowerPlace {
    /// Under this transform, which paint applies to its subtree in its own space.
    At(Matrix4),
    /// Nowhere: unlinked and not shown then, its leader clipped out under
    /// [`LeaderClip::Hide`](flui_layer::LeaderClip::Hide), or on a chain nothing can be
    /// resolved through. Nothing of its subtree is hit.
    Hidden,
}

/// The place of each follower of the scene, as the engine draws it: both read
/// `SceneVersion::follower_transform`.
///
/// A place holds until a patch moves the follower or its boundary is painted again, so a frame
/// resolves only those ([`Self::read`]).
#[derive(Debug, Default)]
pub(crate) struct FollowerPlaces {
    places: FxHashMap<RenderId, FollowerPlace>,
    /// The version the places were read off.
    read: Option<SceneVersionId>,
    /// How many places it has read off a version.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) followers_read: u64,
}

impl FollowerPlaces {
    /// Where `id` stands, `None` when it is no follower of the scene.
    pub(super) fn get(&self, id: RenderId) -> Option<FollowerPlace> {
        // Few scenes hold a follower, and every hit test and placement asks.
        if self.places.is_empty() {
            return None;
        }
        self.places.get(&id).copied()
    }

    pub(super) fn is_hidden(&self, id: RenderId) -> bool {
        matches!(self.get(id), Some(FollowerPlace::Hidden))
    }

    /// How many followers the scene shows, and how many it hides.
    pub(super) fn counts(&self) -> (usize, usize) {
        let hidden = (self.places.values())
            .filter(|place| matches!(place, FollowerPlace::Hidden))
            .count();
        (self.places.len() - hidden, hidden)
    }

    /// Lets go of the followers of a content that is painted again or left.
    pub(super) fn forget(&mut self, followers: &RecordedFollowers) {
        for &(id, ..) in &followers.entries {
            self.places.remove(&id);
        }
    }

    /// Has the next read place every follower, whatever its patch moved.
    pub(super) fn forget_scene(&mut self) {
        self.read = None;
    }

    /// Starts reading `scene`'s current version, which [`Reading::place`] is then given the
    /// followers of. Those already placed keep their places where the version's patch did not
    /// move them, unless it was applied to another version than the one last read.
    pub(super) fn read<'s>(&'s mut self, scene: &'s SceneOwner) -> Reading<'s> {
        let version = scene.current();
        let moved = scene.moved_followers();
        let follows = self.read.is_some() && self.read == moved.since();
        if !follows {
            self.places.clear();
        }
        // A place is read through a `tracing` event at times: should a subscriber panic there, the
        // next read places every follower.
        self.read = None;
        Reading {
            places: &mut self.places,
            read: &mut self.read,
            #[cfg(any(test, feature = "testing"))]
            followers_read: &mut self.followers_read,
            version,
            moved,
            follows,
        }
    }
}

/// A read of the version last applied into the places ([`FollowerPlaces::read`]).
pub(super) struct Reading<'s> {
    places: &'s mut FxHashMap<RenderId, FollowerPlace>,
    read: &'s mut Option<SceneVersionId>,
    #[cfg(any(test, feature = "testing"))]
    followers_read: &'s mut u64,
    version: &'s SceneVersion,
    moved: MovedFollowers<'s>,
    follows: bool,
}

impl Reading<'_> {
    /// Places the followers of the content at `node`.
    pub(super) fn place(&mut self, node: SceneNodeId, followers: &mut RecordedFollowers) {
        let keeps = self.follows && followers.placed;
        if keeps && self.moved.is_empty() && !cfg!(debug_assertions) {
            return;
        }
        for &(id, entry, origin) in &followers.entries {
            let at = EntryAddress { node, entry };
            if keeps && !self.moved.holds(at) {
                debug_assert_eq!(
                    self.places.get(&id),
                    Some(&self.resolve(at, origin)),
                    "BUG: a follower the patch moved is not among those it names"
                );
                continue;
            }
            #[cfg(any(test, feature = "testing"))]
            {
                *self.followers_read += 1;
            }
            let place = self.resolve(at, origin);
            self.places.insert(id, place);
        }
        followers.placed = true;
    }

    /// Every follower of the version is placed.
    pub(super) fn finish(self) {
        *self.read = Some(self.version.id());
    }

    /// The place of the follower at `at`, whose subtree paints at `origin`.
    fn resolve(&self, at: EntryAddress, origin: Offset) -> FollowerPlace {
        match self.version.follower_transform(at) {
            // The subtree is recorded with its accumulated origin baked in and the engine
            // applies the transform outside it, while the hit-test walk and input regions
            // have already subtracted that origin: conjugating by it gives them the mapping
            // paint applies.
            Some(transform) => FollowerPlace::At(conjugate(transform, -origin)),
            None => FollowerPlace::Hidden,
        }
    }
}
