//! Skia's correcting table for glyph coverage (ADR-0471 §1).
//!
//! FLUI blends in sRGB encoding (ADR-0256 §3), where a coverage `c` lands as
//! `c` of the way between the encoded background and the encoded text, not
//! `c` of the way in light: dark text on a light background reads heavy and
//! light text on a dark one thin. Each row of the table is the coverage that,
//! blended in encoded space, lands where the linear-light blend of the text
//! over its luminance-opposite background does, with Skia's contrast boost
//! scaled by that background's linear luminance: Skia's
//! `SkTMaskGamma_build_correcting_lut` (`src/core/SkMaskGamma.cpp`) for an
//! sRGB paint and device (`SK_GAMMA_EXPONENT` 0) and contrast 0.5
//! (`SK_GAMMA_CONTRAST`), one row per three-bit text luminance.
//!
//! The glyph shaders read the table through `glyph_coverage` in
//! `shaders/include/glyph_coverage.wgsl`, which picks the row from the
//! instance's colour: the mask atlas stays independent of the text's colour.

/// Skia's correcting table: 8 text-luminance rows of 256 coverage entries.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct CoverageTable([[u8; 256]; CoverageTable::ROWS]);

impl CoverageTable {
    /// The text-luminance rows: Skia's three luminance bits.
    pub(crate) const ROWS: usize = 8;

    /// Skia's default contrast boost, `SK_GAMMA_CONTRAST`.
    const CONTRAST: f32 = 0.5;

    /// Built with gamma sRGB and contrast 0.5, Skia's defaults.
    pub(crate) fn skia_default() -> Self {
        let mut rows = [[0; 256]; Self::ROWS];
        for (index, row) in rows.iter_mut().enumerate() {
            *row = correcting_row(row_luminance(index), Self::CONTRAST);
        }
        Self(rows)
    }

    /// The table that changes nothing: every row maps coverage to itself.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn linear() -> Self {
        let mut row = [0; 256];
        for (coverage, entry) in (0..=u8::MAX).zip(row.iter_mut()) {
            *entry = coverage;
        }
        Self([row; Self::ROWS])
    }

    /// Row `index`, for text whose luminance falls in that eighth.
    #[cfg(test)]
    pub(crate) fn row(&self, index: usize) -> &[u8; 256] {
        &self.0[index]
    }

    /// The table as the `R8Unorm` texture of 256 by [`Self::ROWS`] texels
    /// the glyph pipelines bind.
    pub(crate) fn create_texture(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> wgpu::Texture {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Glyph Coverage Table"),
            size: Self::EXTENT,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        self.write(queue, &texture);
        texture
    }

    /// Writes the table over `texture`, one [`Self::create_texture`] made.
    pub(crate) fn write(&self, queue: &wgpu::Queue, texture: &wgpu::Texture) {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            self.0.as_flattened(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(Self::ROWS as u32),
            },
            Self::EXTENT,
        );
    }

    const EXTENT: wgpu::Extent3d = wgpu::Extent3d {
        width: 256,
        height: Self::ROWS as u32,
        depth_or_array_layers: 1,
    };
}

/// The luminance row `index` stands for: Skia's `sk_t_scale255<3>`, the three
/// bits repeated through the byte, so row 0 is 0 and row 7 is 255.
fn row_luminance(index: usize) -> u8 {
    let bits = u8::try_from(index).expect("BUG: a coverage row index is below 8");
    (bits << 5) | (bits << 2) | (bits >> 1)
}

/// One row: Skia's `SkTMaskGamma_build_correcting_lut` for text of encoded
/// luminance `luminance` over its opposite, `1 - luminance`.
fn correcting_row(luminance: u8, contrast: f32) -> [u8; 256] {
    let src = f32::from(luminance) / 255.0;
    let linear_src = srgb_to_linear(src);
    // Skia guesses the background as the perceptual opposite of the text.
    let dst = 1.0 - src;
    let linear_dst = srgb_to_linear(dst);
    // The boost tapers to nothing as the background darkens.
    let contrast = contrast * linear_dst;
    let mut row = [0; 256];
    for (index, entry) in (0..=u8::MAX).zip(row.iter_mut()) {
        let raw = f32::from(index) / 255.0;
        let boosted = raw + (1.0 - raw) * contrast * raw;
        // Close to mid-grey the blend cannot be undone stably: Skia keeps the
        // boosted coverage there.
        let corrected = if (src - dst).abs() < 1.0 / 256.0 {
            boosted
        } else {
            let linear_out = linear_src * boosted + (1.0 - boosted) * linear_dst;
            (linear_to_srgb(linear_out) - dst) / (src - dst)
        };
        *entry = to_code(corrected);
    }
    row
}

/// `value` in `0.0..=1.0` as the nearest byte, Skia's `sk_float_round2int`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to 0..=255 before the cast"
)]
fn to_code(value: f32) -> u8 {
    (255.0 * value + 0.5).floor().clamp(0.0, 255.0) as u8
}

/// The sRGB decoding, Skia's `SkSRGBColorSpaceLuminance::toLuma`.
fn srgb_to_linear(encoded: f32) -> f32 {
    if encoded <= 0.04045 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    }
}

/// The sRGB encoding, Skia's `SkSRGBColorSpaceLuminance::fromLuma`.
fn linear_to_srgb(linear: f32) -> f32 {
    if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
}

#[cfg(test)]
mod tests {
    use super::CoverageTable;

    /// Skia's `SkTMaskGamma_build_correcting_lut` entry for coverage `index`
    /// of text at encoded luminance `luminance`, gamma sRGB and contrast 0.5,
    /// written out again in `f64` from Skia's source rather than read from the
    /// table's code.
    fn skia_entry(luminance: u8, index: u8) -> u8 {
        fn to_luma(v: f64) -> f64 {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        }
        fn from_luma(v: f64) -> f64 {
            if v <= 0.003_130_8 {
                v * 12.92
            } else {
                1.055 * v.powf(1.0 / 2.4) - 0.055
            }
        }
        let src = f64::from(luminance) / 255.0;
        let lin_src = to_luma(src);
        let dst = 1.0 - src;
        let lin_dst = to_luma(dst);
        let adjusted_contrast = 0.5 * lin_dst;
        let raw_srca = f64::from(index) / 255.0;
        let srca = raw_srca + ((1.0 - raw_srca) * adjusted_contrast * raw_srca);
        let result = if (src - dst).abs() < 1.0 / 256.0 {
            srca
        } else {
            let dsta = 1.0 - srca;
            let lin_out = lin_src * srca + dsta * lin_dst;
            let out = from_luma(lin_out);
            (out - dst) / (src - dst)
        };
        let code = (255.0 * result + 0.5).floor();
        assert!((0.0..=255.0).contains(&code), "Skia's entry is a byte");
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked to be a byte above"
        )]
        let code = code as u8;
        code
    }

    /// The luminance Skia's `SkTMaskGamma` builds row `index` for:
    /// `sk_t_scale255<3>`, by its definition for three bits.
    fn skia_row_luminance(index: u8) -> u8 {
        [0, 36, 73, 109, 146, 182, 219, 255][usize::from(index)]
    }

    /// Entries at coverage 0, 64, 128, 192 and 255 of rows 0, 3 and 7 equal
    /// Skia's formula, within one code; the rows away from the ends move
    /// coverage, so the check is not of an identity.
    #[test]
    fn coverage_table_matches_skia_at_sampled_points() {
        let table = CoverageTable::skia_default();
        for row in [0u8, 3, 7] {
            for coverage in [0u8, 64, 128, 192, 255] {
                let got = table.row(usize::from(row))[usize::from(coverage)];
                let want = skia_entry(skia_row_luminance(row), coverage);
                assert!(
                    got.abs_diff(want) <= 1,
                    "row {row}, coverage {coverage}: table {got}, Skia {want}"
                );
            }
        }
        // Black text thins its edge in encoded space, white text widens it.
        assert!(
            table.row(0)[128] < 120,
            "row 0 at 128: {}",
            table.row(0)[128]
        );
        assert!(
            table.row(7)[128] > 160,
            "row 7 at 128: {}",
            table.row(7)[128]
        );
    }

    /// What the glyph shaders' `glyph_coverage` answers for each
    /// `(coverage, r, g, b)` of `inputs`, reading `table`.
    #[cfg(feature = "testing")]
    fn shader_coverage(table: &CoverageTable, inputs: &[[f32; 4]]) -> Vec<f32> {
        let (device, queue) = crate::tests::support::test_device_and_queue("Glyph Coverage Probe");
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0513 §1: the test asks the glyph shaders from a compute pipeline of its own"
        )]
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("glyph coverage probe"),
            source: wgpu::ShaderSource::Wgsl(crate::shaders::GLYPH_COVERAGE_PROBE.wgsl()),
        });
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0513 §1: the test asks the glyph shaders from a compute pipeline of its own"
        )]
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("glyph coverage probe"),
            layout: None,
            module: &module,
            entry_point: Some("probe"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let input_bytes: &[u8] = bytemuck::cast_slice(inputs);
        let input = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("probe inputs"),
            size: input_bytes.len() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&input, 0, input_bytes);
        let output_size = (inputs.len() * size_of::<f32>()) as u64;
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("probe outputs"),
            size: output_size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("probe staging"),
            size: output_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let texture = table.create_texture(&device, &queue);
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let buffers = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("probe buffers"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: input.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: output.as_entire_binding(),
                },
            ],
        });
        let table_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("probe table"),
            layout: &pipeline.get_bind_group_layout(1),
            entries: &[wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("probe"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &buffers, &[]);
            pass.set_bind_group(1, &table_group, &[]);
            let groups = u32::try_from(inputs.len().div_ceil(64)).expect("a small probe");
            pass.dispatch_workgroups(groups, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &staging, 0, output_size);
        let submitted = queue.submit([encoder.finish()]);
        crate::device::readback::map_for_read(&device, staging.slice(..), submitted)
            .unwrap_or_else(|error| panic!("the probe could not map its staging buffer: {error}"));
        let mapped = staging
            .slice(..)
            .get_mapped_range()
            .expect("the staging buffer is mapped");
        let values = bytemuck::cast_slice::<u8, f32>(&mapped).to_vec();
        drop(mapped);
        staging.unmap();
        values
    }

    /// The Rec. 709 luma of an encoded colour as a byte, by its definition.
    #[cfg(feature = "testing")]
    fn luma_byte(rgb: [f32; 3]) -> f32 {
        255.0 * (0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2])
    }

    /// A text colour outside sRGB (ADR-0470) picks its row by the luma of
    /// its extended channels, clamped afterwards: a Display P3 green, whose
    /// red and blue lie below zero, reads row 4, not the row 5 its clamped
    /// channels would give, and a P3 white brighter than sRGB's reads row 7.
    /// Each answer is the table's entry for that row, at every sampled
    /// coverage, and an sRGB grey reads its own row.
    #[cfg(feature = "testing")]
    #[test]
    fn extended_text_colour_clamps_its_luminance() {
        use flui_painting::styling::Color;

        let rgb = |color: Color| {
            let [r, g, b, _] = color.to_rgba_f32_array();
            [r, g, b]
        };
        let p3_green = rgb(Color::display_p3(0.0, 1.0, 0.0, 1.0));
        let p3_bright = rgb(Color::display_p3(1.25, 1.25, 1.25, 1.0));
        let grey = rgb(Color::rgb(80, 80, 80));
        // The rows the colours stand for, worked from their channels here.
        let clamped_green = p3_green.map(|channel| channel.clamp(0.0, 1.0));
        assert!(
            (luma_byte(p3_green).round() as u32) >> 5 == 4
                && (luma_byte(clamped_green).round() as u32) >> 5 == 5,
            "precondition: P3 green is row 4 by its own channels and row 5 by clamped ones, \
             {p3_green:?}"
        );
        assert!(
            luma_byte(p3_bright) > 255.0,
            "precondition: {p3_bright:?} is brighter than white"
        );
        let rows = [
            ("P3 green", p3_green, 4),
            ("P3 bright white", p3_bright, 7),
            ("grey", grey, 2),
        ];

        let table = CoverageTable::skia_default();
        let coverages = [0u8, 32, 64, 128, 192, 224, 255];
        let mut inputs = Vec::new();
        for (_, colour, _) in rows {
            for coverage in coverages {
                inputs.push([f32::from(coverage) / 255.0, colour[0], colour[1], colour[2]]);
            }
        }
        let answers = shader_coverage(&table, &inputs);
        let mut failed = Vec::new();
        for (index, (name, _, row)) in rows.into_iter().enumerate() {
            for (offset, coverage) in coverages.into_iter().enumerate() {
                let got = answers[index * coverages.len() + offset] * 255.0;
                let want = f32::from(table.row(row)[usize::from(coverage)]);
                if (got - want).abs() > 0.5 {
                    failed.push(format!(
                        "{name} at coverage {coverage}: shader {got}, row {row} {want}"
                    ));
                }
            }
        }
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }

    /// A coverage between two of the table's entries, as a distance field's
    /// ramp and a resampled mask give, reads the straight line between them:
    /// a quarter and a half of the way from entry `k` to entry `k + 1` of a
    /// grey's row answers that share of their difference, within a tenth of
    /// a code.
    #[cfg(feature = "testing")]
    #[test]
    fn coverage_between_entries_reads_between_them() {
        use flui_painting::styling::Color;

        let [r, g, b, _] = Color::rgb(80, 80, 80).to_rgba_f32_array();
        let table = CoverageTable::skia_default();
        let row = table.row(2);
        let samples: Vec<(usize, f32)> = [8_usize, 40, 100, 180]
            .into_iter()
            .flat_map(|entry| [(entry, 0.25), (entry, 0.5)])
            .collect();
        let stepping = samples
            .iter()
            .filter(|(entry, _)| row[entry + 1] != row[*entry])
            .count();
        assert!(
            stepping >= 6,
            "precondition: most sampled entries differ from the next, {stepping} do"
        );
        let inputs: Vec<[f32; 4]> = samples
            .iter()
            .map(|&(entry, share)| [(entry as f32 + share) / 255.0, r, g, b])
            .collect();
        let answers = shader_coverage(&table, &inputs);
        let mut failed = Vec::new();
        for (&(entry, share), answer) in samples.iter().zip(answers) {
            let (below, above) = (f32::from(row[entry]), f32::from(row[entry + 1]));
            let want = below + share * (above - below);
            let got = answer * 255.0;
            if (got - want).abs() > 0.1 {
                failed.push(format!(
                    "{share} of the way from entry {entry}: shader {got}, line {want}"
                ));
            }
        }
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }

    /// Every row maps no coverage to none and full coverage to full.
    #[test]
    fn coverage_table_is_identity_at_its_ends() {
        let table = CoverageTable::skia_default();
        for row in 0..CoverageTable::ROWS {
            assert_eq!(table.row(row)[0], 0, "row {row} at 0");
            assert_eq!(table.row(row)[255], 255, "row {row} at 255");
        }
    }
}
