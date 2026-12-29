//! The painter: an interface's frames, drawn on the application's `wgpu` device into a texture
//! the engine keeps (ADR-0554 §5).

mod composite;
mod link;

use std::rc::Rc;

use flui_engine::device::HostDevice;
use flui_engine::executor::{
    FrameStatus, RasterCommand, RasterExecutor, RasterSender, SendOutcome, SlotChange, SlotConfig,
    SlotFailure, SlotId, SlotTarget, Ticks,
};
use flui_engine::{GpuContext, wgpu};
use flui_foundation::geometry::DeviceSize;
use flui_foundation::panic::FirstPanic;
use flui_foundation::{
    FrameEpoch, FrameStamp, GpuFault, MonotonicClock, SurfaceGeneration, SystemClock,
};
use flui_layer::{
    DamageMode, DamageRegion, RasterBase, RedrawScratch, SceneSnapshot, SceneVersionId, SurfaceKey,
};
use flui_runtime::sink::SubmitVerdict;

use crate::EmbeddedFrame;
use composite::Compositor;
pub use link::PaintLink;
pub(crate) use link::{PainterLink, PictureOwed};

/// Why a frame was not drawn, or a painter not made.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PaintError {
    /// The device is lost. The application makes another and gives it to
    /// [`EmbeddedPainter::replace_device`].
    #[error("the device is lost")]
    DeviceLost,
    /// The interface made a link after this painter's, or the frame is another interface's.
    #[error("the interface is drawn by a newer painter, or the frame is another interface's")]
    Unlinked,
    /// The device refused the frame's work. The next frame is drawn whole.
    #[error("the device refused the frame's work: {0:?}")]
    Fault(GpuFault),
    /// The frame was not drawn, and the engine's log says why. The next one is drawn whole.
    #[error("the frame was not drawn")]
    Failed,
    /// The device, the format or the frame's size is one the engine does not draw with.
    #[error(transparent)]
    Engine(flui_engine::Error),
}

impl From<flui_engine::Error> for PaintError {
    fn from(error: flui_engine::Error) -> Self {
        match error {
            flui_engine::Error::DeviceLost => Self::DeviceLost,
            error => Self::Engine(error),
        }
    }
}

/// What a frame did to the texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the texture shows something new or it does not, and the application composites again on the first"
)]
pub enum Drawn {
    /// The texture shows something new.
    New,
    /// The texture is as it was: nothing in the frame changed it, or a newer frame was drawn
    /// before this one.
    Same,
}

/// Draws the frames of one interface on a device of the application's.
///
/// It draws into a texture it keeps, and only what changed, so an interface at rest costs the
/// application one blended quad a frame. The application samples
/// [`texture`](Self::texture) wherever it likes, or lays it over a target with
/// [`composite`](Self::composite).
///
/// It stays on the thread that made it. The [`PaintLink`] it is made with and the frames it draws
/// are `Send`, so that thread need not be the interface's.
///
/// ```no_run
/// # fn draw(
/// #     host: flui_embed::HostDevice, mut ui: flui_embed::EmbeddedUi, now: web_time::Instant,
/// #     encoder: &mut flui_embed::wgpu::CommandEncoder, target: &flui_embed::wgpu::TextureView,
/// # ) -> Result<(), flui_embed::PaintError> {
/// use flui_embed::{EmbeddedPainter, PaintError};
/// use flui_embed::wgpu;
///
/// // Of the application's target; the interface's own texture is never an sRGB one.
/// let format = wgpu::TextureFormat::Bgra8UnormSrgb;
/// let mut painter = EmbeddedPainter::try_new(ui.link(), host, wgpu::TextureFormat::Rgba8Unorm)?;
///
/// // Once in each iteration of the application's loop:
/// if let Some(frame) = ui.turn(now).frame {
///     match painter.draw(frame) {
///         Ok(_drawn) => {}
///         Err(PaintError::DeviceLost) => { /* make another, and `replace_device` */ }
///         // The interface offers the picture again.
///         Err(error) => eprintln!("the interface was not drawn: {error}"),
///     }
/// }
/// // After the application drew its own scene into `target`:
/// painter.composite(encoder, target, format);
/// # Ok(())
/// # }
/// ```
///
/// # Order on the queue
///
/// [`draw`](Self::draw) submits its work itself. What the application submits after it samples the
/// new picture, and what it submitted before does not.
pub struct EmbeddedPainter {
    link: PaintLink,
    format: wgpu::TextureFormat,
    clock: Rc<dyn MonotonicClock>,
    stage: Stage,
    /// The newest frame drawn: an older one would take the picture back.
    drawn: Option<FrameEpoch>,
    /// Room for the footprint of the textures that changed.
    scratch: RedrawScratch,
    outcomes: Vec<flui_engine::executor::FrameOutcome>,
    #[cfg(feature = "testing")]
    counters: Option<flui_foundation::RasterCounters>,
    /// Has the next frame leave something out (`testing::owe_picture`).
    #[cfg(feature = "testing")]
    owes_for_a_test: bool,
}

/// The engine on one device, and what it holds there.
struct Stage {
    /// Turned by each draw, on the thread of the painter: the same executor a window has, so a
    /// fault, a loss and a panic mean here what they mean there.
    executor: RasterExecutor<GpuContext>,
    sender: RasterSender,
    slot: SlotId,
    size: DeviceSize,
    generation: SurfaceGeneration,
    /// The size the device refused last.
    refused: Option<DeviceSize>,
    /// The version whose picture stands in the texture.
    base: RasterBase,
    /// Whether the engine has the images of the interface's external textures.
    has_textures: bool,
    compositor: Compositor,
}

impl std::fmt::Debug for EmbeddedPainter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EmbeddedPainter")
            .field("link", &self.link)
            .field("format", &self.format)
            .field("size", &self.stage.size)
            .finish_non_exhaustive()
    }
}

impl EmbeddedPainter {
    /// Draws the interface that made `link` on `device`, into a texture of `format`: `Rgba8Unorm`,
    /// `Bgra8Unorm`, or `Rgba16Float` for colours an 8-bit texture has not. The colours in it are
    /// encoded already, so an sRGB format, which would encode them again, is refused; a target of
    /// the application's may well be one ([`composite`](Self::composite)).
    ///
    /// The interface answers with a whole frame at its next turn, at rest too.
    ///
    /// # Errors
    ///
    /// The link is spent and the painter before it draws no more: the application links again.
    ///
    /// [`PaintError::Unlinked`] when the interface made another link since;
    /// [`PaintError::DeviceLost`]; [`PaintError::Engine`] for a device that lacks a limit the
    /// engine needs, each of which it names, for one whose error handler was replaced, and for
    /// a format the engine does not draw in.
    pub fn try_new(
        link: PaintLink,
        device: HostDevice,
        format: wgpu::TextureFormat,
    ) -> Result<Self, PaintError> {
        // The interface's time is not the engine's: this clock ages what the engine keeps.
        Self::on_clock(link, device, format, Rc::new(SystemClock))
    }

    pub(crate) fn on_clock(
        link: PaintLink,
        device: HostDevice,
        format: wgpu::TextureFormat,
        clock: Rc<dyn MonotonicClock>,
    ) -> Result<Self, PaintError> {
        if !link.is_newest() {
            return Err(PaintError::Unlinked);
        }
        let stage = Stage::try_new(&link, device, format, Rc::clone(&clock))?;
        Ok(Self {
            link,
            format,
            clock,
            stage,
            drawn: None,
            scratch: RedrawScratch::default(),
            outcomes: Vec::new(),
            #[cfg(feature = "testing")]
            counters: None,
            #[cfg(feature = "testing")]
            owes_for_a_test: false,
        })
    }

    /// Draws `frame`'s changes into the texture and submits them on the device's queue.
    ///
    /// A frame older than one already drawn is let go undrawn. After an error the frame is not
    /// drawn either, and the interface offers the picture again: at its next turn after a first
    /// failure, and after more of them once a wait is over that grows with each
    /// ([`Turn::next`](crate::Turn::next) says when). A frame of a size the device refuses is
    /// offered again only with what changes in the interface.
    /// The texture stays, and where the device refused the work it may show a part of it until the
    /// next frame, which draws it whole.
    ///
    /// # Errors
    ///
    /// Each [`PaintError`] says what the application can do about it.
    ///
    /// # Panics
    ///
    /// With the panic of a destructor of the application's that the frame ran. One of a painter
    /// or an effect in the scene is contained: the frame is drawn without that part, and the
    /// interface reports it as it does any panic of a callback.
    pub fn draw(&mut self, mut frame: EmbeddedFrame) -> Result<Drawn, PaintError> {
        if !frame.is_of(self.link.frames()) || !self.link.is_newest() {
            return Err(PaintError::Unlinked);
        }
        if self.drawn.is_some_and(|drawn| frame.epoch() < drawn) {
            return Ok(Drawn::Same);
        }
        if let Err(error) = self.stage.executor.backend().host_device_stands() {
            let error = PaintError::from(error);
            let verdict = match error {
                PaintError::DeviceLost => SubmitVerdict::DeviceLost,
                _ => SubmitVerdict::Failed,
            };
            self.stage.base.forget();
            self.link.settle(frame, verdict, |settlement| settlement);
            return Err(error);
        }
        if self.stage.refused == Some(frame.size()) {
            // Asked again, the device would refuse again, and the interface offer the picture at
            // once: a frame of a slot with no surface is not a failed one.
            self.stage.base.forget();
            let size = frame.size();
            self.link
                .settle(frame, SubmitVerdict::Refused, |settlement| settlement);
            return Err(PaintError::Engine(flui_engine::Error::InvalidTargetSize {
                width: size.width.unsigned_abs(),
                height: size.height.unsigned_abs(),
            }));
        }
        self.stage.resize(frame.size());
        let picture = self.send(&mut frame);
        let mut first = FirstPanic::new();
        first.contain(|| self.stage.executor.step_with(Ticks::None));
        self.stage.let_replaced_go();
        let answer = self.settle(frame, picture, &mut first);
        first.resume();
        answer
    }

    /// Hands `frame` to the engine, with the damage it does to the picture that stands. Answers
    /// the version it draws and the surface it draws it on.
    fn send(&mut self, frame: &mut EmbeddedFrame) -> (SceneVersionId, SurfaceKey) {
        let publication = frame.take_publication();
        let stage = &mut self.stage;
        let surface = SurfaceKey::new(
            (
                stage.size.width.unsigned_abs(),
                stage.size.height.unsigned_abs(),
            ),
            stage.generation,
        );
        let textures = self.link.textures(!stage.has_textures);
        let mut damage = stage.base.damage_for(&publication, surface);
        // A new image changes the pixels of what draws it and of nothing else (ADR-0304 §9).
        if !matches!(damage, DamageRegion::Full(_)) && !textures.is_empty() {
            let users = publication.scene.texture_damage(
                textures.changed(),
                surface.size,
                &mut self.scratch,
            );
            damage = stage.base.thresholded(damage.union(users), surface.size);
        }
        let version = publication.scene.id();
        let stamp = FrameStamp::new(
            self.link.frames().address(),
            frame.epoch(),
            stage.generation,
        );
        let mut snapshot =
            SceneSnapshot::from_version(stamp, publication.base, damage, publication.scene)
                .textures(textures);
        if let Some(cadence) = publication.cadence {
            snapshot = snapshot.cadence(cadence);
        }
        match stage.sender.send(RasterCommand::Frame {
            slot: stage.slot,
            snapshot,
        }) {
            Ok(_) => stage.has_textures = true,
            // The images went back with the frame, and the next one is given all of them.
            Err(error) => {
                stage.has_textures = false;
                tracing::error!(%error, "an embedded frame was refused");
            }
        }
        (version, surface)
    }

    /// Settles `frame` with what the engine made of it, and says what that is. The wakes and
    /// the reports are the application's code: they run after the frame is settled, and `first`
    /// keeps the panic of each.
    fn settle(
        &mut self,
        frame: EmbeddedFrame,
        (version, surface): (SceneVersionId, SurfaceKey),
        first: &mut FirstPanic,
    ) -> Result<Drawn, PaintError> {
        let stage = &mut self.stage;
        self.outcomes.clear();
        stage.sender.drain_outcomes(stage.slot, &mut self.outcomes);
        let outcome = (self.outcomes.iter()).find(|outcome| outcome.epoch == frame.epoch());
        let status = outcome.map_or(FrameStatus::Failed, |outcome| outcome.status);
        let (counters, fault) =
            outcome.map_or((None, None), |outcome| (outcome.counters, outcome.fault));
        let (mut refused, mut panicked) = (None, None);
        match stage.sender.take_failure(stage.slot) {
            Some(SlotFailure::Refused(error)) => refused = Some(error),
            Some(SlotFailure::Panicked(caught)) => panicked = Some(caught),
            Some(failure) => tracing::error!(?failure, "an embedded frame failed"),
            None => {}
        }
        let left_out = stage.sender.take_left_out_panic(stage.slot);
        // Asked for whatever the frame became, so that the word is of this frame alone.
        let owes = stage.sender.take_redraw_owed(stage.slot);
        #[cfg(feature = "testing")]
        let owes = owes | std::mem::take(&mut self.owes_for_a_test);
        #[cfg(feature = "testing")]
        {
            self.counters = counters;
        }
        let (verdict, answer) = match status {
            FrameStatus::Presented => (SubmitVerdict::Presented, Ok(Drawn::New)),
            FrameStatus::NoPresent => (SubmitVerdict::NoPresent, Ok(Drawn::Same)),
            FrameStatus::DeviceLost => (SubmitVerdict::DeviceLost, Err(PaintError::DeviceLost)),
            FrameStatus::Retry => (SubmitVerdict::Retry, Err(PaintError::Failed)),
            FrameStatus::NotShown => (SubmitVerdict::NotShown, Err(PaintError::Failed)),
            FrameStatus::SurfaceStale => (SubmitVerdict::SurfaceStale, Err(PaintError::Failed)),
            FrameStatus::Failed => (SubmitVerdict::Failed, Err(PaintError::Failed)),
        };
        let (verdict, answer) = match (answer, fault, refused) {
            (Err(PaintError::Failed), Some(fault), _) => (verdict, Err(PaintError::Fault(fault))),
            // No retry draws at a size the device refuses: the next size asks for a frame.
            (
                Err(PaintError::Failed),
                None,
                Some(error @ flui_engine::Error::InvalidTargetSize { .. }),
            ) => {
                stage.refused = Some(frame.size());
                (SubmitVerdict::Refused, Err(PaintError::Engine(error)))
            }
            (Err(PaintError::Failed), None, Some(error)) => {
                (verdict, Err(PaintError::Engine(error)))
            }
            (answer, ..) => (verdict, answer),
        };
        if answer.is_ok() {
            stage.base.shown(version, surface);
            self.drawn = Some(frame.epoch());
        } else {
            stage.base.forget();
        }
        first.contain(|| {
            self.link.settle(frame, verdict, |settlement| {
                settlement.counters(counters).fault(fault)
            });
        });
        for caught in [panicked, left_out].into_iter().flatten() {
            first.contain(|| self.link.report(caught));
        }
        if owes && answer.is_ok() {
            first.contain(|| self.link.owe(PictureOwed::Again));
        }
        answer
    }

    /// What the engine did for the frame drawn last.
    #[cfg(feature = "testing")]
    pub(crate) fn counters(&self) -> Option<flui_foundation::RasterCounters> {
        self.counters
    }

    /// Has the next frame drawn leave something out, as glyphs that found no room.
    #[cfg(feature = "testing")]
    pub(crate) fn leave_something_out(&mut self) {
        self.owes_for_a_test = true;
    }

    /// The texture whose binding is kept from the last pass of `composite`.
    #[cfg(feature = "testing")]
    pub(crate) fn bound_texture(&self) -> Option<&wgpu::TextureView> {
        self.stage.compositor.bound()
    }

    /// When the engine gives back what it keeps for the next frame.
    #[cfg(feature = "testing")]
    pub(crate) fn idle_release_at(&self) -> Option<web_time::Instant> {
        self.stage.executor.idle_release_at()
    }

    /// The interface's picture, in the format the painter was made with and the size of the frame
    /// drawn last, clear where the interface draws nothing. `None` until a frame was drawn.
    ///
    /// Its colours are encoded as sRGB encodes them and then premultiplied by their alpha, as a
    /// browser's are. A shader that works in light divides by the alpha, decodes and multiplies
    /// again; [`composite`](Self::composite) does it where its target needs it.
    ///
    /// It is another texture after a frame of a new size, after a fault a browser told late and after
    /// [`replace_device`](Self::replace_device), so an application asks for it after each frame.
    #[must_use]
    pub fn texture(&self) -> Option<&wgpu::TextureView> {
        self.stage
            .executor
            .backend()
            .standing_image(self.stage.slot)
    }

    /// Records a pass into `encoder` that blends the picture over the whole of `target`, a view in
    /// `format` of the application's. Nothing is recorded until a frame was drawn.
    ///
    /// `target` is not cleared: what the application drew there stays under the interface. Over a
    /// target of the interface's size each pixel lands on its own; over another it is scaled.
    ///
    /// The interface has the colours its widgets name on every target. On one that stores light (an
    /// sRGB format, or one of floats) what is translucent blends as light does, with what the
    /// application drew; on another, as encoded colours do, which is how a window of FLUI's blends.
    ///
    /// An error of the pass surfaces where the application finishes or submits `encoder`.
    pub fn composite(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        format: wgpu::TextureFormat,
    ) {
        self.release_idle();
        let Stage {
            executor,
            slot,
            compositor,
            ..
        } = &mut self.stage;
        if let Some(texture) = executor.backend().standing_image(*slot) {
            compositor.composite(encoder, texture, target, format);
        }
    }

    /// Gives back the memory the engine keeps for the next frame, once the interface was at rest
    /// for ten seconds; before that, and after, it does nothing and costs a look at the clock.
    ///
    /// [`composite`](Self::composite) does it. An application that samples the
    /// [texture](Self::texture) itself calls it where it would composite.
    pub fn release_idle(&mut self) {
        let executor = &mut self.stage.executor;
        if (executor.idle_release_at()).is_some_and(|at| at <= self.clock.now()) {
            let _ = executor.step_with(Ticks::None);
        }
    }

    /// Draws on `device` from now on, after the one before it was lost or given up. The interface
    /// answers with a whole frame at its next turn, at rest and with its time stopped too.
    ///
    /// # Errors
    ///
    /// Those of [`try_new`](Self::try_new); the painter keeps the device it has.
    pub fn replace_device(&mut self, device: HostDevice) -> Result<(), PaintError> {
        if !self.link.is_newest() {
            return Err(PaintError::Unlinked);
        }
        let stage = Stage::try_new(&self.link, device, self.format, Rc::clone(&self.clock))?;
        let before = std::mem::replace(&mut self.stage, stage);
        self.link.owe(PictureOwed::Anew);
        // The application's code may go with it, and panic: the next picture is asked for already.
        drop(before);
        Ok(())
    }
}

impl Stage {
    fn try_new(
        link: &PaintLink,
        device: HostDevice,
        format: wgpu::TextureFormat,
        clock: Rc<dyn MonotonicClock>,
    ) -> Result<Self, PaintError> {
        let on = device.device().clone();
        let context = GpuContext::try_on_host_device(device)?;
        let (mut executor, sender) = RasterExecutor::new(
            context,
            clock,
            // Each draw reads what its turn settled.
            || {},
            link.fault_told_late(),
        );
        let slot = sender.mint_slot()?;
        // The first frame says the size.
        let size = DeviceSize::new(1, 1);
        let attached = sender.send(RasterCommand::Attach {
            slot,
            address: link.frames().address(),
            target: SlotTarget::Standing { size, format },
            config: SlotConfig::new(),
        });
        let Ok(SendOutcome::Configured(generation)) = attached else {
            unreachable!("BUG: a new executor takes a slot of one pixel")
        };
        let _ = executor.step_with(Ticks::None);
        match sender.take_failure(slot) {
            Some(SlotFailure::Refused(error)) => return Err(error.into()),
            Some(SlotFailure::Panicked(caught)) => {
                link.report(caught);
                return Err(PaintError::Failed);
            }
            Some(failure) => {
                tracing::error!(?failure, "an embedded interface got no slot");
                return Err(PaintError::Failed);
            }
            None => {}
        }
        Ok(Self {
            executor,
            sender,
            slot,
            size,
            generation,
            refused: None,
            base: RasterBase::new(DamageMode::default()),
            has_textures: false,
            compositor: Compositor::new(on),
        })
    }

    /// Lets go of what the compositor keeps of a texture the last frame replaced.
    fn let_replaced_go(&mut self) {
        let standing = self.executor.backend().standing_image(self.slot);
        self.compositor.keep_only(standing);
    }

    /// Has the next frame drawn at `size`; the texture is the old one until then.
    fn resize(&mut self, size: DeviceSize) {
        if self.size == size {
            return;
        }
        if let Ok(SendOutcome::Configured(generation)) =
            self.sender.send(RasterCommand::Configure {
                slot: self.slot,
                change: SlotChange::Size(size),
            })
        {
            self.size = size;
            self.generation = generation;
        }
    }
}
