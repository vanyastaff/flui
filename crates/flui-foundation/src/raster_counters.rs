//! [`GpuWork`] and [`RasterCounters`]: what one frame's walk, recording,
//! encoding and executor turn cost on the raster side.
//!
//! Like [`GpuFrameTime`](crate::GpuFrameTime), these values cross from the
//! engine back to the UI runtime, scheduler, testing harness and devtools, none
//! of which carry a GPU dependency. Every field is a plain integer, so
//! copying, storing and summing counters allocates nothing.

/// What one frame's encoding asked of the GPU.
///
/// Fixed fields keep per-frame counting allocation-free; each count saturates
/// when summed across passes or frames.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct GpuWork {
    /// Render passes begun: a clear, a content pass, an effect's pass, or a
    /// blit drawn as a pass.
    pub render_passes: u64,
    /// `set_pipeline` calls, repeated binds of the same pipeline included.
    pub pipeline_binds: u64,
    /// `set_bind_group` calls.
    pub bind_group_binds: u64,
    /// `draw` and `draw_indexed` calls.
    pub draws: u64,
    /// Texture-to-texture copies: a retained frame's blit to the surface, a
    /// backdrop snapshot, a destination read, or the copy of a target's image
    /// that seeds a four-sample pass which loads it.
    pub texture_copies: u64,
    /// Passes that draw clip coverage masks, each the masks of one texture; each is also counted in
    /// [`Self::render_passes`].
    pub clip_masks: u64,
    /// 2D render passes drawn at four samples, each holding tessellated geometry
    /// and resolving into its target's image when it ends; each is also
    /// counted in [`Self::render_passes`].
    pub multisample_passes: u64,
    /// Render passes whose tessellated geometry was drawn at one sample
    /// because the target's format, its seed source or the multisample
    /// attachment cache could not serve four, and 3D scenes drawn at one because
    /// that cache could not serve the four they ask for.
    pub sample_downgrades: u64,
    /// Textures created for the frame.
    pub texture_creations: u64,
    /// Bind groups created for the frame.
    pub bind_group_creations: u64,
    /// Bytes the frame wrote to GPU buffers: pooled vertex, index and instance
    /// buffers, uniform rings, and newly promoted resident path meshes
    /// (ADR-0466 §3).
    pub uploaded_bytes: u64,
    /// Bytes encoded in texture-to-texture copies, apart from the presentation
    /// blit into the swapchain surface (ADR-0464 §3).
    pub copied_bytes: u64,
    /// Bytes resolved by multisample passes (`resolve_target`), apart from the
    /// presentation blit (ADR-0464 §3).
    pub resolved_bytes: u64,
}

impl GpuWork {
    /// Sets [`Self::render_passes`].
    #[must_use]
    pub const fn render_passes(mut self, count: u64) -> Self {
        self.render_passes = count;
        self
    }

    /// Sets [`Self::pipeline_binds`].
    #[must_use]
    pub const fn pipeline_binds(mut self, count: u64) -> Self {
        self.pipeline_binds = count;
        self
    }

    /// Sets [`Self::bind_group_binds`].
    #[must_use]
    pub const fn bind_group_binds(mut self, count: u64) -> Self {
        self.bind_group_binds = count;
        self
    }

    /// Sets [`Self::draws`].
    #[must_use]
    pub const fn draws(mut self, count: u64) -> Self {
        self.draws = count;
        self
    }

    /// Sets [`Self::texture_copies`].
    #[must_use]
    pub const fn texture_copies(mut self, count: u64) -> Self {
        self.texture_copies = count;
        self
    }

    /// Sets [`Self::clip_masks`].
    #[must_use]
    pub const fn clip_masks(mut self, count: u64) -> Self {
        self.clip_masks = count;
        self
    }

    /// Sets [`Self::multisample_passes`].
    #[must_use]
    pub const fn multisample_passes(mut self, count: u64) -> Self {
        self.multisample_passes = count;
        self
    }

    /// Sets [`Self::sample_downgrades`].
    #[must_use]
    pub const fn sample_downgrades(mut self, count: u64) -> Self {
        self.sample_downgrades = count;
        self
    }

    /// Sets [`Self::texture_creations`].
    #[must_use]
    pub const fn texture_creations(mut self, count: u64) -> Self {
        self.texture_creations = count;
        self
    }

    /// Sets [`Self::bind_group_creations`].
    #[must_use]
    pub const fn bind_group_creations(mut self, count: u64) -> Self {
        self.bind_group_creations = count;
        self
    }
    /// Sets [`Self::uploaded_bytes`].
    #[must_use]
    pub const fn uploaded_bytes(mut self, bytes: u64) -> Self {
        self.uploaded_bytes = bytes;
        self
    }

    /// Sets [`Self::copied_bytes`].
    #[must_use]
    pub const fn copied_bytes(mut self, bytes: u64) -> Self {
        self.copied_bytes = bytes;
        self
    }

    /// Sets [`Self::resolved_bytes`].
    #[must_use]
    pub const fn resolved_bytes(mut self, bytes: u64) -> Self {
        self.resolved_bytes = bytes;
        self
    }
}

impl core::ops::AddAssign for GpuWork {
    fn add_assign(&mut self, rhs: Self) {
        self.render_passes = self.render_passes.saturating_add(rhs.render_passes);
        self.pipeline_binds = self.pipeline_binds.saturating_add(rhs.pipeline_binds);
        self.bind_group_binds = self.bind_group_binds.saturating_add(rhs.bind_group_binds);
        self.draws = self.draws.saturating_add(rhs.draws);
        self.texture_copies = self.texture_copies.saturating_add(rhs.texture_copies);
        self.clip_masks = self.clip_masks.saturating_add(rhs.clip_masks);
        self.multisample_passes = self
            .multisample_passes
            .saturating_add(rhs.multisample_passes);
        self.sample_downgrades = self.sample_downgrades.saturating_add(rhs.sample_downgrades);
        self.texture_creations = self.texture_creations.saturating_add(rhs.texture_creations);
        self.bind_group_creations = self
            .bind_group_creations
            .saturating_add(rhs.bind_group_creations);
        self.uploaded_bytes = self.uploaded_bytes.saturating_add(rhs.uploaded_bytes);
        self.copied_bytes = self.copied_bytes.saturating_add(rhs.copied_bytes);
        self.resolved_bytes = self.resolved_bytes.saturating_add(rhs.resolved_bytes);
    }
}

/// Why a display list, or an effect layer with the subtree under it, was left
/// out of its frame (ADR-0463 §2): a fault of that list or that layer's own
/// input, which costs it and not the rest of the scene.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LayerFault {
    /// Geometry the engine refuses: a non-finite or unrepresentable value, an
    /// invalid extent or radius, a transform that cannot be inverted.
    Geometry,
    /// An image filter the engine refuses or has no lowering for.
    ImageFilter,
    /// A backdrop filter the adapter cannot draw.
    Backdrop,
    /// An external texture that is not registered or cannot be sampled.
    External,
    /// A recording that panicked (ADR-0540), here or in an earlier frame, and was not tried again
    /// since: what it is recorded from is the same, or it waits for its turn.
    Panicked,
}

impl LayerFault {
    /// Stable lowercase telemetry label for this fault kind.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Geometry => "geometry",
            Self::ImageFilter => "image_filter",
            Self::Backdrop => "backdrop",
            Self::External => "external",
            Self::Panicked => "panicked",
        }
    }

    /// Parses a label returned by [`Self::name`].
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "geometry" => Some(Self::Geometry),
            "image_filter" => Some(Self::ImageFilter),
            "backdrop" => Some(Self::Backdrop),
            "external" => Some(Self::External),
            "panicked" => Some(Self::Panicked),
            _ => None,
        }
    }
}

/// The first region a frame left out ([`RasterCounters::first_left_out`]).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LeftOut {
    /// What the region's list or layer met.
    pub kind: LayerFault,
    /// The whole device pixels of the frame left undrawn, cut by the clip in
    /// force and the surface: the clip or the surface alone where the
    /// region's extent is not known or not mapped affinely onto the frame (a
    /// perspective transform, a projective group, a mesh surface), and the
    /// union of every damage rect's share in a partial frame. Empty where no
    /// pixel of it is inside the clip.
    pub bounds: crate::geometry::Rect<i32>,
}

impl LeftOut {
    /// A region of `bounds` left out for `kind`.
    #[must_use]
    pub const fn new(kind: LayerFault, bounds: crate::geometry::Rect<i32>) -> Self {
        Self { kind, bounds }
    }
}

/// The raster side's work and queue timing for one frame (ADR-0304 §9).
///
/// Carried by settled frames into [`FrameSnapshot`](https://docs.rs/flui-scheduler),
/// `flui.frame` telemetry events, `flui-testing`'s `FrameReport`, and
/// `flui-devtools`' `ProducedFrame`. Fixed fields keep counting allocation-free;
/// work counts and durations saturate when summed, while occupancy and byte
/// levels keep their peak. A partial frame of several passes sums them: a node
/// or chunk two damage rects reach counts once per pass.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct RasterCounters {
    /// The scene nodes the walk entered: a version's boundaries it reached and
    /// did not cull (its effect entries are not nodes; a slot under an effect
    /// the walk skipped is never reached), or every layer of a tree it reached,
    /// a layer that then draws nothing included.
    pub nodes_entered: u64,
    /// The reaches the walk's cull tested (`flui_layer::SubtreeCull`): one for
    /// each block of siblings, chunk, effect and slot it read, the entry a run
    /// of them stopped at counted once.
    /// A full frame is culled by its surface and counts its tests too.
    pub cull_tests: u64,
    /// The chunks of a version whose commands the frame recorded into the
    /// painter's IR; `0` for a tree, whose pictures are layers, not chunks.
    pub chunks_recorded: u64,
    /// The passes a partial frame redrew its region in, one per rect of the
    /// region; `0` for a full frame.
    pub region_passes: u64,
    /// The chunks whose kept recording the frame replayed instead of recording
    /// them (ADR-0304 §9); a chunk counts here or in [`Self::chunks_recorded`],
    /// never both.
    pub recording_cache_hits: u64,
    /// The recordings that left the painter's cache (evicted under the memory
    /// budget, replaced, as one of a long text is once a scroll leaves its
    /// window, dropped with their node or chunk slot, or dropped with a
    /// resource epoch): context-wide work since the previous report the
    /// executor delivered on a settlement of this GPU context, from any
    /// window. A frame that fails, is skipped or is not shown, and a scene
    /// drawn outside a frame, add to the next report; a settlement its window
    /// never reads (the window closed first) loses the work it carried.
    pub recording_cache_evictions: u64,
    /// The engine's memory once the frame's maintenance pass ran: a snapshot,
    /// so adding two counters keeps the later one.
    pub memory: EngineMemory,
    /// Render pipelines that were not ready when a frame asked for them (`0`
    /// when every pipeline was warmed ahead): the frame built each, or waited
    /// for the thread that was building it. Context-wide work since the previous
    /// report the executor delivered on a settlement of this GPU context,
    /// from any window. A frame that fails, is skipped or is not shown, and a
    /// scene drawn outside a frame, add to the next report; a settlement its
    /// window never reads (the window closed first) loses the work it carried.
    pub pipeline_builds: u32,
    /// `KTX 2.0` levels decoded to RGBA8 on the CPU for an upload to a device
    /// without their format (ADR-0474): context-wide work since the previous
    /// report, counted as [`Self::pipeline_builds`] is. `0` while every
    /// `KTX 2.0` image drawn uploads its blocks as they are.
    pub ktx2_levels_decoded: u64,
    /// `KTX 2.0` images refused at their upload because a level did not
    /// decode, each once while it stays among the refusals the texture cache
    /// keeps, whichever slot of the context draws it: context-wide work since
    /// the previous report, counted as [`Self::pipeline_builds`] is.
    pub ktx2_images_refused: u64,
    /// Colour glyphs drawn at rest whose device-size image the glyph atlas
    /// could not place, each of which drew its distance-field route's image
    /// instead (ADR-0471 §2); a glyph the atlas placed neither image of is
    /// drawn nowhere and not counted. Context-wide work since the previous
    /// report, counted as [`Self::pipeline_builds`] is.
    pub color_glyphs_unplaced: u64,
    /// `SVG ` glyphs the subset interpreter refused, each of which draws its
    /// outline (ADR-0476 §4), each counted once while the conversion cache
    /// keeps its refusal: context-wide work since the previous report,
    /// counted as [`Self::pipeline_builds`] is.
    pub svg_glyphs_drawn_as_fallback: u64,
    /// Dashed strokes drawn solid: a dash pattern reaching the engine that is
    /// not valid (empty, a negative or non-finite interval, a cycle of zero, or
    /// a cycle sum that overflows; a canvas refuses non-finite patterns at
    /// record under `RefusedOps::geometry`), or one that cut more than 4096
    /// dashes or walked more than 16384 intervals, each counted when it is
    /// tessellated and not on a hit of the path cache. Context-wide work since
    /// the previous report, counted as [`Self::pipeline_builds`] is.
    pub dashed_strokes_drawn_solid: u64,
    /// 3D viewports recorded at a side above the device's texture limit (at
    /// most 4096), each drawn smaller and magnified: a scene's viewport or a
    /// card's surface. Context-wide work since the previous report, counted
    /// as [`Self::pipeline_builds`] is.
    pub scene3d_viewports_clamped: u64,
    /// Image shader draws and fragment program draws (paint, filter, or mask)
    /// refused because the texture cache could not load a referenced image
    /// (ADR-0467 §1, §3). Context-wide work since the previous report, counted
    /// as [`Self::pipeline_builds`] is.
    pub shader_images_missing: u64,
    /// Peak page occupancy of the glyph atlas at frame end, in permille
    /// (`0..=1000`).
    pub glyph_atlas_occupancy_permille: u16,
    /// Occupancy of the shared image texture atlas at frame end, in permille
    /// (`0..=1000`).
    pub texture_atlas_occupancy_permille: u16,
    /// Microseconds the frame waited in the slot's inbox before the raster
    /// executor popped it; `0` outside the executor.
    pub inbox_wait_us: u64,
    /// Microseconds the raster executor spent on the CPU inside the backend's
    /// render call; `0` outside the executor.
    pub raster_cpu_us: u64,
    /// The CPU time of each step of the frame on the raster side, every step
    /// timed inside the render call [`Self::raster_cpu_us`] measures (ADR-0459
    /// §2): timings, as `raster_cpu_us` is, which no perf baseline holds.
    pub phases: crate::RasterPhases,
    /// What the frame's encoding asked of the GPU.
    pub gpu: GpuWork,
    /// The display lists and effect layers the frame left out, each for a
    /// fault of its own (ADR-0463 §4): the rest of the scene drew. Unlike
    /// the walk's counts, one counts once however many damage rects of a
    /// partial frame reach it; a re-present after a suboptimal present
    /// records the frame again and counts it again, as every count does.
    pub chunks_left_out: u64,
    /// The first of [`Self::chunks_left_out`]; a sum keeps the earlier one.
    pub first_left_out: Option<LeftOut>,
}

impl core::ops::AddAssign for RasterCounters {
    fn add_assign(&mut self, rhs: Self) {
        self.nodes_entered = self.nodes_entered.saturating_add(rhs.nodes_entered);
        self.cull_tests = self.cull_tests.saturating_add(rhs.cull_tests);
        self.chunks_recorded = self.chunks_recorded.saturating_add(rhs.chunks_recorded);
        self.region_passes = self.region_passes.saturating_add(rhs.region_passes);
        self.recording_cache_hits = self
            .recording_cache_hits
            .saturating_add(rhs.recording_cache_hits);
        self.recording_cache_evictions = self
            .recording_cache_evictions
            .saturating_add(rhs.recording_cache_evictions);
        // A snapshot, not a count: the later one, unless that report took
        // none (a ledger always reports its budget, so an empty snapshot is
        // no snapshot).
        if rhs.memory != EngineMemory::default() {
            self.memory = rhs.memory;
        }
        self.pipeline_builds = self.pipeline_builds.saturating_add(rhs.pipeline_builds);
        self.ktx2_levels_decoded = self
            .ktx2_levels_decoded
            .saturating_add(rhs.ktx2_levels_decoded);
        self.ktx2_images_refused = self
            .ktx2_images_refused
            .saturating_add(rhs.ktx2_images_refused);
        self.color_glyphs_unplaced = self
            .color_glyphs_unplaced
            .saturating_add(rhs.color_glyphs_unplaced);
        self.svg_glyphs_drawn_as_fallback = self
            .svg_glyphs_drawn_as_fallback
            .saturating_add(rhs.svg_glyphs_drawn_as_fallback);
        self.dashed_strokes_drawn_solid = self
            .dashed_strokes_drawn_solid
            .saturating_add(rhs.dashed_strokes_drawn_solid);
        self.scene3d_viewports_clamped = self
            .scene3d_viewports_clamped
            .saturating_add(rhs.scene3d_viewports_clamped);
        self.shader_images_missing = self
            .shader_images_missing
            .saturating_add(rhs.shader_images_missing);
        self.glyph_atlas_occupancy_permille = self
            .glyph_atlas_occupancy_permille
            .max(rhs.glyph_atlas_occupancy_permille);
        self.texture_atlas_occupancy_permille = self
            .texture_atlas_occupancy_permille
            .max(rhs.texture_atlas_occupancy_permille);
        self.inbox_wait_us = self.inbox_wait_us.saturating_add(rhs.inbox_wait_us);
        self.raster_cpu_us = self.raster_cpu_us.saturating_add(rhs.raster_cpu_us);
        self.phases += rhs.phases;
        self.gpu += rhs.gpu;
        self.chunks_left_out = self.chunks_left_out.saturating_add(rhs.chunks_left_out);
        self.first_left_out = self.first_left_out.or(rhs.first_left_out);
    }
}

/// Who holds a part of the engine's memory (ADR-0461 §5): each names one
/// holder of `flui-engine`, which charges what it makes to its ledger.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MemoryHolderKind {
    /// Each window's retained image, the retained class (ADR-0464 §1).
    RetainedImages,
    /// The offscreen textures of layers, filters and clip masks: lent to the
    /// open frame (pinned) or kept idle for reuse (transient).
    LayerTextures,
    /// The vertex and index buffers kept for reuse.
    Buffers,
    /// The uniform buffers and gradient-stop ramp kept for reuse.
    Uniforms,
    /// The 3D scenes' shadow atlases, and the targets a later pass of a scene reads,
    /// kept for reuse.
    SceneAttachments,
    /// The recordings of chunks kept for replay.
    Recordings,
    /// The tessellated paths kept for reuse.
    Paths,
    /// The textures and atlas pages of decoded images.
    Images,
    /// The glyph atlas's pages.
    Glyphs,
    /// The colour lookup tables' textures.
    ColorLuts,
    /// The 3D scenes' mesh buffers.
    SceneMeshes,
    /// The 3D scenes' environment maps.
    SceneEnvironments,
    /// The target textures of offscreen slots, the retained class.
    OffscreenTargets,
    /// The resolved images of still 3D scenes each window keeps between
    /// frames, the cache class.
    SceneImages,
    /// The attachments one pass alone touches, the four-sample colour of a 2D
    /// pass or a 3D scene and the depth of either: pinned while the open
    /// frame's passes hold them, transient when idle.
    PassAttachments,
    /// The points of the line meshes drawn of late.
    LineMeshes,
}

impl MemoryHolderKind {
    /// How many holders there are.
    pub const COUNT: usize = 16;

    /// Every holder, in the order [`EngineMemory::holder`] stores them.
    pub const ALL: [Self; Self::COUNT] = [
        Self::RetainedImages,
        Self::LayerTextures,
        Self::Buffers,
        Self::Uniforms,
        Self::SceneAttachments,
        Self::Recordings,
        Self::Paths,
        Self::Images,
        Self::Glyphs,
        Self::ColorLuts,
        Self::SceneMeshes,
        Self::SceneEnvironments,
        Self::OffscreenTargets,
        Self::SceneImages,
        Self::PassAttachments,
        Self::LineMeshes,
    ];

    const fn index(self) -> usize {
        match self {
            Self::RetainedImages => 0,
            Self::LayerTextures => 1,
            Self::Buffers => 2,
            Self::Uniforms => 3,
            Self::SceneAttachments => 4,
            Self::Recordings => 5,
            Self::Paths => 6,
            Self::Images => 7,
            Self::Glyphs => 8,
            Self::ColorLuts => 9,
            Self::SceneMeshes => 10,
            Self::SceneEnvironments => 11,
            Self::OffscreenTargets => 12,
            Self::SceneImages => 13,
            Self::PassAttachments => 14,
            Self::LineMeshes => 15,
        }
    }

    /// The holder's name in the frame's telemetry fields and trace args,
    /// `memory_<name>_bytes`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::RetainedImages => "retained_images",
            Self::LayerTextures => "layer_textures",
            Self::Buffers => "buffers",
            Self::Uniforms => "uniforms",
            Self::SceneAttachments => "scene_attachments",
            Self::Recordings => "recordings",
            Self::Paths => "paths",
            Self::Images => "images",
            Self::Glyphs => "glyphs",
            Self::ColorLuts => "color_luts",
            Self::SceneMeshes => "scene_meshes",
            Self::SceneEnvironments => "scene_environments",
            Self::OffscreenTargets => "offscreen_targets",
            Self::SceneImages => "scene_images",
            Self::PassAttachments => "pass_attachments",
            Self::LineMeshes => "line_meshes",
        }
    }
}

/// One snapshot of the engine's memory ledger (ADR-0461 §5), in bytes the
/// engine asked for, not what the driver holds.
///
/// The budget bounds every class: the ledger evicts cache and transient
/// bytes until the whole fits, so pinned and retained bytes leave the caches
/// less room. What cannot be evicted is never refused below the ledger's
/// hard limit, and [`Self::overrun`] reports a frame that ran past the
/// budget.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct EngineMemory {
    /// What the open frame reads: the layer textures lent to it, multisampled
    /// attachments and admitted 3D images.
    pub pinned: u64,
    /// What a later frame reuses and could rebuild: recordings, paths,
    /// images, glyph pages, colour tables, 3D meshes, environment maps.
    pub cache: u64,
    /// What only saves an allocation: pooled buffers and uniform rings, idle
    /// layer textures, depth and 3D attachments.
    pub transient: u64,
    /// The windows' retained images, and the offscreen slots' targets.
    pub retained: u64,
    /// The bound on the four classes together.
    pub budget: u64,
    /// The most bytes past [`Self::budget`] the draw held, because what was
    /// over could be evicted only by taking what the draw itself uses.
    pub overrun: u64,
    holders: [u64; MemoryHolderKind::COUNT],
}

impl EngineMemory {
    /// The bytes `kind` holds, whatever their class.
    #[must_use]
    pub const fn holder(&self, kind: MemoryHolderKind) -> u64 {
        self.holders[kind.index()]
    }

    /// Sets the bytes `kind` holds.
    #[must_use]
    pub const fn with_holder(mut self, kind: MemoryHolderKind, bytes: u64) -> Self {
        self.holders[kind.index()] = bytes;
        self
    }

    /// The bytes of the four classes, which the budget bounds.
    #[must_use]
    pub const fn total(&self) -> u64 {
        self.pinned
            .saturating_add(self.cache)
            .saturating_add(self.transient)
            .saturating_add(self.retained)
    }
}
