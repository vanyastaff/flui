//! Shader-mask admission and recording (`begin_shader_mask` / `end_shader_mask`)
//! for [`FramePainter`].

use flui_foundation::geometry::Rect;
use flui_painting::paint::{BlendMode, Clip, Paint, Shader};

use super::FramePainter;
use crate::{
    error::GeometryError,
    record::{
        batches::MAX_GRADIENT_STOPS, clip_geometry::ValidatedAffine, command_ir::RecordError,
    },
};

/// Admit only shader semantics represented by the current gradient lowerer.
fn supported_mask_shader(shader: &Shader) -> bool {
    let (shader, _) = shader.unwrap_color_space();
    let packed = |value: f64| {
        value.is_finite() && (value as f32).is_finite() && (value == 0.0 || value as f32 != 0.0)
    };
    let parameters_valid = match shader {
        Shader::LinearGradient { from, to, .. } => [
            from.dx,
            from.dy,
            to.dx,
            to.dy,
            to.dx - from.dx,
            to.dy - from.dy,
        ]
        .into_iter()
        .all(packed),
        Shader::RadialGradient {
            center,
            radius,
            focal,
            focal_radius,
            ..
        } => {
            let f = focal.unwrap_or(*center);
            let r0 = focal_radius.unwrap_or(0.0);
            *radius >= 0.0
                && r0 >= 0.0
                && !(f == *center && r0 == *radius && r0 != 0.0)
                && [center.dx, center.dy, *radius, f.dx, f.dy, r0]
                    .into_iter()
                    .all(packed)
        }
        Shader::SweepGradient {
            center,
            start_angle,
            end_angle,
            ..
        } => {
            [
                center.dx,
                center.dy,
                *start_angle,
                *end_angle,
                end_angle - start_angle,
            ]
            .into_iter()
            .all(packed)
                && (*end_angle as f32 - *start_angle as f32).is_finite()
        }
        _ => true,
    };
    if !parameters_valid {
        return false;
    }
    let (colors, stops) = match shader {
        Shader::Solid { .. } => return true,
        Shader::LinearGradient { colors, stops, .. }
        | Shader::SweepGradient { colors, stops, .. }
        | Shader::RadialGradient { colors, stops, .. } => (colors, stops),
        _ => return false,
    };
    if colors.is_empty() || colors.len() > MAX_GRADIENT_STOPS {
        return false;
    }
    let mut previous = f32::NEG_INFINITY;
    for index in 0..colors.len() {
        let position = stops
            .as_ref()
            .and_then(|values| values.get(index))
            .map_or_else(
                || index as f32 / colors.len().saturating_sub(1).max(1) as f32,
                |value| *value as f32,
            );
        if !position.is_finite() {
            return false;
        }
        let position = position.clamp(0.0, 1.0);
        if position < previous {
            return false;
        }
        previous = position;
    }
    true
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
        shader: &Shader,
        blend: BlendMode,
    ) -> crate::Result<()> {
        let result = (|| {
            self.recording_result()?;
            let matrix = glam::DMat4::from_cols_array(&self.current_transform_matrix().m);
            let affine = ValidatedAffine::try_new(matrix)?;
            if affine.is_empty() {
                return Ok(());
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
                    Paint::fill(flui_painting::styling::Color::WHITE).with_shader(shader.clone())
                }
                _ => return Err(crate::Error::UnsupportedMaskShader),
            }
            .with_anti_alias(false)
            .with_blend_mode(blend);
            self.draw_rect(source_bounds, &paint);
            Ok(())
        })();
        self.restore_layer();
        self.restore();
        result
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::Offset;
    use flui_painting::{
        paint::{GradientColorSpace, Shader, TileMode},
        styling::Color,
    };

    use super::supported_mask_shader;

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
        assert!(supported_mask_shader(&Shader::InColorSpace {
            shader: Box::new(Shader::SweepGradient {
                center: Offset::new(50.0, 50.0),
                colors: vec![Color::BLACK, Color::WHITE],
                stops: Some(vec![0.0, 1.0]),
                tile_mode: TileMode::Clamp,
                start_angle: 0.0,
                end_angle: std::f64::consts::TAU,
            }),
            color_space: GradientColorSpace::Oklab,
        }));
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
        let mask_shader = Shader::InColorSpace {
            shader: Box::new(Shader::linear_gradient(
                Offset::ZERO,
                Offset::new(64.0, 0.0),
                vec![Color::TRANSPARENT, Color::WHITE],
                Some(vec![0.0, 1.0]),
                TileMode::Clamp,
            )),
            color_space: GradientColorSpace::Oklab,
        };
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
            .end_shader_mask(&mask_shader, BlendMode::DstIn)
            .expect("end_shader_mask must unwrap InColorSpace gradient");
    }
}
