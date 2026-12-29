// What the short glyph instance holds beside its place (`GlyphInstance`,
// `record/glyph_quad.rs`): its page, the form of its colour and its clip in a word, and its
// straight-alpha colour in two.

// The page a quad samples, as `include/glyph_page.wgsl` reads it.
fn letterPage(page_and_clip: u32) -> u32 {
    return page_and_clip & 127u;
}

// Its slot in the clip table, 0 for none.
fn letterClip(page_and_clip: u32) -> u32 {
    return page_and_clip >> 8u;
}

// Its colour: parts of one, or half floats where a channel lies outside of them.
fn letterColor(color: vec2<u32>, page_and_clip: u32) -> vec4<f32> {
    if ((page_and_clip & 128u) != 0u) {
        return vec4<f32>(unpack2x16float(color.x), unpack2x16float(color.y));
    }
    return vec4<f32>(unpack2x16unorm(color.x), unpack2x16unorm(color.y));
}
