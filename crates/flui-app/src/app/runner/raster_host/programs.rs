//! Fragment programs registered with the loop's raster host
//! ([`AppConfig::fragment_program`](crate::AppConfig::fragment_program)).

use std::{num::NonZeroU64, sync::Arc};

use flui_engine::{
    MAX_REGISTERED_PROGRAMS, ProgramDraws,
    executor::{RasterBackend, RasterCommand},
};
use flui_foundation::sync::CrossThreadMutex;
use flui_painting::paint::FragmentProgram;

struct DesiredProgram {
    revision: u64,
    draws: ProgramDraws,
}

struct SyncedProgram {
    revision: u64,
    program: FragmentProgram,
}

#[derive(Default)]
struct State {
    next_revision: u64,
    desired_epoch: u64,
    synced_epoch: u64,
    /// Desired registered programs in registration order, bounded to at most
    /// [`MAX_REGISTERED_PROGRAMS`].
    desired: Vec<DesiredProgram>,
    /// Programs currently registered on the placed executor, bounded to at most
    /// [`MAX_REGISTERED_PROGRAMS`].
    synced: Vec<SyncedProgram>,
    /// Whether an [`AppConfig`](crate::AppConfig) already seeded this host.
    seeded: bool,
}

impl State {
    const fn is_synced(&self) -> bool {
        self.synced_epoch == self.desired_epoch
    }

    fn bump_revision(&mut self) -> u64 {
        self.next_revision = self
            .next_revision
            .checked_add(1)
            .expect("fragment program revision counter exhausted");
        self.desired_epoch = self.next_revision;
        self.next_revision
    }
}

pub(super) enum SyncStep {
    Unregister(FragmentProgram),
    Register { revision: u64, draws: ProgramDraws },
}

impl SyncStep {
    pub(super) fn into_command(self) -> (SyncCompletion, RasterCommand) {
        match self {
            Self::Unregister(program) => {
                let id = program.id();
                (
                    SyncCompletion::Unregistered(id),
                    RasterCommand::UnregisterFragmentProgram { program },
                )
            }
            Self::Register { revision, draws } => {
                let program = draws.program().clone();
                (
                    SyncCompletion::Registered { revision, program },
                    RasterCommand::RegisterFragmentProgram { draws },
                )
            }
        }
    }
}

pub(super) enum SyncCompletion {
    Unregistered(NonZeroU64),
    Registered {
        revision: u64,
        program: FragmentProgram,
    },
}

/// Token returned when staging a registration before waking the owner, allowing
/// atomic rollback if waking the owner fails.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
pub(crate) struct StagedRegister {
    id: NonZeroU64,
    staged_revision: u64,
    previous: Option<(usize, DesiredProgram)>,
    previous_desired_epoch: u64,
}

/// Token returned when staging an unregistration before waking the owner,
/// allowing rollback if waking the owner fails.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
pub(crate) struct StagedUnregister {
    removed: Option<(usize, DesiredProgram)>,
    previous_desired_epoch: u64,
}

/// Shared fragment-program registrations across the application handle,
/// [`SharedRasterHost`](super::SharedRasterHost), and
/// [`RasterHost`](super::RasterHost).
#[derive(Clone, Default)]
pub(crate) struct HostPrograms {
    state: Arc<CrossThreadMutex<State>>,
}

impl HostPrograms {
    /// Whether the placed executor has already received every desired
    /// registration and unregistration.
    pub(crate) fn is_synced(&self) -> bool {
        self.state.lock().is_synced()
    }

    /// Seeds `configured` once when the host has not yet been seeded by the
    /// loop's bootstrap.
    pub(crate) fn seed_once(&self, configured: &[ProgramDraws]) {
        if configured.is_empty() && self.state.lock().seeded {
            return;
        }
        {
            let mut state = self.state.lock();
            if state.seeded {
                return;
            }
            state.seeded = true;
        }
        self.apply_configured(configured, false);
    }

    /// Replaces the host's configured programs at application start or desktop
    /// development restart.
    #[cfg(all(
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    pub(crate) fn install_configured(&self, configured: &[ProgramDraws]) {
        self.state.lock().seeded = true;
        self.apply_configured(configured, true);
    }

    fn apply_configured(&self, configured: &[ProgramDraws], replace_existing: bool) {
        let mut accepted = Vec::with_capacity(configured.len().min(MAX_REGISTERED_PROGRAMS));
        for draws in configured {
            if let Err(error) = flui_engine::validate_fragment_program(draws.program()) {
                tracing::warn!(
                    %error,
                    "configured fragment program failed validation and was skipped"
                );
                continue;
            }
            let id = draws.program().id();
            accepted.retain(|held: &ProgramDraws| held.program().id() != id);
            if accepted.len() >= MAX_REGISTERED_PROGRAMS {
                tracing::warn!(
                    limit = MAX_REGISTERED_PROGRAMS,
                    label = draws.program().label(),
                    "configured fragment program exceeds MAX_REGISTERED_PROGRAMS and was skipped"
                );
                continue;
            }
            accepted.push(draws.clone());
        }
        let mut dropped = Vec::new();
        {
            let mut state = self.state.lock();
            if replace_existing {
                let mut i = 0;
                while i < state.desired.len() {
                    let keep = accepted
                        .iter()
                        .any(|next| next.program().id() == state.desired[i].draws.program().id());
                    if keep {
                        i += 1;
                    } else {
                        let removed = state.desired.remove(i);
                        let _ = state.bump_revision();
                        dropped.push(removed);
                    }
                }
            }
            for draws in accepted {
                let id = draws.program().id();
                if let Some(pos) = state
                    .desired
                    .iter()
                    .position(|held| held.draws.program().id() == id)
                {
                    let old = state.desired.remove(pos);
                    dropped.push(old);
                } else if state.desired.len() >= MAX_REGISTERED_PROGRAMS {
                    continue;
                }
                let revision = state.bump_revision();
                state.desired.push(DesiredProgram { revision, draws });
            }
        }
        drop(dropped);
    }

    /// Validates `draws` against the engine's host-module rules without
    /// acquiring any lock.
    #[cfg(all(
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    pub(crate) fn validate(draws: &ProgramDraws) -> Result<(), crate::FragmentProgramError> {
        if let Err(error) = flui_engine::validate_fragment_program(draws.program()) {
            return Err(
                if let flui_engine::Error::InvalidFragmentShader { label, reason } = error {
                    crate::FragmentProgramError::InvalidShader { label, reason }
                } else {
                    crate::FragmentProgramError::InvalidShader {
                        label: draws.program().label().to_owned(),
                        reason: error.to_string(),
                    }
                },
            );
        }
        Ok(())
    }

    /// Stages `draws` into desired state before waking the owner thread, so an
    /// owner turn that runs immediately observes the registration.
    #[cfg(all(
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    pub(crate) fn stage_register(
        &self,
        draws: ProgramDraws,
    ) -> Result<StagedRegister, crate::FragmentProgramError> {
        let mut state = self.state.lock();
        let id = draws.program().id();
        let existing_pos = state
            .desired
            .iter()
            .position(|held| held.draws.program().id() == id);
        if existing_pos.is_none() && state.desired.len() >= MAX_REGISTERED_PROGRAMS {
            return Err(crate::FragmentProgramError::LimitReached {
                limit: MAX_REGISTERED_PROGRAMS,
            });
        }
        let previous_desired_epoch = state.desired_epoch;
        let previous = existing_pos.map(|pos| (pos, state.desired.remove(pos)));
        let staged_revision = state.bump_revision();
        state.desired.push(DesiredProgram {
            revision: staged_revision,
            draws,
        });
        drop(state);
        Ok(StagedRegister {
            id,
            staged_revision,
            previous,
            previous_desired_epoch,
        })
    }

    /// Commits a staged registration after waking the owner, dropping any
    /// replaced program outside all locks.
    #[cfg(all(
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    pub(crate) fn commit_register(staged: StagedRegister) {
        drop(staged.previous);
    }

    /// Rolls back a staged registration when waking the owner failed.
    #[cfg(all(
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    pub(crate) fn rollback_register(&self, staged: StagedRegister) {
        let mut dropped = None;
        {
            let mut state = self.state.lock();
            if let Some(pos) = state.desired.iter().position(|held| {
                held.draws.program().id() == staged.id && held.revision == staged.staged_revision
            }) {
                dropped = Some(state.desired.remove(pos));
                if let Some((prev_pos, prev)) = staged.previous {
                    let insert_at = prev_pos.min(state.desired.len());
                    state.desired.insert(insert_at, prev);
                }
                if state.desired_epoch == staged.staged_revision {
                    state.desired_epoch = staged.previous_desired_epoch;
                }
            }
        }
        drop(dropped);
    }

    /// Stages `program`'s removal before waking the owner thread.
    #[cfg(all(
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    pub(crate) fn stage_unregister(&self, program: &FragmentProgram) -> StagedUnregister {
        let mut state = self.state.lock();
        let previous_desired_epoch = state.desired_epoch;
        let id = program.id();
        let removed = state
            .desired
            .iter()
            .position(|held| held.draws.program().id() == id)
            .map(|pos| (pos, state.desired.remove(pos)));
        // Bump even if `desired` did not hold `id` when `synced` still holds it.
        let in_synced = state.synced.iter().any(|entry| entry.program.id() == id);
        if removed.is_some() || in_synced {
            let _ = state.bump_revision();
        }
        drop(state);
        StagedUnregister {
            removed,
            previous_desired_epoch,
        }
    }

    /// Commits a staged unregistration after waking the owner, dropping any
    /// removed program outside all locks.
    #[cfg(all(
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    pub(crate) fn commit_unregister(staged: StagedUnregister) {
        drop(staged.removed);
    }

    /// Rolls back a staged unregistration when waking the owner failed.
    #[cfg(all(
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    pub(crate) fn rollback_unregister(&self, staged: StagedUnregister) {
        if let Some((pos, entry)) = staged.removed {
            let mut state = self.state.lock();
            let id = entry.draws.program().id();
            let already_present = state
                .desired
                .iter()
                .any(|held| held.draws.program().id() == id);
            if !already_present && state.desired.len() < MAX_REGISTERED_PROGRAMS {
                let insert_at = pos.min(state.desired.len());
                state.desired.insert(insert_at, entry);
                state.desired_epoch = staged.previous_desired_epoch;
            }
        }
    }

    /// Clears synced tracking when an executor is retired, so a replacement
    /// executor receives the full desired set.
    pub(super) fn clear_synced(&self) {
        let cleared = {
            let mut state = self.state.lock();
            let cleared = std::mem::take(&mut state.synced);
            if state.desired.is_empty() {
                state.synced_epoch = state.desired_epoch;
            } else {
                state.synced_epoch = 0;
            }
            cleared
        };
        drop(cleared);
    }

    /// Registers every desired program directly onto a newly constructed
    /// `backend` before it is wrapped in a `RasterExecutor`, recording the
    /// synced state.
    pub(super) fn seed_backend(&self, backend: &mut dyn RasterBackend) {
        let (snapshot_epoch, snapshot, old_synced) = {
            let mut state = self.state.lock();
            let old_synced = std::mem::take(&mut state.synced);
            let snapshot: Vec<(u64, ProgramDraws)> = state
                .desired
                .iter()
                .map(|entry| (entry.revision, entry.draws.clone()))
                .collect();
            (state.desired_epoch, snapshot, old_synced)
        };
        drop(old_synced);

        let mut seeded = Vec::with_capacity(snapshot.len());
        for (revision, draws) in snapshot {
            let program = draws.program().clone();
            if let Err(error) = backend.register_fragment_program(draws) {
                tracing::warn!(
                    %error,
                    "raster host: pre-registered fragment program refused by backend"
                );
            }
            seeded.push(SyncedProgram { revision, program });
        }

        let mut state = self.state.lock();
        state.synced = seeded;
        if state.desired_epoch == snapshot_epoch {
            state.synced_epoch = snapshot_epoch;
        }
    }

    /// Computes the next unsynced command to send to the placed executor,
    /// always returning unregistrations ahead of registrations so the backend
    /// never exceeds [`MAX_REGISTERED_PROGRAMS`]. Marks the state synced and
    /// returns `None` once `synced` matches `desired`.
    pub(super) fn next_step(&self) -> Option<SyncStep> {
        let mut state = self.state.lock();
        if state.is_synced() {
            return None;
        }
        for synced in &state.synced {
            let id = synced.program.id();
            let still_desired = state
                .desired
                .iter()
                .any(|entry| entry.draws.program().id() == id);
            if !still_desired {
                return Some(SyncStep::Unregister(synced.program.clone()));
            }
        }
        for desired in &state.desired {
            let id = desired.draws.program().id();
            let matches_synced = state
                .synced
                .iter()
                .any(|entry| entry.program.id() == id && entry.revision == desired.revision);
            if !matches_synced {
                return Some(SyncStep::Register {
                    revision: desired.revision,
                    draws: desired.draws.clone(),
                });
            }
        }
        state.synced_epoch = state.desired_epoch;
        None
    }

    /// Records that `completion` was accepted by the placed executor's
    /// lifecycle queue.
    pub(super) fn complete_step(&self, completion: SyncCompletion) {
        let mut dropped = None;
        {
            let mut state = self.state.lock();
            match completion {
                SyncCompletion::Unregistered(id) => {
                    if let Some(pos) = state
                        .synced
                        .iter()
                        .position(|entry| entry.program.id() == id)
                    {
                        dropped = Some(state.synced.remove(pos));
                    }
                }
                SyncCompletion::Registered { revision, program } => {
                    let id = program.id();
                    if let Some(pos) = state
                        .synced
                        .iter()
                        .position(|entry| entry.program.id() == id)
                    {
                        dropped = Some(state.synced.remove(pos));
                    }
                    state.synced.push(SyncedProgram { revision, program });
                }
            }
            // Mark synced immediately if `synced` now matches `desired`.
            let all_removed = state.synced.iter().all(|synced| {
                state
                    .desired
                    .iter()
                    .any(|desired| desired.draws.program().id() == synced.program.id())
            });
            let all_registered = state.desired.iter().all(|desired| {
                let id = desired.draws.program().id();
                state
                    .synced
                    .iter()
                    .any(|synced| synced.program.id() == id && synced.revision == desired.revision)
            });
            if all_removed && all_registered {
                state.synced_epoch = state.desired_epoch;
            }
        }
        drop(dropped);
    }
}

impl std::fmt::Debug for HostPrograms {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostPrograms").finish_non_exhaustive()
    }
}
