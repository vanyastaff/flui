//! The closed set of commands the owner feeds the raster executor, and the
//! answers it gets back (ADR-0305 §3, §4).
//!
//! Every enum here is exhaustive (ADR-0068 §2): a new command, change, refusal
//! or verdict breaks every match that has to classify it.

use std::fmt;

use flui_foundation::{
    DebugOverlays, FrameEpoch, PresentGrant, PresentationAddress, SurfaceGeneration, SwapMode,
    geometry::{DeviceRect, DeviceSize},
    memory::MemoryPressureLevel,
    panic::PanicLocation,
};
use flui_layer::SceneSnapshot;
use flui_platform::{DisplayColor, SubpixelOrder};

use super::{SlotId, snapshot::SnapshotTicket};
use crate::{FrameLatency, PendingSurface, SurfaceColor};

/// How many lifecycle commands wait for the executor before a send answers
/// [`RasterSendError::Full`].
pub const LIFECYCLE_CAPACITY: usize = 64;

/// One command for the raster executor.
///
/// `Attach`, `Release`, `Restore`, `Detach` and `RetryDevice` travel in order
/// on the bounded lifecycle queue; `Frame` and `Configure` coalesce in the
/// slot's inbox; `SetMemoryBudget` keeps its latest value; `Trim` coalesces to
/// the strongest level. A turn drains the lifecycle queue
/// before any inbox, so a frame never reaches a slot that is not attached yet.
#[derive(Debug)]
#[non_exhaustive]
pub enum RasterCommand {
    /// Give `slot`, a freshly minted id, a target and bind it to `address`.
    Attach {
        /// The slot's id, from [`mint_slot`](super::RasterSender::mint_slot).
        slot: SlotId,
        /// The presentation whose frames the slot renders.
        address: PresentationAddress,
        /// What the slot renders into.
        target: SlotTarget,
        /// The slot's starting configuration.
        config: SlotConfig,
    },
    /// The window's surface goes away (a suspend, a window whose handle is
    /// about to die): the slot drops it, keeps everything else, and settles
    /// its frames [`FrameStatus::NotShown`] until a `Restore`.
    Release {
        /// The window slot whose surface goes.
        slot: SlotId,
    },
    /// Present to `surface` from now on, configured at the slot's size. A
    /// frame stamped before it is refused on its surface generation.
    Restore {
        /// The window slot the surface comes back to.
        slot: SlotId,
        /// The new surface, from the owner's
        /// [`SurfaceFactory`](crate::SurfaceFactory).
        surface: PendingSurface,
    },
    /// Take `slot` down; its pending frame leaves with it, unsettled.
    Detach {
        /// The slot to take down.
        slot: SlotId,
    },
    /// Render `snapshot` into `slot`, superseding a frame still pending there.
    Frame {
        /// The slot to render into.
        slot: SlotId,
        /// The frame, stamped with the slot's address and surface generation.
        snapshot: SceneSnapshot,
    },
    /// Change one thing about `slot`; each kind of change keeps its latest
    /// value until the next turn applies it.
    Configure {
        /// The slot to change.
        slot: SlotId,
        /// What changes.
        change: SlotChange,
    },
    /// Bounds the engine's cache and transient GPU memory at `budget` bytes,
    /// or restores the window-derived bound when `None` (ADR-0461 §3).
    SetMemoryBudget(Option<u64>),
    /// Give back GPU memory the next frames can rebuild, before the next frame.
    Trim(MemoryPressureLevel),
    /// Adopt `device` in place of the context's device. The owner sends it
    /// after the rebuild was given up
    /// ([`DeviceHealth::GivenUp`](crate::device::DeviceHealth::GivenUp)), having run
    /// ADR-0244's probe again in fresh instances
    /// ([`GpuContext::probe`](crate::GpuContext::probe)), since the backend
    /// whose rebuilds exhausted the backoff may be the cause (ADR-0305 §8).
    /// The executor adopts every device sent, in order, so its instance is
    /// the one the owner's newest factory makes surfaces on. Every window's
    /// surface is dropped, and the owner makes each another with the
    /// probe's factory.
    RetryDevice {
        /// The device the probe answered.
        device: crate::device::GpuDevice,
    },
    /// Register `draws`' fragment program so its pipelines are compiled ahead
    /// of the frames and retained across critical memory trims and device
    /// rebuilds (ADR-0456 §1).
    RegisterFragmentProgram {
        /// The program and the blend modes and geometries its draws use.
        draws: crate::ProgramDraws,
    },
    /// Drop `program`'s registration and the pipelines it kept (ADR-0456 §1).
    UnregisterFragmentProgram {
        /// The program to unregister.
        program: flui_painting::paint::FragmentProgram,
    },
    /// Copy `slot`'s retained working image (or `region` of it, clipped to the
    /// image) into a staging buffer without drawing a frame, answering `ticket`
    /// once into the slot's snapshot answer record (ADR-0472 §1, §2).
    Snapshot {
        /// The slot whose retained image is copied.
        slot: SlotId,
        /// The owner-minted ticket this snapshot answers.
        ticket: SnapshotTicket,
        /// Sub-region in device pixels; `None` copies the whole image.
        region: Option<DeviceRect>,
    },
}

impl RasterCommand {
    /// The slot the command names; `None` for one addressed to the executor.
    #[must_use]
    pub const fn slot(&self) -> Option<SlotId> {
        match self {
            Self::Attach { slot, .. }
            | Self::Release { slot }
            | Self::Restore { slot, .. }
            | Self::Detach { slot }
            | Self::Frame { slot, .. }
            | Self::Configure { slot, .. }
            | Self::Snapshot { slot, .. } => Some(*slot),
            Self::SetMemoryBudget(_)
            | Self::Trim(_)
            | Self::RetryDevice { .. }
            | Self::RegisterFragmentProgram { .. }
            | Self::UnregisterFragmentProgram { .. } => None,
        }
    }
}

/// What a slot renders into.
#[derive(Debug)]
#[non_exhaustive]
pub enum SlotTarget {
    /// A window's surface. It attaches without a size: the slot's first
    /// [`SlotChange::Size`] configures it.
    Window(PendingSurface),
    /// A texture the executor reads back: headless rendering and tests.
    Offscreen {
        /// The target's size in device pixels.
        size: DeviceSize,
        /// An encoded RGBA8 or BGRA8 colour format.
        format: wgpu::TextureFormat,
    },
    /// An image the engine keeps between frames and lends to the application, which shows it
    /// itself ([`GpuContext::standing_image`](crate::GpuContext::standing_image)). A frame
    /// draws into it what the scene changed, and what no frame draws is clear.
    Standing {
        /// The image's size in device pixels.
        size: DeviceSize,
        /// `Rgba8Unorm`, `Bgra8Unorm` or `Rgba16Float`. The colours stored are sRGB-encoded and
        /// premultiplied by alpha, so an sRGB format, which encodes what it stores, is refused.
        format: wgpu::TextureFormat,
    },
}

impl SlotTarget {
    /// The size the target is attached at; `None` for a window, which gets
    /// its size from the slot's first [`SlotChange::Size`].
    #[must_use]
    pub const fn size(&self) -> Option<DeviceSize> {
        match *self {
            Self::Window(_) => None,
            Self::Offscreen { size, .. } | Self::Standing { size, .. } => Some(size),
        }
    }
}

/// A slot's starting configuration, given at [`RasterCommand::Attach`].
///
/// # Examples
///
/// ```
/// use flui_engine::executor::{SlotConfig, SlotVisibility};
/// use flui_engine::{FrameLatency, SurfaceColor, SwapMode};
///
/// let config = SlotConfig::new()
///     .visibility(SlotVisibility::Shown)
///     .surface_color(SurfaceColor::Srgb8)
///     .display_color(None)
///     .frame_latency(FrameLatency::Low)
///     .swap_mode(SwapMode::Newest);
/// assert_eq!(config.frame_latency, FrameLatency::Low);
/// assert_eq!(config.swap_mode, SwapMode::Newest);
/// ```
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SlotConfig {
    /// Whether the slot's presentation reaches the screen.
    pub visibility: SlotVisibility,
    /// The colour capability a window slot's surface asks for (ADR-0256).
    pub surface_color: SurfaceColor,
    /// The colour the platform reports for the window's display, `None`
    /// where it reports none.
    pub display_color: Option<DisplayColor>,
    /// How many frames a window slot's swapchain holds ahead of the display
    /// (ADR-0347).
    pub frame_latency: FrameLatency,
    /// How a window slot's frames reach the screen: the mode its surface is
    /// configured with is this request resolved against what the surface
    /// offers (ADR-0462 §1). An offscreen slot ignores it.
    pub swap_mode: SwapMode,
    /// Whether the window can draw a material behind its content: its
    /// capabilities report the material available, on this platform, device
    /// and host. A window slot then asks its
    /// surface for premultiplied alpha, chosen once when the surface is
    /// attached, so a transparent background shows the material (ADR-0469
    /// §3). An offscreen slot ignores it.
    pub may_show_material: bool,
    /// Post-composition debug overlays enabled on the slot at attach
    /// (ADR-0459 §4).
    pub debug_overlays: DebugOverlays,
    /// The slot whose external textures this one draws, `None` for its own: the page of a popup is
    /// part of its window's scene, whose images are sent to the window's slot (ADR-0536 §5). Detach
    /// this slot before that one: from then on it has no textures but its own.
    pub textures_of: Option<SlotId>,
}

impl SlotConfig {
    /// A slot that starts shown, in sRGB, at balanced latency, paced by the
    /// display, without a material or debug overlays.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            visibility: SlotVisibility::Shown,
            surface_color: SurfaceColor::Srgb8,
            display_color: None,
            frame_latency: FrameLatency::Balanced,
            swap_mode: SwapMode::Paced,
            may_show_material: false,
            debug_overlays: DebugOverlays::NONE,
            textures_of: None,
        }
    }

    /// The configuration drawing the external textures of `slot`, a window's, in place of its own.
    #[must_use]
    pub const fn textures_of(mut self, slot: SlotId) -> Self {
        self.textures_of = Some(slot);
        self
    }

    /// The configuration drawing `debug_overlays` after composition.
    #[must_use]
    pub const fn debug_overlays(mut self, debug_overlays: DebugOverlays) -> Self {
        self.debug_overlays = debug_overlays;
        self
    }

    /// The configuration asking for `swap_mode`.
    #[must_use]
    pub const fn swap_mode(mut self, swap_mode: SwapMode) -> Self {
        self.swap_mode = swap_mode;
        self
    }

    /// The configuration of a window that can draw a material behind its
    /// content when `may_show_material`.
    #[must_use]
    pub const fn may_show_material(mut self, may_show_material: bool) -> Self {
        self.may_show_material = may_show_material;
        self
    }

    /// The configuration with `visibility`.
    #[must_use]
    pub const fn visibility(mut self, visibility: SlotVisibility) -> Self {
        self.visibility = visibility;
        self
    }

    /// The configuration asking for `surface_color`.
    #[must_use]
    pub const fn surface_color(mut self, surface_color: SurfaceColor) -> Self {
        self.surface_color = surface_color;
        self
    }

    /// The configuration on a display reporting `display_color`.
    #[must_use]
    pub const fn display_color(mut self, display_color: Option<DisplayColor>) -> Self {
        self.display_color = display_color;
        self
    }

    /// The configuration with `frame_latency`.
    #[must_use]
    pub const fn frame_latency(mut self, frame_latency: FrameLatency) -> Self {
        self.frame_latency = frame_latency;
        self
    }
}

/// One change to a slot, sent in [`RasterCommand::Configure`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SlotChange {
    /// A new target size in device pixels. A side of zero or less leaves the
    /// slot's configuration as it is and mints no generation.
    Size(DeviceSize),
    /// Whether the presentation reaches the screen.
    Visibility(SlotVisibility),
    /// The window's display now reports this colour: its profile changed, or
    /// the window moved to another display (ADR-0256 §6). An offscreen slot
    /// ignores it.
    DisplayColor(DisplayColor),
    /// How the stripes of the window's pixels stand from now on, for its text to take where the
    /// place under it is opaque; `None` for a window whose text is grayscale: its display has
    /// none, the user wants none, or its pixels are not the display's one to one (ADR-0528 §4).
    /// An offscreen slot ignores it.
    Subpixels(Option<SubpixelOrder>),
    /// How many frames the window's swapchain holds ahead of the display. An
    /// offscreen slot ignores it.
    FrameLatency(FrameLatency),
    /// How the window's frames reach the screen from now on (ADR-0462). An
    /// offscreen slot ignores it.
    SwapMode(SwapMode),
    /// Post-composition debug overlays drawn on the slot from now on
    /// (ADR-0459 §4).
    DebugOverlays(DebugOverlays),
    /// Whether the time lines of the slot's frames are kept from now on
    /// (ADR-0459 §5), for [`RasterSender::drain_timings`](super::RasterSender::drain_timings).
    TimeLine(bool),
}

/// Whether a slot's presentation reaches the screen: the window's visible,
/// minimised and occluded state.
///
/// A frame for a slot that is not shown is not rendered and settles
/// [`FrameStatus::NotShown`]; the slot redraws in full once it is shown
/// again (ADR-0305 §5).
/// # Examples
///
/// ```
/// use flui_engine::executor::SlotVisibility;
///
/// assert!(SlotVisibility::Shown.is_shown());
/// assert!(!SlotVisibility::Hidden.is_shown());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum SlotVisibility {
    /// Shown and not covered.
    #[default]
    Shown,
    /// Hidden by its application.
    Hidden,
    /// Minimised.
    Minimized,
    /// Shown and unminimised, and none of it reaches the screen.
    Occluded,
}

impl SlotVisibility {
    /// Whether frames of the slot are rendered.
    #[must_use]
    pub const fn is_shown(self) -> bool {
        match self {
            Self::Shown => true,
            Self::Hidden | Self::Minimized | Self::Occluded => false,
        }
    }
}

/// What an accepted [`RasterCommand`] answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the owner stamps the next frame from a changed configuration and folds a replaced frame's record, and a `_` arm would drop the generation or the fold"
)]
pub enum SendOutcome {
    /// Queued, or a change coalesced with one queued before it; nothing for
    /// the owner to stamp.
    Accepted,
    /// A frame accepted in place of the slot's unrendered frame stamped with
    /// this epoch, which never renders and gets no settlement: the owner folds
    /// its record by that stamp (ADR-0305 §4).
    Replaced(FrameEpoch),
    /// The slot's configuration changed: its next frame is stamped with this
    /// generation.
    Configured(SurfaceGeneration),
    /// Accepted with a size of zero or less, which mints no generation; the
    /// slot keeps its configuration (an attach with one is refused by the
    /// executor and reported in the slot's record).
    Unconfigured,
}

/// A command the executor did not accept, handed back.
///
/// No send drops a command: every answer accepts it or returns it, boxed, so
/// a refusal costs one allocation and an accepted send moves no more than it
/// sent.
#[non_exhaustive]
pub enum RasterSendError {
    /// The lifecycle queue holds [`LIFECYCLE_CAPACITY`] commands; send it
    /// again after the executor's next turn.
    Full(Box<RasterCommand>),
    /// The command names a slot that is not attached under that id, one
    /// detaching, or (a frame) one bound to another presentation.
    StaleSlot(Box<RasterCommand>),
    /// The executor has stopped.
    Gone(Box<RasterCommand>),
}

impl RasterSendError {
    /// The command, back.
    #[must_use]
    pub fn into_command(self) -> RasterCommand {
        match self {
            Self::Full(command) | Self::StaleSlot(command) | Self::Gone(command) => *command,
        }
    }

    pub(crate) fn full(command: RasterCommand) -> Self {
        Self::Full(Box::new(command))
    }

    pub(crate) fn stale_slot(command: RasterCommand) -> Self {
        Self::StaleSlot(Box::new(command))
    }

    pub(crate) fn gone(command: RasterCommand) -> Self {
        Self::Gone(Box::new(command))
    }

    fn reason(&self) -> &'static str {
        match self {
            Self::Full(_) => "the lifecycle queue is full",
            Self::StaleSlot(_) => "the command names a stale slot",
            Self::Gone(_) => "the raster executor has stopped",
        }
    }
}

impl fmt::Debug for RasterSendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let command = match self {
            Self::Full(command) | Self::StaleSlot(command) | Self::Gone(command) => command,
        };
        f.debug_struct("RasterSendError")
            .field("reason", &self.reason())
            .field("slot", &command.slot())
            .finish_non_exhaustive()
    }
}

impl fmt::Display for RasterSendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.reason())
    }
}

impl std::error::Error for RasterSendError {}

static_assertions::assert_impl_all!(RasterSendError: std::error::Error, Send, Sync, std::any::Any);

/// What became of a frame, as the executor settles it.
///
/// The UI runtime's submit verdict without its `Queued` answer, which only a
/// send gives: the host maps one to the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the host maps each verdict to the one its submit gives, and a `_` arm would misreport a frame"
)]
pub enum FrameStatus {
    /// The frame rendered and reached its target.
    Presented,
    /// The frame rendered and had nothing to present.
    NoPresent,
    /// The frame owed content and was not shown: its slot is hidden, or its
    /// surface was unavailable.
    NotShown,
    /// Rendering failed for now (a transient error, or a contained panic);
    /// a paced retry can succeed.
    Retry,
    /// The frame was stamped against a surface generation the slot no longer
    /// has, or the surface went away while it rendered.
    SurfaceStale,
    /// The device was lost.
    DeviceLost,
    /// The frame failed in a way no retry of it fixes, or the executor
    /// stopped before rendering it.
    Failed,
}

/// The settlement of one frame, written into its slot's record.
///
/// A frame superseded in the inbox gets none of its own: the settlement of
/// the frame that superseded it settles it too.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RasterOutcome {
    /// The presentation the frame was stamped for.
    pub address: PresentationAddress,
    /// The frame's epoch.
    pub epoch: FrameEpoch,
    /// What became of it.
    pub status: FrameStatus,
    /// Whether a call on the slot panicked since its previous settlement and
    /// the owner has not taken the panic yet (a resize, a texture upload or
    /// the render of this frame's turn, or a configuration or surface
    /// command before it): the frame the panic came with, which an owner
    /// that drains later than the turn cannot tell otherwise. The payload is
    /// the slot's held failure
    /// ([`RasterSender::take_failure`](super::RasterSender::take_failure)),
    /// unless an earlier panic the owner has not taken yet holds its place.
    pub panicked: bool,
    /// Raster and GPU work counters when the frame rendered on a GPU backend.
    pub counters: Option<crate::frame::protocol::RasterCounters>,
    /// The kind of the first GPU error the frame's own work raised, when the
    /// device refused it (ADR-0460 §2): the frame was neither committed nor
    /// presented, and `status` is the retry, failure or device loss its
    /// slot's streak of such frames gave it. The host hands it to the runtime,
    /// which reports it as the frame's failure.
    pub fault: Option<flui_foundation::GpuFault>,
    /// The present mode the frame was presented with and the mode asked for
    /// (ADR-0462 §3), for a frame that settled [`FrameStatus::Presented`] on a
    /// window slot; `None` for any other status and for an offscreen slot.
    pub grant: Option<PresentGrant>,
}

/// The late correction of a frame that had already settled optimistically as
/// shown before its asynchronous GPU error scope reported a fault (browser
/// WebGPU, ADR-0460 §1, §2).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LateFrameFault {
    /// The presentation the frame was stamped for.
    pub address: PresentationAddress,
    /// The frame's epoch.
    pub epoch: FrameEpoch,
    /// What §2's escalation made of the frame (`Retry`, `Failed`, or
    /// `DeviceLost`).
    pub status: FrameStatus,
    /// The kind of the first GPU error the frame's work raised.
    pub fault: flui_foundation::GpuFault,
}

pub(crate) use flui_foundation::GpuFrameTime;

/// Whether the executor still takes commands (ADR-0305 §9).
///
/// An inline executor stops only by shutting down; a raster thread also
/// dies, when its owner waits for it and it gets nothing done for
/// [`WEDGED_AFTER`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ExecutorHealth {
    /// It takes commands.
    Running,
    /// It was shut down or dropped; every frame still pending settled
    /// [`FrameStatus::Failed`], and every send answers
    /// [`RasterSendError::Gone`].
    ShutDown,
    /// Its raster thread got nothing done for [`WEDGED_AFTER`] while its owner
    /// waited, or ended without an executor: every send answers
    /// [`RasterSendError::Gone`], and
    /// the owner's sender settles every frame still pending in an inbox
    /// [`FrameStatus::Failed`] at its next drain, since the thread no longer
    /// can; a frame queued behind a render the wedged thread holds settles
    /// after that render, and only if it returns, so a slot settles in order.
    /// Once the call it died during returns, it makes no backend call but its
    /// stop's, which takes each slot down.
    /// Terminal for the application's rendering: the wedged thread
    /// still holds the context (ADR-0305 §9).
    Died,
}

/// How long a raster thread gets nothing done before an owner that waits for it
/// (an attach, a detach, the stop) marks the executor [`ExecutorHealth::Died`]
/// (ADR-0305 §9). A thread that draws for longer is slow: each call of the
/// backend that returns, and each pipeline a frame builds or waits for, starts the
/// time again.
///
/// Meant to be above what one call takes that still returns: a surface's acquire
/// waits one second, and Windows resets a GPU that hangs once it finds one busy for
/// two ([`TdrDelay`](https://learn.microsoft.com/en-us/windows-hardware/drivers/display/tdr-registry-keys)),
/// after which the call fails and the executor rebuilds the device.
pub const WEDGED_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

/// What went wrong on a raster thread, for its owner to report as it reports
/// a device's failure ([`RasterSender::take_executor_failure`]).
///
/// [`RasterSender::take_executor_failure`]: super::RasterSender::take_executor_failure
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ExecutorFailure {
    /// The thread got nothing done while the owner waited for it: the executor
    /// died.
    #[error("the raster thread got nothing done in {waited:?}; rendering stopped")]
    Wedged {
        /// How long the owner waited since the last thing it got done.
        waited: std::time::Duration,
    },
    /// Code the executor does not own panicked outside a slot's own command
    /// (the host's wake, the clock, a trim, a destructor, or a log subscriber
    /// on the executor's death). The executor contained it and kept serving; the
    /// payload is discarded once its text and place are read, since it cannot be
    /// resumed on the owner's thread.
    #[error("a raster turn panicked{}: {message}", raised_at(location.as_ref()))]
    TurnPanicked {
        /// The panic's text, or a placeholder for a payload that has none.
        message: String,
        /// Where the panic was raised, when its catch could tell (ADR-0537): always
        /// `None` in a build without `debug_assertions`.
        location: Option<PanicLocation>,
    },
}

#[cfg(not(target_arch = "wasm32"))]
impl ExecutorFailure {
    /// The failure `caught` is reported as: its text and where it was raised. The payload is
    /// discarded here, before the failure is told: no one resumes it on another thread.
    pub(crate) fn of_panic(caught: flui_foundation::panic::CaughtPanic) -> Self {
        let failure = Self::TurnPanicked {
            message: caught
                .text()
                .unwrap_or("a panic without a message")
                .to_owned(),
            location: caught.location().cloned(),
        };
        drop(caught);
        failure
    }
}

/// ` at file:line:column` of a panic whose catch knows where it was raised.
fn raised_at(location: Option<&PanicLocation>) -> String {
    location.map_or_else(String::new, |location| format!(" at {location}"))
}

static_assertions::assert_impl_all!(ExecutorFailure: std::error::Error, Send, Sync, std::any::Any);

pub use crate::frame::{PresentOutcome, RedrawOwed};
pub use crate::surface::slot::FontReset;
