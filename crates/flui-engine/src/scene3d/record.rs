//! Record-time capture of `DrawOp::Spatial` (`Scene3d` and `SpatialScene2d`),
//! pre-recording live 2D `DisplayList` textures and `ProjectedCard2d` pictures.

use std::sync::Arc;

use flui_painting::spatial3d::{Card2dContent, ProjectedCard2d, Surface2dSource};

use super::{RecordedSubSurface, SpatialOp, SpatialPayload};

/// Records `DrawOp::Spatial` on [`crate::painter::FramePainter`], pre-recording
/// any live 2D `DisplayList` textures or `ProjectedCard2d` pictures (and custom
/// `FragmentShader` overlays) into self-contained [`RecordedSubSurface`]s.
pub(crate) fn record_spatial_draw(
    painter: &mut crate::painter::FramePainter,
    dst: flui_foundation::geometry::Rect<f64>,
    spatial: &flui_painting::SpatialPlacement,
) {
    if !dst.left().is_finite()
        || !dst.top().is_finite()
        || !dst.width().is_finite()
        || !dst.height().is_finite()
        || dst.width() <= 0.0
        || dst.height() <= 0.0
    {
        return;
    }

    let ctm = painter.current_transform_matrix();
    let p00 = ctm.transform_point(dst.left(), dst.top());
    let p10 = ctm.transform_point(dst.right(), dst.top());
    let p01 = ctm.transform_point(dst.left(), dst.bottom());
    if !p00.0.is_finite()
        || !p00.1.is_finite()
        || !p10.0.is_finite()
        || !p10.1.is_finite()
        || !p01.0.is_finite()
        || !p01.1.is_finite()
    {
        return;
    }
    let axis_x = [p10.0 - p00.0, p10.1 - p00.1];
    let axis_y = [p01.0 - p00.0, p01.1 - p00.1];
    let len_x = axis_x[0].hypot(axis_x[1]);
    let len_y = axis_y[0].hypot(axis_y[1]);
    if !len_x.is_finite() || !len_y.is_finite() || len_x <= 1e-6 || len_y <= 1e-6 {
        return;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped positive pixel bounds"
    )]
    let px_w = len_x.round().clamp(1.0, 4096.0) as u32;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped positive pixel bounds"
    )]
    let px_h = len_y.round().clamp(1.0, 4096.0) as u32;

    #[expect(
        clippy::cast_possible_truncation,
        reason = "validated finite device quad coordinates"
    )]
    let origin_and_x = [
        p00.0 as f32,
        p00.1 as f32,
        axis_x[0] as f32,
        axis_x[1] as f32,
    ];
    #[expect(
        clippy::cast_possible_truncation,
        reason = "validated finite device quad coordinates"
    )]
    let axis_y_f32 = [axis_y[0] as f32, axis_y[1] as f32];
    if origin_and_x
        .iter()
        .chain(&axis_y_f32)
        .any(|v| !v.is_finite())
    {
        return;
    }

    let payload = match spatial {
        flui_painting::SpatialPlacement::Scene3d(scene) => {
            if !scene.is_finite() {
                return;
            }
            let mut live_surfaces = Vec::with_capacity(scene.instances().len());
            for inst in scene.instances() {
                let sub = match &inst.material.base_color_texture {
                    Some(Surface2dSource::DisplayList {
                        list,
                        width,
                        height,
                        background,
                    }) => Some(painter.record_isolated_2d_surface(
                        list,
                        (*width).clamp(1, 4096),
                        (*height).clamp(1, 4096),
                        *background,
                        None,
                    )),
                    _ => None,
                };
                live_surfaces.push(sub);
            }
            SpatialPayload::Scene3d {
                scene: Arc::clone(scene),
                live_surfaces,
            }
        }
        flui_painting::SpatialPlacement::Spatial2d(group) => {
            if !group.is_finite() || group.cards().is_empty() {
                return;
            }
            let scale_x = (f64::from(px_w) / dst.width()).clamp(0.25, 8.0);
            let scale_y = (f64::from(px_h) / dst.height()).clamp(0.25, 8.0);
            let mut card_surfaces = Vec::with_capacity(group.cards().len());
            for card in group.cards() {
                let sub = record_card_2d_surface(painter, card, scale_x, scale_y);
                card_surfaces.push(sub);
            }
            SpatialPayload::Spatial2d {
                group: Arc::clone(group),
                card_surfaces,
            }
        }
    };

    painter.emit_spatial_op(SpatialOp {
        payload,
        origin_and_x,
        axis_y: axis_y_f32,
        viewport_px: (px_w, px_h),
        logical_size: (dst.width(), dst.height()),
        opacity: 1.0,
        scissor: None,
        clip: None,
        attachment_to_root: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    });
}

fn record_card_2d_surface(
    painter: &mut crate::painter::FramePainter,
    card: &ProjectedCard2d,
    scale_x: f64,
    scale_y: f64,
) -> Option<RecordedSubSurface> {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped positive pixel bounds"
    )]
    let cw = (card.width * scale_x).round().clamp(1.0, 4096.0) as u32;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped positive pixel bounds"
    )]
    let ch = (card.height * scale_y).round().clamp(1.0, 4096.0) as u32;

    match (&card.content, &card.custom_shader) {
        (Card2dContent::Picture { list, background }, custom_shader) => Some(
            painter.record_isolated_2d_surface(list, cw, ch, *background, custom_shader.as_ref()),
        ),
        (Card2dContent::Image(img), Some(shader)) => {
            let mut c = flui_painting::Canvas::new();
            c.draw_image(
                img.clone(),
                flui_foundation::geometry::Rect::from_xywh(0.0, 0.0, card.width, card.height),
                None,
            );
            let dl = c.finish();
            Some(painter.record_isolated_2d_surface(
                &dl,
                cw,
                ch,
                flui_painting::styling::Color::TRANSPARENT,
                Some(shader),
            ))
        }
        _ => None,
    }
}
