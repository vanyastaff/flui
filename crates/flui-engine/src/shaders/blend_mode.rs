//! The number a shader receives for a [`BlendMode`].
//!
//! `blend_math.wgsl` names every mode by a `BLEND_*` constant and writes each
//! blend formula once, switched on that constant; a pipeline puts
//! [`blend_mode_number`] of its mode in the uniform the switch reads. The
//! number is the variant's declaration index in [`BlendMode`], the enum
//! `blend_state_for` matches, so one ordering numbers the Rust side and the
//! shader side, and the test below holds every constant of the shader text the
//! crate embeds to it.

use flui_painting::paint::BlendMode;

/// The `BLEND_*` constant of `blend_math.wgsl` that names `mode`: its
/// declaration index in [`BlendMode`].
#[must_use]
pub(crate) const fn blend_mode_number(mode: BlendMode) -> u32 {
    mode as u32
}

/// Every mode, in declaration order, for the tests that cover each one.
#[cfg(test)]
pub(crate) const ALL_BLEND_MODES: [BlendMode; 29] = [
    BlendMode::Clear,
    BlendMode::Src,
    BlendMode::Dst,
    BlendMode::SrcOver,
    BlendMode::DstOver,
    BlendMode::SrcIn,
    BlendMode::DstIn,
    BlendMode::SrcOut,
    BlendMode::DstOut,
    BlendMode::SrcAtop,
    BlendMode::DstAtop,
    BlendMode::Xor,
    BlendMode::Plus,
    BlendMode::Modulate,
    BlendMode::Screen,
    BlendMode::Overlay,
    BlendMode::Darken,
    BlendMode::Lighten,
    BlendMode::ColorDodge,
    BlendMode::ColorBurn,
    BlendMode::HardLight,
    BlendMode::SoftLight,
    BlendMode::Difference,
    BlendMode::Exclusion,
    BlendMode::Multiply,
    BlendMode::Hue,
    BlendMode::Saturation,
    BlendMode::Color,
    BlendMode::Luminosity,
];

#[cfg(test)]
mod tests {
    use flui_painting::paint::BlendMode;

    use crate::shaders::ShaderText;

    use super::{ALL_BLEND_MODES, blend_mode_number};

    /// The WGSL constant that names `mode`. The match is exhaustive, so a new
    /// variant does not compile until it is named here.
    fn constant_name(mode: BlendMode) -> &'static str {
        match mode {
            BlendMode::Clear => "BLEND_CLEAR",
            BlendMode::Src => "BLEND_SRC",
            BlendMode::Dst => "BLEND_DST",
            BlendMode::SrcOver => "BLEND_SRC_OVER",
            BlendMode::DstOver => "BLEND_DST_OVER",
            BlendMode::SrcIn => "BLEND_SRC_IN",
            BlendMode::DstIn => "BLEND_DST_IN",
            BlendMode::SrcOut => "BLEND_SRC_OUT",
            BlendMode::DstOut => "BLEND_DST_OUT",
            BlendMode::SrcAtop => "BLEND_SRC_ATOP",
            BlendMode::DstAtop => "BLEND_DST_ATOP",
            BlendMode::Xor => "BLEND_XOR",
            BlendMode::Plus => "BLEND_PLUS",
            BlendMode::Modulate => "BLEND_MODULATE",
            BlendMode::Screen => "BLEND_SCREEN",
            BlendMode::Overlay => "BLEND_OVERLAY",
            BlendMode::Darken => "BLEND_DARKEN",
            BlendMode::Lighten => "BLEND_LIGHTEN",
            BlendMode::ColorDodge => "BLEND_COLOR_DODGE",
            BlendMode::ColorBurn => "BLEND_COLOR_BURN",
            BlendMode::HardLight => "BLEND_HARD_LIGHT",
            BlendMode::SoftLight => "BLEND_SOFT_LIGHT",
            BlendMode::Difference => "BLEND_DIFFERENCE",
            BlendMode::Exclusion => "BLEND_EXCLUSION",
            BlendMode::Multiply => "BLEND_MULTIPLY",
            BlendMode::Hue => "BLEND_HUE",
            BlendMode::Saturation => "BLEND_SATURATION",
            BlendMode::Color => "BLEND_COLOR",
            BlendMode::Luminosity => "BLEND_LUMINOSITY",
        }
    }

    /// Every `const BLEND_<NAME>: u32 = <N>u;` declaration of `text`, as its
    /// name and value, in any spacing. A declaration that does not have that
    /// shape fails the test rather than going unchecked.
    fn declared_numbers<'t>(shader: &str, text: &'t str) -> Vec<(&'t str, u32)> {
        text.match_indices("const BLEND_")
            .map(|(start, _)| {
                let declaration = &text[start + "const ".len()..];
                let declaration = &declaration[..declaration
                    .find(';')
                    .unwrap_or_else(|| panic!("{shader}: an unterminated `const BLEND_`"))];
                let parsed = declaration.split_once(':').and_then(|(name, rest)| {
                    let (kind, value) = rest.split_once('=')?;
                    let digits = value.trim().strip_suffix('u')?;
                    (kind.trim() == "u32")
                        .then(|| digits.parse::<u32>().ok())
                        .flatten()
                        .map(|value| (name.trim(), value))
                });
                parsed.unwrap_or_else(|| {
                    panic!(
                        "{shader}: `const {declaration}` is not `const BLEND_<NAME>: u32 = <N>u`"
                    )
                })
            })
            .collect()
    }

    /// The constants of `text` against the Rust numbers: at least one is
    /// declared, every one names a mode and has its Rust number, and
    /// `complete` asks for every mode to be declared exactly once.
    fn assert_numbers_match(shader: &str, text: ShaderText, complete: bool) {
        let text = text.wgsl();
        let declared = declared_numbers(shader, &text);
        assert!(
            !declared.is_empty(),
            "{shader} declares no blend-mode number"
        );
        for (name, value) in &declared {
            let mode = ALL_BLEND_MODES
                .into_iter()
                .find(|mode| constant_name(*mode) == *name)
                .unwrap_or_else(|| panic!("{shader}: `{name}` names no BlendMode"));
            assert_eq!(
                *value,
                blend_mode_number(mode),
                "{shader}: `{name}` is {value} in WGSL and {} in Rust",
                blend_mode_number(mode),
            );
        }
        if complete {
            for mode in ALL_BLEND_MODES {
                let name = constant_name(mode);
                assert!(
                    declared.iter().any(|(declared, _)| *declared == name),
                    "{shader} declares no `{name}`"
                );
            }
            assert_eq!(
                declared.len(),
                ALL_BLEND_MODES.len(),
                "{shader} declares a mode number twice"
            );
        }
    }

    /// The shader side and the Rust side number every mode alike. The shared
    /// module and the shaders that dispatch every mode (the advanced-blend
    /// composite, the mode filter and the filtered image that runs it)
    /// declare all of them; the portable coverage composite declares the
    /// Porter-Duff ones; any other pipeline text that declares one has the
    /// number `blend_mode_number` puts in its uniform.
    #[test]
    fn every_blend_mode_has_one_number_in_wgsl_and_rust() {
        use crate::shaders;
        for (shader, text, complete) in [
            ("blend_math.wgsl", shaders::BLEND_MATH, true),
            ("ADVANCED_BLEND", shaders::ADVANCED_BLEND, true),
            ("MODE", shaders::MODE, true),
            (
                "TEXTURE_SAMPLED_FILTERED",
                shaders::TEXTURE_SAMPLED_FILTERED,
                true,
            ),
            (
                "TEXTURE_WALKED_FILTERED_ISOLATION",
                shaders::TEXTURE_WALKED_FILTERED_ISOLATION,
                true,
            ),
            ("PORTABLE_COVERAGE", shaders::PORTABLE_COVERAGE, false),
        ] {
            assert_numbers_match(shader, text, complete);
        }
        for (shader, text) in shaders::TEXTS {
            if text.wgsl().contains("const BLEND_") {
                assert_numbers_match(shader, *text, false);
            }
        }
        // The folded assemblies switch on the modes the record encodes with
        // `folded_mode_number` (ADR-0456 §2).
        for (shader, sources) in shaders::COVERAGE_SHADERS {
            assert_numbers_match(shader, sources.folded_modes, false);
        }
    }

    /// The declaration order `as u32` reads is the order of
    /// [`ALL_BLEND_MODES`], which the shader's numbers follow.
    #[test]
    fn a_blend_mode_number_is_its_declaration_index() {
        for (index, mode) in ALL_BLEND_MODES.into_iter().enumerate() {
            assert_eq!(
                blend_mode_number(mode),
                u32::try_from(index).expect("29 modes fit in u32"),
                "{mode:?}"
            );
        }
    }

    /// A gradient's folded mode sits in its instance's flags word at the
    /// shift the WGSL reader takes, above every bit `pack_gradient_flags`
    /// writes and within the reader's five-bit mask, so the word gives both
    /// back (ADR-0456 §2).
    ///
    /// Red-check: change the shift in either language and the shader's line
    /// no longer matches; lower it to 2 and the tile and encoding bits
    /// read back wrong.
    #[test]
    fn a_gradients_folded_mode_reads_back_from_its_own_bits_of_the_flags_word() {
        use flui_painting::paint::TileMode;
        use flui_painting::styling::{Color, ColorRamp, GradientAlpha, GradientColorSpace};

        use crate::record::effects::gradient::{
            GRADIENT_FOLDED_MODE_SHIFT, folded_mode_flags, pack_gradient_flags,
        };

        let coverage = include_str!("include/coverage.wgsl");
        assert!(coverage.contains(&format!(
            "const GRADIENT_FOLDED_MODE_SHIFT: u32 = {GRADIENT_FOLDED_MODE_SHIFT}u;"
        )));
        assert!(coverage.contains("return (flags >> GRADIENT_FOLDED_MODE_SHIFT) & 31u;"));
        let below_the_mode = (1_u32 << GRADIENT_FOLDED_MODE_SHIFT) - 1;
        for tile_mode in [
            TileMode::Clamp,
            TileMode::Repeat,
            TileMode::Mirror,
            TileMode::Decal,
        ] {
            for (color_space, alpha) in [
                (GradientColorSpace::Srgb, GradientAlpha::Straight),
                (GradientColorSpace::Srgb, GradientAlpha::Premultiplied),
                (GradientColorSpace::LinearSrgb, GradientAlpha::Straight),
                (GradientColorSpace::LinearSrgb, GradientAlpha::Premultiplied),
                (GradientColorSpace::Oklab, GradientAlpha::Straight),
                (GradientColorSpace::Oklab, GradientAlpha::Premultiplied),
            ] {
                let ramp = ColorRamp::from([Color::BLACK])
                    .in_color_space(color_space)
                    .in_alpha(alpha);
                let packed = pack_gradient_flags(tile_mode, &ramp);
                for mode in crate::shaders::keys::FOLDED_MODES {
                    let word = packed | folded_mode_flags(mode);
                    assert_eq!(
                        word & below_the_mode,
                        packed,
                        "{tile_mode:?} {color_space:?} {alpha:?}"
                    );
                    assert_eq!(
                        (word >> GRADIENT_FOLDED_MODE_SHIFT) & 31,
                        blend_mode_number(mode),
                        "{mode:?}"
                    );
                }
            }
        }
    }
}
