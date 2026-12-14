//! External textures a presentation draws (`Canvas::draw_texture`, ADR-0233), fed with
//! frames from any thread.
//!
//! A [`TextureRegistry`] belongs to one presentation. [`TextureRegistry::register`]
//! issues a [`TextureRegistration`]: an owned handle whose [`TextureId`] is never
//! issued again, which accepts frames until it is dropped. Each frame is held as
//! its id's pending frame and wakes the presentation, as Flutter's
//! `markTextureFrameAvailable` schedules a frame: the runtime's next frame,
//! finding the registry holding updates its held version draws
//! ([`TextureRegistry::has_updates_for`]),
//! publishes the version its scene holds even when nothing in the tree changed,
//! and the raster host takes the newest frame per id
//! ([`TextureRegistry::take_updates_into`]) with that publication (ADR-0304 §8). A
//! producer that outruns the display only costs its skipped frames. Dropping a
//! registration retires its id; the backend releases the allocation on its next
//! update.

use std::{fmt, num::NonZeroU64, sync::Arc};

use flui_foundation::IdMint;
use flui_painting::paint::{Image, TextureId};
use parking_lot::Mutex;
use rustc_hash::FxHashMap;

/// A presentation's external textures. Cloning shares the registry.
#[derive(Clone)]
pub struct TextureRegistry {
    shared: Arc<Shared>,
}

struct Shared {
    state: Mutex<State>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

#[derive(Default)]
struct State {
    /// Texture ids, never reissued: a stale layer or draw may still name
    /// a retired one.
    ids: IdMint<NonZeroU64>,
    /// Each live texture's frame not yet taken.
    live: FxHashMap<TextureId, Option<Image>>,
    retired: Vec<TextureId>,
    /// How many entries of `live` hold a frame.
    pending: usize,
}

/// Every texture id has been issued; the registry refuses further ids rather
/// than reuse one a stale layer may still name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("texture ids are exhausted")]
pub struct TextureIdsExhaustedError;

/// What the raster backend applies before rendering: the newest frame of each
/// texture that received one, and the ids to release.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct TextureUpdates {
    /// The newest frame per texture since the previous update.
    pub frames: Vec<(TextureId, Image)>,
    /// Textures whose registration was dropped.
    pub retired: Vec<TextureId>,
}

impl TextureUpdates {
    /// Frames to apply with nothing retired, as a backend re-uploads the
    /// textures it holds after replacing its device.
    #[must_use]
    pub fn from_frames(frames: Vec<(TextureId, Image)>) -> Self {
        Self {
            frames,
            retired: Vec::new(),
        }
    }

    /// Whether there is nothing to apply.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty() && self.retired.is_empty()
    }

    /// Fold `newer`, taken after these, into these, as one update that
    /// applies both: a texture's frame in `newer` replaces its frame here, a
    /// texture `newer` retires loses its frame here, and the retirements of
    /// both are kept. An id is never issued again, so no frame follows its
    /// retirement.
    pub fn merge(&mut self, newer: Self) {
        let Self { frames, retired } = newer;
        if self.is_empty() {
            *self = Self { frames, retired };
            return;
        }
        if self
            .frames
            .len()
            .saturating_mul(retired.len() + frames.len())
            > 64
        {
            let superseded: rustc_hash::FxHashSet<TextureId> = retired
                .iter()
                .copied()
                .chain(frames.iter().map(|(id, _)| *id))
                .collect();
            self.frames.retain(|(id, _)| !superseded.contains(id));
        } else {
            self.frames.retain(|(id, _)| {
                !retired.contains(id) && !frames.iter().any(|(newer_id, _)| newer_id == id)
            });
        }
        self.frames.extend(frames);
        self.retired.extend(retired);
    }
}

impl TextureRegistry {
    /// A registry whose frames and retirements call `wake` so the presentation
    /// produces a frame.
    pub fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State::default()),
                wake,
            }),
        }
    }

    /// Issues a texture id and the handle that feeds and owns it.
    ///
    /// # Errors
    ///
    /// [`TextureIdsExhaustedError`] once every id has been issued; the refusal is
    /// permanent.
    pub fn register(&self) -> Result<TextureRegistration, TextureIdsExhaustedError> {
        let mut state = self.shared.state.lock();
        // The mint's refusal is sticky, so once exhausted every later
        // `register` refuses too.
        let id = TextureId::new(
            state
                .ids
                .next()
                .map_err(|_| TextureIdsExhaustedError)?
                .get(),
        );
        state.live.insert(id, None);
        Ok(TextureRegistration {
            registry: self.clone(),
            id,
        })
    }

    /// Whether the presentation's next frame owes a publication for these
    /// updates when nothing in its tree changed (ADR-0304 §8): a retirement
    /// waits, or a texture `drawn` reports as drawn by the held version has a
    /// pending frame. A frame no drawn texture shows waits, one per id, for
    /// the next publication. With no pending frame the answer costs no walk.
    ///
    /// `drawn` runs under the registry's lock, so it must not reach the
    /// registry.
    #[must_use]
    pub fn has_updates_for(&self, mut drawn: impl FnMut(TextureId) -> bool) -> bool {
        let state = self.shared.state.lock();
        if !state.retired.is_empty() {
            return true;
        }
        if state.pending == 0 {
            return false;
        }
        state
            .live
            .iter()
            .any(|(id, frame)| frame.is_some() && drawn(*id))
    }

    /// Takes the newest pending frame of each live texture and the retired
    /// ids, for the raster backend to apply before it renders.
    #[must_use]
    pub fn take_updates(&self) -> TextureUpdates {
        let mut updates = TextureUpdates::default();
        self.take_updates_into(&mut updates);
        updates
    }

    /// Takes the pending updates into `into`, folded as
    /// [`TextureUpdates::merge`] folds a newer update. Small working sets
    /// (`<= 8` live frames) scan in place without allocating once `into` has
    /// grown; larger sets index `into.frames` with `FxHashMap`/`FxHashSet` to
    /// stay linear in the number of textures.
    pub fn take_updates_into(&self, into: &mut TextureUpdates) {
        // The frames newer ones replace, and the frames of retired ids, drop
        // after the lock.
        let mut replaced = Vec::new();
        {
            let mut state = self.shared.state.lock();
            let State {
                live,
                retired,
                pending,
                ..
            } = &mut *state;
            if *pending > 0 {
                if into.frames.len() > 8 {
                    let mut index: rustc_hash::FxHashMap<TextureId, usize> = into
                        .frames
                        .iter()
                        .enumerate()
                        .map(|(i, (id, _))| (*id, i))
                        .collect();
                    for (id, frame) in live.iter_mut() {
                        let Some(frame) = frame.take() else { continue };
                        if let Some(&at) = index.get(id) {
                            replaced.push(std::mem::replace(&mut into.frames[at].1, frame));
                        } else {
                            let at = into.frames.len();
                            into.frames.push((*id, frame));
                            index.insert(*id, at);
                        }
                    }
                } else {
                    for (id, frame) in live.iter_mut() {
                        let Some(frame) = frame.take() else { continue };
                        if let Some(at) = into.frames.iter().position(|(held, _)| held == id) {
                            replaced.push(std::mem::replace(&mut into.frames[at].1, frame));
                        } else {
                            into.frames.push((*id, frame));
                        }
                    }
                }
                *pending = 0;
            }
            if !retired.is_empty() {
                if into.frames.len().saturating_mul(retired.len()) > 64 {
                    let retired_set: rustc_hash::FxHashSet<TextureId> =
                        retired.iter().copied().collect();
                    replaced.extend(
                        into.frames
                            .extract_if(.., |(id, _)| retired_set.contains(id))
                            .map(|(_, frame)| frame),
                    );
                } else {
                    replaced.extend(
                        into.frames
                            .extract_if(.., |(id, _)| retired.contains(id))
                            .map(|(_, frame)| frame),
                    );
                }
                into.retired.append(retired);
            }
        }
        drop(replaced);
    }

    fn submit(&self, id: TextureId, frame: Image) {
        // The frame a newer one replaces drops after the lock.
        let replaced = {
            let mut state = self.shared.state.lock();
            let State { live, pending, .. } = &mut *state;
            let Some(slot) = live.get_mut(&id) else {
                return;
            };
            let replaced = slot.replace(frame);
            if replaced.is_none() {
                *pending += 1;
            }
            replaced
        };
        // Outside the lock: the wake is the host's, and may reach this
        // registry again. The frame is already pending, so a wake that panics
        // leaves it for whatever frame the presentation draws next.
        (self.shared.wake)();
        drop(replaced);
    }

    fn retire(&self, id: TextureId) {
        let retired = {
            let mut state = self.shared.state.lock();
            let frame = state.live.remove(&id).flatten();
            if frame.is_some() {
                state.pending -= 1;
            }
            state.retired.push(id);
            frame
        };
        // The id is already queued, so a wake that panics leaves the
        // retirement for the presentation's next frame; the frame it never
        // drew drops after the wake, outside the lock.
        (self.shared.wake)();
        drop(retired);
    }
}

impl fmt::Debug for TextureRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.shared.state.lock();
        f.debug_struct("TextureRegistry")
            .field("live", &state.live.len())
            .field("retired", &state.retired)
            .finish_non_exhaustive()
    }
}

/// An external texture's id and the right to feed it. Dropping it retires the
/// id for good.
#[must_use = "dropping the registration retires its texture"]
pub struct TextureRegistration {
    registry: TextureRegistry,
    id: TextureId,
}

impl TextureRegistration {
    /// The id a `Texture` widget or a `Canvas::draw_texture` call names.
    #[must_use]
    pub fn id(&self) -> TextureId {
        self.id
    }

    /// Hands over the texture's next frame, from any thread. A frame not yet
    /// drawn is replaced, and the presentation wakes to draw it.
    pub fn submit_frame(&self, frame: Image) {
        self.registry.submit(self.id, frame);
    }
}

impl Drop for TextureRegistration {
    fn drop(&mut self) {
        self.registry.retire(self.id);
    }
}

impl fmt::Debug for TextureRegistration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextureRegistration")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The last texture id is issued once; after it every `register`
    /// refuses, so no id a stale draw names is issued again.
    #[test]
    fn exhausted_texture_ids_refuse_for_good() {
        let registry = TextureRegistry::new(Arc::new(|| {}));
        registry.shared.state.lock().ids = IdMint::starting_after(u64::MAX - 1);
        let last = registry.register().expect("the last id");
        assert_eq!(last.id().get(), u64::MAX);
        for _ in 0..2 {
            assert_eq!(registry.register().err(), Some(TextureIdsExhaustedError));
        }
        assert_eq!(registry.shared.state.lock().live.len(), 1);
    }
}
