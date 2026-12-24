//! A CPU model of the fixed-function blender, shared by every readback suite
//! that asserts an exact blended byte.
//!
//! The model is built from [`blend_state_for`] — production's own mode table —
//! so a mode cannot be classified one way in a test and another way on the
//! device. What it deliberately does NOT reproduce is the coverage correction:
//! [`coverage_correct`] states the coverage-correct DEFINITION
//! (`mix(dst, blend_at_full_coverage, cov)`), so a fix that is consistently
//! wrong fails against it rather than agreeing with itself.
//!
//! It lives here rather than inside one suite because two now depend on it —
//! the tessellated shape path's and the gradient path's — and a second copy of
//! a blender is a second opinion about what `Modulate` means. The
//! anti-aliased-clip geometry both suites sample lives here for the same
//! reason: [`FRINGE_COVERAGE`] is derived on paper, and one derivation is
//! enough.

use flui_painting::paint::BlendMode;
use flui_painting::styling::Color;

use crate::pipelines::variants::blend_state_for;

/// Byte tolerance per channel, absorbing `Rgba8Unorm` quantisation and the
/// R8 coverage quantisation and this file's arithmetic.
pub(crate) const TOLERANCE: i32 = 2;

// ── The anti-aliased clip both suites blend through ──────────────────────────

/// Side of the square surface every oracle renders.
pub(crate) const SIDE: u32 = 64;

/// The clip's left edge, in device pixels.
///
/// The quarter-pixel region at the right of column 15 is inside the clip.
/// The conservative enclosing scissor preserves that partially covered column.
pub(crate) const CLIP_LEFT: f32 = 15.75;

/// Top of the clip, in device pixels.
pub(crate) const CLIP_TOP: f32 = 8.0;
/// Width of the clip, in device pixels.
pub(crate) const CLIP_WIDTH: f32 = 32.0;
/// Height of the clip, in device pixels.
///
/// 48 with [`CLIP_RADIUS`] 8 keeps both corner arcs inside rows 8..16 and
/// 48..56, clear of [`SAMPLE_ROW`].
pub(crate) const CLIP_HEIGHT: f32 = 48.0;
/// Circular corner radius of the clip, in device pixels.
pub(crate) const CLIP_RADIUS: f32 = 8.0;

/// Coverage on the common 8-by-8 clip sample lattice, derived geometrically.
/// At column 15 the x sample coordinates are 15 + (i + 0.5) / 8.
/// Only i = 6 and i = 7 are at or beyond CLIP_LEFT = 15.75;
/// all eight y samples lie on the straight edge. Thus 16 of 64 samples
/// are inside, giving one quarter of the pixel before R8 quantisation.
pub(crate) const FRINGE_COVERAGE: f32 = 0.25;

/// The single column the clip's left edge partially covers.
pub(crate) const FRINGE_COLUMN: u32 = 15;
/// A column well inside the clip, clear of both the edge and the corner arcs.
pub(crate) const COVERED_COLUMN: u32 = 20;
/// A column outside the clip, and outside its bounding-box scissor.
pub(crate) const UNCOVERED_COLUMN: u32 = 10;
/// The sampled row: the clip's vertical midline, where the corner arcs cannot
/// reach and the edge is exactly vertical.
pub(crate) const SAMPLE_ROW: u32 = 32;

/// The three sampled pixels of one render through that clip.
#[derive(Debug, Clone, Copy)]
pub(crate) struct EdgeSamples {
    /// [`UNCOVERED_COLUMN`]: the destination must be untouched here.
    pub(crate) outside_the_clip: [u8; 4],
    /// [`FRINGE_COLUMN`]: coverage [`FRINGE_COVERAGE`], where the corrected and
    /// folded predictions part company.
    pub(crate) partially_covered: [u8; 4],
    /// [`COVERED_COLUMN`]: coverage 1, where they must agree.
    pub(crate) fully_covered: [u8; 4],
}

/// Read [`SAMPLE_ROW`]'s three sampled columns out of an `Rgba8` readback of a
/// [`SIDE`]×[`SIDE`] surface.
pub(crate) fn sample_the_clip_edge(pixels: &[u8]) -> EdgeSamples {
    let at = |column: u32| {
        let index = ((SAMPLE_ROW * SIDE + column) * 4) as usize;
        [
            pixels[index],
            pixels[index + 1],
            pixels[index + 2],
            pixels[index + 3],
        ]
    };
    EdgeSamples {
        outside_the_clip: at(UNCOVERED_COLUMN),
        partially_covered: at(FRINGE_COLUMN),
        fully_covered: at(COVERED_COLUMN),
    }
}

/// One `wgpu::BlendFactor`, evaluated for a single channel.
///
/// `Src`/`Dst` take the channel itself, which is what the hardware does in
/// both the colour and the alpha component — in the alpha component the
/// channel IS the alpha.
fn factor(
    blend_factor: wgpu::BlendFactor,
    source: f32,
    source_alpha: f32,
    destination: f32,
    destination_alpha: f32,
) -> f32 {
    match blend_factor {
        wgpu::BlendFactor::Zero => 0.0,
        wgpu::BlendFactor::One => 1.0,
        wgpu::BlendFactor::Src => source,
        wgpu::BlendFactor::OneMinusSrc => 1.0 - source,
        wgpu::BlendFactor::SrcAlpha => source_alpha,
        wgpu::BlendFactor::OneMinusSrcAlpha => 1.0 - source_alpha,
        wgpu::BlendFactor::Dst => destination,
        wgpu::BlendFactor::OneMinusDst => 1.0 - destination,
        wgpu::BlendFactor::DstAlpha => destination_alpha,
        wgpu::BlendFactor::OneMinusDstAlpha => 1.0 - destination_alpha,
        unmodelled => panic!(
            "{unmodelled:?} reached this CPU blender, which models only the factors \
             `blend_state_for` emits; add it here rather than letting the oracle guess"
        ),
    }
}

/// `Color::blend` of a PREMULTIPLIED source and destination.
pub(crate) fn blend_by_formula(
    mode: BlendMode,
    source: [f32; 4],
    destination: [f32; 4],
) -> [f32; 4] {
    let straight = |[r, g, b, a]: [f32; 4]| {
        let scale = if a > 0.0 { a.recip() } else { 0.0 };
        Color::from_rgba_f32_array([r * scale, g * scale, b * scale, a])
    };
    premultiplied(straight(source).blend(straight(destination), mode), 1.0)
}

/// `mode` applied on the CPU to a PREMULTIPLIED source and destination: by its
/// `blend_state_for`, or, for a mode without one, by the formula of `Color::blend`.
pub(crate) fn blend(mode: BlendMode, source: [f32; 4], destination: [f32; 4]) -> [f32; 4] {
    let Some(state) = blend_state_for(mode) else {
        return blend_by_formula(mode, source, destination);
    };
    let mut out = [0.0; 4];
    for channel in 0..4 {
        let component = if channel == 3 {
            state.alpha
        } else {
            state.color
        };
        assert_eq!(
            component.operation,
            wgpu::BlendOperation::Add,
            "{mode:?} uses a blend operation this CPU model does not implement"
        );
        out[channel] = factor(
            component.src_factor,
            source[channel],
            source[3],
            destination[channel],
            destination[3],
        ) * source[channel]
            + factor(
                component.dst_factor,
                source[channel],
                source[3],
                destination[channel],
                destination[3],
            ) * destination[channel];
    }
    out
}

/// Premultiplied `color`, scaled by `alpha_scale`.
pub(crate) fn premultiplied(color: Color, alpha_scale: f32) -> [f32; 4] {
    let [r, g, b, a] = color.to_rgba_f32_array();
    let alpha = a * alpha_scale;
    [r * alpha, g * alpha, b * alpha, alpha]
}

/// The coverage-correct result: the mode applied at full strength, mixed with
/// the untouched destination by `coverage`.
///
/// This is the DEFINITION the correction must reproduce, not a restatement of
/// it — nothing here knows about a second blend source.
pub(crate) fn coverage_correct(
    mode: BlendMode,
    source: Color,
    destination: Color,
    coverage: f32,
) -> [f32; 4] {
    let destination = premultiplied(destination, 1.0);
    let blended = blend(mode, premultiplied(source, 1.0), destination);
    std::array::from_fn(|channel| {
        destination[channel] + coverage * (blended[channel] - destination[channel])
    })
}

/// The result when coverage rides in the source alpha, which is what a device
/// without a second blend source can do and no more.
pub(crate) fn coverage_folded(
    mode: BlendMode,
    source: Color,
    destination: Color,
    coverage: f32,
) -> [f32; 4] {
    blend(
        mode,
        premultiplied(source, coverage),
        premultiplied(destination, 1.0),
    )
}

/// Quantise a linear-space RGBA quadruple the way an `Rgba8Unorm` target does.
pub(crate) fn to_rgba8(channels: [f32; 4]) -> [u8; 4] {
    channels.map(|channel| (channel.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// Assert one readback pixel against a predicted value, within [`TOLERANCE`].
pub(crate) fn assert_pixel(actual: [u8; 4], expected: [f32; 4], what: &str) {
    let expected = to_rgba8(expected);
    let within_tolerance = actual
        .iter()
        .zip(expected)
        .all(|(&got, want)| (i32::from(got) - i32::from(want)).abs() <= TOLERANCE);
    assert!(
        within_tolerance,
        "{what}: expected {expected:?} (±{TOLERANCE}), got {actual:?}"
    );
}
