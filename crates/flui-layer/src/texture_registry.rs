//! External textures a presentation draws (`Canvas::draw_texture`, ADR-0233), fed with
//! frames from any thread.
//!
//! A [`TextureRegistry`] belongs to one presentation. [`TextureRegistry::register`]
//! issues a [`TextureRegistration`]: an owned handle whose [`TextureId`] is never
//! issued again, which accepts frames until it is dropped. A frame is a CPU image
//! ([`TextureRegistration::submit_frame`]) or a GPU surface its producer lends
//! ([`TextureRegistration::submit_surface`], ADR-0440). Each is held as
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

use crate::external_surface::{ExternalSurface, SurfaceAccess};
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

/// A texture's frame not yet taken. Dropping a surface ends its access, which
/// runs its producer's callback, so one is never dropped under the registry's
/// lock.
enum Pending {
    Image(Image),
    Surface(SurfaceAccess),
}

#[derive(Default)]
struct State {
    /// Texture ids, never reissued: a stale layer or draw may still name
    /// a retired one.
    ids: IdMint<NonZeroU64>,
    /// Each live texture's frame not yet taken.
    live: FxHashMap<TextureId, Option<Pending>>,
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
/// texture that received one, as an image or as a surface, and the ids to
/// release. A texture has at most one entry in `frames` and `surfaces`
/// together.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct TextureUpdates {
    /// The newest CPU frame per texture since the previous update.
    pub frames: Vec<(TextureId, Image)>,
    /// The newest GPU surface per texture since the previous update
    /// (ADR-0440).
    pub surfaces: Vec<(TextureId, SurfaceAccess)>,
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
            surfaces: Vec::new(),
            retired: Vec::new(),
        }
    }

    /// Whether there is nothing to apply.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty() && self.surfaces.is_empty() && self.retired.is_empty()
    }

    /// Every texture these updates change the pixels of: one with a new
    /// frame or surface, and one retired.
    pub fn changed(&self) -> impl Iterator<Item = TextureId> + '_ {
        let frames = self.frames.iter().map(|(id, _)| *id);
        let surfaces = self.surfaces.iter().map(|(id, _)| *id);
        frames.chain(surfaces).chain(self.retired.iter().copied())
    }

    /// Fold `newer`, taken after these, into these, as one update that
    /// applies both: a texture's frame or surface in `newer` replaces what it
    /// has here, a texture `newer` retires loses it, and the retirements of
    /// both are kept. An id is never issued again, so no frame follows its
    /// retirement.
    pub fn merge(&mut self, newer: Self) {
        let Self {
            frames,
            surfaces,
            retired,
        } = newer;
        if self.is_empty() {
            *self = Self {
                frames,
                surfaces,
                retired,
            };
            return;
        }
        let replaced = |id: &TextureId| {
            retired.contains(id)
                || frames.iter().any(|(newer_id, _)| newer_id == id)
                || surfaces.iter().any(|(newer_id, _)| newer_id == id)
        };
        self.frames.retain(|(id, _)| !replaced(id));
        self.surfaces.retain(|(id, _)| !replaced(id));
        self.frames.extend(frames);
        self.surfaces.extend(surfaces);
        self.retired.extend(retired);
    }

    /// Puts `pending` in as `id`'s entry and hands back the entry it
    /// replaces, of either kind, for the caller to drop where it holds no
    /// lock.
    fn replace(&mut self, id: TextureId, pending: Pending) -> Option<Pending> {
        let held = self.take(id);
        match pending {
            Pending::Image(image) => self.frames.push((id, image)),
            Pending::Surface(surface) => self.surfaces.push((id, surface)),
        }
        held
    }

    /// Takes `id`'s entry out.
    fn take(&mut self, id: TextureId) -> Option<Pending> {
        if let Some(at) = self.frames.iter().position(|(held, _)| *held == id) {
            return Some(Pending::Image(self.frames.remove(at).1));
        }
        let at = self.surfaces.iter().position(|(held, _)| *held == id)?;
        Some(Pending::Surface(self.surfaces.remove(at).1))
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
    /// [`TextureUpdates::merge`] folds a newer update: a backend that keeps
    /// one buffer across frames takes them without allocating once the
    /// buffer has grown to its working size.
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
                for (id, frame) in live.iter_mut() {
                    let Some(frame) = frame.take() else { continue };
                    replaced.extend(into.replace(*id, frame));
                }
                *pending = 0;
            }
            if !retired.is_empty() {
                replaced.extend(retired.iter().filter_map(|id| into.take(*id)));
                into.retired.append(retired);
            }
        }
        drop(replaced);
    }

    fn submit(&self, id: TextureId, frame: Pending) {
        // The frame a newer one replaces, or this one when its texture is
        // gone, drops after the lock.
        let replaced = {
            let mut state = self.shared.state.lock();
            let State { live, pending, .. } = &mut *state;
            match live.get_mut(&id) {
                Some(slot) => {
                    let replaced = slot.replace(frame);
                    if replaced.is_none() {
                        *pending += 1;
                    }
                    Ok(replaced)
                }
                None => Err(frame),
            }
        };
        let replaced = match replaced {
            Ok(replaced) => replaced,
            Err(unplaced) => {
                drop(unplaced);
                return;
            }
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
        self.registry.submit(self.id, Pending::Image(frame));
    }

    /// Lends the texture a GPU surface as its next frame, from any thread,
    /// and wakes the presentation to draw it (ADR-0440). The raster side
    /// samples the surface's memory in place: no texel is copied on the CPU
    /// or uploaded. A surface not yet drawn is replaced like a frame, and
    /// every surface's [`ExternalSurface::ended`] callback runs once, when no
    /// frame reads it any more or none ever did.
    pub fn submit_surface(&self, surface: ExternalSurface) {
        self.registry
            .submit(self.id, Pending::Surface(SurfaceAccess::begin(surface)));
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
