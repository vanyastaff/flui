//! Shader-mask admission and recording (`begin_shader_mask` / `end_shader_mask`)
//! for [`FramePainter`].

use flui_foundation::geometry::Rect;
use flui_painting::paint::{BlendMode, Clip, Paint, Shader};

use super::FramePainter;
use crate::{
    error::GeometryError,
    record::{
        batches::{MAX_GRADIENT_STOPS, gradient_rule, validate_gradient_payload},
        clip_geometry::ValidatedAffine,
        command_ir::RecordError,
    },
};

/// Whether a shader mask lowers `shader`: a solid colour, or a gradient a fill
/// admits by the geometry-independent gradient rule (`gradient_rule`, up to
/// `MAX_GRADIENT_STOPS`), so a gradient a fill refuses is refused here as the
/// mask's `UnsupportedMaskShader`. Extent-dependent packing is checked in
/// `end_shader_mask` against the mask's `source_bounds`.
fn supported_mask_shader(shader: &Shader) -> bool {
    match shader.unwrap_color_space().0 {
        Shader::Solid { .. } => true,
        Shader::LinearGradient { .. }
        | Shader::RadialGradient { .. }
        | Shader::SweepGradient { .. } => {
            shader.color_count() <= MAX_GRADIENT_STOPS && gradient_rule(shader).is_ok()
        }
        Shader::Fragment(frag) => frag.is_finite(),
        _ => false,
    }
}

impl FramePainter {
    pub(crate) fn recording_result(&self) -> crate::Result<()> {
        self.current_segment.recording_result()
    }

    pub(crate) fn begin_shader_mask(
        &mut self,
        bounds: Rect<f64>,
        shader: &Shader,
    ) -> crate::Result<bool> {
        self.recording_result()?;
        if !supported_mask_shader(shader) {
            return Err(crate::Error::UnsupportedMaskShader);
        }
        if self.compositor.depth() >= 64 {
            self.current_segment
                .budget
                .record_error(RecordError::Limit {
                    resource: "effect nesting",
                    requested: 65,
                    limit: 64,
                });
            return self.recording_result().map(|()| false);
        }
        let affine = ValidatedAffine::try_new(glam::DMat4::from_cols_array(
            &self.current_transform_matrix().m,
        ))?;
        let Some(device_bounds) = affine.map_bounds(bounds)? else {
            return Ok(false);
        };
        self.save();
        self.clip_rect(bounds, Clip::AntiAlias);
        let clip = self.captured_group_clip();
        self.save_layer_clipped(clip, device_bounds);
        self.compositor.force_current_layer_isolation();
        Ok(true)
    }

    pub(crate) fn end_shader_mask(
        &mut self,
        bounds: Rect<f64>,
        shader: &Shader,
        blend: BlendMode,
    ) -> crate::Result<()> {
        let result = (|| {
            self.recording_result()?;
            if !supported_mask_shader(shader) {
                return Err(crate::Error::UnsupportedMaskShader);
            }
            let matrix = glam::DMat4::from_cols_array(&self.current_transform_matrix().m);
            let affine = ValidatedAffine::try_new(matrix)?;
            if affine.is_empty() {
                return Ok(());
            }
            if let Shader::Fragment(frag) = shader.unwrap_color_space().0 {
                // A program mask draws over the mask's bounds, not the whole
                // working viewport, so `uv` is normalised over `bounds`
                // (ADR-0467 §2).
                let paint = Paint::fill(flui_painting::styling::Color::WHITE)
                    .with_anti_alias(false)
                    .with_blend_mode(blend);
                self.draw_fragment_mask(bounds, frag, &paint);
                return self.recording_result();
            }
            let inverse = ValidatedAffine::try_new(matrix.inverse())?;
            let viewport = self.filter_desired_output().map_err(|error| match error {
                RecordError::Geometry(error) => crate::Error::InvalidGeometry(error),
                _ => crate::Error::InvalidGeometry(GeometryError::Unrepresentable {
                    context: "shader mask working domain",
                }),
            })?;
            let source_bounds =
                inverse
                    .map_bounds(viewport)?
                    .ok_or(GeometryError::Unrepresentable {
                        context: "mask source extent",
                    })?;
            let paint = match shader.unwrap_color_space().0 {
                Shader::Solid { color } => Paint::fill(*color),
                Shader::LinearGradient { .. }
                | Shader::RadialGradient { .. }
                | Shader::SweepGradient { .. } => {
                    validate_gradient_payload(shader, source_bounds)
                        .map_err(|_| crate::Error::UnsupportedMaskShader)?;
                    Paint::fill(flui_painting::styling::Color::WHITE).with_shader(shader.clone())
                }
                _ => return Err(crate::Error::UnsupportedMaskShader),
            }
            .with_anti_alias(false)
            .with_blend_mode(blend);
            self.draw_rect(source_bounds, &paint);
            self.recording_result()
        })();
        self.restore_layer();
        self.restore();
        result
    }

    fn draw_fragment_mask(
        &mut self,
        bounds: Rect<f64>,
        shader: &flui_painting::paint::FragmentShader,
        paint: &Paint,
    ) {
        let mut target = crate::record::batches::RecordTarget {
            segment: &mut self.current_segment,
            order: &mut self.draw_order,
            pool: &mut self.segment_pool,
        };
        crate::record::batches::DrawBatcher::record_fragment_mask(
            &mut target,
            &self.state,
            bounds,
            shader,
            paint,
        );
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::{Offset, Rect};
    use flui_painting::{
        paint::{GradientColorSpace, Shader, TileMode},
        styling::Color,
    };

    use super::supported_mask_shader;

    /// The mask admits a gradient by the fill's rule, so what a fill refuses
    /// the mask refuses: a sweep whose span collapses when its angles narrow
    /// to `f32`, and stops whose count is not the colour count, which the
    /// mask's own rule used to let through.
    ///
    /// Red-check: return `true` from `supported_mask_shader` for a gradient
    /// with finite angles and ordered stops, as its own rule did, and both
    /// cases are admitted.
    #[test]
    fn a_mask_refuses_the_gradients_a_fill_refuses() {
        let bounds = Rect::from_xywh(0.0, 0.0, 100.0, 100.0);
        let refused = [
            (
                "collapsed sweep span",
                Shader::sweep_gradient(
                    Offset::new(50.0, 50.0),
                    vec![Color::BLACK, Color::WHITE],
                    None,
                    TileMode::Clamp,
                    3.0,
                    3.0 + 1e-8,
                ),
            ),
            (
                "stop count other than the colour count",
                Shader::linear_gradient(
                    Offset::ZERO,
                    Offset::new(100.0, 0.0),
                    vec![Color::BLACK, Color::WHITE],
                    Some(vec![0.0]),
                    TileMode::Clamp,
                ),
            ),
        ];
        for (case, shader) in refused {
            assert!(
                crate::record::batches::validate_gradient_payload(&shader, bounds).is_err(),
                "{case}: a fill refuses it"
            );
            assert!(!supported_mask_shader(&shader), "{case}: so does the mask");
        }
    }

    #[test]
    fn supported_mask_shader_accepts_valid_gradients_and_rejects_degenerate_specs() {
        assert!(supported_mask_shader(&Shader::Solid {
            color: Color::WHITE,
        }));
        assert!(supported_mask_shader(&Shader::LinearGradient {
            from: Offset::ZERO,
            to: Offset::new(100.0, 0.0),
            colors: vec![Color::BLACK, Color::WHITE],
            stops: Some(vec![0.0, 1.0]),
            tile_mode: TileMode::Clamp,
        }));
        assert!(supported_mask_shader(&Shader::RadialGradient {
            center: Offset::new(50.0, 50.0),
            radius: 40.0,
            colors: vec![Color::BLACK, Color::WHITE],
            stops: Some(vec![0.0, 1.0]),
            tile_mode: TileMode::Clamp,
            focal: None,
            focal_radius: None,
        }));
        assert!(supported_mask_shader(
            &Shader::SweepGradient {
                center: Offset::new(50.0, 50.0),
                colors: vec![Color::BLACK, Color::WHITE],
                stops: Some(vec![0.0, 1.0]),
                tile_mode: TileMode::Clamp,
                start_angle: 0.0,
                end_angle: std::f64::consts::TAU,
            }
            .with_color_space(GradientColorSpace::Oklab)
        ));
        // Decreasing stops are rejected.
        assert!(!supported_mask_shader(&Shader::LinearGradient {
            from: Offset::ZERO,
            to: Offset::new(100.0, 0.0),
            colors: vec![Color::BLACK, Color::WHITE],
            stops: Some(vec![0.8, 0.2]),
            tile_mode: TileMode::Clamp,
        }));
        // Degenerate two-point conical gradient (`focal == center && focal_radius == radius != 0`) is rejected.
        assert!(!supported_mask_shader(&Shader::RadialGradient {
            center: Offset::new(50.0, 50.0),
            radius: 20.0,
            colors: vec![Color::BLACK, Color::WHITE],
            stops: None,
            tile_mode: TileMode::Clamp,
            focal: Some(Offset::new(50.0, 50.0)),
            focal_radius: Some(20.0),
        }));
    }

    #[cfg(feature = "testing")]
    #[test]
    fn shader_mask_round_trips_in_color_space_gradient() {
        use flui_foundation::geometry::Rect;
        use flui_painting::paint::{BlendMode, Paint};

        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let mut painter = crate::painter::FramePainter::with_shared_device(
            device,
            queue,
            wgpu::TextureFormat::Rgba8Unorm,
            (128, 128),
        );
        painter.begin_frame().expect("begin_frame");
        let mask_shader = Shader::linear_gradient(
            Offset::ZERO,
            Offset::new(64.0, 0.0),
            vec![Color::TRANSPARENT, Color::WHITE],
            Some(vec![0.0, 1.0]),
            TileMode::Clamp,
        )
        .with_color_space(GradientColorSpace::Oklab);
        assert!(supported_mask_shader(&mask_shader));
        let opened = painter
            .begin_shader_mask(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), &mask_shader)
            .expect("begin_shader_mask must accept Oklab gradient");
        assert!(opened);
        painter.draw_rect(
            Rect::from_xywh(8.0, 8.0, 32.0, 32.0),
            &Paint::fill(Color::WHITE),
        );
        painter
            .end_shader_mask(
                Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
                &mask_shader,
                BlendMode::DstIn,
            )
            .expect("end_shader_mask must unwrap InColorSpace gradient");
    }
}
