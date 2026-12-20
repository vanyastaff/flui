//! What a presented frame changed of the image its surface showed before, in
//! the form `wgpu::Queue::present_with_damage` takes.
//!
//! The compositor reads it as a hint. wgpu 31 hands it to
//! `VK_KHR_incremental_present` on Vulkan where the device has the extension,
//! and to `eglSwapBuffersWithDamage` on EGL (flipping it to EGL's bottom-left
//! origin itself); DX12, Metal, WGL, Vulkan over a DXGI swapchain and WebGPU
//! drop it and show the whole image. Every backend receives the whole image,
//! which the compositor may read anywhere.

use flui_layer::{DamageRect, Region};

use crate::frame::damage::{FramePlan, OverlayCover};

/// A rect with no pixels, filling the unused places of [`PresentDamage`].
const NO_RECT: wgpu::Rect<u32> = wgpu::Rect {
    x: 0,
    y: 0,
    w: 0,
    h: 0,
};

/// The damage a frame hands the compositor with its present: the rects its
/// plan redrew, in device pixels with a top-left origin, clamped to the
/// surface; none when the frame changed the whole image, which is how wgpu
/// reads an empty list.
///
/// The rects are measured against the image the surface presented last, not
/// against what the acquired swapchain image held: every frame writes the
/// whole of its swapchain image (a direct frame draws all of it, a retained
/// one is blitted whole), so the image the compositor gets is complete
/// whatever older frame that swapchain image last held, and the image's age
/// plays no part. A partial plan's region is the damage owed since the last
/// present, closed over its backdrop readers: the tracker is reset only by
/// `FrameProtocol::presented`, so a frame that committed and never presented
/// leaves its damage owed to the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PresentDamage {
    rects: [wgpu::Rect<u32>; Region::MAX],
    len: usize,
}

impl PresentDamage {
    /// The whole image changed.
    pub(crate) const FULL: Self = Self {
        rects: [NO_RECT; Region::MAX],
        len: 0,
    };

    /// What a frame run by `plan` changes of the image shown, including any
    /// overlay rectangles the previous shown frame left on the surface
    /// (`old_overlay`) and any this frame drew (`new_overlay`, ADR-0459 §4).
    /// Expanding past [`Region::MAX`] rectangles reports [`Self::FULL`].
    pub(crate) fn of_frame(
        plan: &FramePlan,
        old_overlay: &OverlayCover,
        new_overlay: &OverlayCover,
        surface: (u32, u32),
    ) -> Self {
        let scene_rects: &[DamageRect] = match plan {
            FramePlan::RetainedPartial(region) => region.rects(),
            FramePlan::RetainedOverlay => &[],
            FramePlan::Skip | FramePlan::Direct | FramePlan::RetainedFull => {
                return Self::FULL;
            }
        };
        if matches!(old_overlay, OverlayCover::Full) || matches!(new_overlay, OverlayCover::Full) {
            return Self::FULL;
        }
        let (width, height) = surface;
        let mut damage = Self::FULL;
        let all = scene_rects
            .iter()
            .copied()
            .chain(old_overlay.rects())
            .chain(new_overlay.rects());
        for rect in all {
            let right = rect.right().min(width);
            let bottom = rect.bottom().min(height);
            if rect.left() >= right || rect.top() >= bottom {
                continue;
            }
            let clamped = wgpu::Rect {
                x: rect.left(),
                y: rect.top(),
                w: right - rect.left(),
                h: bottom - rect.top(),
            };
            if damage.rects[..damage.len].iter().any(|existing| {
                existing.x <= clamped.x
                    && existing.y <= clamped.y
                    && existing.x.saturating_add(existing.w) >= clamped.x.saturating_add(clamped.w)
                    && existing.y.saturating_add(existing.h) >= clamped.y.saturating_add(clamped.h)
            }) {
                continue;
            }
            let Some(place) = damage.rects.get_mut(damage.len) else {
                return Self::FULL;
            };
            *place = clamped;
            damage.len += 1;
        }
        damage
    }

    /// The rects `wgpu::Queue::present_with_damage` takes; empty for the
    /// whole image.
    pub(crate) fn rects(&self) -> &[wgpu::Rect<u32>] {
        &self.rects[..self.len]
    }
}
