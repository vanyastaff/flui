//! `DrawCommand` dispatch.
//!
//! The match that routes each `flui_painting::DrawOp` variant to its
//! [`LayerDispatcher`] method (`layers/dispatcher/commands.rs`): the enum and
//! those methods are read together.
//!
//! ```text
//! DrawCommand { transform, op } (flui_painting)
//!     │
//!     ▼
//! dispatch_command() ─────► LayerDispatcher::render_*(…, transform)
//! ```

use flui_painting::{DrawCommand, DrawOp};

use crate::layers::dispatcher::LayerDispatcher;

/// Dispatch a single `DrawCommand` to the `LayerDispatcher` method of its
/// variant.
///
/// The match compiles to a jump table, so dispatch is O(1).
#[inline]
fn dispatch_command(command: DrawCommand<'_>, dispatcher: &mut LayerDispatcher<'_>) {
    let transform = command.transform;
    match command.op {
        // === Drawing Commands ===
        DrawOp::Rect { rect, paint } => {
            dispatcher.render_rect(*rect, paint, transform);
        }
        DrawOp::RRect { rrect, paint } => {
            dispatcher.render_rrect(*command.payload(*rrect), paint, transform);
        }
        DrawOp::RSuperellipse {
            rsuperellipse,
            paint,
        } => {
            dispatcher.render_rsuperellipse(*command.payload(*rsuperellipse), paint, transform);
        }
        DrawOp::Circle {
            center,
            radius,
            paint,
        } => {
            dispatcher.render_circle(*center, *radius as f32, paint, transform);
        }
        DrawOp::Line { p1, p2, paint } => {
            dispatcher.render_line(*p1, *p2, paint, transform);
        }
        DrawOp::Oval { rect, paint } => {
            dispatcher.render_oval(*rect, paint, transform);
        }
        DrawOp::Path { path, paint } => {
            dispatcher.render_path(command.payload(*path), paint, transform);
        }
        DrawOp::Paragraph {
            paragraph,
            offset,
            fill,
        } => {
            dispatcher.render_paragraph(paragraph, *offset, fill, transform);
        }
        DrawOp::ParagraphShadow {
            paragraph,
            offset,
            color,
            sigma,
        } => {
            dispatcher.render_paragraph_shadow(paragraph, *offset, *color, *sigma, transform);
        }
        DrawOp::ImageRegion {
            image,
            region,
            paint,
        } => {
            let region = command.payload(*region);
            dispatcher.render_image_region(
                image,
                region.src,
                region.dst,
                region.tile,
                region.repeat,
                region.filter,
                paint.as_deref(),
                transform,
            );
        }
        DrawOp::Image { image, dst, paint } => {
            dispatcher.render_image(image, *dst, paint.as_deref(), transform);
        }
        DrawOp::Texture {
            texture_id,
            placement,
        } => {
            let placement = command.payload(*placement);
            dispatcher.render_texture(
                *texture_id,
                placement.dst,
                placement.src,
                placement.filter_quality,
                placement.opacity as f32,
                transform,
            );
        }
        DrawOp::NativeView { view, dst } => {
            dispatcher.render_native_view(*view, *dst, transform);
        }
        DrawOp::Shadow {
            path,
            color,
            elevation,
        } => {
            dispatcher.render_shadow(command.payload(*path), *color, *elevation as f32, transform);
        }
        DrawOp::BoxShadow {
            silhouette,
            side,
            offset,
            sigma,
            color,
        } => {
            dispatcher.render_box_shadow(
                *command.payload(*silhouette),
                *side,
                *offset,
                *sigma,
                *color,
                transform,
            );
        }
        DrawOp::Arc {
            rect,
            start_angle,
            sweep_angle,
            use_center,
            paint,
        } => {
            dispatcher.render_arc(
                *rect,
                *start_angle as f32,
                *sweep_angle as f32,
                *use_center,
                paint,
                transform,
            );
        }
        DrawOp::DRRect { rrects, paint } => {
            let rrects = command.payload(*rrects);
            dispatcher.render_drrect(rrects.outer, rrects.inner, paint, transform);
        }
        DrawOp::Border { band } => {
            dispatcher.render_border(command.payload(*band), transform);
        }
        DrawOp::Points {
            mode,
            points,
            paint,
        } => {
            dispatcher.render_points(*mode, points, paint, transform);
        }
        DrawOp::Vertices {
            mesh,
            blend_mode,
            paint,
        } => {
            dispatcher.render_vertices(command.payload(*mesh), *blend_mode, paint, transform);
        }
        DrawOp::MeshGradient { rect, mesh, paint } => {
            dispatcher.render_mesh_gradient(command.payload(*mesh), *rect, paint, transform);
        }
        DrawOp::LineMesh { lines, color } => {
            dispatcher.render_line_mesh(command.payload(*lines), *color, transform);
        }
        DrawOp::AreaMesh { areas, color } => {
            dispatcher.render_area_mesh(command.payload(*areas), *color, transform);
        }
        DrawOp::Color { color, blend_mode } => {
            dispatcher.render_color(*color, *blend_mode, transform);
        }
        DrawOp::Paint { paint } => {
            dispatcher.render_paint(paint, transform);
        }
        DrawOp::Atlas {
            image,
            atlas,
            paint,
        } => {
            let atlas = command.payload(*atlas);
            dispatcher.render_atlas(
                image,
                &atlas.sprites,
                &atlas.transforms,
                atlas.colors.as_deref(),
                atlas.blend_mode,
                paint.as_deref(),
                transform,
            );
        }
        DrawOp::Spatial { dst, spatial } => {
            dispatcher.render_spatial(*dst, command.payload(*spatial), transform);
        }

        // === Clipping Commands ===
        DrawOp::ClipRect {
            rect,
            clip_op,
            clip_behavior,
        } => {
            dispatcher.clip_rect(*rect, *clip_op, *clip_behavior, transform);
        }
        DrawOp::ClipRRect {
            rrect,
            clip_op,
            clip_behavior,
        } => {
            dispatcher.clip_rrect(
                *command.payload(*rrect),
                *clip_op,
                *clip_behavior,
                transform,
            );
        }
        DrawOp::ClipRSuperellipse {
            rsuperellipse,
            clip_op,
            clip_behavior,
        } => {
            dispatcher.clip_rsuperellipse(
                *command.payload(*rsuperellipse),
                *clip_op,
                *clip_behavior,
                transform,
            );
        }
        DrawOp::ClipPath {
            path,
            clip_op,
            clip_behavior,
        } => {
            dispatcher.clip_path(command.payload(*path), *clip_op, *clip_behavior, transform);
        }
        // === Image Extensions ===
        DrawOp::ImageRepeat {
            image,
            dst,
            repeat,
            paint,
        } => {
            dispatcher.render_image_repeat(image, *dst, *repeat, paint.as_deref(), transform);
        }
        DrawOp::ImageNineSlice {
            image,
            placement,
            paint,
        } => {
            let slice = command.payload(*placement);
            dispatcher.render_image_nine_slice(
                image,
                slice.center_slice,
                slice.dst,
                paint.as_deref(),
                transform,
            );
        }
        DrawOp::ImageFiltered {
            image,
            dst,
            filter,
            paint,
        } => {
            dispatcher.render_image_filtered(
                image,
                *dst,
                *command.payload(*filter),
                paint.as_deref(),
                transform,
            );
        }

        // === Layer Commands ===
        DrawOp::SaveLayer { bounds, paint } => {
            dispatcher.save_layer(*bounds, paint, transform);
        }
        DrawOp::RestoreLayer => {
            dispatcher.restore_layer(transform);
        }
        DrawOp::Save => {
            dispatcher.save_state();
        }
        DrawOp::Restore => {
            dispatcher.restore_state();
        }
    }
}

/// Dispatch one display list in its own transform and clip scope.
///
/// Dispatches every command of one display list inside one state scope, the
/// only way a recorded `DrawCommand` reaches the dispatcher: the scope's save and
/// restore flush the dispatcher's installed command transform, so the address
/// it keeps of the entry it was read from never outlives the list
/// (ADR-0306 §5). A layer that calls a `render_*` method itself passes a
/// matrix it owns for the call alone; the scene walk flushes the transform at
/// each node's enter and exit, which bounds that address to the node.
///
/// A list whose scope has faulted stops there: its recording is taken back
/// whole when the scope finishes (ADR-0463 §1).
#[inline]
pub(crate) fn dispatch_commands<'a, I>(commands: I, dispatcher: &mut LayerDispatcher<'_>)
where
    I: IntoIterator<Item = DrawCommand<'a>>,
{
    dispatcher.save_state();
    for command in commands {
        if dispatcher.painter().scope_faulted() {
            break;
        }
        dispatch_command(command, dispatcher);
    }
    dispatcher.restore_state();
}
