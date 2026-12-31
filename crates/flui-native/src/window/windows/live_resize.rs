//! A step of a live resize: the user drags an edge, and Win32 gives the window one size after
//! another in a loop of its own.
//!
//! Win32 has no word for a window's size and its content together: `WM_SIZE` says that the
//! window has its size, and the desktop shows it with whatever content it has. So the frame of a
//! size is drawn in `WM_SIZING`, which proposes it, and presented where the desktop finds both at its
//! next refresh ([`resize_step`](super::resize_step), ADR-0523). The step ends in `WM_SIZE` with that
//! frame on the screen (ADR-0523 §4). A size nobody proposed, or that came as another, is drawn in
//! `WM_SIZE` itself.

use std::time::Duration;

use flui_foundation::geometry::{Bounds, Size};
use web_time::Instant;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetWindowRect, SPI_GETDRAGFULLWINDOWS, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SystemParametersInfoW,
};
use windows::core::BOOL;

use super::chrome::Edges;
use super::frame_timing::RefreshTiming;
use super::frames::{ROOM_SLICE, compositor_refresh};
use super::proc::WindowContext;
use super::record::WindowRecord;
use super::resize_step::{ComingSize, NextSize, time_to_show};
use crate::owner::windows::room::SwapChainRoom;

/// The client size of `hwnd`, one pixel at least as in `WM_SIZE`, and how much larger the window
/// is; `None` once the handle names none.
pub(super) fn client_and_frame(hwnd: HWND) -> Option<(Size<i32>, Size<i32>)> {
    let (mut window, mut client) = (RECT::default(), RECT::default());
    // SAFETY: plain queries of a window into live locals; a handle that names none fails.
    unsafe {
        GetWindowRect(hwnd, &raw mut window).ok()?;
        GetClientRect(hwnd, &raw mut client).ok()?;
    }
    let frame = Size::new(
        window.right - window.left - client.right,
        window.bottom - window.top - client.bottom,
    );
    Some((Size::new(client.right.max(1), client.bottom.max(1)), frame))
}

/// Waits, on the thread that presents, until a frame drawn for its window's next size may be
/// presented ([`time_to_show`]), on the display `chain` is shown on.
pub(super) fn await_time_to_show(chain: &SwapChainRoom) {
    let own = chain
        .beside_refreshes(Instant::now())
        .map(|(since, until)| RefreshTiming {
            since_refresh: since,
            until_refresh: until,
            period: since + until,
        });
    if let Some(wait) = time_to_show(own, compositor_refresh) {
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: the time to the next refresh is what a frame waits for, and no event marks it"
        )]
        std::thread::sleep(wait);
    }
}

/// Whether the desktop shows the contents of a window while the user drags it or its edge, or an
/// outline. One that does not say shows them, as Windows does unless it is told otherwise.
fn drags_show_contents() -> bool {
    let mut shown = BOOL::from(true);
    // SAFETY: this getter writes one `BOOL` through a pointer to a live local, and updates nothing.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETDRAGFULLWINDOWS,
            0,
            Some((&raw mut shown).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_err() || shown.as_bool()
}

impl WindowContext {
    /// Records that the window's client area is `client` pixels.
    pub(super) fn record_client_size(&self, client: Size<i32>) {
        let scale = self.scale.ratio();
        self.update_window_state(|record| WindowRecord {
            bounds: Bounds {
                size: Size::new(
                    scale.to_logical(f64::from(client.width)),
                    scale.to_logical(f64::from(client.height)),
                ),
                ..record.bounds
            },
            ..record
        });
    }

    /// The application reads `hwnd`, this context's window, with a client area of `client` pixels.
    fn tells_client_size(&self, hwnd: HWND, client: Size<i32>) {
        self.record_client_size(client);
        self.publish_window_state(hwnd);
        self.report_resize(client);
    }

    /// The user starts to drag the window or its edge.
    pub(super) fn starts_drag(&self) {
        self.next_size.set(NextSize::of_drag(drags_show_contents()));
    }

    /// The user is about to give `hwnd`, this context's window, the rectangle `proposed`: what
    /// the window drew since its last size, or before the first, is on the screen first, or the
    /// frame of the new one would queue behind it. Then the frame of that size is drawn and
    /// presented, where this drag gives the window the sizes it proposes ([`NextSize`]).
    ///
    /// Waits [`ROOM_SLICE`] at most for the screen and as long for room. A frame that finds none is
    /// left to `WM_SIZE`.
    pub(super) fn draws_ahead(&self, hwnd: HWND, proposed: Edges) {
        self.waits_until_shown(hwnd, ROOM_SLICE);
        let Some((now, frame)) = client_and_frame(hwnd).filter(|_| self.still_owns(hwnd)) else {
            return;
        };
        let client = Size::new(
            (proposed.right - proposed.left - frame.width).max(1),
            (proposed.bottom - proposed.top - frame.height).max(1),
        );
        let before = self.next_size.get();
        if client == now && before == NextSize::Unknown {
            return;
        }
        let next = before.proposed(ComingSize {
            window: proposed,
            client,
        });
        if next == NextSize::Refused {
            self.next_size.set(next);
            if before != next {
                self.keeps_its_size(hwnd, now);
            }
        } else if self.starts_frame(hwnd) {
            self.next_size.set(next);
            self.tells_client_size(hwnd, client);
            // The application heard of it, and may have closed the window.
            if self.still_owns(hwnd) {
                let _before_size = self.frame_room.chain().frames_come_before_size();
                self.request_resize_step();
            }
        }
    }

    /// The window has the client size `client`: whether its frame is drawn already.
    pub(super) fn takes_size(&self, client: Size<i32>) -> bool {
        let (next, drawn) = self.next_size.get().taken(client);
        self.next_size.set(next);
        drawn
    }

    /// The drag of `hwnd`, this context's window, ended: a size it proposed last that never came is
    /// not the window's.
    pub(super) fn ends_drag(&self, hwnd: HWND) {
        if let NextSize::Coming(_) = self.next_size.take()
            && let Some((client, _)) = client_and_frame(hwnd)
        {
            self.keeps_its_size(hwnd, client);
        }
    }

    /// `hwnd`, this context's window, did not take the size its last frame was drawn for: it has
    /// `client` still, and is drawn for it.
    fn keeps_its_size(&self, hwnd: HWND, client: Size<i32>) {
        self.tells_client_size(hwnd, client);
        self.redraw_if_still_owned(hwnd);
    }

    /// Ends the step in which `hwnd`, this context's window, took its size, in the message that
    /// says so, with the frame of that size on the screen (ADR-0523 §4): the loop then asks for the
    /// pointer's newest place right after a refresh, and the frame of the next size has the whole of
    /// the next one to be drawn in. The frame is `drawn` already or is drawn here. Waits
    /// [`ROOM_SLICE`] at most, for room and for the screen together. `false` where the frame did not
    /// start.
    pub(super) fn ends_step(&self, hwnd: HWND, drawn: bool) -> bool {
        let began = Instant::now();
        let mut waited = Duration::ZERO;
        if !drawn {
            if !self.starts_frame(hwnd) {
                return false;
            }
            waited = began.elapsed();
            self.request_resize_step();
        }
        if !self.waits_until_shown(hwnd, ROOM_SLICE.saturating_sub(waited)) {
            self.frame_room.chain().step_skips_display();
        }
        true
    }

    /// Waits until the display shows the last frame of `hwnd`, for `most` at the
    /// longest. `false` without a wait, where the display did not answer the waits
    /// before ([`SwapChainRoom::awaits_display`]). As in [`Self::starts_frame`],
    /// the application's code may run meanwhile and close the window.
    fn waits_until_shown(&self, hwnd: HWND, most: Duration) -> bool {
        let (chain, end) = (self.frame_room.chain(), Instant::now() + most);
        let mut now = Instant::now();
        while self.still_owns(hwnd) && self.snapshot.presents_frames() && !chain.is_empty(now) {
            let due = chain.awaits_display();
            let left = end.saturating_duration_since(now);
            if due && !left.is_zero() {
                chain.wait(left);
                now = Instant::now();
                continue;
            }
            chain.window_rests();
            if due {
                chain.display_is_silent();
            }
            return due;
        }
        true
    }
}
