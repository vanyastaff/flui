//! The split-sum DFG table a scene's image-based specular light reads
//! (ADR-0435 §3; Karis, "Real Shading in Unreal Engine 4", 2013).
//!
//! Texel `(column, row)` holds the scale `A` and bias `B` of `F0` in
//! `∫ BRDF cosθ = F0·A + B` for `n·v = (column + 0.5) / DFG_SIZE` and
//! perceptual roughness `(row + 0.5) / DFG_SIZE`, integrated with the GGX
//! distribution and the height-correlated Smith visibility the PBR shader's
//! direct light uses. The table is precomputed in the repository
//! (`dfg_table.bin`, `Rg16Float` little-endian) and uploaded once with the
//! fallback textures, so no frame integrates it;
//! `the_dfg_table_is_the_split_sum_integral` checks it against a fresh
//! integration and `FLUI_OVERWRITE=1` restates it.

/// Texels along each axis of the table.
pub(super) const DFG_SIZE: u32 = 32;

/// `DFG_SIZE²` texels of two little-endian `f16` channels.
static DFG_TABLE: &[u8; (DFG_SIZE * DFG_SIZE * 4) as usize] = include_bytes!("dfg_table.bin");

/// Creates and fills the table's texture.
pub(super) fn create_dfg_texture(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::Texture {
    let size = wgpu::Extent3d {
        width: DFG_SIZE,
        height: DFG_SIZE,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("FLUI Scene3d DFG Table"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rg16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        DFG_TABLE,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(DFG_SIZE * 4),
            rows_per_image: Some(DFG_SIZE),
        },
        size,
    );
    texture
}

/// The table's `(A, B)` at `n·v` and perceptual roughness, bilinear between
/// texel centres and clamped at the edges, as the shader's sampler reads it.
#[cfg(test)]
pub(crate) fn sample_dfg(n_dot_v: f32, roughness: f32) -> [f32; 2] {
    let texel = |column: u32, row: u32| -> [f32; 2] {
        let at = ((row * DFG_SIZE + column) * 4) as usize;
        let channel = |offset: usize| {
            f32_from_f16(u16::from_le_bytes([
                DFG_TABLE[at + offset],
                DFG_TABLE[at + offset + 1],
            ]))
        };
        [channel(0), channel(2)]
    };
    #[expect(clippy::cast_precision_loss, reason = "the table is 32 texels wide")]
    let last = (DFG_SIZE - 1) as f32;
    let axis = |coordinate: f32| {
        #[expect(clippy::cast_precision_loss, reason = "the table is 32 texels wide")]
        let position = (coordinate * DFG_SIZE as f32 - 0.5).clamp(0.0, last);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "position is clamped to 0..=31"
        )]
        let low = position.floor() as u32;
        (low, (low + 1).min(DFG_SIZE - 1), position.fract())
    };
    let (c0, c1, fx) = axis(n_dot_v);
    let (r0, r1, fy) = axis(roughness);
    let lerp =
        |a: [f32; 2], b: [f32; 2], t: f32| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
    lerp(
        lerp(texel(c0, r0), texel(c1, r0), fx),
        lerp(texel(c0, r1), texel(c1, r1), fx),
        fy,
    )
}

#[cfg(test)]
fn f32_from_f16(bits: u16) -> f32 {
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    let exponent = i32::from((bits >> 10) & 0x1f);
    let mantissa = f32::from(bits & 0x3ff);
    let magnitude = if exponent == 0 {
        mantissa * (-24.0_f32).exp2()
    } else {
        #[expect(clippy::cast_precision_loss, reason = "a 5-bit exponent")]
        let scale = ((exponent - 15) as f32).exp2();
        (1.0 + mantissa / 1024.0) * scale
    };
    sign * magnitude
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Importance samples per texel; the integral settles below the table's
    /// `f16` precision well before it.
    const SAMPLES: u32 = 1024;

    /// The `f16` bits nearest `value`, ties to even.
    fn f16_bits(value: f32) -> u16 {
        let bits = value.to_bits();
        let sign = ((bits >> 16) & 0x8000) as u16;
        #[expect(clippy::cast_possible_wrap, reason = "an 8-bit exponent")]
        let exponent = ((bits >> 23) & 0xff) as i32 - 127 + 15;
        let mantissa = bits & 0x7f_ffff;
        let round = |kept: u32, rest: u32, halfway: u32| {
            kept + u32::from(rest > halfway || (rest == halfway && kept & 1 == 1))
        };
        if exponent >= 31 {
            return sign | 0x7c00;
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a rounded f16 magnitude fits 15 bits"
        )]
        if exponent <= 0 {
            if exponent < -10 {
                return sign;
            }
            #[expect(clippy::cast_sign_loss, reason = "exponent is in -10..=0")]
            let shift = (14 - exponent) as u32;
            let full = mantissa | 0x80_0000;
            let kept = full >> shift;
            let rest = full & ((1 << shift) - 1);
            sign | round(kept, rest, 1 << (shift - 1)) as u16
        } else {
            #[expect(clippy::cast_sign_loss, reason = "exponent is in 1..=30")]
            let kept = ((exponent as u32) << 10) | (mantissa >> 13);
            sign | round(kept, mantissa & 0x1fff, 0x1000) as u16
        }
    }

    fn radical_inverse(index: u32) -> f64 {
        f64::from(index.reverse_bits()) / 4_294_967_296.0
    }

    /// The shader's `vSmithGgxCorrelated`.
    fn visibility(n_dot_v: f64, n_dot_l: f64, alpha: f64) -> f64 {
        let a2 = alpha * alpha;
        let gv = n_dot_l * (n_dot_v * n_dot_v * (1.0 - a2) + a2).sqrt();
        let gl = n_dot_v * (n_dot_l * n_dot_l * (1.0 - a2) + a2).sqrt();
        0.5 / (gv + gl).max(1e-6)
    }

    /// `(A, B)` by importance sampling the GGX half vector: each sample's
    /// `D·V·F·cosθ` over its pdf `D·(n·h) / (4·(v·h))` leaves
    /// `4·V·(n·l)·(v·h) / (n·h)` times `F`, split into `F0` and its bias.
    fn integrate(n_dot_v: f64, roughness: f64) -> [f64; 2] {
        let alpha = roughness * roughness;
        let a2 = alpha * alpha;
        let view = [(1.0 - n_dot_v * n_dot_v).sqrt(), 0.0, n_dot_v];
        let (mut scale, mut bias) = (0.0, 0.0);
        for index in 0..SAMPLES {
            let u = (f64::from(index) + 0.5) / f64::from(SAMPLES);
            let v = radical_inverse(index);
            let phi = std::f64::consts::TAU * u;
            let cos_theta = ((1.0 - v) / (1.0 + (a2 - 1.0) * v)).sqrt();
            let sin_theta = (1.0 - cos_theta * cos_theta).max(0.0).sqrt();
            let half = [sin_theta * phi.cos(), sin_theta * phi.sin(), cos_theta];
            let v_dot_h = view[0] * half[0] + view[1] * half[1] + view[2] * half[2];
            let n_dot_l = 2.0 * v_dot_h * half[2] - view[2];
            if n_dot_l > 0.0 && v_dot_h > 0.0 {
                let weighted =
                    visibility(n_dot_v, n_dot_l, alpha) * 4.0 * n_dot_l * v_dot_h / half[2];
                let fresnel = (1.0 - v_dot_h).powi(5);
                scale += (1.0 - fresnel) * weighted;
                bias += fresnel * weighted;
            }
        }
        [scale / f64::from(SAMPLES), bias / f64::from(SAMPLES)]
    }

    /// Every texel of the checked-in table is the split-sum integral at its
    /// centre to within `f16` rounding; `FLUI_OVERWRITE=1` restates the file
    /// from the integration. Rough texels also match a second integration
    /// over a uniform grid of light directions.
    #[test]
    fn the_dfg_table_is_the_split_sum_integral() {
        let mut fresh = Vec::with_capacity(DFG_TABLE.len());
        for row in 0..DFG_SIZE {
            for column in 0..DFG_SIZE {
                let at = |index: u32| (f64::from(index) + 0.5) / f64::from(DFG_SIZE);
                #[expect(clippy::cast_possible_truncation, reason = "the table stores f16")]
                let [scale, bias] = integrate(at(column), at(row)).map(|value| value as f32);
                fresh.extend_from_slice(&f16_bits(scale).to_le_bytes());
                fresh.extend_from_slice(&f16_bits(bias).to_le_bytes());
            }
        }
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/replay/scene3d/dfg_table.bin"
        );
        if std::env::var_os("FLUI_OVERWRITE").is_some_and(|value| value == "1") {
            std::fs::write(path, &fresh).expect("the table file is writable");
            return;
        }
        assert!(
            std::fs::read(path).is_ok_and(|file| file == DFG_TABLE),
            "`FLUI_OVERWRITE=1` writes {path}, which is not the table the crate includes"
        );
        for (index, (stored, integrated)) in DFG_TABLE
            .as_chunks::<2>()
            .0
            .iter()
            .zip(fresh.as_chunks::<2>().0)
            .enumerate()
        {
            let stored = f32_from_f16(u16::from_le_bytes(*stored));
            let integrated = f32_from_f16(u16::from_le_bytes(*integrated));
            assert!(
                (stored - integrated).abs() <= 2e-3,
                "texel {} channel {}: {stored} against {integrated}; \
                 `FLUI_OVERWRITE=1` restates the table",
                index / 2,
                index % 2
            );
        }
        // A smooth surface seen head on reflects all it receives.
        let [smooth_scale, smooth_bias] = sample_dfg(1.0, 0.04);
        assert!(smooth_scale + smooth_bias > 0.97);
        // Rough texels against a second integration that shares no sampling
        // with the first: the full BRDF over a uniform grid of light
        // directions.
        for (column, row) in [(31, 31), (5, 31), (16, 20)] {
            let at = |index: u32| (f64::from(index) + 0.5) / f64::from(DFG_SIZE);
            let uniform = integrate_uniform(at(column), at(row));
            let texel = (row * DFG_SIZE + column) as usize * 4;
            for (channel, want) in uniform.into_iter().enumerate() {
                let stored = f64::from(f32_from_f16(u16::from_le_bytes([
                    DFG_TABLE[texel + channel * 2],
                    DFG_TABLE[texel + channel * 2 + 1],
                ])));
                assert!(
                    (stored - want).abs() < 0.01,
                    "texel ({column}, {row}) channel {channel}: {stored} against {want}"
                );
            }
        }
    }

    /// `(A, B)` as `∫ D·V·F·(n·l) dω` over a uniform grid in `cos θ` and `φ`
    /// of the light direction; converges only where the lobe is wide.
    fn integrate_uniform(n_dot_v: f64, roughness: f64) -> [f64; 2] {
        const STEPS: u32 = 512;
        let alpha = roughness * roughness;
        let a2 = alpha * alpha;
        let view = [(1.0 - n_dot_v * n_dot_v).sqrt(), 0.0, n_dot_v];
        let d_omega = std::f64::consts::TAU / f64::from(STEPS * STEPS);
        let (mut scale, mut bias) = (0.0, 0.0);
        for i in 0..STEPS {
            let n_dot_l = (f64::from(i) + 0.5) / f64::from(STEPS);
            let sin_l = (1.0 - n_dot_l * n_dot_l).sqrt();
            for j in 0..STEPS {
                let phi = std::f64::consts::TAU * (f64::from(j) + 0.5) / f64::from(STEPS);
                let light = [sin_l * phi.cos(), sin_l * phi.sin(), n_dot_l];
                let sum = [view[0] + light[0], view[1] + light[1], view[2] + light[2]];
                let length = (sum[0] * sum[0] + sum[1] * sum[1] + sum[2] * sum[2]).sqrt();
                let n_dot_h = sum[2] / length;
                let v_dot_h = (view[0] * sum[0] + view[2] * sum[2]) / length;
                let denominator = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
                let distribution = a2 / (std::f64::consts::PI * denominator * denominator);
                let weighted =
                    distribution * visibility(n_dot_v, n_dot_l, alpha) * n_dot_l * d_omega;
                let fresnel = (1.0 - v_dot_h).powi(5);
                scale += (1.0 - fresnel) * weighted;
                bias += fresnel * weighted;
            }
        }
        [scale, bias]
    }

    #[test]
    fn f16_round_trips_the_table_range() {
        for value in [0.0_f32, 1e-6, 0.000_061, 0.25, 0.5, 0.999, 1.0, 1.5] {
            let back = f32_from_f16(f16_bits(value));
            assert!(
                (back - value).abs() <= value * 1e-3 + 6e-8,
                "{value} -> {back}"
            );
        }
    }
}
