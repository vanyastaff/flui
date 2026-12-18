//! A window slot's swap mode (ADR-0462): the mode its surface is configured
//! with is the request resolved against what the surface offers, a mode the
//! surface refuses is dropped for the slot's life, and what each frame
//! presented with is the slot's grant.

use std::sync::Arc;

use flui_foundation::present::{PresentGrant, PresentedMode, SwapMode};
use flui_layer::{DamageRegion, FullReason};
use wgpu::PresentMode::{Fifo, Immediate, Mailbox};

use super::tests::{
    configures_refused, drawn_frame, frame_after, noop_context, noop_context_with_a_window,
    square_and_glyph, window_frame,
};
use crate::executor::{PresentOutcome, RasterBackend};
use crate::surface::slot::{SurfaceOffer, WindowSlot};
use crate::testing::{AcquireScript, FakeWindow, ScriptedAcquire};

/// An 8-bit sRGB surface offering `present_modes`.
fn offer(present_modes: &[wgpu::PresentMode]) -> Arc<SurfaceOffer> {
    let format = wgpu::TextureFormat::Bgra8Unorm;
    Arc::new(SurfaceOffer {
        capabilities: wgpu::SurfaceCapabilities {
            formats: vec![format],
            format_capabilities: vec![wgpu::SurfaceFormatCapabilities {
                format,
                color_spaces: wgpu::SurfaceColorSpaces::SRGB,
            }],
            present_modes: present_modes.to_vec(),
            alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
            usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
        },
        hdr: wgpu::DisplayHdrInfo::default(),
        working_renderable: true,
    })
}

/// A slot whose surface refused `Immediate` once configures `Mailbox` at
/// every configuration after: a resize, a latency change, a release and
/// restore and a rebuilt device each keep the fallen mode, though the
/// surface refuses nothing from then on.
///
/// Red-check: keep the refused modes in the surface's configuration instead
/// of the slot, so that a release or a rebuild drops them, and the restore
/// configures `Immediate` again.
#[test]
fn a_fallen_mode_survives_resize_latency_change_release_and_rebuild() {
    let (context, factory) = noop_context();
    let new_surface = |id| {
        factory
            .create(Arc::new(FakeWindow::new(id)))
            .expect("the no-op backend makes a surface for any window")
    };
    let gpu = context.gpu();
    let mut window = WindowSlot::configured_without_capabilities(
        new_surface(7),
        (32, 16),
        ScriptedAcquire::Success,
    );
    window.offered = Some(offer(&[Fifo, Mailbox, Immediate]));
    window.request_swap_mode(SwapMode::Tearing);
    window.refuse_modes(&[Immediate], &[]);
    window
        .rebuild_unchecked(&gpu)
        .expect("the slot configures from the offer");
    assert_eq!(window.configured_present_mode(), Some(Mailbox));

    window.refuse_modes(&[], &[]);
    window
        .resize(&gpu, (64, 32))
        .expect("the resize configures");
    assert_eq!(window.configured_present_mode(), Some(Mailbox), "resize");
    window.set_frame_latency(&gpu, crate::FrameLatency::Low);
    assert_eq!(window.configured_present_mode(), Some(Mailbox), "latency");
    window.release();
    window
        .restore_unchecked(&gpu, new_surface(8))
        .expect("the restored surface configures");
    assert_eq!(window.configured_present_mode(), Some(Mailbox), "restore");
    window
        .rebuild_unchecked(&gpu)
        .expect("the rebuilt slot configures");
    assert_eq!(window.configured_present_mode(), Some(Mailbox), "rebuild");
    assert_eq!(
        window.present_grant(),
        Some(PresentGrant::new(
            SwapMode::Tearing,
            PresentedMode::Mailbox,
            false
        ))
    );
}

/// A swap mode that resolves to the mode the surface holds configures
/// nothing, and the grant still names the new request.
///
/// Red-check: store the request only when the resolved mode changes, and the
/// grant names `Paced`.
#[test]
fn set_swap_mode_that_resolves_to_the_same_mode_still_updates_requested() {
    let (mut context, slot, _shown, refused) = noop_context_with_a_window(|surface| {
        WindowSlot::configured_without_capabilities(surface, (32, 16), ScriptedAcquire::Success)
    });
    let _ = configures_refused(&refused);
    assert_eq!(
        context.present_grant(slot),
        Some(PresentGrant::new(
            SwapMode::Paced,
            PresentedMode::Fifo,
            false
        ))
    );
    context.set_swap_mode(slot, SwapMode::Tearing);
    assert_eq!(
        configures_refused(&refused),
        0,
        "a surface offering only Fifo is not configured again"
    );
    assert_eq!(
        context.present_grant(slot),
        Some(PresentGrant::new(
            SwapMode::Tearing,
            PresentedMode::Fifo,
            false
        ))
    );
}

/// A configure the surface refuses under `Immediate`, here the reconfigure of
/// an outdated acquisition, falls to `Mailbox` and the frame presents: the
/// refusal is taken by the slot's scope and reaches neither the device's
/// handler nor the frame, which settles `Presented`, never `Error::Gpu`, so
/// no streak of faulted frames starts. A present refused under `Mailbox`
/// falls to `Fifo` and the same frame presents again.
///
/// Red-check: configure without the scope and the no-op device's refusals
/// reach the handler; drop the fall from the reconfigure and the frame
/// presents in `Immediate`; drop the present's scope and the frame presents
/// in `Mailbox`.
#[test]
fn a_configure_failure_under_immediate_falls_back_and_does_not_advance_the_fault_streak() {
    let (mut context, slot, shown, refused) = noop_context_with_a_window(|surface| {
        let mut window = WindowSlot::configured_without_capabilities(
            surface,
            (32, 16),
            AcquireScript::new([ScriptedAcquire::Outdated], ScriptedAcquire::Success),
        );
        window.offered = Some(offer(&[Fifo, Mailbox, Immediate]));
        window.request_swap_mode(SwapMode::Tearing);
        // The surface takes every mode until the frame below.
        window.refuse_modes(&[], &[]);
        window
    });
    {
        let (window, gpu) = context.window_slot(slot).expect("a window slot");
        window
            .rebuild_unchecked(&gpu)
            .expect("the slot configures from the offer");
        assert_eq!(window.configured_present_mode(), Some(Immediate));
        window.refuse_modes(&[Immediate], &[]);
    }
    let _ = refused.take();

    let scene = square_and_glyph();
    let first = drawn_frame();
    let (answered, _) = window_frame(
        &mut context,
        slot,
        first,
        &scene,
        DamageRegion::Full(FullReason::FirstFrame),
    );
    assert!(
        matches!(answered, Ok(PresentOutcome::Presented)),
        "the refusal is not the frame's: {answered:?}"
    );
    assert_eq!(
        configures_refused(&refused),
        0,
        "no refused configure reached the device's handler"
    );
    assert_eq!(context.take_unwound_fault(), None);
    assert_eq!(
        context.present_grant(slot),
        Some(PresentGrant::new(
            SwapMode::Tearing,
            PresentedMode::Mailbox,
            false
        ))
    );

    context
        .window_slot(slot)
        .expect("a window slot")
        .0
        .refuse_modes(&[], &[Mailbox]);
    let second = frame_after(first);
    let (answered, _) = window_frame(
        &mut context,
        slot,
        second,
        &scene,
        DamageRegion::Full(FullReason::FirstFrame),
    );
    assert!(
        matches!(answered, Ok(PresentOutcome::Presented)),
        "{answered:?}"
    );
    assert_eq!(
        shown.announced_presents(),
        [Some(first), Some(second), Some(second)],
        "the frame refused in Mailbox presents again in Fifo"
    );
    assert_eq!(
        context.present_grant(slot),
        Some(PresentGrant::new(
            SwapMode::Tearing,
            PresentedMode::Fifo,
            false
        ))
    );
    assert_eq!(context.take_unwound_fault(), None);
}
