//! Off-owner desktop z-order covering tracker for Win32 windows (ADR-0357 §2).
//!
//! Win32 delivers no occlusion message when opaque desktop windows cover a
//! shown top-level window. Evaluating desktop z-order (`EnumWindows` and DWM
//! attributes) on the owner thread would stall UI turns and wake the owner for
//! every show, hide or move of unrelated processes.
//!
//! `OcclusionWatch` runs that evaluation on a dedicated background worker
//! thread in `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2` physical pixels while
//! at least one FLUI window lives on the owner thread. The worker coalesces
//! WinEvent bursts, excludes non-covering windows ([`rules::is_opaque_occluder`]),
//! subtracts opaque rectangles above each tracked window in top-down z-order
//! ([`rules::is_rect_covered_by`]), updates each window's shared `AtomicBool`,
//! and wakes the owner via `WindowPost` (`COVERING_CHANGED`) only when a
//! tracked window's covering boolean changes.

pub(crate) mod rules {
    //! Pure style classification and bounded 2D rectangle-subtraction rules,
    //! compiled and tested on every host.

    #![forbid(unsafe_code)]

    use smallvec::SmallVec;

    /// Upper bound on uncovered rectangle shards kept for one target window
    /// during a single z-order pass. Beyond this bound, further splits are
    /// skipped so the target stays conservatively unoccluded without unbounded
    /// allocation.
    pub(crate) const MAX_UNCOVERED_SHARDS: usize = 128;

    /// Axis-aligned rectangle in physical desktop pixels (`left..right`,
    /// `top..bottom`).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub(crate) struct PixelRect {
        pub(crate) left: i32,
        pub(crate) top: i32,
        pub(crate) right: i32,
        pub(crate) bottom: i32,
    }

    impl PixelRect {
        #[must_use]
        pub(crate) const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
            Self {
                left,
                top,
                right,
                bottom,
            }
        }

        #[must_use]
        pub(crate) const fn is_empty(self) -> bool {
            self.left >= self.right || self.top >= self.bottom
        }

        #[must_use]
        pub(crate) fn intersection(self, other: Self) -> Option<Self> {
            let rect = Self {
                left: self.left.max(other.left),
                top: self.top.max(other.top),
                right: self.right.min(other.right),
                bottom: self.bottom.min(other.bottom),
            };
            (!rect.is_empty()).then_some(rect)
        }
    }

    /// Sampled style and composition facts of a top-level window above a
    /// tracked target in z-order.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    #[expect(
        clippy::struct_excessive_bools,
        reason = "each boolean names an independent Win32 style or DWM attribute gate"
    )]
    pub(crate) struct OccluderFacts {
        pub(crate) visible: bool,
        pub(crate) minimized: bool,
        pub(crate) is_child: bool,
        pub(crate) is_tool_window: bool,
        pub(crate) is_transparent_hit: bool,
        pub(crate) no_redirection_bitmap: bool,
        pub(crate) is_layered: bool,
        pub(crate) layered_opaque_alpha: bool,
        pub(crate) translucent_backdrop: bool,
        pub(crate) cloaked: bool,
        pub(crate) has_complex_region: bool,
        pub(crate) moving: bool,
        pub(crate) shell_background: bool,
        pub(crate) bounds: PixelRect,
    }

    /// Whether `facts` describe a window that is known to paint every pixel of
    /// `facts.bounds` opaquely over windows beneath it.
    ///
    /// Conservative by ADR-0357: any style or composition mode that can leave
    /// underlying pixels visible (tool windows, `WS_EX_TRANSPARENT`,
    /// `WS_EX_NOREDIRECTIONBITMAP` DirectComposition overlays, non-opaque or
    /// `UpdateLayeredWindow` layered windows, transient Acrylic backdrops,
    /// cloaked or minimized windows, windows with non-rectangular regions, and
    /// windows mid-drag) is excluded.
    #[must_use]
    pub(crate) const fn is_opaque_occluder(facts: &OccluderFacts) -> bool {
        facts.visible
            && !facts.minimized
            && !facts.is_child
            && !facts.is_tool_window
            && !facts.is_transparent_hit
            && !facts.no_redirection_bitmap
            && (!facts.is_layered || facts.layered_opaque_alpha)
            && !facts.translucent_backdrop
            && !facts.cloaked
            && !facts.has_complex_region
            && !facts.moving
            && !facts.shell_background
            && !facts.bounds.is_empty()
    }

    /// Subtract `occluder` from the list of uncovered shards in place.
    pub(crate) fn subtract_occluder(uncovered: &mut SmallVec<[PixelRect; 8]>, occluder: PixelRect) {
        if occluder.is_empty() || uncovered.is_empty() {
            return;
        }
        let mut next: SmallVec<[PixelRect; 8]> = SmallVec::with_capacity(uncovered.len());
        let mut saturated = false;
        let mut drain = uncovered.drain(..);
        while let Some(shard) = drain.next() {
            if saturated {
                next.push(shard);
                continue;
            }
            let Some(hit) = shard.intersection(occluder) else {
                next.push(shard);
                continue;
            };
            // Up to four non-overlapping strips of `shard` outside `hit`.
            let candidates = [
                PixelRect::new(shard.left, shard.top, shard.right, hit.top),
                PixelRect::new(shard.left, hit.bottom, shard.right, shard.bottom),
                PixelRect::new(shard.left, hit.top, hit.left, hit.bottom),
                PixelRect::new(hit.right, hit.top, shard.right, hit.bottom),
            ];
            let added = candidates
                .into_iter()
                .filter(|candidate| !candidate.is_empty())
                .count();
            if next.len().saturating_add(added).saturating_add(drain.len()) > MAX_UNCOVERED_SHARDS {
                next.push(shard);
                saturated = true;
                continue;
            }
            for candidate in candidates {
                if !candidate.is_empty() {
                    next.push(candidate);
                }
            }
        }
        drop(drain);
        *uncovered = next;
    }

    /// Whether `occluders_above` together cover every pixel of a non-empty
    /// `target`.
    #[must_use]
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the worker subtracts each occluder across all active targets in one pass"
        )
    )]
    pub(crate) fn is_rect_covered_by(
        target: PixelRect,
        occluders_above: impl IntoIterator<Item = PixelRect>,
    ) -> bool {
        if target.is_empty() {
            return false;
        }
        let mut uncovered: SmallVec<[PixelRect; 8]> = smallvec::smallvec![target];
        for occluder in occluders_above {
            subtract_occluder(&mut uncovered, occluder);
            if uncovered.is_empty() {
                return true;
            }
        }
        false
    }
}

#[cfg(windows)]
mod win32 {
    use std::cell::{Cell, RefCell};
    use std::sync::Arc;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;

    use flui_foundation::sync::CrossThreadMutex;
    use rustc_hash::FxHashSet;
    use smallvec::SmallVec;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Dwm::{
        DWM_SYSTEMBACKDROP_TYPE, DWMSBT_TRANSIENTWINDOW, DWMWA_CLOAKED,
        DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_SYSTEMBACKDROP_TYPE, DwmGetWindowAttribute,
    };
    use windows::Win32::Graphics::Gdi::{
        COMPLEXREGION, CreateRectRgn, DeleteObject, GetWindowRgn, HGDIOBJ, HRGN, NULLREGION,
        SIMPLEREGION,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CHILDID_SELF, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        EVENT_OBJECT_CLOAKED, EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE,
        EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_REORDER, EVENT_OBJECT_SHOW,
        EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND,
        EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZESTART, GWL_EXSTYLE, GWL_STYLE,
        GWLP_USERDATA, GetClassNameW, GetLayeredWindowAttributes, GetMessageW, GetWindowLongPtrW,
        GetWindowRect, HWND_MESSAGE, IsIconic, IsWindow, IsWindowVisible, KillTimer,
        LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA, LWA_COLORKEY, MSG, OBJID_WINDOW, PostMessageW,
        PostQuitMessage, RegisterClassW, SetTimer, SetWindowLongPtrW, WINDOW_EX_STYLE,
        WINDOW_STYLE, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNTHREAD, WM_APP, WM_NCDESTROY,
        WM_TIMER, WNDCLASSW, WS_CHILD, WS_EX_LAYERED, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
        WS_EX_TRANSPARENT,
    };
    use windows::core::BOOL;
    use windows::core::{PCWSTR, w};

    use super::rules::{OccluderFacts, PixelRect, is_opaque_occluder, subtract_occluder};
    use crate::owner::panic_boundary::{AfterPanic, os_entry};
    use crate::owner::windows::{
        CreatedWindow, WindowIdentity, WindowMessages, WindowRef, WindowStep, WindowTable,
    };
    use crate::window::windows::proc::{WindowPost, with_window_context};

    /// Posted by the off-owner occlusion worker when a window's covering state
    /// changes (`wparam`/`lparam` carry the window's [`WindowIdentity`]).
    pub(crate) const COVERING_CHANGED: u32 = WM_APP + 6;

    /// Per-window timer serving `PlatformWindow::request_frame_at` (ADR-0389).
    const OCCLUDED_FRAME_TIMER: usize = 0x4F46;
    /// Per-window timer that settles a covering an active interaction holds
    /// back, whichever way the interaction ends (a release, a capture loss, a
    /// removed device, a handler that unwound).
    const DEFERRED_COVERING_TIMER: usize = 0x4F47;
    const DEFERRED_COVERING_MS: u32 = 100;

    const WORKER_CLASS_NAME: PCWSTR = w!("FluiOcclusionWorkerClass");
    const WORKER_EVALUATE_NOW: u32 = WM_APP + 1;
    const WORKER_SHUTDOWN: u32 = WM_APP + 2;
    const WORKER_COALESCE_TIMER: usize = 1;
    const WORKER_FALLBACK_TIMER: usize = 2;
    const COALESCE_DELAY_MS: u32 = 16;
    const FALLBACK_COVERED_MS: u32 = 250;
    const MAX_MOVING_WINDOWS: usize = 64;

    static WORKER_CLASS: OnceLock<Result<(), String>> = OnceLock::new();

    /// The message-only window of the occlusion worker running on the calling
    /// thread, found by its class and thread: an out-of-context `WinEventProc`
    /// carries no context of its own.
    fn this_threads_worker() -> Option<HWND> {
        use windows::Win32::System::Threading::GetCurrentThreadId;
        use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetWindowThreadProcessId};

        // SAFETY: reads this thread's id.
        let thread = unsafe { GetCurrentThreadId() };
        let mut after: Option<HWND> = None;
        loop {
            // SAFETY: enumerates message-only windows of `WORKER_CLASS_NAME`;
            // `after` is a handle the previous call returned.
            let found = unsafe {
                FindWindowExW(Some(HWND_MESSAGE), after, WORKER_CLASS_NAME, PCWSTR::null())
            }
            .ok()?;
            if found.is_invalid() {
                return None;
            }
            // SAFETY: reads the creating thread of a live handle.
            if unsafe { GetWindowThreadProcessId(found, None) } == thread {
                return Some(found);
            }
            after = Some(found);
        }
    }

    #[derive(Clone)]
    struct TrackedTarget {
        hwnd: isize,
        identity: WindowIdentity,
        covered: Arc<AtomicBool>,
        notify: WindowPost,
    }

    struct WorkerHandle {
        worker_hwnd: isize,
    }

    impl WorkerHandle {
        fn evaluate_now(&self) {
            let hwnd = HWND(self.worker_hwnd as *mut _);
            // SAFETY: `PostMessageW` validates the handle in the kernel; a
            // worker window that has already shut down rejects the post cleanly.
            let _ = unsafe { PostMessageW(Some(hwnd), WORKER_EVALUATE_NOW, WPARAM(0), LPARAM(0)) };
        }

        fn shutdown(self) {
            let hwnd = HWND(self.worker_hwnd as *mut _);
            // SAFETY: as above; tells the worker's message loop to unhook and exit.
            let _ = unsafe { PostMessageW(Some(hwnd), WORKER_SHUTDOWN, WPARAM(0), LPARAM(0)) };
        }
    }

    /// Per-owner-thread hook registered on FLUI's window class: owns the
    /// background covering worker while at least one FLUI window lives, and
    /// answers [`COVERING_CHANGED`] and [`OCCLUDED_FRAME_TIMER`].
    #[derive(Default)]
    pub(crate) struct OcclusionWatch {
        windows: WindowTable<()>,
        targets: Arc<CrossThreadMutex<Vec<TrackedTarget>>>,
        worker: RefCell<Option<WorkerHandle>>,
    }

    impl OcclusionWatch {
        fn ensure_worker(&self) {
            if self.worker.borrow().is_some() {
                return;
            }
            let targets = Arc::clone(&self.targets);
            let (tx, rx) = mpsc::sync_channel::<Option<isize>>(1);
            let spawned = std::thread::Builder::new()
                .name("flui-win32-occlusion".into())
                .spawn(move || run_worker_thread(targets, &tx));
            if spawned.is_err() {
                tracing::warn!("failed to spawn Win32 occlusion worker thread");
                return;
            }
            if let Ok(Some(worker_hwnd)) = rx.recv() {
                *self.worker.borrow_mut() = Some(WorkerHandle { worker_hwnd });
            }
        }

        fn nudge_worker(&self) {
            if let Some(worker) = self.worker.borrow().as_ref() {
                worker.evaluate_now();
            }
        }

        fn remove_window(&self, identity: WindowIdentity, hwnd: HWND) {
            // SAFETY: kills this window's timers if armed; fails harmlessly when
            // none is armed or `hwnd` is already destroyed.
            let _ = unsafe { KillTimer(Some(hwnd), OCCLUDED_FRAME_TIMER) };
            // SAFETY: as above.
            let _ = unsafe { KillTimer(Some(hwnd), DEFERRED_COVERING_TIMER) };
            {
                let mut targets = self.targets.lock();
                targets.retain(|target| target.identity != identity);
            }
            if self.windows.is_empty() {
                if let Some(worker) = self.worker.borrow_mut().take() {
                    worker.shutdown();
                }
            } else {
                // The closed window may have been covering a surviving sibling.
                self.nudge_worker();
            }
        }
    }

    impl Drop for OcclusionWatch {
        fn drop(&mut self) {
            self.targets.lock().clear();
            if let Some(worker) = self.worker.borrow_mut().take() {
                worker.shutdown();
            }
        }
    }

    impl WindowMessages for OcclusionWatch {
        fn created(&self, window: &CreatedWindow) {
            let reference = window.window();
            let Some((covered, notify)) = reference.with_context("occlusion watch", |ctx| {
                (
                    Arc::clone(&ctx.visibility.covered_flag),
                    ctx.covering_post.clone(),
                )
            }) else {
                return;
            };
            let _ = self.windows.put(reference, ());
            self.targets.lock().push(TrackedTarget {
                hwnd: window.hwnd.0 as isize,
                identity: window.identity,
                covered,
                notify,
            });
            self.ensure_worker();
            self.nudge_worker();
        }

        fn step(&self, _window: WindowRef, step: WindowStep) {
            if matches!(
                step,
                WindowStep::PlacementChanged
                    | WindowStep::Resized(_)
                    | WindowStep::Minimized
                    | WindowStep::SizeMoveEnded
                    | WindowStep::ScaleApplied
            ) {
                self.nudge_worker();
            }
        }

        fn destroyed(&self, window: WindowRef) {
            if self.windows.take(window.identity()).is_some() {
                self.remove_window(window.identity(), window.hwnd());
            }
        }

        fn answers(&self, msg: u32, wparam: WPARAM) -> bool {
            msg == COVERING_CHANGED
                || (msg == WM_TIMER
                    && (wparam.0 == OCCLUDED_FRAME_TIMER || wparam.0 == DEFERRED_COVERING_TIMER))
        }

        unsafe fn message(
            &self,
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> Option<LRESULT> {
            if msg == WM_NCDESTROY {
                if let Some((window, ())) = self.windows.take_handle(hwnd) {
                    self.remove_window(window.identity(), hwnd);
                }
                return None;
            }
            match msg {
                COVERING_CHANGED => {
                    let _ = with_window_context(hwnd, "covering changed", |ctx| {
                        if ctx.identity.halves() == (wparam.0, lparam.0) {
                            ctx.covering_post.taken();
                            ctx.apply_sampled_covering(hwnd);
                        }
                    });
                    Some(LRESULT(0))
                }
                WM_TIMER if wparam.0 == OCCLUDED_FRAME_TIMER => {
                    let _ = with_window_context(hwnd, "occluded frame timer", |ctx| {
                        ctx.fire_timed_frame(hwnd);
                    });
                    Some(LRESULT(0))
                }
                WM_TIMER if wparam.0 == DEFERRED_COVERING_TIMER => {
                    let _ = with_window_context(hwnd, "deferred covering timer", |ctx| {
                        ctx.settle_deferred_covering(hwnd);
                    });
                    Some(LRESULT(0))
                }
                _ => None,
            }
        }
    }

    struct WorkerState {
        worker_hwnd: HWND,
        targets: Arc<CrossThreadMutex<Vec<TrackedTarget>>>,
        moving: FxHashSet<isize>,
        coalesce_armed: bool,
        fallback_armed: bool,
        probe_region: HRGN,
        hooks: Vec<HWINEVENTHOOK>,
    }

    /// What the worker's window holds in `GWLP_USERDATA`: its state behind a
    /// `RefCell`, reached only as `&WorkerCell`. A WinEvent that `user32`
    /// delivers while a pass runs (any syscall on this thread may pump one)
    /// finds the state borrowed and asks for one more pass instead.
    struct WorkerCell {
        state: RefCell<WorkerState>,
        reentered: Cell<bool>,
    }

    impl WorkerCell {
        fn with(&self, run: impl FnOnce(&mut WorkerState)) {
            let Ok(mut state) = self.state.try_borrow_mut() else {
                self.reentered.set(true);
                return;
            };
            run(&mut state);
            while self.reentered.take() {
                state.evaluate_now();
            }
        }
    }

    impl WorkerState {
        fn schedule_coalesced(&mut self) {
            if self.coalesce_armed {
                return;
            }
            // SAFETY: sets a timer owned by `self.worker_hwnd` on this thread.
            let id = unsafe {
                SetTimer(
                    Some(self.worker_hwnd),
                    WORKER_COALESCE_TIMER,
                    COALESCE_DELAY_MS,
                    None,
                )
            };
            if id != 0 {
                self.coalesce_armed = true;
            } else {
                self.evaluate_now();
            }
        }

        fn evaluate_now(&mut self) {
            if self.coalesce_armed {
                // SAFETY: kills the pending coalesce timer on `self.worker_hwnd`.
                let _ = unsafe { KillTimer(Some(self.worker_hwnd), WORKER_COALESCE_TIMER) };
                self.coalesce_armed = false;
            }
            let snapshot: Vec<TrackedTarget> = self.targets.lock().clone();
            if snapshot.is_empty() {
                self.set_fallback_timer(false);
                return;
            }
            // Prune stale handles from `moving`.
            self.moving.retain(|&raw| {
                // SAFETY: `IsWindow` is a thread-safe Win32 handle-validity query.
                unsafe { IsWindow(Some(HWND(raw as *mut _))).as_bool() }
            });

            let mut active: Vec<TargetPass> = Vec::with_capacity(snapshot.len());
            let mut any_covered = false;
            for target in snapshot {
                let hwnd = HWND(target.hwnd as *mut _);
                // SAFETY: thread-safe Win32 visibility/minimized checks.
                let shown = unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() };
                let bounds = if shown {
                    window_visible_bounds(hwnd, self.probe_region).0
                } else {
                    PixelRect::default()
                };
                if !shown || bounds.is_empty() {
                    if target.covered.swap(false, Ordering::AcqRel) {
                        target.notify.ask();
                    }
                    continue;
                }
                active.push(TargetPass {
                    target,
                    uncovered: smallvec::smallvec![bounds],
                    seen_self: false,
                });
            }

            if !active.is_empty() {
                let mut walk = ZOrderWalk {
                    active: &mut active,
                    moving: &self.moving,
                    probe_region: self.probe_region,
                };
                // SAFETY: `enum_windows_proc` reads `&mut walk` solely during the
                // synchronous `EnumWindows` call on this thread and never retains
                // the pointer after `EnumWindows` returns.
                let _ = unsafe {
                    windows::Win32::UI::WindowsAndMessaging::EnumWindows(
                        Some(enum_windows_proc),
                        LPARAM((&raw mut walk) as isize),
                    )
                };

                for pass in active {
                    let covered_now = pass.uncovered.is_empty();
                    if covered_now {
                        any_covered = true;
                    }
                    if pass.target.covered.swap(covered_now, Ordering::AcqRel) != covered_now {
                        pass.target.notify.ask();
                    }
                }
            }

            self.set_fallback_timer(any_covered);
        }

        fn set_fallback_timer(&mut self, needed: bool) {
            if needed && !self.fallback_armed {
                // SAFETY: arms a fallback check on `self.worker_hwnd` while at
                // least one window is covered.
                let id = unsafe {
                    SetTimer(
                        Some(self.worker_hwnd),
                        WORKER_FALLBACK_TIMER,
                        FALLBACK_COVERED_MS,
                        None,
                    )
                };
                self.fallback_armed = id != 0;
            } else if !needed && self.fallback_armed {
                // SAFETY: stops the fallback timer once no window is covered.
                let _ = unsafe { KillTimer(Some(self.worker_hwnd), WORKER_FALLBACK_TIMER) };
                self.fallback_armed = false;
            }
        }

        fn note_move_size(&mut self, hwnd: HWND, started: bool) {
            let raw = hwnd.0 as isize;
            if raw == 0 {
                return;
            }
            if started {
                if self.moving.len() < MAX_MOVING_WINDOWS {
                    self.moving.insert(raw);
                }
            } else {
                self.moving.remove(&raw);
            }
            self.evaluate_now();
        }

        fn teardown(&mut self) {
            if self.coalesce_armed {
                // SAFETY: timer owned by `self.worker_hwnd` on this thread.
                let _ = unsafe { KillTimer(Some(self.worker_hwnd), WORKER_COALESCE_TIMER) };
                self.coalesce_armed = false;
            }
            if self.fallback_armed {
                // SAFETY: timer owned by `self.worker_hwnd` on this thread.
                let _ = unsafe { KillTimer(Some(self.worker_hwnd), WORKER_FALLBACK_TIMER) };
                self.fallback_armed = false;
            }
            for hook in self.hooks.drain(..) {
                // SAFETY: each hook was installed on this worker thread.
                let _ = unsafe { UnhookWinEvent(hook) };
            }
            if !self.probe_region.is_invalid() {
                // SAFETY: GDI region created once for this worker thread.
                let _ = unsafe { DeleteObject(HGDIOBJ(self.probe_region.0)) };
                self.probe_region = HRGN::default();
            }
        }
    }

    struct TargetPass {
        target: TrackedTarget,
        uncovered: SmallVec<[PixelRect; 8]>,
        seen_self: bool,
    }

    struct ZOrderWalk<'a> {
        active: &'a mut [TargetPass],
        moving: &'a FxHashSet<isize>,
        probe_region: HRGN,
    }

    unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        os_entry(
            "occlusion EnumWindows callback",
            hwnd,
            AfterPanic::Answer(|_| BOOL(0)),
            || {
                // SAFETY: `lparam` is the `&raw mut ZOrderWalk` passed by
                // `WorkerState::evaluate_now` on this same stack frame.
                let walk = unsafe { &mut *(lparam.0 as *mut ZOrderWalk<'_>) };
                let raw = hwnd.0 as isize;
                for pass in walk.active.iter_mut() {
                    if pass.target.hwnd == raw {
                        pass.seen_self = true;
                    }
                }
                if walk
                    .active
                    .iter()
                    .all(|pass| pass.seen_self || pass.uncovered.is_empty())
                {
                    return BOOL(0);
                }

                let facts = sample_occluder_facts(hwnd, walk.moving, walk.probe_region);
                if !is_opaque_occluder(&facts) {
                    return BOOL(1);
                }
                for pass in walk.active.iter_mut() {
                    if !pass.seen_self && !pass.uncovered.is_empty() {
                        subtract_occluder(&mut pass.uncovered, facts.bounds);
                    }
                }
                let more_needed = walk
                    .active
                    .iter()
                    .any(|pass| !pass.seen_self && !pass.uncovered.is_empty());
                BOOL(i32::from(more_needed))
            },
        )
    }

    fn sample_occluder_facts(
        hwnd: HWND,
        moving: &FxHashSet<isize>,
        probe_region: HRGN,
    ) -> OccluderFacts {
        // SAFETY: read-only kernel queries of top-level window styles.
        let (visible, minimized, style, ex_style) = unsafe {
            (
                IsWindowVisible(hwnd).as_bool(),
                IsIconic(hwnd).as_bool(),
                GetWindowLongPtrW(hwnd, GWL_STYLE) as u32,
                GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32,
            )
        };
        let is_child = style & WS_CHILD.0 != 0;
        let is_tool_window = ex_style & WS_EX_TOOLWINDOW.0 != 0;
        let is_transparent_hit = ex_style & WS_EX_TRANSPARENT.0 != 0;
        let no_redirection_bitmap = ex_style & WS_EX_NOREDIRECTIONBITMAP.0 != 0;
        let is_layered = ex_style & WS_EX_LAYERED.0 != 0;
        if !visible
            || minimized
            || is_child
            || is_tool_window
            || is_transparent_hit
            || no_redirection_bitmap
        {
            return OccluderFacts {
                visible,
                minimized,
                is_child,
                is_tool_window,
                is_transparent_hit,
                no_redirection_bitmap,
                is_layered,
                layered_opaque_alpha: false,
                translucent_backdrop: false,
                cloaked: false,
                has_complex_region: false,
                moving: false,
                shell_background: false,
                bounds: PixelRect::default(),
            };
        }

        let layered_opaque_alpha = if is_layered {
            let mut alpha = 0_u8;
            let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
            // SAFETY: out-pointers are initialized stack locals; fails for
            // `UpdateLayeredWindow` per-pixel alpha windows, excluding them.
            let ok = unsafe {
                GetLayeredWindowAttributes(hwnd, None, Some(&raw mut alpha), Some(&raw mut flags))
                    .is_ok()
            };
            ok && (flags.0 & LWA_COLORKEY.0) == 0 && ((flags.0 & LWA_ALPHA.0) == 0 || alpha == 255)
        } else {
            true
        };

        let mut cloaked_bits = 0_u32;
        // SAFETY: `cloaked_bits` is a stack `u32` matching `DWMWA_CLOAKED`.
        let cloaked = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&raw mut cloaked_bits).cast(),
                std::mem::size_of::<u32>() as u32,
            )
            .map_or(true, |()| cloaked_bits != 0)
        };

        let mut backdrop = DWM_SYSTEMBACKDROP_TYPE::default();
        // SAFETY: `backdrop` is a stack 4-byte enum; unsupported builds leave
        // it defaulted (`DWMSBT_AUTO`, opaque).
        let translucent_backdrop = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                (&raw mut backdrop).cast(),
                std::mem::size_of::<DWM_SYSTEMBACKDROP_TYPE>() as u32,
            )
            .is_ok()
                && backdrop == DWMSBT_TRANSIENTWINDOW
        };

        let shell_background = is_shell_background_window(hwnd);
        let is_moving = moving.contains(&(hwnd.0 as isize));
        let (bounds, has_complex_region) = window_visible_bounds(hwnd, probe_region);

        OccluderFacts {
            visible,
            minimized,
            is_child,
            is_tool_window,
            is_transparent_hit,
            no_redirection_bitmap,
            is_layered,
            layered_opaque_alpha,
            translucent_backdrop,
            cloaked,
            has_complex_region,
            moving: is_moving,
            shell_background,
            bounds,
        }
    }

    fn is_shell_background_window(hwnd: HWND) -> bool {
        let mut buf = [0_u16; 32];
        // SAFETY: `GetClassNameW` writes up to `buf.len()` UTF-16 code units.
        let len = unsafe { GetClassNameW(hwnd, &mut buf) };
        let Ok(len) = usize::try_from(len) else {
            return false;
        };
        let slice = &buf[..len.min(buf.len())];
        slice
            == [
                b'P' as u16,
                b'r' as u16,
                b'o' as u16,
                b'g' as u16,
                b'm' as u16,
                b'a' as u16,
                b'n' as u16,
            ]
            || slice
                == [
                    b'W' as u16,
                    b'o' as u16,
                    b'r' as u16,
                    b'k' as u16,
                    b'e' as u16,
                    b'r' as u16,
                    b'W' as u16,
                ]
    }

    /// Physical-pixel visible bounds of `hwnd`, and whether it carries a custom
    /// window region. A region's box is in the coordinates of the window's own
    /// DPI awareness, which a per-monitor worker cannot convert for another
    /// process, so a window with a region is not taken as an occluder at all:
    /// a window left seen is the safe error.
    fn window_visible_bounds(hwnd: HWND, probe_region: HRGN) -> (PixelRect, bool) {
        let mut raw_window = RECT::default();
        // SAFETY: `raw_window` is a stack `RECT`.
        if unsafe { GetWindowRect(hwnd, &raw mut raw_window) }.is_err() {
            return (PixelRect::default(), false);
        }
        let mut extended = RECT::default();
        // SAFETY: `extended` is a stack `RECT` matching `DWMWA_EXTENDED_FRAME_BOUNDS`.
        let frame = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&raw mut extended).cast(),
                std::mem::size_of::<RECT>() as u32,
            )
        };
        let base = if frame.is_ok() { extended } else { raw_window };
        let rect = PixelRect::new(base.left, base.top, base.right, base.bottom);

        let has_region = !probe_region.is_invalid() && {
            // SAFETY: `probe_region` is a valid GDI `HRGN` owned exclusively by
            // this worker thread.
            let kind = unsafe { GetWindowRgn(hwnd, probe_region) };
            kind == COMPLEXREGION || kind == NULLREGION || kind == SIMPLEREGION
        };
        (rect, has_region)
    }

    fn ensure_worker_class() -> Result<(), String> {
        WORKER_CLASS
            .get_or_init(|| {
                // SAFETY: registers a message-only window class once per process.
                unsafe {
                    let hinstance = GetModuleHandleW(None)
                        .map_err(|err| format!("GetModuleHandleW failed: {err}"))?;
                    let wc = WNDCLASSW {
                        lpfnWndProc: Some(worker_wnd_proc),
                        hInstance: hinstance.into(),
                        lpszClassName: WORKER_CLASS_NAME,
                        ..Default::default()
                    };
                    if RegisterClassW(&raw const wc) == 0 {
                        return Err(format!(
                            "RegisterClassW failed: {}",
                            windows::core::Error::from_thread()
                        ));
                    }
                    Ok(())
                }
            })
            .clone()
    }

    fn run_worker_thread(
        targets: Arc<CrossThreadMutex<Vec<TrackedTarget>>>,
        ready: &mpsc::SyncSender<Option<isize>>,
    ) {
        // Evaluate every desktop coordinate in physical pixels so multi-DPI
        // setups never compare virtualized 96-DPI bounds against physical ones.
        // SAFETY: sets only this worker thread's DPI awareness context.
        let _ = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };

        if ensure_worker_class().is_err() {
            let _ = ready.send(None);
            return;
        }

        // SAFETY: creates a message-only window owned by this worker thread.
        let worker_hwnd = unsafe {
            let Ok(hinstance) = GetModuleHandleW(None) else {
                let _ = ready.send(None);
                return;
            };
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                WORKER_CLASS_NAME,
                PCWSTR::null(),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(hinstance.into()),
                None,
            )
        };
        let Ok(worker_hwnd) = worker_hwnd else {
            let _ = ready.send(None);
            return;
        };
        if worker_hwnd.is_invalid() {
            let _ = ready.send(None);
            return;
        }

        // SAFETY: creates a 1x1 scratch region reused across `GetWindowRgn` calls.
        let probe_region = unsafe { CreateRectRgn(0, 0, 1, 1) };
        let mut hooks = Vec::with_capacity(4);
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNTHREAD;
        for (min_event, max_event) in [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_CREATE, EVENT_OBJECT_LOCATIONCHANGE),
            (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
        ] {
            // SAFETY: `win_event_proc` is a valid `extern "system"` callback,
            // dispatched on this worker thread's message loop while hooked.
            let hook = unsafe {
                SetWinEventHook(
                    min_event,
                    max_event,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    flags,
                )
            };
            if !hook.is_invalid() {
                hooks.push(hook);
            }
        }

        let cell = WorkerCell {
            state: RefCell::new(WorkerState {
                worker_hwnd,
                targets,
                moving: FxHashSet::default(),
                coalesce_armed: false,
                fallback_armed: false,
                probe_region,
                hooks,
            }),
            reentered: Cell::new(false),
        };

        // SAFETY: `cell` lives on this stack frame until after `DestroyWindow`
        // below; `GWLP_USERDATA` is cleared before the state is torn down and
        // before `cell` drops, and it is only ever read as `&WorkerCell`.
        unsafe {
            SetWindowLongPtrW(worker_hwnd, GWLP_USERDATA, (&raw const cell) as isize);
        }

        if ready.send(Some(worker_hwnd.0 as isize)).is_ok() {
            let mut msg = MSG::default();
            // SAFETY: standard Win32 message loop for this worker thread alone.
            unsafe {
                while GetMessageW(&raw mut msg, None, 0, 0).0 > 0 {
                    DispatchMessageW(&raw const msg);
                }
            }
        }

        // SAFETY: clears the user data first, so no callback reaches the state
        // while it is torn down.
        unsafe {
            SetWindowLongPtrW(worker_hwnd, GWLP_USERDATA, 0);
        }
        cell.state.borrow_mut().teardown();
        // SAFETY: destroys this thread's message window before `cell` drops.
        unsafe {
            let _ = DestroyWindow(worker_hwnd);
        }
    }

    /// The worker cell `hwnd` holds, while it holds one.
    ///
    /// # Safety
    ///
    /// `hwnd` is the calling thread's worker window.
    unsafe fn worker_cell<'a>(hwnd: HWND) -> Option<&'a WorkerCell> {
        // SAFETY: `GWLP_USERDATA` of the worker window is either 0 or points to
        // `run_worker_thread`'s stack `WorkerCell` on this thread, which outlives
        // every message the window dispatches; only shared references are made.
        unsafe { (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const WorkerCell).as_ref() }
    }

    unsafe extern "system" fn worker_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        os_entry(
            "occlusion worker procedure",
            (msg, hwnd),
            AfterPanic::Abort,
            || {
                // SAFETY: the class's windows are created on the worker thread.
                let Some(cell) = (unsafe { worker_cell(hwnd) }) else {
                    // SAFETY: forwards an unhandled message to the default procedure.
                    return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
                };
                match msg {
                    WORKER_EVALUATE_NOW => {
                        cell.with(WorkerState::evaluate_now);
                        LRESULT(0)
                    }
                    WORKER_SHUTDOWN => {
                        // SAFETY: posts `WM_QUIT` to this thread's own queue.
                        unsafe { PostQuitMessage(0) };
                        LRESULT(0)
                    }
                    WM_TIMER if wparam.0 == WORKER_COALESCE_TIMER => {
                        cell.with(|state| {
                            state.coalesce_armed = false;
                            // SAFETY: the timer is this thread's worker window's.
                            let _ = unsafe { KillTimer(Some(hwnd), WORKER_COALESCE_TIMER) };
                            state.evaluate_now();
                        });
                        LRESULT(0)
                    }
                    WM_TIMER if wparam.0 == WORKER_FALLBACK_TIMER => {
                        cell.with(WorkerState::evaluate_now);
                        LRESULT(0)
                    }
                    // SAFETY: forwards any other message to the default procedure.
                    _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
                }
            },
        )
    }

    /// Whether `hwnd` is a top-level window, the only kind that covers another.
    fn is_top_level(hwnd: HWND) -> bool {
        if hwnd.is_invalid() {
            return false;
        }
        // SAFETY: a read-only style query; a stale handle answers 0.
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 };
        style & WS_CHILD.0 == 0
    }

    unsafe extern "system" fn win_event_proc(
        _hook: HWINEVENTHOOK,
        event: u32,
        hwnd: HWND,
        id_object: i32,
        id_child: i32,
        _event_thread: u32,
        _event_time: u32,
    ) {
        os_entry(
            "occlusion WinEvent hook",
            (event, hwnd),
            AfterPanic::Abort,
            || {
                if id_child != CHILDID_SELF as i32 {
                    return;
                }
                // Each window event concerns a window object; a cursor or caret
                // moving says nothing of the z-order.
                let window_object = id_object == OBJID_WINDOW.0;
                let step: fn(&mut WorkerState, HWND) = match event {
                    EVENT_SYSTEM_FOREGROUND => |state, _| state.evaluate_now(),
                    EVENT_SYSTEM_MOVESIZESTART if window_object && is_top_level(hwnd) => {
                        |state, hwnd| state.note_move_size(hwnd, true)
                    }
                    EVENT_SYSTEM_MOVESIZEEND if window_object => {
                        |state, hwnd| state.note_move_size(hwnd, false)
                    }
                    e if (EVENT_SYSTEM_MOVESIZEEND + 1..=EVENT_SYSTEM_MINIMIZEEND).contains(&e) => {
                        |state, _| state.evaluate_now()
                    }
                    EVENT_OBJECT_REORDER => |state, _| state.schedule_coalesced(),
                    EVENT_OBJECT_DESTROY if window_object => |state, _| state.schedule_coalesced(),
                    EVENT_OBJECT_CREATE
                    | EVENT_OBJECT_SHOW
                    | EVENT_OBJECT_HIDE
                    | EVENT_OBJECT_LOCATIONCHANGE
                    | EVENT_OBJECT_CLOAKED
                    | EVENT_OBJECT_UNCLOAKED
                        if window_object && is_top_level(hwnd) =>
                    {
                        |state, _| state.schedule_coalesced()
                    }
                    _ => return,
                };
                let Some(worker) = this_threads_worker() else {
                    return;
                };
                // SAFETY: `worker` is this thread's worker window.
                if let Some(cell) = unsafe { worker_cell(worker) } {
                    cell.with(|state| step(state, hwnd));
                }
            },
        );
    }

    impl super::super::proc::WindowContext {
        /// Whether an active user interaction on `hwnd` (a mouse or pointer
        /// press, mouse capture, cursor grab, modal size-move, or outgoing OLE
        /// drag) must keep desktop covering from marking the window unseen and
        /// cancelling the interaction mid-flight.
        pub(crate) fn holds_active_interaction(&self, hwnd: HWND) -> bool {
            if self.in_size_move.get()
                || self.in_system_command.get()
                || self.in_ole_drag.get()
                || self.pointer_hold.get().is_some()
            {
                return true;
            }
            // SAFETY: queries this thread's active mouse capture handle.
            if unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetCapture() } == hwnd {
                return true;
            }
            crate::owner::windows::window_inputs()
                .and_then(|inputs| {
                    inputs
                        .has_open_press(crate::owner::windows::WindowRef::new(hwnd, self.identity))
                })
                .unwrap_or(false)
        }

        /// Whether `hwnd` is occluded in its snapshot: cloaked, in a hidden
        /// session, or completely covered by opaque windows while no
        /// interaction on `hwnd` holds it seen.
        pub(crate) fn effective_occluded(&self, hwnd: HWND) -> bool {
            let occlusion = self.visibility.occlusion.get();
            occlusion.cloaked
                || occlusion.session.hides_windows()
                || (occlusion.covered && !self.holds_active_interaction(hwnd))
        }

        /// Adopt the latest covering boolean sampled by the off-owner worker.
        pub(crate) fn apply_sampled_covering(&self, hwnd: HWND) {
            let covered = self.visibility.covered_flag.load(Ordering::Acquire);
            let occlusion = self.visibility.occlusion.get();
            if occlusion.covered != covered {
                self.visibility
                    .occlusion
                    .set(super::super::visibility::Occlusion {
                        covered,
                        ..occlusion
                    });
                self.settle_visibility();
            }
            self.watch_deferred_covering(hwnd);
        }

        /// Re-publish visibility once an interaction that held a recorded
        /// covering back may have ended. Called at the ends the input sees
        /// and by [`DEFERRED_COVERING_TIMER`] for every other end.
        pub(crate) fn settle_deferred_covering(&self, hwnd: HWND) {
            if self.visibility.occlusion.get().covered {
                self.settle_visibility();
            }
            self.watch_deferred_covering(hwnd);
        }

        /// Keep [`DEFERRED_COVERING_TIMER`] armed while a covering is held
        /// back by an interaction, and only then.
        fn watch_deferred_covering(&self, hwnd: HWND) {
            if self.visibility.occlusion.get().covered && self.holds_active_interaction(hwnd) {
                // SAFETY: sets or replaces a timer on `hwnd`, which this owner
                // thread created and still holds the context of.
                let _ = unsafe {
                    SetTimer(
                        Some(hwnd),
                        DEFERRED_COVERING_TIMER,
                        DEFERRED_COVERING_MS,
                        None,
                    )
                };
            } else {
                // SAFETY: as above; killing an unarmed timer fails harmlessly.
                let _ = unsafe { KillTimer(Some(hwnd), DEFERRED_COVERING_TIMER) };
            }
        }

        /// Arm or withdraw the window's timed frame request (ADR-0389).
        pub(crate) fn request_frame_at(&self, hwnd: HWND, at: Option<flui_platform::EventTime>) {
            let armed = self
                .timed_frame
                .borrow_mut()
                .request(at, flui_platform::EventTime::now());
            if let Some((_, delay)) = armed {
                // SAFETY: sets or replaces a timer on `hwnd`, which this owner
                // thread created.
                let _ =
                    unsafe { SetTimer(Some(hwnd), OCCLUDED_FRAME_TIMER, timer_ms(delay), None) };
            } else if at.is_none() {
                // SAFETY: as above; killing an unarmed timer fails harmlessly.
                let _ = unsafe { KillTimer(Some(hwnd), OCCLUDED_FRAME_TIMER) };
            }
        }

        /// Serve `OCCLUDED_FRAME_TIMER` when its live generation's instant has come.
        pub(crate) fn fire_timed_frame(&self, hwnd: HWND) {
            use crate::owner::timed_frame::TimedTick;

            let now = flui_platform::EventTime::now();
            let outcome = {
                let mut timed = self.timed_frame.borrow_mut();
                timed
                    .live()
                    .map_or(TimedTick::Stale, |tick| timed.tick(tick, now))
            };
            match outcome {
                TimedTick::Serve => {
                    // SAFETY: a timer on this owner thread's `hwnd`; disarmed
                    // before the frame request runs user code.
                    let _ = unsafe { KillTimer(Some(hwnd), OCCLUDED_FRAME_TIMER) };
                    self.request_frame();
                }
                TimedTick::Wait(rest) => {
                    // SAFETY: as above; the timer fired early and waits the rest.
                    let _ =
                        unsafe { SetTimer(Some(hwnd), OCCLUDED_FRAME_TIMER, timer_ms(rest), None) };
                }
                TimedTick::Stale => {
                    // SAFETY: as above; a superseded or withdrawn request.
                    let _ = unsafe { KillTimer(Some(hwnd), OCCLUDED_FRAME_TIMER) };
                }
            }
        }
    }

    /// A wait as `SetTimer` milliseconds, rounded up so the timer never fires
    /// before the instant it serves, within the range `SetTimer` accepts.
    fn timer_ms(wait: std::time::Duration) -> u32 {
        use windows::Win32::UI::WindowsAndMessaging::{USER_TIMER_MAXIMUM, USER_TIMER_MINIMUM};
        let millis = wait.as_micros().div_ceil(1000);
        u32::try_from(millis)
            .unwrap_or(USER_TIMER_MAXIMUM)
            .clamp(USER_TIMER_MINIMUM, USER_TIMER_MAXIMUM)
    }
}

#[cfg(windows)]
pub(crate) use win32::{COVERING_CHANGED, OcclusionWatch};

#[cfg(test)]
mod tests {
    use super::rules::{
        MAX_UNCOVERED_SHARDS, OccluderFacts, PixelRect, is_opaque_occluder, is_rect_covered_by,
        subtract_occluder,
    };

    fn opaque_facts() -> OccluderFacts {
        OccluderFacts {
            visible: true,
            minimized: false,
            is_child: false,
            is_tool_window: false,
            is_transparent_hit: false,
            no_redirection_bitmap: false,
            is_layered: false,
            layered_opaque_alpha: true,
            translucent_backdrop: false,
            cloaked: false,
            has_complex_region: false,
            moving: false,
            shell_background: false,
            bounds: PixelRect::new(0, 0, 800, 600),
        }
    }

    #[test]
    fn occlusion_classifier_excludes_non_opaque_and_tool_styles() {
        assert!(is_opaque_occluder(&opaque_facts()));
        assert!(
            is_opaque_occluder(&OccluderFacts {
                is_layered: true,
                layered_opaque_alpha: true,
                ..opaque_facts()
            }),
            "a layered window with LWA_ALPHA == 255 and no color key is opaque"
        );

        let excluded: [(&str, OccluderFacts); 14] = [
            (
                "hidden window",
                OccluderFacts {
                    visible: false,
                    ..opaque_facts()
                },
            ),
            (
                "minimized window",
                OccluderFacts {
                    minimized: true,
                    ..opaque_facts()
                },
            ),
            (
                "child window",
                OccluderFacts {
                    is_child: true,
                    ..opaque_facts()
                },
            ),
            (
                "WS_EX_TOOLWINDOW",
                OccluderFacts {
                    is_tool_window: true,
                    ..opaque_facts()
                },
            ),
            (
                "WS_EX_TRANSPARENT",
                OccluderFacts {
                    is_transparent_hit: true,
                    ..opaque_facts()
                },
            ),
            (
                "WS_EX_NOREDIRECTIONBITMAP DirectComposition overlay",
                OccluderFacts {
                    no_redirection_bitmap: true,
                    ..opaque_facts()
                },
            ),
            (
                "non-opaque or UpdateLayeredWindow WS_EX_LAYERED",
                OccluderFacts {
                    is_layered: true,
                    layered_opaque_alpha: false,
                    ..opaque_facts()
                },
            ),
            (
                "transient Acrylic backdrop",
                OccluderFacts {
                    translucent_backdrop: true,
                    ..opaque_facts()
                },
            ),
            (
                "DWM cloaked window",
                OccluderFacts {
                    cloaked: true,
                    ..opaque_facts()
                },
            ),
            (
                "complex or empty window region",
                OccluderFacts {
                    has_complex_region: true,
                    ..opaque_facts()
                },
            ),
            (
                "window currently in move-size drag",
                OccluderFacts {
                    moving: true,
                    ..opaque_facts()
                },
            ),
            (
                "Progman or WorkerW shell desktop surface",
                OccluderFacts {
                    shell_background: true,
                    ..opaque_facts()
                },
            ),
            (
                "zero-width bounds",
                OccluderFacts {
                    bounds: PixelRect::new(10, 10, 10, 200),
                    ..opaque_facts()
                },
            ),
            (
                "inverted bounds",
                OccluderFacts {
                    bounds: PixelRect::new(100, 100, 50, 50),
                    ..opaque_facts()
                },
            ),
        ];

        for (label, candidate) in excluded {
            assert!(
                !is_opaque_occluder(&candidate),
                "{label} must not count as an opaque occluder"
            );
        }
    }

    #[test]
    fn region_subtraction_covers_only_when_every_pixel_is_obscured() {
        let target = PixelRect::new(100, 100, 500, 400);
        assert!(!is_rect_covered_by(target, []));
        assert!(is_rect_covered_by(target, [PixelRect::new(0, 0, 600, 500)]));

        // Two side-by-side windows tiling the whole target cover it.
        assert!(is_rect_covered_by(
            target,
            [
                PixelRect::new(100, 100, 300, 400),
                PixelRect::new(300, 100, 500, 400),
            ]
        ));

        // A 1-pixel uncovered vertical seam keeps the target seen.
        assert!(!is_rect_covered_by(
            target,
            [
                PixelRect::new(100, 100, 299, 400),
                PixelRect::new(300, 100, 500, 400),
            ]
        ));

        // Four quadrants covering the whole target.
        assert!(is_rect_covered_by(
            target,
            [
                PixelRect::new(90, 90, 300, 250),
                PixelRect::new(300, 90, 510, 250),
                PixelRect::new(90, 250, 300, 410),
                PixelRect::new(300, 250, 510, 410),
            ]
        ));

        // Empty target is never covered.
        assert!(!is_rect_covered_by(
            PixelRect::new(10, 10, 10, 10),
            [PixelRect::new(0, 0, 100, 100)]
        ));

        // Punching tiny holes bounds shard growth at MAX_UNCOVERED_SHARDS and
        // stays conservatively uncovered.
        let mut shards: smallvec::SmallVec<[PixelRect; 8]> =
            smallvec::smallvec![PixelRect::new(0, 0, 1000, 1000)];
        for step in 0..80_i32 {
            let x = step * 10 + 2;
            let y = step * 10 + 2;
            subtract_occluder(&mut shards, PixelRect::new(x, y, x + 3, y + 3));
        }
        assert!(!shards.is_empty());
        assert!(shards.len() <= MAX_UNCOVERED_SHARDS);
    }
}
