//! `DrawCommand` dispatch.
//!
//! The match that routes each `flui_painting::DrawOp` variant to its
//! [`crate::layers::command_renderer::CommandRenderer`] method — the
//! two are read together, since the enum and the trait are the two halves of
//! one contract.
//!
//! ```text
//! DrawCommand { transform, op } (flui_painting)
//!     │
//!     ▼
//! dispatch_command() ─────► CommandRenderer::render_*(…, transform)
//! ```

use flui_painting::{DrawCommand, DrawOp};

use crate::layers::command_renderer::CommandRenderer;

/// Dispatch a single DrawCommand to the appropriate CommandRenderer method
///
/// This is the core visitor dispatch function. It performs type-safe
/// double-dispatch: the command type determines which renderer method is
/// called.
///
/// # Arguments
///
/// * `command` - The drawing command to execute
/// * `renderer` - The renderer that will execute the command
///
/// # Performance
///
/// The match statement compiles to a jump table, making dispatch O(1).
/// Uses static dispatch via generics for zero-overhead renderer calls.
#[inline]
fn dispatch_command<R: CommandRenderer + ?Sized>(command: DrawCommand<'_>, renderer: &mut R) {
    let transform = command.transform;
    match command.op {
        // === Drawing Commands ===
        DrawOp::Rect { rect, paint } => {
            renderer.render_rect(*rect, paint, transform);
        }
        DrawOp::RRect { rrect, paint } => {
            renderer.render_rrect(*command.payload(*rrect), paint, transform);
        }
        DrawOp::RSuperellipse {
            rsuperellipse,
            paint,
        } => {
            renderer.render_rsuperellipse(*command.payload(*rsuperellipse), paint, transform);
        }
        DrawOp::Circle {
            center,
            radius,
            paint,
        } => {
            renderer.render_circle(*center, *radius as f32, paint, transform);
        }
        DrawOp::Line { p1, p2, paint } => {
            renderer.render_line(*p1, *p2, paint, transform);
        }
        DrawOp::Oval { rect, paint } => {
            renderer.render_oval(*rect, paint, transform);
        }
        DrawOp::Path { path, paint } => {
            renderer.render_path(command.payload(*path), paint, transform);
        }
        DrawOp::Paragraph {
            paragraph,
            offset,
            color,
        } => {
            renderer.render_paragraph(paragraph, *offset, *color, transform);
        }
        DrawOp::ParagraphShadow {
            paragraph,
            offset,
            color,
            sigma,
        } => {
            renderer.render_paragraph_shadow(paragraph, *offset, *color, *sigma, transform);
        }
        DrawOp::ImageRegion {
            image,
            region,
            paint,
        } => {
            let region = command.payload(*region);
            renderer.render_image_region(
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
            renderer.render_image(image, *dst, paint.as_deref(), transform);
        }
        DrawOp::Texture {
            texture_id,
            placement,
        } => {
            let placement = command.payload(*placement);
            renderer.render_texture(
                *texture_id,
                placement.dst,
                placement.src,
                placement.filter_quality,
                placement.opacity as f32,
                transform,
            );
        }
        DrawOp::Shadow {
            path,
            color,
            elevation,
        } => {
            renderer.render_shadow(command.payload(*path), *color, *elevation as f32, transform);
        }
        DrawOp::InsetShadow {
            silhouette,
            offset,
            sigma,
            spread,
            color,
        } => {
            renderer.render_inset_shadow(
                *command.payload(*silhouette),
                *offset,
                *sigma,
                *spread,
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
            renderer.render_arc(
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
            renderer.render_drrect(rrects.outer, rrects.inner, paint, transform);
        }
        DrawOp::Points {
            mode,
            points,
            paint,
        } => {
            renderer.render_points(*mode, points, paint, transform);
        }
        DrawOp::Vertices { mesh, paint } => {
            let mesh = command.payload(*mesh);
            renderer.render_vertices(
                &mesh.vertices,
                mesh.colors.as_deref(),
                mesh.tex_coords.as_deref(),
                &mesh.indices,
                paint,
                transform,
            );
        }
        DrawOp::Color { color, blend_mode } => {
            renderer.render_color(*color, *blend_mode, transform);
        }
        DrawOp::Paint { paint } => {
            renderer.render_paint(paint, transform);
        }
        DrawOp::Atlas {
            image,
            atlas,
            paint,
        } => {
            let atlas = command.payload(*atlas);
            renderer.render_atlas(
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
            renderer.render_spatial(*dst, command.payload(*spatial), transform);
        }

        // === Clipping Commands ===
        DrawOp::ClipRect {
            rect,
            clip_op,
            clip_behavior,
        } => {
            renderer.clip_rect(*rect, *clip_op, *clip_behavior, transform);
        }
        DrawOp::ClipRRect {
            rrect,
            clip_op,
            clip_behavior,
        } => {
            renderer.clip_rrect(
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
            renderer.clip_rsuperellipse(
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
            renderer.clip_path(command.payload(*path), *clip_op, *clip_behavior, transform);
        }
        // === Image Extensions ===
        DrawOp::ImageRepeat {
            image,
            dst,
            repeat,
            paint,
        } => {
            renderer.render_image_repeat(image, *dst, *repeat, paint.as_deref(), transform);
        }
        DrawOp::ImageNineSlice {
            image,
            placement,
            paint,
        } => {
            let slice = command.payload(*placement);
            renderer.render_image_nine_slice(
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
            renderer.render_image_filtered(
                image,
                *dst,
                *command.payload(*filter),
                paint.as_deref(),
                transform,
            );
        }

        // === Layer Commands ===
        DrawOp::SaveLayer { bounds, paint } => {
            renderer.save_layer(*bounds, paint, transform);
        }
        DrawOp::RestoreLayer => {
            renderer.restore_layer(transform);
        }
        DrawOp::Save => {
            renderer.save_state();
        }
        DrawOp::Restore => {
            renderer.restore_state();
        }
    }
}

/// Dispatch one display list in its own transform and clip scope.
///
/// Dispatches every command of one display list inside one state scope, the
/// only way a recorded `DrawCommand` reaches a renderer: the scope's save and
/// restore flush the renderer's installed command transform, so the address
/// it keeps of the entry it was read from never outlives the list
/// (ADR-0306 §5). A layer that calls a `render_*` method itself passes a
/// matrix it owns for the call alone; the scene walk flushes the transform at
/// each node's enter and exit, which bounds that address to the node.
///
/// Uses static dispatch via generics for zero-overhead renderer calls.
#[inline]
pub(crate) fn dispatch_commands<'a, I, R>(commands: I, renderer: &mut R)
where
    I: IntoIterator<Item = DrawCommand<'a>>,
    R: CommandRenderer + ?Sized,
{
    renderer.save_state();
    for command in commands {
        dispatch_command(command, renderer);
    }
    renderer.restore_state();
}
