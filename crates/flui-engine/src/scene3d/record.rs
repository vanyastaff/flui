//! Record-time capture of `DrawOp::Spatial` (`Scene3d` and `CardScene3d`),
//! pre-recording live 2D `DisplayList` textures and `Card3d` pictures with
//! `Arc`-pointer deduplication.

use std::sync::Arc;

use flui_painting::scene3d::{Card3d, SurfaceContent};
use rustc_hash::FxHashMap;

use super::{IsolatedSurface, SpatialOp, SpatialPayload};

/// Key identifying an identical `(DisplayList, width, height, background)` surface
/// within one `Scene3d` or `CardScene3d` so shared `Arc<DisplayList>`s are recorded
/// and rasterized once rather than `O(N^depth)` times.
type SharedSurfaceKey = (usize, u32, u32, [u8; 4]);

/// Records `DrawOp::Spatial` on [`crate::painter::FramePainter`], pre-recording
/// any live 2D `DisplayList` textures or `Card3d` pictures into deduplicated
/// [`IsolatedSurface`]s.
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
    let max_dim = painter.device().limits().max_texture_dimension_2d.min(4096);
    let max_dim_f64 = f64::from(max_dim);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped positive pixel bounds"
    )]
    let px_w = len_x.round().clamp(1.0, max_dim_f64) as u32;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped positive pixel bounds"
    )]
    let px_h = len_y.round().clamp(1.0, max_dim_f64) as u32;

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
            let mut dedup = std::mem::take(&mut painter.batcher.spatial_dedup);
            dedup.clear();
            let mut live_surfaces: smallvec::SmallVec<[Option<IsolatedSurface>; 2]> =
                smallvec::SmallVec::new();
            let mut layer_surfaces: smallvec::SmallVec<
                [(flui_painting::scene3d::MeshSurfaceId, u16); 2],
            > = smallvec::SmallVec::new();
            let mut instance_surfaces: smallvec::SmallVec<[Option<u16>; 16]> =
                smallvec::SmallVec::with_capacity(scene.instances().len());
            for inst in scene.instances() {
                let surface_idx = match &inst.material.base_color_texture {
                    Some(SurfaceContent::Picture { list, background }) => {
                        let w = inst.material.surface_size.0.clamp(1, max_dim);
                        let h = inst.material.surface_size.1.clamp(1, max_dim);
                        let key = (
                            Arc::as_ptr(list.as_arc()) as usize,
                            w,
                            h,
                            background.to_rgba8(),
                        );
                        if let Some(&existing) = dedup.get(&key) {
                            Some(existing)
                        } else if let Ok(idx) = u16::try_from(live_surfaces.len()) {
                            let recorded =
                                painter.record_isolated_2d_surface(list, w, h, *background, None);
                            live_surfaces.push(Some(recorded));
                            dedup.insert(key, idx);
                            Some(idx)
                        } else {
                            None
                        }
                    }
                    // The layer subtree the walk recorded earlier in this frame (ADR-0438);
                    // instances naming one surface share its recording.
                    Some(SurfaceContent::Layer(surface)) => {
                        if let Some(&(_, existing)) =
                            layer_surfaces.iter().find(|(id, _)| *id == surface.id)
                        {
                            Some(existing)
                        } else if let (Some(recorded), Ok(idx)) = (
                            painter.take_mesh_surface(surface.id),
                            u16::try_from(live_surfaces.len()),
                        ) {
                            live_surfaces.push(Some(recorded));
                            layer_surfaces.push((surface.id, idx));
                            Some(idx)
                        } else {
                            None
                        }
                    }
                    _ => None,
                };
                instance_surfaces.push(surface_idx);
            }
            dedup.clear();
            painter.batcher.spatial_dedup = dedup;
            SpatialPayload::Scene3d {
                scene: Arc::clone(scene),
                live_surfaces,
                instance_surfaces,
            }
        }
        flui_painting::SpatialPlacement::CardScene3d(group) => {
            if !group.is_finite() || group.cards().is_empty() {
                return;
            }
            let scale_x = (f64::from(px_w) / dst.width()).clamp(0.25, 8.0);
            let scale_y = (f64::from(px_h) / dst.height()).clamp(0.25, 8.0);
            let mut dedup = std::mem::take(&mut painter.batcher.spatial_dedup);
            dedup.clear();
            let mut card_surfaces: smallvec::SmallVec<[Option<IsolatedSurface>; 2]> =
                smallvec::SmallVec::new();
            let mut card_surface_indices: smallvec::SmallVec<[Option<u16>; 16]> =
                smallvec::SmallVec::with_capacity(group.cards().len());
            for card in group.cards() {
                let idx = record_card_2d_surface(
                    painter,
                    card,
                    scale_x,
                    scale_y,
                    &mut dedup,
                    &mut card_surfaces,
                );
                card_surface_indices.push(idx);
            }
            dedup.clear();
            painter.batcher.spatial_dedup = dedup;
            SpatialPayload::CardScene3d {
                group: Arc::clone(group),
                card_surfaces,
                card_surface_indices,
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
    card: &Card3d,
    scale_x: f64,
    scale_y: f64,
    dedup: &mut FxHashMap<SharedSurfaceKey, u16>,
    card_surfaces: &mut smallvec::SmallVec<[Option<IsolatedSurface>; 2]>,
) -> Option<u16> {
    let max_dim_f64 = f64::from(painter.device().limits().max_texture_dimension_2d.min(4096));
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped positive pixel bounds"
    )]
    let cw = (card.width * scale_x).round().clamp(1.0, max_dim_f64) as u32;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped positive pixel bounds"
    )]
    let ch = (card.height * scale_y).round().clamp(1.0, max_dim_f64) as u32;

    match (&card.content, &card.custom_shader) {
        (SurfaceContent::Picture { list, background }, None) => {
            let key = (
                Arc::as_ptr(list.as_arc()) as usize,
                cw,
                ch,
                background.to_rgba8(),
            );
            if let Some(&existing) = dedup.get(&key) {
                return Some(existing);
            }
            let idx = u16::try_from(card_surfaces.len()).ok()?;
            card_surfaces.push(Some(painter.record_isolated_2d_surface(
                list,
                cw,
                ch,
                *background,
                None,
            )));
            dedup.insert(key, idx);
            Some(idx)
        }
        (SurfaceContent::Picture { list, background }, Some(shader)) => {
            let idx = u16::try_from(card_surfaces.len()).ok()?;
            card_surfaces.push(Some(painter.record_isolated_2d_surface(
                list,
                cw,
                ch,
                *background,
                Some(shader),
            )));
            Some(idx)
        }
        (SurfaceContent::Image(img), Some(shader)) => {
            let mut c = flui_painting::Canvas::new();
            c.draw_image(
                img.clone(),
                flui_foundation::geometry::Rect::from_xywh(0.0, 0.0, card.width, card.height),
                None,
            );
            let dl = c.finish();
            let idx = u16::try_from(card_surfaces.len()).ok()?;
            card_surfaces.push(Some(painter.record_isolated_2d_surface(
                &dl,
                cw,
                ch,
                flui_painting::styling::Color::TRANSPARENT,
                Some(shader),
            )));
            Some(idx)
        }
        _ => None,
    }
}
