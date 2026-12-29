//! Scripted surface acquisition and configuration answers for tests on wgpu's
//! no-op backend (ADR-0462 §1).

use std::collections::VecDeque;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[cfg(test)]
use crate::device::clear::ClearColor;
use crate::frame::present_damage::PresentDamage;
use crate::surface::configuration::SurfaceOffer;

/// What one acquisition of a test's window slot answers instead of its
/// surface, which on wgpu's no-op backend hands out no texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ScriptedAcquire {
    /// The surface hands out a texture that matches its configuration.
    Success,
    /// The surface hands out a texture and reports it suboptimal.
    Suboptimal,
    /// The surface hands out no texture in time.
    Timeout,
    /// The window is occluded: the surface hands out no texture, and nothing
    /// is wrong with it.
    Occluded,
    /// The surface is outdated.
    Outdated,
    /// wgpu's validation refuses the acquisition.
    Validation,
    /// The surface is lost.
    Lost,
}

/// What the acquisitions of a test's window slot answer, one answer each:
/// the first ones in order, then one answer for every acquisition after
/// them, a reconfigure changing none.
#[derive(Debug, Clone)]
pub struct AcquireScript {
    first: VecDeque<ScriptedAcquire>,
    rest: ScriptedAcquire,
    /// The images it lent that a panicking thread dropped.
    dropped_by_an_unwind: Arc<AtomicUsize>,
}

impl AcquireScript {
    /// `first`, in order, then `rest` for every later acquisition.
    #[must_use]
    pub fn new(first: impl IntoIterator<Item = ScriptedAcquire>, rest: ScriptedAcquire) -> Self {
        Self {
            first: first.into_iter().collect::<VecDeque<ScriptedAcquire>>(),
            rest,
            dropped_by_an_unwind: Arc::default(),
        }
    }

    /// The next acquisition's answer.
    pub(crate) fn answer(&mut self) -> ScriptedAcquire {
        self.first.pop_front().unwrap_or(self.rest)
    }

    /// The image an acquisition that answers with one lends, of the size, format, usage and
    /// view formats of `config`, the slot's surface configuration.
    pub(crate) fn lend(
        &self,
        device: &wgpu::Device,
        config: &wgpu::SurfaceConfiguration,
        extra_usage: wgpu::TextureUsages,
    ) -> ScriptedImage {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("scripted surface texture"),
            size: wgpu::Extent3d {
                width: config.width,
                height: config.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: config.format,
            usage: config.usage | extra_usage,
            view_formats: &config.view_formats,
            texture_binding_view_dimension: None,
        });
        ScriptedImage {
            texture,
            dropped_by_an_unwind: Arc::clone(&self.dropped_by_an_unwind),
        }
    }

    /// Counts the images lent from here on that a panicking thread drops.
    #[cfg(test)]
    pub(crate) fn dropped_by_an_unwind(&self) -> Arc<AtomicUsize> {
        Arc::clone(&self.dropped_by_an_unwind)
    }
}

/// Every acquisition answers the same.
impl From<ScriptedAcquire> for AcquireScript {
    fn from(every: ScriptedAcquire) -> Self {
        Self::new([], every)
    }
}

/// What a test's window slot answers a configure in a mode other than `Fifo`
/// instead of the device (ADR-0462 §1), each answer the error wgpu 31 hands
/// the device's error sink for it: wgpu's no-op adapter offers no present
/// mode, so its own answer is always a failure that names none.
#[cfg(test)]
#[derive(Debug, Clone, Default)]
pub(crate) struct ScriptedConfigure {
    /// The modes the surface refuses, with the error that names the mode.
    pub(crate) refused_modes: Vec<wgpu::PresentMode>,
    /// The surface is lost for every other mode: the error of a lost or
    /// outdated surface, which names no mode.
    pub(crate) lost: bool,
}

#[cfg(test)]
impl ScriptedConfigure {
    /// A surface that refuses `modes` and takes every other.
    pub(crate) fn refusing(modes: &[wgpu::PresentMode]) -> Self {
        Self {
            refused_modes: modes.to_vec(),
            lost: false,
        }
    }

    /// A surface lost for every mode it does not refuse.
    pub(crate) fn lost() -> Self {
        Self {
            refused_modes: Vec::new(),
            lost: true,
        }
    }

    /// What a configure in `mode` answers: `None` when the surface took it.
    pub(crate) fn answer(&self, mode: wgpu::PresentMode) -> Option<wgpu::Error> {
        let description = if self.refused_modes.contains(&mode) {
            format!(
                "Validation Error\n\nCaused by:\n  In Surface::configure\n    Requested present \
                 mode {mode:?} is not in the list of supported present modes: [Fifo]\n"
            )
        } else if self.lost {
            "Validation Error\n\nCaused by:\n  In Surface::configure\n    Invalid surface\n"
                .to_owned()
        } else {
            return None;
        };
        Some(wgpu::Error::Validation {
            source: Box::new(std::io::Error::other(description.clone())),
            description,
        })
    }
}

/// The image a scripted acquisition lends a window slot in place of its
/// surface's: an offscreen texture, which no surface shows.
pub(crate) struct ScriptedImage {
    texture: wgpu::Texture,
    dropped_by_an_unwind: Arc<AtomicUsize>,
}

impl ScriptedImage {
    pub(crate) const fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }
}

/// wgpu gives no image back to its swap chain that a panicking thread drops.
impl Drop for ScriptedImage {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.dropped_by_an_unwind.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// What stands in for a window slot's surface in a test, and what the slot's frames
/// left for it to read.
#[derive(Default)]
pub(crate) struct SlotDoubles {
    /// What each acquire answers instead of the surface, in a test of a
    /// surface no GPU presents to.
    pub(crate) acquire_answers: Option<AcquireScript>,
    /// What the surface offers instead of what the adapter reports, in a test
    /// of a configuration the no-op adapter cannot offer (an HDR pair).
    pub(crate) offered: Option<Arc<SurfaceOffer>>,
    /// Whether the slot's surface is a placeholder from another
    /// `wgpu::Instance` (the no-op factory paired with a hardware
    /// `HeadlessRenderer` device), so reconfigures skip
    /// `wgpu::Surface::configure`.
    pub(super) is_surface_scripted: bool,
    /// What each configure in a mode other than `Fifo` answers instead of the
    /// device; `None` keeps the device's answer.
    #[cfg(test)]
    pub(crate) configure_script: Option<ScriptedConfigure>,
    /// Make the next configure of a configured surface panic.
    #[cfg(test)]
    pub(crate) panic_in_next_configure: bool,
    /// The damage each present was handed, in order.
    pub(super) presented_damage: Vec<PresentDamage>,
    /// The last scripted swapchain texture the slot presented, kept for
    /// readback in `flui_engine::testing`.
    pub(super) last_presented: Option<wgpu::Texture>,
    /// What each frame drawn to the surface cleared to, in order.
    #[cfg(test)]
    pub(super) presented_clears: Vec<ClearColor>,
}
