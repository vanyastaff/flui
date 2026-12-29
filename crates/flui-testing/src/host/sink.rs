//! The frame sink of a [`HeadlessHost`](super::HeadlessHost) and the reasons it leaves a frame
//! unshown.

use std::cell::OnceCell;
use std::num::NonZeroU32;

use flui_layer::{
    LayerTree, Lineage, ScenePublication, SceneVersion, ShownViews, TextureRegistry,
    TextureUpdates, TrackTime,
};
use flui_platform::native_view::NativeViewPlacement;
use flui_runtime::sink::{FrameSink, SubmitVerdict};

use super::window_renderer::{DrawnImage, OpenRenderer, WindowRenderer};

/// The frame sink of a [`HeadlessHost`](super::HeadlessHost): a surface of fixed size that
/// presents every scene and keeps the last version, unless told to leave
/// some unshown ([`HeadlessHost::leave_unshown`](super::HeadlessHost::leave_unshown)).
/// Like a runner's raster host, a frame it presents takes the texture
/// frames and retirements of the presentation that produced it
/// ([`Self::textures`]); one it leaves unshown leaves them in the registry.
///
/// The version is flattened into a layer tree only when a test reads it, so a
/// frame costs the sink nothing that grows with the tree.
#[derive(Debug)]
pub struct HeadlessSink {
    pub(super) size: (u32, u32),
    last: Option<(SceneVersion, OnceCell<Option<LayerTree>>)>,
    submits: u64,
    /// The next frames left unshown, and how.
    pub(super) unshown: Option<(NonZeroU32, UnshownFrame)>,
    /// The epochs of the frames presented most recently, oldest first, at
    /// most [`PRESENTED_KEPT`].
    presented: std::collections::VecDeque<flui_foundation::FrameEpoch>,
    /// Each open presentation's external textures, by the lineage of its
    /// scene: a publication takes the updates of the registry its lineage
    /// names. Refreshed before and after each pump into the same buffer.
    registries: Vec<(Lineage, TextureRegistry)>,
    /// The lineage of a presented frame no tracked registry named: a
    /// lineage the pump renewed before the frame (a hot reload). Its
    /// registry's updates are taken once the host refreshes the registries
    /// after the pump ([`Self::claim_textures`]).
    unclaimed: Option<Lineage>,
    /// What the frame presented last took from its presentation's registry,
    /// kept so a frame takes them without allocating.
    textures: TextureUpdates,
    /// The raster counters the sink reports for the next frame it presents,
    /// as a sink over a raster backend does ([`FrameSink::take_raster_counters`]).
    pub(super) next_raster: Option<flui_foundation::RasterCounters>,
    /// What the frame presented last reports, until the UI runtime takes it.
    reported_raster: Option<flui_foundation::RasterCounters>,
    /// The cadence the frame presented last was stated on (ADR-0439 §3), as a raster host
    /// builds its snapshot with it.
    cadence: Option<flui_layer::TrackCadence>,
    /// The latest settle time of the tracks the sink last reported at rest, so each is reported
    /// once.
    settled: Option<flui_layer::TrackTime>,
    /// The fault of the frame submitted last, until the UI runtime takes it
    /// ([`FrameSink::take_gpu_fault`]).
    gpu_fault: Option<flui_foundation::GpuFault>,
    /// What draws the frames, at a window mounted with a renderer; `None` where nothing does. Boxed,
    /// since most windows have none and every tester holds a sink by value.
    renderer: Option<Box<WindowRenderer>>,
    /// Where the native views stand in the frames presented since the host placed them
    /// ([`HeadlessHost::place_native_views`](super::HeadlessHost::place_native_views)).
    pub(super) native_views: super::native_views::FramesNativeViews,
}

/// Why a [`HeadlessSink`] leaves a frame unshown, as a real surface does:
/// each is the verdict a runner's sink answers then, and the UI runtime
/// recovers from it as it does on screen (ADR-0334, ADR-0335).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum UnshownFrame {
    /// The surface is not ready to show the window yet
    /// ([`SubmitVerdict::Retry`]): the frame is retried at the next paced
    /// wake, and pointer input waits for the first frame shown (ADR-0048).
    NotReady,
    /// The surface is covered or released and shows nothing
    /// ([`SubmitVerdict::NotShown`]): the frame is retried.
    Withdrawn,
    /// The surface was lost or went stale ([`SubmitVerdict::SurfaceStale`]):
    /// the frame is retried against the surface configured again.
    SurfaceLost,
    /// The GPU device was lost ([`SubmitVerdict::DeviceLost`]): the frame is
    /// retried after the dropped-frame backoff. The UI runtime reports it as
    /// a dropped frame, which [`HeadlessHost::pump`](super::HeadlessHost::pump) raises (see its
    /// [module docs](super#failures)).
    DeviceLost,
    /// The frame failed in a way its retry cannot fix
    /// ([`SubmitVerdict::Failed`]): it is painted again after the
    /// dropped-frame backoff.
    Failed,
    /// The window cannot show a frame until it changes
    /// ([`SubmitVerdict::Refused`]): nothing is retried until its next
    /// change asks for a frame.
    Refused,
    /// The GPU refused the frame's work with this fault, the first frame of
    /// a run a raster backend retries at once ([`SubmitVerdict::Retry`],
    /// with [`FrameSink::take_gpu_fault`] answering the fault, ADR-0460 §2).
    /// The UI runtime reports it as a dropped
    /// [`FrameFailureKind::GpuFault`](flui_runtime::frame_failure::FrameFailureKind::GpuFault),
    /// which [`HeadlessHost::pump`](super::HeadlessHost::pump) raises.
    GpuFault(flui_foundation::GpuFault),
}

impl UnshownFrame {
    const fn verdict(self) -> SubmitVerdict {
        match self {
            Self::NotReady | Self::GpuFault(_) => SubmitVerdict::Retry,
            Self::Withdrawn => SubmitVerdict::NotShown,
            Self::SurfaceLost => SubmitVerdict::SurfaceStale,
            Self::DeviceLost => SubmitVerdict::DeviceLost,
            Self::Failed => SubmitVerdict::Failed,
            Self::Refused => SubmitVerdict::Refused,
        }
    }

    const fn fault(self) -> Option<flui_foundation::GpuFault> {
        match self {
            Self::GpuFault(fault) => Some(fault),
            Self::NotReady
            | Self::Withdrawn
            | Self::SurfaceLost
            | Self::DeviceLost
            | Self::Failed
            | Self::Refused => None,
        }
    }
}

/// How many presented frames a [`HeadlessSink`] remembers for a presentation
/// report to name.
const PRESENTED_KEPT: usize = 16;

impl HeadlessSink {
    /// A `width` × `height` surface that has presented nothing yet.
    #[must_use]
    pub(crate) fn new(width: u32, height: u32) -> Self {
        Self {
            size: (width, height),
            last: None,
            submits: 0,
            unshown: None,
            // Its room is taken here, so a frame that presents allocates nothing.
            presented: std::collections::VecDeque::with_capacity(PRESENTED_KEPT),
            registries: Vec::new(),
            unclaimed: None,
            textures: TextureUpdates::default(),
            next_raster: None,
            reported_raster: None,
            cadence: None,
            settled: None,
            gpu_fault: None,
            renderer: None,
            native_views: Vec::new(),
        }
    }

    /// Draws every later frame through a renderer of `open`.
    pub(super) fn draw_with(&mut self, open: OpenRenderer) {
        self.renderer = Some(Box::new(WindowRenderer::new(open)));
    }

    /// The image the window's renderer keeps, or why there is none; `None` at a window mounted with
    /// no renderer.
    pub(crate) fn kept_image(&self) -> Option<Result<DrawnImage, String>> {
        Some(self.renderer.as_ref()?.image())
    }

    /// The scene presented last drawn whole by a renderer that kept nothing; `None` as
    /// [`Self::kept_image`].
    pub(crate) fn image_from_nothing(&self) -> Option<Result<DrawnImage, String>> {
        let renderer = self.renderer.as_ref()?;
        Some(match self.version() {
            Some(version) => renderer.image_from_nothing(version),
            None => renderer.image(),
        })
    }

    /// What a renderer that kept nothing records to draw the scene presented last whole, or why
    /// it draws none; `None` at a window that has no renderer or has presented no scene.
    pub(crate) fn record_from_nothing(&self) -> Option<Result<String, String>> {
        Some((self.renderer.as_ref()?).record_from_nothing(self.version()?))
    }

    /// Notes where `publication`'s native views stand at its own frame's time, as the scene has
    /// them: no pixels are drawn here that they would be fitted to.
    fn note_native_views(&mut self, publication: &ScenePublication) {
        let mut views = ShownViews::default();
        if publication.scene.holds_native_views() {
            let at = publication
                .cadence
                .map_or(TrackTime::REST, |cadence| cadence.anchor());
            publication.scene.native_views(at, &mut views);
        }
        let placed = views.views().iter().map(|drawn| {
            NativeViewPlacement::new(
                drawn.view,
                drawn.dst.size(),
                drawn.from_view(),
                drawn.visible,
            )
        });
        let lineage = publication.scene.id().lineage();
        self.native_views.push((lineage, placed.collect()));
    }

    /// Replaces the registries a publication takes its texture updates from
    /// with `registries`, each open presentation's under its scene's current
    /// lineage, reusing the buffer.
    pub(super) fn track_textures(
        &mut self,
        registries: impl IntoIterator<Item = (Lineage, TextureRegistry)>,
    ) {
        self.registries.clear();
        self.registries.extend(registries);
    }

    /// Takes the updates of the presented frame whose lineage no registry
    /// named when it was submitted, from the registry that names it now.
    pub(super) fn claim_textures(&mut self) {
        let Some(lineage) = self.unclaimed.take() else {
            return;
        };
        if let Some((_, registry)) = self.registries.iter().find(|(of, _)| *of == lineage) {
            registry.take_updates_into(&mut self.textures);
            if let Some(renderer) = &mut self.renderer
                && !self.textures.is_empty()
            {
                renderer.present_textures(&self.textures);
            }
        }
    }

    /// The epoch of the frame presented last, which a presentation report
    /// may name ([`HeadlessHost::report_presented`](super::HeadlessHost::report_presented)).
    #[must_use]
    pub fn last_presented(&self) -> Option<flui_foundation::FrameEpoch> {
        self.presented.back().copied()
    }

    /// Whether the frame of `epoch` is one of the frames presented recently.
    pub(super) fn presented(&self, epoch: flui_foundation::FrameEpoch) -> bool {
        self.presented.contains(&epoch)
    }

    /// The layer tree the pipeline's frame node paints in the last version
    /// submitted, rooted at its device-pixel-ratio layer and retained across
    /// frames that painted nothing.
    #[must_use]
    pub fn layer_tree(&self) -> Option<&LayerTree> {
        let (version, tree) = self.last.as_ref()?;
        tree.get_or_init(|| {
            let root = version.node(version.root())?;
            let frame = root.content().slots().next()?;
            version.flatten_node(frame)
        })
        .as_ref()
    }

    /// The size in device pixels of the surface the frames are presented into: the primary
    /// window's, as of its last resize or change of scale.
    #[cfg(feature = "golden")]
    pub(crate) fn device_size(&self) -> (u32, u32) {
        self.size
    }

    /// The last version submitted.
    #[must_use]
    pub fn version(&self) -> Option<&SceneVersion> {
        self.last.as_ref().map(|(version, _)| version)
    }

    /// How many scenes have been presented: a frame left unshown is not
    /// counted.
    #[must_use]
    pub fn submits(&self) -> u64 {
        self.submits
    }

    /// The cadence the frame presented last was stated on (ADR-0439 §3): its frame's time on
    /// the host's clock, then every refresh interval of its window's display. `None` before a
    /// frame is presented.
    #[must_use]
    pub fn cadence(&self) -> Option<flui_layer::TrackCadence> {
        self.cadence
    }

    /// The tick at which the frame presented last shows its tracks settled, all but those
    /// without end, the first time the clock reading `now` reaches it, as a raster executor reports
    /// each settle time once (ADR-0439 §6): the tick of the frame's cadence drawn at `now`. `None`
    /// for a version with no such track or no cadence, one still moving at `now`, and one
    /// whose rest was reported already.
    pub(super) fn take_tracks_settled(
        &mut self,
        now: flui_layer::TrackTime,
    ) -> Option<flui_layer::TrackTime> {
        let (version, _) = self.last.as_ref()?;
        let tick = self.cadence?.tick_drawn_at(now);
        let last = version.tracks_rest_at().filter(|rests| *rests <= tick)?;
        (self.settled.replace(last) != Some(last)).then_some(tick)
    }

    /// The texture frames and retirements the frame presented last took
    /// from the registry, as a raster host applies them before it draws:
    /// the newest frame of each texture fed since the frame before.
    #[must_use]
    pub fn textures(&self) -> &TextureUpdates {
        &self.textures
    }
}

impl FrameSink for HeadlessSink {
    fn surface_size(&mut self) -> (u32, u32) {
        self.size
    }

    fn submit(
        &mut self,
        epoch: flui_foundation::FrameEpoch,
        publication: ScenePublication,
    ) -> SubmitVerdict {
        self.gpu_fault = None;
        if let Some((frames, how)) = self.unshown {
            self.unshown = NonZeroU32::new(frames.get() - 1).map(|left| (left, how));
            self.gpu_fault = how.fault();
            return how.verdict();
        }
        // Taken with the frame it rides, from the registry of the
        // presentation that produced it, as the raster host takes them; a
        // lineage renewed during this pump is claimed after it.
        self.textures.frames.clear();
        self.textures.surfaces.clear();
        self.textures.retired.clear();
        let lineage = publication.scene.id().lineage();
        self.unclaimed = None;
        let mut unclaimed = None;
        if let Some((_, registry)) = self.registries.iter().find(|(of, _)| *of == lineage) {
            registry.take_updates_into(&mut self.textures);
        } else {
            unclaimed = Some(lineage);
        }
        self.reported_raster = self.next_raster.take();
        if let Some(renderer) = &mut self.renderer {
            let drawn = renderer.present(&publication, self.size, &self.textures);
            self.reported_raster = self.reported_raster.or(drawn);
        }
        // Once the frame is drawn: a renderer that unwinds leaves none to give the textures to.
        self.unclaimed = unclaimed;
        self.cadence = publication.cadence;
        self.note_native_views(&publication);
        self.last = Some((publication.scene, OnceCell::new()));
        self.submits = self.submits.saturating_add(1);
        if self.presented.len() == PRESENTED_KEPT {
            self.presented.pop_front();
        }
        self.presented.push_back(epoch);
        SubmitVerdict::Presented
    }

    fn take_raster_counters(&mut self) -> Option<flui_foundation::RasterCounters> {
        self.reported_raster.take()
    }

    fn take_gpu_fault(&mut self) -> Option<flui_foundation::GpuFault> {
        self.gpu_fault.take()
    }
}
