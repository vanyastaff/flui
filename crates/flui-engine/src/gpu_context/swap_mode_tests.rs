//! A window slot's swap mode (ADR-0462): the mode its surface is configured
//! with is the request resolved against who paces the surface and what it
//! offers, a mode the surface refuses is dropped for the slot's life, a
//! failure that is not the mode's drops nothing, and what each frame presented
//! with is the slot's grant.

use std::sync::Arc;

use flui_foundation::{
    PresentGrant, PresentedMode, SwapMode,
    geometry::DeviceSize,
    panic::{FirstPanic, discard_payload},
};
use flui_layer::{DamageRegion, FullReason};
use wgpu::PresentMode::{Fifo, Immediate, Mailbox};

use super::tests::{
    configures_refused, drawn_frame, frame_after, noop_context, noop_context_with_a_window,
    square_and_glyph, window_frame,
};
use crate::executor::{PresentOutcome, RasterBackend, SlotConfig, SlotMint, SlotTarget};
use crate::surface::{configuration::SurfaceOffer, slot::WindowSlot};
use crate::testing::{AcquireScript, FakeWindow, RefusedCalls, ScriptedAcquire, ScriptedConfigure};

/// An 8-bit sRGB surface offering `present_modes`.
pub(super) fn offer(present_modes: &[wgpu::PresentMode]) -> Arc<SurfaceOffer> {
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

pub(super) const EVERY_MODE: &[wgpu::PresentMode] = &[Fifo, Mailbox, Immediate];

/// A window attached through the context with the swap mode of its
/// `SlotConfig` configures, at its first size, the mode that request resolves
/// to against who paces its surface: the display's rows on a window it paces,
/// ADR-0356's order on one its compositor paces, whatever was asked.
///
/// Red-check: let `WindowSlot::attach` drop the config's swap mode and the `Newest` and
/// `Tearing` rows configure `Fifo`.
///
/// ```diff
/// src/surface/slot.rs
/// -        slot.swap = SwapChoice::new(swap_mode);
/// ```
///
/// Red-check: let the slot read every surface as display-paced and the compositor row
/// configures `Fifo`.
///
/// ```diff
/// src/surface/slot.rs
/// -            pacing: self.lease.pacing(),
/// +            pacing: FramePacing::Display,
/// ```
#[test]
fn a_window_attached_through_the_context_resolves_its_swap_mode_against_its_pacing() {
    for (window, mode, expected, may_tear) in [
        (
            FakeWindow::new(7),
            SwapMode::Newest,
            PresentedMode::Mailbox,
            false,
        ),
        (
            FakeWindow::new(7),
            SwapMode::Tearing,
            PresentedMode::Immediate,
            true,
        ),
        (
            FakeWindow::compositor_paced(7),
            SwapMode::Paced,
            PresentedMode::Mailbox,
            false,
        ),
    ] {
        let (mut context, factory) = noop_context();
        context.faults.any_surface = true;
        let slot = SlotMint::default().mint().expect("a slot id");
        let surface = factory
            .create(Arc::new(window))
            .expect("the no-op backend makes a surface for any window");
        context
            .attach(
                slot,
                SlotTarget::Window(surface),
                SlotConfig::new().swap_mode(mode),
            )
            .expect("the window attaches");
        {
            let (window, _) = context.window_slot(slot).expect("a window slot");
            window.doubles.offered = Some(offer(EVERY_MODE));
            window.doubles.configure_script = Some(ScriptedConfigure::refusing(&[]));
        }
        context
            .resize(slot, DeviceSize::new(32, 16))
            .expect("the first size configures the window");
        assert_eq!(
            context.present_grant(slot),
            Some(PresentGrant::new(mode, expected, may_tear)),
            "{mode:?}"
        );
    }
}

/// A slot whose surface refused `Immediate` once configures `Mailbox` at
/// every configuration after: a resize, a latency change, a release and
/// restore and a rebuilt device each keep the fallen mode, though the
/// surface refuses nothing from then on.
///
/// Red-check: drop the refused modes with the surface in `WindowSlot::release` and the
/// restore configures `Immediate` again.
///
/// ```diff
/// src/surface/slot.rs
///          self.layers = None;
/// +        self.swap = SwapChoice::new(self.swap.grant(wgpu::PresentMode::Fifo, FramePacing::Display).requested);
///          self.unconfigure();
/// ```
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
    window.doubles.offered = Some(offer(EVERY_MODE));
    window.request_swap_mode(SwapMode::Tearing);
    window.doubles.configure_script = Some(ScriptedConfigure::refusing(&[Immediate]));
    window
        .rebuild_unchecked(&gpu)
        .expect("the slot configures from the offer");
    assert_eq!(window.configured_present_mode(), Some(Mailbox));

    window.doubles.configure_script = Some(ScriptedConfigure::refusing(&[]));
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

/// A configure that fails for a reason other than its mode keeps the mode:
/// a lost or outdated surface, and the no-op device's own refusal, which
/// names no present mode. The configure is made again outside the scope, so
/// the failure reaches the device's handler as a `Fifo` configure's does, and
/// the slot configures `Immediate` again once the surface is restored.
///
/// Red-check: let any error the scope takes refuse the mode and the slot falls to
/// `Mailbox`.
///
/// ```diff
/// src/surface/configuration.rs
/// -            Some(error) if refuses_present_mode(&error) => fall(&mut swap, modes, &mut config),
/// +            Some(_) => fall(&mut swap, modes, &mut config),
/// ```
///
/// Red-check: drop the second configure and no failure reaches the handler.
///
/// ```diff
/// src/surface/configuration.rs
///              Some(_) => {
/// -                surface.configure(device, &config);
/// ```
#[test]
fn a_surface_lost_under_immediate_keeps_immediate_after_recovery() {
    for script in [Some(ScriptedConfigure::lost()), None] {
        let (context, factory) = noop_context();
        let refused = RefusedCalls::of(&context.domain);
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
        window.doubles.offered = Some(offer(EVERY_MODE));
        window.request_swap_mode(SwapMode::Tearing);
        window.doubles.configure_script = script.clone();
        let _ = refused.take();
        window
            .rebuild_unchecked(&gpu)
            .expect("the slot configures from the offer");
        assert_eq!(
            window.configured_present_mode(),
            Some(Immediate),
            "{script:?}"
        );
        assert_eq!(
            configures_refused(&refused),
            1,
            "the failure takes the path of a Fifo configure's: {script:?}"
        );

        window.release();
        window.doubles.configure_script = Some(ScriptedConfigure::refusing(&[]));
        window
            .restore_unchecked(&gpu, new_surface(8))
            .expect("the restored surface configures");
        assert_eq!(
            window.present_grant(),
            Some(PresentGrant::new(
                SwapMode::Tearing,
                PresentedMode::Immediate,
                true
            )),
            "{script:?}"
        );
    }
}

/// A swap mode that resolves to the mode the surface holds configures
/// nothing, and the grant still names the new request.
///
/// Red-check: store the request only when the resolved mode changes, and the grant names
/// `Paced`.
///
/// ```diff
/// src/surface/slot.rs
///          if resolved == surface_settings.chain.config.present_mode {
/// -            self.swap = swap;
/// ```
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

/// A window configured in `Fifo` and offering every mode, whose first frame
/// presented.
fn a_presented_paced_window() -> super::tests::WindowUnderTest {
    let (mut context, slot, shown, refused) = noop_context_with_a_window(|surface| {
        let mut window = WindowSlot::configured_without_capabilities(
            surface,
            (32, 16),
            ScriptedAcquire::Success,
        );
        window.doubles.offered = Some(offer(EVERY_MODE));
        window.doubles.configure_script = Some(ScriptedConfigure::refusing(&[]));
        window
    });
    {
        let (window, gpu) = context.window_slot(slot).expect("a window slot");
        window
            .rebuild_unchecked(&gpu)
            .expect("the slot configures from the offer");
    }
    let (answered, _) = window_frame(
        &mut context,
        slot,
        drawn_frame(),
        &square_and_glyph(),
        DamageRegion::Full(FullReason::FirstFrame),
    );
    assert!(matches!(answered, Ok(PresentOutcome::Presented)));
    (context, slot, shown, refused)
}

/// A swap mode that resolves to another mode configures the surface in it,
/// the grant names both, and the next frame of an unchanged scene repaints
/// in full, since the reconfigured swapchain may hold none of the pixels
/// shown.
///
/// Red-check: leave the configuration uncommitted and the grant names `Fifo`.
///
/// ```diff
/// src/surface/slot.rs
///          config.present_mode = resolved;
///          let reconfigure_outcome = self.reconfigure(gpu, config, swap);
/// -        self.commit(reconfigure_outcome);
/// +        let _ = reconfigure_outcome;
/// ```
///
/// Red-check: drop the slot's `surface_changed` from `WindowSlot::commit` and the unchanged
/// frame is skipped.
///
/// ```diff
/// src/surface/slot.rs
///              surface_settings.owed_configures.configured();
///          }
/// -        self.frame.surface_changed();
/// ```
#[test]
fn set_swap_mode_configures_the_surface_when_the_mode_changes() {
    let (mut context, slot, _shown, _refused) = a_presented_paced_window();
    assert!(
        !context
            .window_slot(slot)
            .expect("a window slot")
            .0
            .needs_frame(),
        "an unchanged scene owes no frame"
    );
    context.set_swap_mode(slot, SwapMode::Newest);
    let (window, _) = context.window_slot(slot).expect("a window slot");
    assert_eq!(window.configured_present_mode(), Some(Mailbox));
    assert!(
        window.needs_frame(),
        "the reconfigured swapchain is repainted"
    );
    assert_eq!(
        context.present_grant(slot),
        Some(PresentGrant::new(
            SwapMode::Newest,
            PresentedMode::Mailbox,
            false
        ))
    );
}

/// The window's host hears the mode of the chain a swap mode change made, so
/// that it holds no frame of a chain whose presents wait for no refresh.
///
/// Red-check: tell it `Fifo` whatever the surface was configured with.
///
/// ```diff
/// src/surface/swap_chain.rs
/// -        .presented_in(super::pacing::presented_mode(mode));
/// +        .presented_in(flui_foundation::PresentedMode::Fifo);
/// ```
#[test]
fn a_window_hears_the_mode_its_new_swap_chain_presents_in() {
    let (mut context, slot, shown, _refused) = a_presented_paced_window();
    context.set_swap_mode(slot, SwapMode::Newest);
    let (answered, _) = window_frame(
        &mut context,
        slot,
        frame_after(drawn_frame()),
        &square_and_glyph(),
        DamageRegion::Full(FullReason::FirstFrame),
    );
    assert!(matches!(answered, Ok(PresentOutcome::Presented)));
    let chains = shown.announced_swap_chains();
    // The chain the window was made with goes first, which leaves it none.
    let modes: Vec<_> = chains.iter().filter_map(|chain| chain.mode).collect();
    assert_eq!(modes, [PresentedMode::Fifo, PresentedMode::Mailbox]);
}

/// A swap mode change whose configure unwinds commits nothing: the surface
/// still holds `Fifo`, and the grant still names the request `Fifo` was
/// resolved for, not one the surface would seem to have refused.
///
/// Red-check: store the request before the configure, and the grant names `Newest` granted
/// `Fifo`.
///
/// ```diff
/// src/surface/slot.rs
///          config.present_mode = resolved;
/// +        self.swap = swap.clone();
/// ```
#[test]
fn a_swap_mode_change_whose_configure_unwinds_leaves_the_grant_true() {
    let (mut context, slot, _shown, _refused) = a_presented_paced_window();
    context
        .window_slot(slot)
        .expect("a window slot")
        .0
        .doubles
        .panic_in_next_configure = true;
    let mut caught = FirstPanic::new();
    assert!(
        caught
            .contain(|| context.set_swap_mode(slot, SwapMode::Newest))
            .is_none(),
        "the injected configure panicked"
    );
    if let Some(payload) = caught.into_payload() {
        discard_payload(payload);
    }
    assert_eq!(
        context.present_grant(slot),
        Some(PresentGrant::new(
            SwapMode::Paced,
            PresentedMode::Fifo,
            false
        ))
    );
    context.set_swap_mode(slot, SwapMode::Newest);
    assert_eq!(
        context.present_grant(slot),
        Some(PresentGrant::new(
            SwapMode::Newest,
            PresentedMode::Mailbox,
            false
        )),
        "the request sent again applies"
    );
}

/// A configure the surface refuses for its mode, here the reconfigure of an
/// outdated acquisition under `Immediate`, falls to `Mailbox` and the frame
/// presents: the refusal is taken by the slot's scope and reaches neither the
/// device's handler nor the frame, which settles `Presented`, never
/// `Error::Gpu`, so no streak of faulted frames starts.
///
/// Red-check: configure without the scope and the refusal reaches the handler.
///
/// ```diff
/// src/surface/configuration.rs
/// -        let failure = configure_in_scope(device, || surface.configure(device, &config));
/// +        surface.configure(device, &config);
/// +        let failure = None::<wgpu::Error>;
/// ```
///
/// Red-check: drop the fall from the reconfigure of an outdated acquisition and the frame
/// presents in `Immediate`.
///
/// ```diff
/// src/surface/acquire.rs
/// -        let (config, swap) = configure_falling(
/// -            self.surface,
/// -            self.gpu.device,
/// -            self.chain.config.clone(),
/// -            self.swap.clone(),
/// -            &self.chain.modes,
/// -            #[cfg(all(test, feature = "testing"))]
/// -            self.doubles.configure_script.as_ref(),
/// -        );
/// +        self.surface.configure(self.gpu.device, &self.chain.config);
/// +        let (config, swap) = (self.chain.config.clone(), self.swap.clone());
/// ```
#[test]
fn a_configure_failure_under_immediate_falls_back_and_does_not_advance_the_fault_streak() {
    let (mut context, slot, _shown, refused) = noop_context_with_a_window(|surface| {
        let mut window = WindowSlot::configured_without_capabilities(
            surface,
            (32, 16),
            AcquireScript::new([ScriptedAcquire::Outdated], ScriptedAcquire::Success),
        );
        window.doubles.offered = Some(offer(EVERY_MODE));
        window.request_swap_mode(SwapMode::Tearing);
        // The surface takes every mode until the frame below.
        window.doubles.configure_script = Some(ScriptedConfigure::refusing(&[]));
        window
    });
    {
        let (window, gpu) = context.window_slot(slot).expect("a window slot");
        window
            .rebuild_unchecked(&gpu)
            .expect("the slot configures from the offer");
        assert_eq!(window.configured_present_mode(), Some(Immediate));
        window.doubles.configure_script = Some(ScriptedConfigure::refusing(&[Immediate]));
    }
    let _ = refused.take();

    let (answered, _) = window_frame(
        &mut context,
        slot,
        drawn_frame(),
        &square_and_glyph(),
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
}
