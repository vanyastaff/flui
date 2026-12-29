//! Pass multisample count and single-coverage stroke depth types
//! (ADR-0454 §1, ADR-0481 §1–§4, ADR-0458 §3 M7).

/// Multisample count for a pipeline target (ADR-0454 §1).
///
/// A pass draws at `Four` when its runs hold tessellated geometry and at `One`
/// otherwise (ADR-0454 §3); a pipeline set on a pass has the pass's count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Samples {
    One,
    Four,
}

impl Samples {
    /// Sample count passed to `wgpu::MultisampleState::count`.
    #[inline]
    pub(crate) const fn count(self) -> u32 {
        match self {
            Self::One => 1,
            Self::Four => 4,
        }
    }

    /// The position of this count in a pair indexed `[One, Four]`.
    #[inline]
    pub(crate) const fn index(self) -> usize {
        match self {
            Self::One => 0,
            Self::Four => 1,
        }
    }
}

/// Whether a tessellated stroke requires per-sample single-coverage depth
/// testing (ADR-0481 §1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SingleCoverage {
    /// Applying the per-sample blend twice equals applying it once.
    NotNeeded,
    /// Overlapping triangles of this draw would double-blend a sample.
    Required,
}

impl SingleCoverage {
    /// Maximum single-coverage depth steps a single pass can encode in
    /// `Depth16Unorm` (`1..=65_535`, ADR-0481 §2).
    pub(crate) const MAX_STEPS_PER_PASS: usize = u16::MAX as usize;

    /// Depth value for a 1-based monotonic `step` (`1..=65_535`), both ends of
    /// the viewport's depth range (ADR-0481 §2).
    #[inline]
    pub(crate) fn depth_for_step(step: u16) -> f32 {
        debug_assert!(step >= 1, "single-coverage depth steps are 1-based");
        f32::from(step) / f32::from(u16::MAX)
    }
}

/// The depth an occluder writes and what lies under it is tested against (ADR-0427 §3).
pub(crate) const OCCLUDER_DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// What a render pass attaches a transient depth for, if it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum DepthUse {
    /// The pass has no depth attachment.
    Absent,
    /// Single-coverage strokes (ADR-0481 §2 & §3): `Depth16Unorm`, cleared to `0.0`.
    Strokes,
    /// Opaque rectangles that hide what was painted before them (ADR-0427 §3):
    /// [`OCCLUDER_DEPTH`], cleared to `1.0`, in a pass of one sample.
    Occluders,
}

impl DepthUse {
    /// `Strokes` when `present` holds.
    #[inline]
    pub(crate) const fn from_present(present: bool) -> Self {
        if present { Self::Strokes } else { Self::Absent }
    }

    /// How many of them there are.
    pub(crate) const COUNT: usize = 3;

    /// The position of this use among [`Self::COUNT`].
    #[inline]
    pub(crate) const fn index(self) -> usize {
        match self {
            Self::Absent => 0,
            Self::Strokes => 1,
            Self::Occluders => 2,
        }
    }
}

/// Depth-stencil state of a pipeline in a 2D pass (ADR-0481 §4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PassDepth {
    /// No depth attachment (`DepthUse::Absent`).
    None,
    /// `Depth16Unorm` attached, passthrough (`Always`, write off) for fills and
    /// non-stroke draws sharing a `DepthUse::Strokes` pass.
    Passthrough,
    /// `Depth16Unorm` attached, single-coverage (`Greater`, write on) for
    /// `SingleCoverage::Required` strokes.
    SingleCoverage,
    /// [`OCCLUDER_DEPTH`] attached, tested (`LessEqual`, write off) for a draw in a
    /// `DepthUse::Occluders` pass.
    Tested,
}

impl PassDepth {
    /// Depth state a pipeline needs for a draw with `single_coverage` in a pass
    /// with `depth_use`.
    #[inline]
    pub(crate) const fn for_draw(depth_use: DepthUse, single_coverage: SingleCoverage) -> Self {
        match (depth_use, single_coverage) {
            (DepthUse::Absent, _) => Self::None,
            (DepthUse::Strokes, SingleCoverage::NotNeeded) => Self::Passthrough,
            (DepthUse::Strokes, SingleCoverage::Required) => Self::SingleCoverage,
            (DepthUse::Occluders, SingleCoverage::NotNeeded) => Self::Tested,
            (DepthUse::Occluders, SingleCoverage::Required) => {
                panic!("BUG: a stroke that covers a sample twice is in a pass with occluders")
            }
        }
    }

    /// Passthrough depth state for non-stroke draws in a pass with
    /// `depth_use`.
    #[inline]
    pub(crate) const fn passthrough(depth_use: DepthUse) -> Self {
        match depth_use {
            DepthUse::Absent => Self::None,
            DepthUse::Strokes => Self::Passthrough,
            DepthUse::Occluders => Self::Tested,
        }
    }

    /// Single-coverage depth state for stroke-only passes (`isolation_pass`,
    /// `GpuReplay::replay_shader_fills`) with `depth_use`.
    #[inline]
    pub(crate) const fn single_coverage(depth_use: DepthUse) -> Self {
        match depth_use {
            DepthUse::Absent => Self::None,
            DepthUse::Strokes => Self::SingleCoverage,
            DepthUse::Occluders => {
                panic!("BUG: an isolated or a stepped draw has no pass with occluders")
            }
        }
    }

    /// The `wgpu::DepthStencilState` matching this depth mode.
    pub(crate) fn state(self) -> Option<wgpu::DepthStencilState> {
        match self {
            Self::None => None,
            Self::Passthrough => Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth16Unorm,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            Self::Tested => Some(wgpu::DepthStencilState {
                format: OCCLUDER_DEPTH,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            Self::SingleCoverage => Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth16Unorm,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Greater),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
        }
    }
}
