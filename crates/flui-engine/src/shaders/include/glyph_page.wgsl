// The pages of the glyph atlas and how each kind of glyph is read off them, included by
// every glyph shader. A quad's page lane (`GlyphPage`, `record/instancing.rs`) names the
// kind in its two low bits: a coverage mask `0`, a colour image `1`, a colour image's
// alpha `2`, a distance field `3`. GLYPH_STRIPES beside a `0` says that the mask is the
// green of the colour page, between the coverages of a pixel's left and right stripe, and
// GLYPH_RGB or GLYPH_BGR above it that the glyph is drawn in the three of them, on a display
// whose stripes stand in that order (`include/fragment_stripes.wgsl`, ADR-0528).
// Beside a `3` the same two bits are GLYPH_TWICE and GLYPH_FOUR_TIMES, the texels the field has
// for each one of the canonical size, along each axis (ADR-0620).
//
// The colour the coverage is drawn in is told by two more: GLYPH_SHADOW for a text shadow's,
// whose coverage is not corrected, since its blur and its colour come later than the blend
// the correction is for, and GLYPH_GRADIENT for a gradient's (`glyph_gradient.wgsl`).

const GLYPH_SHADOW: u32 = 4u;
const GLYPH_STRIPES: u32 = 8u;
const GLYPH_RGB: u32 = 16u;
const GLYPH_BGR: u32 = 32u;
const GLYPH_TWICE: u32 = 16u;
const GLYPH_FOUR_TIMES: u32 = 32u;
const GLYPH_GRADIENT: u32 = 64u;

// The distance range, in texels of the canonical size, every MSDF slot is generated with:
// `GlyphContent::MSDF_PX_RANGE` (`msdf_px_range_matches_the_atlas`).
const MSDF_PX_RANGE: f32 = 4.0;

@group(1) @binding(0)
var mask_page: texture_2d<f32>;

@group(1) @binding(1)
var color_page: texture_2d<f32>;

@group(1) @binding(2)
var atlas_sampler: sampler;

// The size, in texels, of the page `page` samples. The atlas texels of an instance are
// normalised against it at the draw, so an atlas that grew after the instance was recorded
// still samples the right texels: allocations keep their place on a grow.
fn glyphPageSize(page: u32) -> vec2<f32> {
    if ((page & (3u | GLYPH_STRIPES)) == 0u) {
        return vec2<f32>(textureDimensions(mask_page));
    }
    return vec2<f32>(textureDimensions(color_page));
}

// The texels a quad of `page` has for each one of the canonical size, along each axis: one for all
// but a finer distance field.
fn fieldFineness(page: u32) -> f32 {
    if ((page & 3u) != 3u) {
        return 1.0;
    }
    return select(1.0, 2.0, (page & GLYPH_TWICE) != 0u) * select(1.0, 4.0, (page & GLYPH_FOUR_TIMES) != 0u);
}

// The coverage of a glyph of any kind but a colour image at `uv`, whose derivatives over
// the screen are `uv_fwidth`; a distance field's outline is grown by `edge_bias` canonical
// texels.
fn glyphCoverage(page: u32, uv: vec2<f32>, uv_fwidth: vec2<f32>, edge_bias: f32) -> f32 {
    let kind = page & 3u;
    let is_striped = (page & GLYPH_STRIPES) != 0u;
    if (kind == 0u && !is_striped) {
        return textureSampleLevel(mask_page, atlas_sampler, uv, 0.0).r;
    }
    let texel = textureSampleLevel(color_page, atlas_sampler, uv, 0.0);
    if (is_striped) {
        return texel.g;
    }
    if (kind != 3u) {
        return texel.a;
    }
    // The median is the signed distance in units of the whole range.
    let sd = max(min(texel.r, texel.g), min(max(texel.r, texel.g), texel.b)) - 0.5;
    let unit_texel = vec2<f32>(1.0) / vec2<f32>(textureDimensions(color_page));
    let screen_tex_size = vec2<f32>(1.0) / max(uv_fwidth, vec2<f32>(1e-6));
    // Screen pixels per texel of the canonical size. The antialiasing ramp is kept at least a pixel wide.
    // The edge bias moves the 0.5 contour outward by its own texels: it is added in `sd`
    // units (a texel is 1 / MSDF_PX_RANGE of the range) and scaled by the ramp, so the
    // contour moves by the same field distance whether or not the ramp's floor widened it.
    // Where the field has saturated (`sd` at -0.5, farther out than its range encodes) the
    // bias fades to nothing over its own reach, so the slot's padding and a glyph's
    // counters take no tint.
    let texel_px = 0.5 * fieldFineness(page) * dot(unit_texel, screen_tex_size);
    let screen_px_range = max(MSDF_PX_RANGE * texel_px, 1.0);
    let bias_reach = edge_bias / MSDF_PX_RANGE;
    let bias = clamp(sd + 0.5, 0.0, bias_reach);
    return clamp((sd + bias) * screen_px_range + 0.5, 0.0, 1.0);
}

// A colour image at `uv`, its texels blended premultiplied, so the atlas's transparent
// gutters never darken a resampled edge.
fn sampleColorGlyph(uv: vec2<f32>) -> vec4<f32> {
    let dims = vec2<i32>(textureDimensions(color_page, 0));
    let max_coord = max(dims - vec2<i32>(1), vec2<i32>(0));
    let pos = uv * vec2<f32>(dims) - vec2<f32>(0.5);
    let base = vec2<i32>(floor(pos));
    let w = fract(pos);
    if (w.x == 0.0 && w.y == 0.0) {
        return textureLoad(color_page, clamp(base, vec2<i32>(0), max_coord), 0);
    }
    let t00 = textureLoad(color_page, clamp(base, vec2<i32>(0), max_coord), 0);
    let t10 = textureLoad(color_page, clamp(base + vec2<i32>(1, 0), vec2<i32>(0), max_coord), 0);
    let t01 = textureLoad(color_page, clamp(base + vec2<i32>(0, 1), vec2<i32>(0), max_coord), 0);
    let t11 = textureLoad(color_page, clamp(base + vec2<i32>(1, 1), vec2<i32>(0), max_coord), 0);
    let p00 = vec4<f32>(t00.rgb * t00.a, t00.a);
    let p10 = vec4<f32>(t10.rgb * t10.a, t10.a);
    let p01 = vec4<f32>(t01.rgb * t01.a, t01.a);
    let p11 = vec4<f32>(t11.rgb * t11.a, t11.a);
    let pm = mix(mix(p00, p10, w.x), mix(p01, p11, w.x), w.y);
    let rgb = select(
        vec3<f32>(0.0),
        clamp(pm.rgb / pm.a, vec3<f32>(0.0), vec3<f32>(1.0)),
        pm.a > 0.0,
    );
    return vec4<f32>(rgb, pm.a);
}

// A fragment of a glyph, as its shader's `glyphFragment` hands it to the entry point.
struct GlyphFragment {
    page: u32,
    // Where on its page, and the derivatives of it over the screen.
    uv: vec2<f32>,
    uv_fwidth: vec2<f32>,
    // Texels a distance field's outline grows by on each side.
    edge_bias: f32,
    // Straight alpha.
    color: vec4<f32>,
    clip_alpha: f32,
}

// The glyph in its colour, straight alpha both: a colour image keeps its colours and takes
// the alpha, and every other kind's coverage is drawn in the colour, corrected for it
// (`glyph_coverage`, ADR-0471 §1) unless it is a shadow's or an image's.
fn glyphInColor(glyph: GlyphFragment) -> vec4<f32> {
    let kind = glyph.page & 3u;
    let alpha = glyph.color.a * glyph.clip_alpha;
    if (kind == 1u) {
        let texel = sampleColorGlyph(glyph.uv);
        return vec4<f32>(texel.rgb, texel.a * alpha);
    }
    var coverage = glyphCoverage(glyph.page, glyph.uv, glyph.uv_fwidth, glyph.edge_bias);
    if (kind != 2u && (glyph.page & GLYPH_SHADOW) == 0u) {
        coverage = glyph_coverage(coverage, luma(glyph.color.rgb));
    }
    return vec4<f32>(glyph.color.rgb, coverage * alpha);
}
