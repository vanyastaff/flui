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

#[cfg(test)]
mod tests {
    use flui_painting::paint::BlendMode;

    use super::blend_mode_number;

    /// Every mode, in declaration order.
    const MODES: [BlendMode; 29] = [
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

    /// Every `const BLEND_<NAME>: u32 = <N>u;` line of `text`, as its name and
    /// value.
    fn declared_numbers(text: &str) -> Vec<(&str, u32)> {
        text.lines()
            .filter_map(|line| {
                let declaration = line.trim().strip_prefix("const ")?.strip_suffix(';')?;
                let (name, value) = declaration.split_once('=')?;
                let name = name.split(':').next()?.trim();
                if !name.starts_with("BLEND_") {
                    return None;
                }
                let digits = value.trim().trim_end_matches('u');
                let value = digits
                    .parse::<u32>()
                    .unwrap_or_else(|error| panic!("{name} = `{digits}`: {error}"));
                Some((name, value))
            })
            .collect()
    }

    /// The constants of `text` against the Rust numbers; every constant must
    /// name a mode, and `complete` asks for every mode to be declared.
    fn assert_numbers_match(shader: &str, text: &str, complete: bool) {
        let declared = declared_numbers(text);
        for (name, value) in &declared {
            let mode = MODES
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
            for mode in MODES {
                let name = constant_name(mode);
                assert!(
                    declared.iter().any(|(declared, _)| *declared == name),
                    "{shader} declares no `{name}`"
                );
            }
            assert_eq!(
                declared.len(),
                MODES.len(),
                "{shader} declares a mode number twice"
            );
        }
    }

    /// The shader side and the Rust side number every mode alike: the shared
    /// module declares all of them, and each pipeline text that carries one
    /// (the advanced-blend composite carries all, since it dispatches every
    /// mode) has the number `blend_mode_number` puts in its uniform.
    #[test]
    fn every_blend_mode_has_one_number_in_wgsl_and_rust() {
        assert_numbers_match("blend_math.wgsl", crate::shaders::BLEND_MATH, true);
        assert_numbers_match("ADVANCED_BLEND", crate::shaders::ADVANCED_BLEND, true);
        let mut carriers = 0;
        for (name, text) in crate::shaders::TEXTS {
            if text.contains("const BLEND_") {
                carriers += 1;
                assert_numbers_match(name, text, false);
            }
        }
        assert!(
            carriers >= 3,
            "the advanced-blend, mode-filter and portable-coverage shaders carry mode numbers, found {carriers}"
        );
    }

    /// The declaration order `as u32` reads is the order of [`MODES`], which
    /// the shader's numbers follow.
    #[test]
    fn a_blend_mode_number_is_its_declaration_index() {
        for (index, mode) in MODES.into_iter().enumerate() {
            assert_eq!(
                blend_mode_number(mode),
                u32::try_from(index).expect("29 modes fit in u32"),
                "{mode:?}"
            );
        }
    }
}
