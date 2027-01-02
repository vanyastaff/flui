//! The loop's handle on the host: [`SharedRasterHost`] runs work on the
//! [`RasterHost`] when it is free and keeps what met it busy until the turn
//! that holds it ends. Work deferred is never dropped, and its first panic is
//! held for a window's wake to resume.

use std::cell::RefCell;
use std::rc::Rc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
use super::thread_link::{Leaving, ThreadLink};
use super::{DeviceReports, HostPrograms, RasterFactory, RasterHost};

use flui_engine::RasterPlacement;
use flui_foundation::PopupId;
use flui_foundation::PresentationAddress;
use flui_foundation::panic::FirstPanic;
#[cfg(not(target_arch = "wasm32"))]
use flui_platform::SurfaceTarget;
use flui_platform::popup::PopupSurfaceChange;

/// The loop's raster host, owner-local (ADR-0323 §1).
///
/// The host is busy while it turns the executor, which runs code that is not
/// ours (a tracing subscriber, a scene's or target's `Drop`). Work that
/// finds it busy and must not be lost (a window's detach, a memory trim) is
/// kept here and done when the turn that holds the host ends.
#[derive(Clone)]
pub(crate) struct SharedRasterHost {
    host: Rc<RefCell<RasterHost>>,
    deferred_work: Rc<DeferredWork>,
    /// Where the executor turns, read by each frame's sink for its in-flight
    /// limit.
    pub(super) placement: RasterPlacement,
    /// Scratch for the settlements a window's wake drains, kept between
    /// wakes.
    #[cfg_attr(
        all(
            any(target_os = "android", target_os = "ios", target_arch = "wasm32"),
            not(all(test, feature = "testing"))
        ),
        expect(dead_code, reason = "only the desktop loop turns a raster thread")
    )]
    pub(super) settled: Rc<RefCell<Vec<flui_runtime::sink::FrameSettlement>>>,
    /// The raster thread and its slots, shared with the host, so a window's
    /// detach that meets the host busy still waits for the thread before
    /// the window goes.
    #[cfg(not(target_arch = "wasm32"))]
    link: Rc<RefCell<ThreadLink>>,
    /// The report of the device the host's executor draws on, shared with
    /// the host, which places and retires the executor.
    device_reports: DeviceReports,
    /// Fragment programs registered for the host's executor.
    programs: HostPrograms,
}

impl Default for SharedRasterHost {
    /// The application's GPU context, turned inline: the host every runner
    /// but the desktop loop keeps.
    fn default() -> Self {
        Self::placed_on(RasterFactory::default(), RasterPlacement::default())
    }
}

/// Work that met a busy host.
#[derive(Default)]
pub(super) struct DeferredWork {
    has_pending: std::cell::Cell<bool>,
    detach: RefCell<Vec<PresentationAddress>>,
    /// Surfaces the platform released or gave back, in the order it did.
    surfaces: RefCell<Vec<(PresentationAddress, bool)>>,
    /// Slot visibility changes that arrived while the host was turning.
    visibilities: RefCell<Vec<(PresentationAddress, flui_engine::executor::SlotVisibility)>>,
    /// Surfaces of popups that came or went, in order.
    popups: RefCell<Vec<(PresentationAddress, PopupId, PopupSurfaceChange)>>,
    trim: std::cell::Cell<Option<flui_foundation::memory::MemoryPressureLevel>>,
    /// The first panic of that work, held until a window's wake resumes it
    /// ([`SharedRasterHost::take_deferred_panic`]) instead of in place of
    /// the answer of whatever ran before the work.
    panic: RefCell<FirstPanic>,
}

/// Resume `caught`, or, on a thread already unwinding (a window dropped by
/// another panic), say it before `FirstPanic` discards it.
pub(super) fn resume_unless_unwinding(caught: FirstPanic) {
    if std::thread::panicking() {
        if let Some(caught) = caught.into_caught() {
            tracing::error!(
                panic = caught.text().unwrap_or("<non-text payload>"),
                panic_location = ?caught.location(),
                "raster host: a GPU panic met another panic's unwind"
            );
        }
        return;
    }
    caught.resume();
}

impl Drop for DeferredWork {
    fn drop(&mut self) {
        // The run ended before a wake resumed it: said, not lost silently.
        if let Some(caught) = std::mem::take(self.panic.get_mut()).into_caught() {
            tracing::error!(
                panic = caught.text().unwrap_or("<non-text payload>"),
                panic_location = ?caught.location(),
                "raster host: a closed window's GPU panic outlived the run"
            );
        }
    }
}

impl SharedRasterHost {
    /// A host whose executor will be placed on `factory`'s backend, turned
    /// in `placement`.
    #[cfg_attr(
        all(
            any(target_os = "android", target_os = "ios", target_arch = "wasm32"),
            not(all(test, feature = "testing"))
        ),
        expect(
            dead_code,
            reason = "the mobile and web runners keep the default GPU host; only the desktop loop picks a factory"
        )
    )]
    pub(crate) fn new(factory: RasterFactory, placement: RasterPlacement) -> Self {
        Self::placed_on(factory, placement)
    }

    /// Where the application's handle reads the device this host's executor
    /// draws on, for as long as the host serves the loop.
    #[cfg_attr(
        any(target_os = "android", target_os = "ios", target_arch = "wasm32"),
        expect(
            dead_code,
            reason = "only the desktop loop has an application handle to ask"
        )
    )]
    pub(crate) fn device_reports(&self) -> DeviceReports {
        self.device_reports.clone()
    }

    /// Fragment-program registrations shared with this host.
    #[cfg_attr(
        any(target_os = "android", target_os = "ios"),
        expect(
            dead_code,
            reason = "Android and iOS seed programs through `RasterHost::attach`; desktop and web also reach them through `SharedRasterHost`"
        )
    )]
    pub(crate) fn programs(&self) -> HostPrograms {
        self.programs.clone()
    }

    fn placed_on(factory: RasterFactory, placement: RasterPlacement) -> Self {
        let host = RasterHost::new(factory, placement);
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            link: Rc::clone(&host.link),
            device_reports: host.device_reports.clone(),
            programs: host.programs.clone(),
            host: Rc::new(RefCell::new(host)),
            deferred_work: Rc::default(),
            placement,
            settled: Rc::default(),
        }
    }

    /// Run `with` on the host, then the work that met it busy meanwhile;
    /// `None` while the host is turning.
    pub(crate) fn try_with<R>(&self, with: impl FnOnce(&mut RasterHost) -> R) -> Option<R> {
        let mut host = self.host.try_borrow_mut().ok()?;
        let answer = with(&mut host);
        self.run_deferred(&mut host);
        let owner_turn_owed = host.take_owner_turn_owed();
        let host_panic = std::mem::take(&mut host.deferred_panic);
        let snapshot_deliveries = std::mem::take(&mut host.snapshot_deliveries);
        let snapshot_redraws = std::mem::take(&mut host.snapshot_redraws);
        // A raster thread's detaches are waited for with the host released,
        // and so is the wake a death asks of every window; a panic either
        // meets is held as the deferred work's is.
        #[cfg(not(target_arch = "wasm32"))]
        {
            let leaving = std::mem::take(&mut host.leaving);
            let death_wake = host.death_wake.take();
            drop(host);
            let mut caught = host_panic;
            let mut wedged = death_wake.is_some();
            for wait in leaving {
                wedged |= !wait.wait(&mut caught);
            }
            if wedged {
                self.keep_every_window(&mut caught);
            }
            if let Some(redraws) = death_wake {
                let _woken = caught.contain(|| redraws.wake());
            }
            for (callback, answer) in snapshot_deliveries {
                let _delivered = caught.contain(move || callback(answer));
            }
            for redraw in snapshot_redraws {
                let _asked = caught.contain(|| redraw.request_redraw());
            }
            self.hold_deferred(caught);
        }
        #[cfg(target_arch = "wasm32")]
        {
            drop(host);
            let mut caught = host_panic;
            for (callback, answer) in snapshot_deliveries {
                let _delivered = caught.contain(move || callback(answer));
            }
            for redraw in snapshot_redraws {
                let _asked = caught.contain(|| redraw.request_redraw());
            }
            self.hold_deferred(caught);
        }
        if owner_turn_owed {
            // With the host released: the wake is the platform's code.
            let mut caught = FirstPanic::new();
            let _asked = caught.contain(super::super::host::ask_owner_turn);
            self.hold_deferred(caught);
        }
        Some(answer)
    }

    /// Turn an inline executor whose idle release is due by `now`
    /// ([`RasterHost::release_idle`]). The turn is no window's, so a panic it
    /// meets is held with the deferred work's
    /// ([`take_deferred_panic`](Self::take_deferred_panic)). A host met
    /// turning is asked again at the owner's next turn, which this asks for.
    pub(crate) fn release_idle(&self, now: web_time::Instant) {
        let mut caught = FirstPanic::new();
        let released = self.try_with(|host| {
            let _turned = caught.contain(|| host.release_idle(now));
        });
        if released.is_none() {
            let _asked = caught.contain(super::super::host::ask_owner_turn);
        }
        self.hold_deferred(caught);
    }

    /// Sync desired fragment-program registrations and unregistrations onto the
    /// placed executor at the current run clock instant.
    #[cfg(all(
        test,
        not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
    ))]
    pub(crate) fn flush_programs(&self) {
        self.flush_programs_at(super::super::run_clock::now(), false);
    }

    /// Sync desired fragment-program registrations and unregistrations onto the
    /// placed executor during an owner wake (`now`), even when no window draws
    /// a frame. When the host is currently turning, schedules an owner turn so
    /// the pending sync runs once the host finishes.
    #[cfg_attr(
        any(target_os = "android", target_os = "ios"),
        expect(
            dead_code,
            reason = "mobile platforms have no cross-thread `AppHandle` program registration"
        )
    )]
    pub(crate) fn flush_programs_on_owner_turn(&self, now: web_time::Instant) {
        self.flush_programs_at(now, true);
    }

    #[cfg_attr(
        any(target_os = "android", target_os = "ios"),
        expect(
            dead_code,
            reason = "mobile platforms have no cross-thread `AppHandle` program registration"
        )
    )]
    fn flush_programs_at(&self, now: web_time::Instant, from_owner_turn: bool) {
        if self.programs.is_synced() {
            return;
        }
        let mut caught = FirstPanic::new();
        let flushed = self.try_with(|host| {
            host.flush_programs_at_held(now, from_owner_turn, &mut caught);
        });
        if flushed.is_none() {
            let _asked = caught.contain(super::super::host::ask_owner_turn);
        }
        self.hold_deferred(caught);
        if flushed.is_some() {
            resume_unless_unwinding(self.take_deferred_panic());
        }
    }

    /// Ask every attached window's host to keep its native window past its
    /// close: the raster thread is wedged (it did not answer a detach or an
    /// attach), and a wedged thread may
    /// still present over any surface it holds. Asked while the windows are
    /// open, so a close that comes later, by any path, already finds it
    /// (ADR-0305 §9). A host's panic is held in `caught`, and every other
    /// window is still asked.
    #[cfg(not(target_arch = "wasm32"))]
    fn keep_every_window(&self, caught: &mut FirstPanic) {
        // Read, then let go of the link before any host code runs.
        let Ok(link) = self.link.try_borrow() else {
            return;
        };
        let targets: Vec<Arc<dyn SurfaceTarget>> = link
            .slots
            .values()
            .map(|(_, target)| Arc::clone(target))
            .chain(link.popups.iter().map(|(.., target)| Arc::clone(target)))
            .collect();
        drop(link);
        for target in targets {
            let _kept = caught.contain(|| target.keep_past_close());
        }
    }

    /// Read the host; `None` while it is turning.
    pub(crate) fn try_read<R>(&self, read: impl FnOnce(&RasterHost) -> R) -> Option<R> {
        let host = self.host.try_borrow().ok()?;
        Some(read(&host))
    }

    /// Whether the loop owes `address`'s window its in-flight floor
    /// (`RasterHost::floor_owed`): while the host is turning the floor stands,
    /// that turn answers it. The one rule the loop's wake and each runtime's
    /// half of what keeps the application from being idle read
    /// (`RuntimeHostServices::with_floor_owed`).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn floor_owed(&self, address: PresentationAddress) -> bool {
        self.try_read(|host| host.floor_owed(address))
            .unwrap_or(true)
    }

    /// The ticks `address`'s motion tracks were drawn at so far, for a performance span
    /// (`RuntimeHostServices::with_track_ticks`); `None` while the host is turning, and for a
    /// window with no slot.
    pub(crate) fn track_ticks(
        &self,
        address: PresentationAddress,
    ) -> Option<flui_layer::TrackTicks> {
        self.try_read(|host| host.track_ticks(address)).flatten()
    }

    /// What `address`'s last presented frame was presented with (ADR-0462
    /// §3); `None` while the host is turning, which a platform's frame
    /// request does not reach.
    pub(crate) fn present_grant(
        &self,
        address: PresentationAddress,
    ) -> Option<flui_engine::PresentGrant> {
        self.try_read(|host| host.present_grant(address)).flatten()
    }

    /// Whether a snapshot of `address` waits for a frame that leaves an image
    /// of its window ([`RasterHost::owes_kept_image`]); `false` while the host
    /// is turning, which a platform's frame request does not reach.
    pub(crate) fn owes_kept_image(&self, address: PresentationAddress) -> bool {
        self.try_read(|host| host.owes_kept_image(address))
            .unwrap_or(false)
    }

    /// Whether the host paces `address`'s frames by the refresh period
    /// ([`RasterHost::paces_by_refresh`]); `false` while the host is turning.
    #[cfg(all(
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    pub(crate) fn paces_by_refresh(&self, address: PresentationAddress) -> bool {
        self.try_read(|host| host.paces_by_refresh(address))
            .unwrap_or(false)
    }

    /// Request a live window snapshot for `address` (ADR-0472 §1, §4),
    /// invoking `on_answer` once on the owner's thread after the host borrow
    /// is released.
    pub(crate) fn request_window_snapshot(
        &self,
        address: PresentationAddress,
        region: Option<flui_foundation::geometry::DeviceRect>,
        on_answer: flui_runtime::snapshot::WindowSnapshotCallback,
    ) {
        let mut boxed_cb = Some(on_answer);
        let ran = self.try_with(|host| {
            let cb = boxed_cb.take().expect("BUG: callback taken once");
            host.request_snapshot(
                address,
                region,
                Box::new(move |answer| cb(super::snapshot::into_runtime_answer(answer))),
            );
        });
        if ran.is_none()
            && let Some(cb) = boxed_cb
        {
            cb(flui_runtime::snapshot::WindowSnapshotAnswer::Refused(
                flui_runtime::snapshot::WindowSnapshotRefusal::Busy,
            ));
        }
    }

    /// Release `address`'s slot now, or when the turn that holds the host
    /// ends.
    pub(crate) fn detach(&self, address: PresentationAddress) {
        if self.try_with(|host| host.detach(address)).is_none() {
            self.deferred_work.detach.borrow_mut().push(address);
            self.deferred_work.has_pending.set(true);
            // A surface a popup of it was to have goes with it, before the host took it.
            let popups = std::mem::take(&mut *self.deferred_work.popups.borrow_mut());
            let (kept, gone) = (popups.into_iter()).partition::<Vec<_>, _>(|(of, _, change)| {
                *of != address || matches!(change, PopupSurfaceChange::Release)
            });
            self.deferred_work.popups.replace(kept);
            let mut caught = FirstPanic::new();
            caught.contain(|| drop(gone));
            self.hold_deferred(caught);
            // Its popups first, the last opened before the others.
            #[cfg(not(target_arch = "wasm32"))]
            {
                let mut caught = FirstPanic::new();
                while let Some(wait) = self
                    .link
                    .try_borrow_mut()
                    .ok()
                    .and_then(|mut link| link.leave_last_popup(address))
                {
                    if !wait.wait(&mut caught) {
                        self.keep_every_window(&mut caught);
                    }
                }
                self.hold_deferred(caught);
            }
            // A raster thread draws on concurrently, and the window goes when
            // this returns: its slot comes down first, and the host forgets it
            // when the turn that holds it ends.
            #[cfg(not(target_arch = "wasm32"))]
            if self.wait_while_busy(address, Leaving::Slot)
                && let Ok(mut link) = self.link.try_borrow_mut()
            {
                // The slot it took down is not the link's any more: the
                // host's deferred detach then expects the thread to answer
                // it stale, and still says so of any other slot.
                let _forgotten = link.slots.remove(&address);
            }
            return;
        }
        // A detach answers nothing, so the deferred work it ran resumes its
        // panic here: the window it closed may have been the last to wake.
        resume_unless_unwinding(self.take_deferred_panic());
    }

    /// Have the raster thread let go of `leaving` of `address`'s window while
    /// another call holds the host, and answer whether it did: `false` too where no
    /// thread holds it. A panic met is held for a window's wake to resume.
    #[cfg(not(target_arch = "wasm32"))]
    fn wait_while_busy(&self, address: PresentationAddress, leaving: Leaving) -> bool {
        // Read, then let go of the link before the wait, which runs a host's code.
        let wait = self
            .link
            .try_borrow()
            .ok()
            .and_then(|link| link.wait_for(address, leaving));
        let Some(wait) = wait else {
            return false;
        };
        let mut caught = FirstPanic::new();
        let let_go = wait.wait(&mut caught);
        if !let_go {
            self.keep_every_window(&mut caught);
        }
        self.hold_deferred(caught);
        let_go
    }

    /// Wait until every frame `address`'s window sent is settled, at most
    /// `bound`, and answer whether they are: at once where the owner draws them
    /// itself. No borrow of the host is held, since the platform's wait may call
    /// the application meanwhile ([`flui_platform::OwnerWait`]).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn await_frames(
        &self,
        address: PresentationAddress,
        bound: std::time::Duration,
    ) -> bool {
        let drawing = self
            .link
            .try_borrow()
            .ok()
            .and_then(|link| link.drawing(address));
        let settled =
            drawing.is_none_or(|(thread, sender, slot)| thread.await_frames(&sender, slot, bound));
        if !settled {
            tracing::debug!(?address, ?bound, "a resized window's frame is late");
        }
        settled
    }

    /// The platform gave `address`'s window a surface (`available`) or is
    /// taking it away ([`RasterHost::set_surface`]), now, or when the turn
    /// that holds the host ends. A raster thread lets go of the surface before
    /// this returns either way; an inline executor's release that met the host
    /// turning lands after the platform's callback returned, which only a
    /// platform callback re-entering the GPU work can cause. Answers whether the window's next frame repaints in
    /// full: a surface given back while the host is busy is taken as on its
    /// way.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(dead_code, reason = "no page takes a canvas's surface away")
    )]
    pub(crate) fn set_surface(&self, address: PresentationAddress, available: bool) -> bool {
        if let Some(restoring) = self.try_with(|host| host.set_surface(address, available)) {
            // A surface change answers nothing the deferred work can take
            // the place of, as a detach does.
            resume_unless_unwinding(self.take_deferred_panic());
            return restoring;
        }
        tracing::warn!("raster host: a window's surface change met the host turning");
        self.deferred_work
            .surfaces
            .borrow_mut()
            .push((address, available));
        self.deferred_work.has_pending.set(true);
        // The surface goes when this returns, whatever the host is busy with.
        #[cfg(not(target_arch = "wasm32"))]
        if !available {
            let _let_go = self.wait_while_busy(address, Leaving::Surface);
        }
        available
    }

    /// Popup `popup` of `address`'s window has the surface `change` names, or is about to lose it
    /// ([`RasterHost::change_popup_held`]), now, or when the turn that holds the host ends. A
    /// raster thread lets go of a surface released before this returns either way; an inline
    /// executor that met the host turning does when the turn ends, as for a window's surface
    /// ([`Self::set_surface`]).
    #[cfg_attr(
        target_arch = "wasm32",
        expect(dead_code, reason = "a page shows no popup past its canvas")
    )]
    pub(crate) fn change_popup(
        &self,
        address: PresentationAddress,
        popup: PopupId,
        change: PopupSurfaceChange,
    ) {
        #[cfg(not(target_arch = "wasm32"))]
        let released = matches!(change, PopupSurfaceChange::Release);
        let mut caught = FirstPanic::new();
        let mut change = Some(change);
        let done = self.try_with(|host| {
            if let Some(change) = change.take() {
                host.change_popup_held(address, popup, change, &mut caught);
            }
        });
        if let Some(change) = change {
            let mut deferred = self.deferred_work.popups.borrow_mut();
            // One it was to have, and is gone before the host took it, is never drawn on.
            if matches!(change, PopupSurfaceChange::Release) {
                deferred.retain(|(of, id, _)| (*of, *id) != (address, popup));
            }
            deferred.push((address, popup, change));
            self.deferred_work.has_pending.set(true);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if done.is_none()
            && released
            && let Some(wait) = self
                .link
                .try_borrow_mut()
                .ok()
                .and_then(|mut link| link.leave_popup(address, popup))
            && !wait.wait(&mut caught)
        {
            self.keep_every_window(&mut caught);
        }
        self.hold_deferred(caught);
        if done.is_some() {
            resume_unless_unwinding(self.take_deferred_panic());
        }
    }

    /// Update `address`'s slot visibility now, or when the turn that holds the
    /// host ends.
    pub(crate) fn set_visibility(
        &self,
        address: PresentationAddress,
        visibility: flui_engine::executor::SlotVisibility,
    ) {
        if self
            .try_with(|host| host.set_visibility(address, visibility))
            .is_some()
        {
            resume_unless_unwinding(self.take_deferred_panic());
            return;
        }
        self.deferred_work
            .visibilities
            .borrow_mut()
            .push((address, visibility));
        self.deferred_work.has_pending.set(true);
    }

    /// Trim the GPU memory behind every slot now, or when the turn that
    /// holds the host ends; the strongest of the trims asked meanwhile.
    pub(crate) fn reclaim(&self, level: flui_foundation::memory::MemoryPressureLevel) {
        let mut caught = FirstPanic::new();
        if self
            .try_with(|host| host.reclaim_held(level, &mut caught))
            .is_none()
        {
            let strongest = self
                .deferred_work
                .trim
                .get()
                .map_or(level, |held| held.max(level));
            self.deferred_work.trim.set(Some(strongest));
            self.deferred_work.has_pending.set(true);
            return;
        }
        self.hold_deferred(caught);
        // A trim answers nothing, as a detach does.
        resume_unless_unwinding(self.take_deferred_panic());
    }

    /// Take the first panic of the work that met the host busy, for a
    /// window's wake to resume once it has nothing left to answer.
    pub(crate) fn take_deferred_panic(&self) -> FirstPanic {
        self.deferred_work
            .panic
            .try_borrow_mut()
            .map_or_else(|_| FirstPanic::new(), |mut held| std::mem::take(&mut *held))
    }

    /// Run the work that met the host busy. Each item runs whatever an
    /// earlier one did; the first panic is held for
    /// [`take_deferred_panic`](Self::take_deferred_panic), so it does not
    /// take the place of the answer `try_with` returns.
    fn run_deferred(&self, host: &mut RasterHost) {
        let mut caught = FirstPanic::new();
        while self.deferred_work.has_pending.take() {
            let surfaces = std::mem::take(&mut *self.deferred_work.surfaces.borrow_mut());
            let visibilities = std::mem::take(&mut *self.deferred_work.visibilities.borrow_mut());
            let popups = std::mem::take(&mut *self.deferred_work.popups.borrow_mut());
            let detach = std::mem::take(&mut *self.deferred_work.detach.borrow_mut());
            let trim = self.deferred_work.trim.take();
            if popups.is_empty()
                && surfaces.is_empty()
                && visibilities.is_empty()
                && detach.is_empty()
                && trim.is_none()
            {
                break;
            }
            for (address, available) in surfaces {
                let _restoring = host.set_surface_held(address, available, &mut caught);
            }
            for (address, visibility) in visibilities {
                host.set_visibility_held(address, visibility, &mut caught);
            }
            for (address, popup, change) in popups {
                host.change_popup_held(address, popup, change, &mut caught);
            }
            for address in detach {
                host.detach_closed(address, &mut caught);
            }
            if let Some(level) = trim {
                host.reclaim_held(level, &mut caught);
            }
        }
        let skip_programs = host.placed.as_mut().is_some_and(|placed| {
            let attempted = std::mem::take(&mut placed.programs_attempted_in_turn);
            attempted
                || placed.sender_closed
                || placed
                    .program_retry_at
                    .is_some_and(|at| super::super::run_clock::now() < at)
        });
        if !skip_programs && host.placed.is_some() && !host.programs.is_synced() {
            host.flush_programs_held(&mut caught);
        }
        if let Some(placed) = host.placed.as_mut() {
            placed.programs_attempted_in_turn = false;
        }
        self.hold_deferred(caught);
    }

    /// Hold `caught` for [`take_deferred_panic`](Self::take_deferred_panic).
    fn hold_deferred(&self, caught: FirstPanic) {
        if let Ok(mut held) = self.deferred_work.panic.try_borrow_mut() {
            held.absorb(caught);
        } else {
            // Only a payload's own `Drop` runs while it is borrowed.
            resume_unless_unwinding(caught);
        }
    }
}
