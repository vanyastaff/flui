//! What the swap chain behind a window's surface tells its presenter, for the
//! window's host: the statistics of the presents it made, and its signal that
//! it takes another (ADR-0347, ADR-0495).

/// `DXGI_ERROR_FRAME_STATISTICS_DISJOINT`: the statistics broke off (a mode
/// change, a move to another output), so what came before does not compare.
#[cfg(windows)]
const DXGI_ERROR_FRAME_STATISTICS_DISJOINT: u32 = 0x887A_000B;

/// What the swap chain behind `surface`, which made `made` presents, says
/// about them before the next: DXGI's frame statistics on DX12, and on the
/// systems whose swap chains tell nothing the count itself, which numbers the
/// next present.
pub(crate) fn swap_chain_statistics(
    surface: &wgpu::Surface<'static>,
    made: u64,
) -> flui_platform::SwapChainStatistics {
    #[cfg(windows)]
    {
        let _ = made;
        dxgi_frame_statistics(surface)
    }
    #[cfg(not(windows))]
    {
        let _ = surface;
        flui_platform::SwapChainStatistics::Presents(made)
    }
}

/// The counters of the DXGI swap chain behind `surface`, when wgpu presents
/// it through DX12: how many presents it made before the one about to be,
/// which numbers that present, and what its frame statistics name: a shown
/// present, a break in the statistics, or nothing (nothing shown yet: DXGI
/// then answers an error, not statistics). Nothing on another backend.
///
/// A production `unsafe` the crate's `ARCHITECTURE.md` lists: wgpu reaches its swap chain only
/// through the hal escape (`Surface::as_hal`), and DXGI's statistics are COM
/// calls on it.
#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "DXGI frame statistics are read from wgpu's swap chain, reachable only through the hal"
)]
#[expect(
    clippy::default_trait_access,
    reason = "`DXGI_FRAME_STATISTICS` is wgpu-hal's `windows` type, which this crate does not name"
)]
pub(crate) fn dxgi_frame_statistics(
    surface: &wgpu::Surface<'static>,
) -> flui_platform::SwapChainStatistics {
    use flui_platform::{DxgiFrameStatistics, DxgiShown, DxgiStatistics, SwapChainStatistics};

    // SAFETY: `as_hal` requires that the resource it hands out is not
    // destroyed unless its guard is the last reference to it and the GPU no
    // longer uses it, and that wgpu-hal's own rules hold. Nothing here
    // destroys anything: the guard is only read for a counted reference to
    // the swap chain (`swap_chain()` clones the COM pointer, an AddRef), and
    // is dropped before any call on that reference; the swap chain stays
    // wgpu's, alive while wgpu keeps it. The read runs on the thread that
    // presents through this surface, between its presents, so no wgpu call on
    // the surface overlaps it.
    let Some(hal) = (unsafe { surface.as_hal::<wgpu::hal::api::Dx12>() }) else {
        return SwapChainStatistics::None;
    };
    // Released at the end of this function: holding it past the present would
    // keep a swap chain wgpu replaced alive against its window.
    let Some(swap_chain) = hal.swap_chain() else {
        return SwapChainStatistics::None;
    };
    drop(hal);
    let mut statistics = Default::default();
    // SAFETY: reads of the swap chain's counters through a reference this
    // function holds, on the thread that presents through it; `statistics`
    // is an initialized `DXGI_FRAME_STATISTICS` the call fills and outlives.
    let (read, made) = unsafe {
        (
            swap_chain.GetFrameStatistics(&raw mut statistics),
            swap_chain.GetLastPresentCount(),
        )
    };
    // Without the count of presents made, no shown present can be told
    // apart: the statistics alone would name a present no frame is kept for.
    let Ok(made) = made else {
        return SwapChainStatistics::None;
    };
    let shown = match read {
        Ok(()) => DxgiShown::Present(DxgiFrameStatistics::new(
            statistics.PresentCount,
            statistics.SyncRefreshCount,
            statistics.SyncQPCTime,
        )),
        #[expect(
            clippy::cast_sign_loss,
            reason = "an HRESULT's bits, compared with the documented value"
        )]
        Err(error) if error.code().0 as u32 == DXGI_ERROR_FRAME_STATISTICS_DISJOINT => {
            DxgiShown::Disjoint
        }
        Err(_) => DxgiShown::Nothing,
    };
    SwapChainStatistics::Dxgi(DxgiStatistics::new(made, shown))
}

/// Tell the window's host, `target`, of the swap chain `surface` was configured
/// with, which holds `latency` presents and makes them in `mode`.
pub(crate) fn tell_host(
    target: &dyn flui_platform::SurfaceTarget,
    surface: &wgpu::Surface<'static>,
    latency: flui_foundation::FrameLatency,
    mode: wgpu::PresentMode,
    host_waits: bool,
) {
    let chain = new_swap_chain(surface, latency, host_waits)
        .presented_in(super::pacing::presented_mode(mode));
    target.swap_chain_notify(Some(chain));
}

/// The swap chain `surface` was configured with, holding `latency` presents,
/// as its host is told of it. With `host_waits`, the
/// host waits for the chain's room before it starts a frame, and is handed the
/// signal to wait on where the chain has one: a DXGI chain wgpu presents
/// through DX12 with
/// [`DontWait`](wgpu::Dx12UseFrameLatencyWaitableObject::DontWait).
fn new_swap_chain(
    surface: &wgpu::Surface<'static>,
    latency: flui_foundation::FrameLatency,
    host_waits: bool,
) -> flui_platform::NewSwapChain {
    let made = flui_platform::NewSwapChain::new(latency);
    #[cfg(windows)]
    if host_waits && let Some(room) = dxgi_room(surface) {
        return made.room(room);
    }
    #[cfg(not(windows))]
    let _ = (surface, host_waits);
    made
}

/// A duplicate of the frame-latency waitable object of the DXGI swap chain
/// behind `surface`, when wgpu presents it through DX12: the host waits on it,
/// and wgpu closes its own handle with the swap chain. `None` on another
/// backend, and where the handle cannot be duplicated, whose window then starts
/// its frames without waiting.
///
/// A production `unsafe` the crate's `ARCHITECTURE.md` lists: wgpu hands out
/// the handle only through the hal escape (`Surface::as_hal`).
#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "the swap chain's waitable object is reachable only through wgpu's hal"
)]
fn dxgi_room(surface: &wgpu::Surface<'static>) -> Option<flui_platform::RoomSignal> {
    use std::os::windows::io::BorrowedHandle;

    // SAFETY: as in `dxgi_frame_statistics`, the guard is only read and
    // destroys nothing, on the thread that presents through this surface.
    let hal = unsafe { surface.as_hal::<wgpu::hal::api::Dx12>() }?;
    // SAFETY: the handle is only duplicated while `hal` holds the surface,
    // whose swap chain owns it and closes it no earlier than its next
    // configure; nothing here waits on it or closes it.
    let waitable = unsafe { hal.waitable_handle() }?;
    // SAFETY: a live handle for as long as `hal` is held, which is past the
    // duplication below.
    let waitable = unsafe { BorrowedHandle::borrow_raw(waitable.0) };
    let duplicate = waitable.try_clone_to_owned();
    drop(hal);
    match duplicate {
        Ok(waitable) => Some(flui_platform::RoomSignal::from_waitable(waitable)),
        Err(error) => {
            tracing::warn!(
                target: "flui.gpu",
                %error,
                "the window starts its frames without waiting for its swap chain"
            );
            None
        }
    }
}
