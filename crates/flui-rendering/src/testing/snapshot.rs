//! The stable text of a painted layer tree: [`serialize_layer_tree`] and
//! [`serialize_layer_subtree`] walk a [`flui_layer::LayerTree`] and print each layer and, under a
//! picture, one normalized line for each [`DrawCommand`].
//!
//! Stability contract: once the line format is chosen (floats 2-dec, color
//! `#RRGGBBAA`, transform omitted unless non-identity) it must not drift. A test that asks what
//! a frame drew reads the typed [`DrawList`](super::DrawList); this text is for a snapshot of
//! the whole tree.

use std::fmt::Write as _;

use flui_foundation::geometry::{Matrix4, Point, RRect, Rect};
use flui_foundation::{LayerId, RenderId};
use flui_layer::LayerTree;
use flui_painting::paint::PaintStyle;
use flui_painting::paint::{BlendMode, ClipOp, Paint, Shader};
use flui_painting::{BoxShadowSide, DisplayList, DrawCommand, DrawOp, EdgePlacement, GlyphFill};
use flui_painting::{paint::Clip, styling::Color};

/// The stable single-line text of one [`DrawCommand`].
struct DrawCommandSummary {
    line: String,
}

// ── private helpers ──────────────────────────────────────────────────────────

/// Format one `f64` to 2 decimal places, normalizing `-0.0` → `0.0`.
fn f(v: f64) -> String {
    // Stability contract: callers pass finite floats. A non-finite value would
    // format as "NaN"/"inf" and break the fixed-decimal snapshot invariant — it
    // signals a bug in the render object that produced the command, not here.
    debug_assert!(
        v.is_finite(),
        "snapshot: non-finite float in a draw command"
    );
    // Normalize negative zero before formatting.
    let v = if v == 0.0 { 0.0_f64 } else { v };
    format!("{v:.2}")
}

/// Format a `Color` as `#RRGGBBAA`.
fn hex_color(color: Color) -> String {
    let [r, g, b, a] = color.to_rgba8();
    format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
}

/// Summarize a `Paint` as `"<style> <#RRGGBBAA>[ stroke=<w>]"`.
fn summarize_paint(paint: &Paint) -> String {
    let style = match paint.style {
        PaintStyle::Fill => "fill",
        PaintStyle::Stroke => "stroke",
    };
    let color = hex_color(paint.color);
    // Only the NON-default is printed. Anti-aliasing is on for almost every
    // command, so printing it always would add a constant to every line of
    // every snapshot and change all of them at once; printing only the
    // deviation keeps existing snapshots untouched while making a paint that
    // opted out visible to any test reading these lines.
    let aliased = if paint.anti_alias { "" } else { " aliased" };
    let shared = if paint.shares_edges {
        " shares_edges"
    } else {
        ""
    };
    if matches!(paint.style, PaintStyle::Stroke) {
        format!(
            "{style} {color} stroke={}{aliased}{shared}",
            f(paint.stroke_width)
        )
    } else {
        format!("{style} {color}{aliased}{shared}")
    }
}

/// Format a `Rect` as `"(l,t WxH)"`.
fn fmt_rect(r: Rect<f64>) -> String {
    format!(
        "({},{} {}x{})",
        f(r.left()),
        f(r.top()),
        f(r.width()),
        f(r.height()),
    )
}

/// Format what a paragraph is filled with: a colour as its hex, a gradient as its kind, its
/// colours and the box of the text it is laid over.
fn fmt_fill(fill: &GlyphFill) -> String {
    let placed = match fill {
        GlyphFill::Color(color) => return hex_color(*color),
        GlyphFill::Gradient(placed) => placed,
    };
    let shader = placed.shader();
    let kind = match shader {
        Shader::LinearGradient { .. } => "linear",
        Shader::RadialGradient { .. } => "radial",
        Shader::SweepGradient { .. } => "sweep",
        _ => "gradient",
    };
    let stops = shader.ramp().map_or(&[][..], |ramp| ramp.stops());
    let colors: Vec<String> = stops.iter().map(|stop| hex_color(stop.color)).collect();
    format!(
        "{kind}[{}] over {}",
        colors.join(" "),
        fmt_rect(placed.bounds())
    )
}

/// Format a `Point` as `"(x,y)"`.
fn fmt_point(p: Point<f64>) -> String {
    format!("({},{})", f(p.x), f(p.y))
}

/// Format an `RRect` as `"(l,t WxH r=tl/tr/br/bl)"`.
///
/// Uses the `rect` field of `RRect` for geometry and the four corner radii
/// (circular approximation: `x` component of each radius).
fn fmt_rrect(rr: &RRect) -> String {
    let r = rr.rect;
    format!(
        "({},{} {}x{} r={}/{}/{}/{})",
        f(r.left()),
        f(r.top()),
        f(r.width()),
        f(r.height()),
        f(rr.top_left.x),
        f(rr.top_right.x),
        f(rr.bottom_right.x),
        f(rr.bottom_left.x),
    )
}

/// Format a `ClipOp` as a short lowercase string.
fn fmt_clip_op(op: ClipOp) -> &'static str {
    match op {
        ClipOp::Intersect => "intersect",
        ClipOp::Difference => "difference",
    }
}

/// Format a `Clip` behavior as a short lowercase string.
///
/// Distinct rendering qualities must serialize distinctly so a regression that
/// swaps, say, `AntiAlias` for `HardEdge` shows up as a snapshot diff instead
/// of passing silently.
fn fmt_clip(behavior: Clip) -> &'static str {
    match behavior {
        Clip::None => "none",
        Clip::HardEdge => "hard",
        Clip::AntiAlias => "antialias",
        Clip::AntiAliasWithSaveLayer => "antialias-savelayer",
    }
}

/// Append a transform suffix when the matrix is non-identity.
fn maybe_transform(transform: &Matrix4) -> String {
    if transform.is_identity() {
        return String::new();
    }
    // Build the bracket inline without an intermediate `Vec` allocation.
    let mut s = " xf=[".to_owned();
    let mut first = true;
    for v in &transform.m {
        if !first {
            s.push(',');
        }
        first = false;
        s.push_str(&f(*v));
    }
    s.push(']');
    s
}

// ── public API ───────────────────────────────────────────────────────────────

/// The stable, normalized single line of one [`DrawCommand`]: its op, then its transform unless
/// that is the identity.
///
/// Every named variant gets its own match arm so that adding a new variant
/// to `DrawCommand` (a coordinated breaking change) immediately produces a
/// compile error here rather than silently falling through.
fn summarize_command(cmd: DrawCommand<'_>) -> String {
    let DrawCommandSummary { mut line } = summarize_op(cmd);
    line.push_str(&maybe_transform(cmd.transform));
    line
}

/// The op half of [`summarize_command`]: the variant and its geometry,
/// without the transform suffix.
fn summarize_op(cmd: DrawCommand<'_>) -> DrawCommandSummary {
    match cmd.op {
        DrawOp::Save => DrawCommandSummary {
            line: "Save".to_owned(),
        },
        DrawOp::Restore => DrawCommandSummary {
            line: "Restore".to_owned(),
        },
        // ── Clips ────────────────────────────────────────────────────────────
        DrawOp::ClipRect {
            rect,
            clip_op,
            clip_behavior,
            ..
        } => DrawCommandSummary {
            line: format!(
                "ClipRect rect={} op={} clip={}",
                fmt_rect(*rect),
                fmt_clip_op(*clip_op),
                fmt_clip(*clip_behavior),
            ),
        },

        DrawOp::ClipRRect {
            rrect,
            clip_op,
            clip_behavior,
            ..
        } => DrawCommandSummary {
            line: format!(
                "ClipRRect rrect={} op={} clip={}",
                fmt_rrect(cmd.payload(*rrect)),
                fmt_clip_op(*clip_op),
                fmt_clip(*clip_behavior),
            ),
        },

        DrawOp::ClipRSuperellipse {
            rsuperellipse,
            clip_op,
            clip_behavior,
            ..
        } => DrawCommandSummary {
            line: format!(
                "ClipRSuperellipse rect={} op={} clip={}",
                fmt_rect(cmd.payload(*rsuperellipse).outer_rect()),
                fmt_clip_op(*clip_op),
                fmt_clip(*clip_behavior),
            ),
        },

        DrawOp::ClipPath {
            path,
            clip_op,
            clip_behavior,
            ..
        } => DrawCommandSummary {
            line: format!(
                "ClipPath bounds={} pts={} op={} clip={}",
                fmt_rect(cmd.payload(*path).compute_bounds()),
                cmd.payload(*path).commands().len(),
                fmt_clip_op(*clip_op),
                fmt_clip(*clip_behavior),
            ),
        },

        // ── Primitive shapes ─────────────────────────────────────────────────
        DrawOp::Line { p1, p2, paint } => DrawCommandSummary {
            line: format!(
                "DrawLine {}->{} {}",
                fmt_point(*p1),
                fmt_point(*p2),
                summarize_paint(paint),
            ),
        },

        DrawOp::Rect { rect, paint } => DrawCommandSummary {
            line: format!(
                "DrawRect rect={} {}",
                fmt_rect(*rect),
                summarize_paint(paint),
            ),
        },

        DrawOp::RRect { rrect, paint } => DrawCommandSummary {
            line: format!(
                "DrawRRect rrect={} {}",
                fmt_rrect(cmd.payload(*rrect)),
                summarize_paint(paint),
            ),
        },

        DrawOp::RSuperellipse {
            rsuperellipse,
            paint,
        } => {
            let rse = cmd.payload(*rsuperellipse);
            let as_rrect = RRect::from_rect_and_corners(
                rse.outer_rect(),
                rse.tl_radius(),
                rse.tr_radius(),
                rse.br_radius(),
                rse.bl_radius(),
            );
            DrawCommandSummary {
                line: format!(
                    "DrawRSuperellipse rsuperellipse={} {}",
                    fmt_rrect(&as_rrect),
                    summarize_paint(paint),
                ),
            }
        }

        DrawOp::Circle {
            center,
            radius,
            paint,
        } => DrawCommandSummary {
            line: format!(
                "DrawCircle center={} r={} {}",
                fmt_point(*center),
                f(*radius),
                summarize_paint(paint),
            ),
        },

        DrawOp::Oval { rect, paint } => DrawCommandSummary {
            line: format!(
                "DrawOval rect={} {}",
                fmt_rect(*rect),
                summarize_paint(paint),
            ),
        },

        DrawOp::Path { path, paint } => {
            // Do NOT dump raw path verbs — too verbose and unstable.
            // Use bounds + command count as the stable fingerprint.
            DrawCommandSummary {
                line: format!(
                    "DrawPath bounds={} pts={} {}",
                    fmt_rect(cmd.payload(*path).compute_bounds()),
                    cmd.payload(*path).commands().len(),
                    summarize_paint(paint),
                ),
            }
        }

        DrawOp::Arc {
            rect,
            start_angle,
            sweep_angle,
            use_center,
            paint,
        } => DrawCommandSummary {
            line: format!(
                "DrawArc rect={} start={} sweep={} center={} {}",
                fmt_rect(*rect),
                f(*start_angle),
                f(*sweep_angle),
                use_center,
                summarize_paint(paint),
            ),
        },

        DrawOp::DRRect { rrects, paint } => DrawCommandSummary {
            line: format!(
                "DrawDRRect outer={} inner={} {}",
                fmt_rrect(&cmd.payload(*rrects).outer),
                fmt_rrect(&cmd.payload(*rrects).inner),
                summarize_paint(paint),
            ),
        },

        DrawOp::Border { band } => {
            let band = cmd.payload(*band);
            let widths = band.widths;
            DrawCommandSummary {
                line: format!(
                    "DrawBorder outer={} widths={},{},{},{} colors={}{}",
                    fmt_rrect(&band.outer),
                    f(widths.left),
                    f(widths.top),
                    f(widths.right),
                    f(widths.bottom),
                    band.colors.map(hex_color).join(","),
                    match band.edges {
                        EdgePlacement::DeviceGrid => "",
                        EdgePlacement::AsRecorded => " off-grid",
                    },
                ),
            }
        }

        DrawOp::Points {
            mode,
            points,
            paint,
        } => DrawCommandSummary {
            line: format!(
                "DrawPoints mode={mode:?} pts={} {}",
                points.len(),
                summarize_paint(paint),
            ),
        },

        DrawOp::MeshGradient { rect, mesh, paint } => {
            let mesh = cmd.payload(*mesh);
            DrawCommandSummary {
                line: format!(
                    "DrawMeshGradient rect={} points={}x{} {}",
                    fmt_rect(*rect),
                    mesh.columns(),
                    mesh.rows(),
                    summarize_paint(paint),
                ),
            }
        }

        DrawOp::LineMesh { lines, color } => {
            let lines = cmd.payload(*lines);
            let pattern = (lines.stroke.pattern).map_or_else(String::new, |pattern| {
                format!(" pattern={:?} every={}", pattern.mark(), pattern.every())
            });
            DrawCommandSummary {
                line: format!(
                    "DrawLineMesh points={} width={:?}{pattern} color={}",
                    lines.mesh.points().len(),
                    lines.stroke.width,
                    hex_color(*color),
                ),
            }
        }

        DrawOp::AreaMesh { areas, color } => {
            let areas = cmd.payload(*areas);
            DrawCommandSummary {
                line: format!(
                    "DrawAreaMesh triangles={} bounds={} color={}",
                    areas.outline().triangles().len() / 3,
                    fmt_rect(areas.bounds()),
                    hex_color(*color),
                ),
            }
        }

        DrawOp::Vertices {
            mesh,
            blend_mode,
            paint,
        } => {
            let mesh = cmd.payload(*mesh);
            DrawCommandSummary {
                line: format!(
                    "DrawVertices mode={:?} blend={blend_mode:?} verts={} {}",
                    mesh.mode,
                    mesh.vertices.len(),
                    summarize_paint(paint),
                ),
            }
        }

        // ── Text ─────────────────────────────────────────────────────────────
        DrawOp::Paragraph {
            paragraph,
            offset,
            fill,
        } => {
            // The text, what it is filled with, and what reached the shaper per span.
            // Glyph geometry is deliberately absent, but the shaped styles are
            // NOT optional detail: a regression that recolours, re-weights, or
            // resizes a span moves no other field in this summary, so
            // omitting them makes such a change invisible to every snapshot.
            let runs = paragraph.describe_spans();
            let of_run =
                |run: flui_painting::ShapedRun<'_>| run.synthesis().halo_width(run.font_size());
            let halo = paragraph.runs().map(of_run).fold(0.0, f32::max);
            DrawCommandSummary {
                line: format!(
                    "Paragraph{}{} offset=({},{}) {:?} {} lines={} runs=[{}]",
                    if paragraph.is_along() { " along" } else { "" },
                    if halo > 0.0 {
                        format!(" halo={}", f(halo.into()))
                    } else {
                        String::new()
                    },
                    f(offset.dx),
                    f(offset.dy),
                    paragraph.text(),
                    fmt_fill(fill),
                    paragraph.line_count(),
                    runs.join(", "),
                ),
            }
        }
        // The glyphs that cast it, its colour and its blur.
        DrawOp::ParagraphShadow {
            paragraph,
            offset,
            color,
            sigma,
        } => DrawCommandSummary {
            line: format!(
                "ParagraphShadow offset=({},{}) {:?} {} sigma={}",
                f(offset.dx),
                f(offset.dy),
                paragraph.text(),
                hex_color(*color),
                f(f64::from(sigma.get())),
            ),
        },

        // ── Images ───────────────────────────────────────────────────────────
        DrawOp::ImageRegion { region, .. } => DrawCommandSummary {
            line: format!(
                "DrawImageRegion src={} dst={}",
                fmt_rect(cmd.payload(*region).src),
                fmt_rect(cmd.payload(*region).dst)
            ),
        },
        DrawOp::Image { dst, .. } => DrawCommandSummary {
            line: format!("DrawImage dst={}", fmt_rect(*dst)),
        },

        DrawOp::ImageRepeat { dst, .. } => DrawCommandSummary {
            line: format!("DrawImageRepeat dst={}", fmt_rect(*dst)),
        },

        DrawOp::ImageNineSlice { placement, .. } => DrawCommandSummary {
            line: format!(
                "DrawImageNineSlice dst={}",
                fmt_rect(cmd.payload(*placement).dst)
            ),
        },

        DrawOp::ImageFiltered { dst, .. } => DrawCommandSummary {
            line: format!("DrawImageFiltered dst={}", fmt_rect(*dst)),
        },

        DrawOp::Texture { placement, .. } => DrawCommandSummary {
            line: format!("DrawTexture dst={}", fmt_rect(cmd.payload(*placement).dst)),
        },

        DrawOp::NativeView { dst, .. } => DrawCommandSummary {
            line: format!("DrawNativeView dst={}", fmt_rect(*dst)),
        },

        DrawOp::Spatial { dst, .. } => DrawCommandSummary {
            line: format!("DrawSpatial dst={}", fmt_rect(*dst)),
        },

        DrawOp::Atlas {
            image: _, atlas, ..
        } => DrawCommandSummary {
            line: format!("DrawAtlas sprites={}", cmd.payload(*atlas).sprites.len()),
        },

        // ── Effects ──────────────────────────────────────────────────────────
        DrawOp::Shadow {
            path,
            color,
            elevation,
        } => DrawCommandSummary {
            line: format!(
                "DrawShadow path_bounds={} color={} elev={}",
                fmt_rect(cmd.payload(*path).compute_bounds()),
                hex_color(*color),
                f(*elevation),
            ),
        },

        DrawOp::BoxShadow {
            silhouette,
            side,
            offset,
            sigma,
            color,
        } => DrawCommandSummary {
            line: format!(
                "DrawBoxShadow side={} rrect={} offset=({},{}) sigma={} color={}",
                match side {
                    BoxShadowSide::Outer => "outer".to_owned(),
                    BoxShadowSide::Inset { spread, .. } => format!("inset spread={}", f(*spread)),
                },
                fmt_rrect(cmd.payload(*silhouette)),
                f(offset.dx),
                f(offset.dy),
                f(f64::from(sigma.get())),
                hex_color(*color),
            ),
        },

        // ── Fills ────────────────────────────────────────────────────────────
        DrawOp::Color { color, blend_mode } => DrawCommandSummary {
            line: format!("DrawColor {} mode={blend_mode:?}", hex_color(*color)),
        },

        DrawOp::Paint { paint, .. } => DrawCommandSummary {
            line: format!("DrawPaint {}", summarize_paint(paint)),
        },

        // ── Layer commands ───────────────────────────────────────────────────
        DrawOp::SaveLayer { bounds, paint } => DrawCommandSummary {
            line: format!(
                "SaveLayer bounds={} {}",
                match bounds {
                    Some(r) => fmt_rect(*r),
                    None => "none".to_owned(),
                },
                summarize_paint(paint),
            ),
        },

        DrawOp::RestoreLayer => DrawCommandSummary {
            line: "RestoreLayer".to_owned(),
        },
    }
}

// ── LayerTree serialization ──────────────────────────────────────────────────

/// Serialize a `DisplayList`'s commands into `out` at the given indent depth.
fn write_display_list(out: &mut String, dl: &DisplayList, depth: usize) {
    let indent = "  ".repeat(depth);
    for cmd in dl {
        let line = summarize_command(cmd);
        out.push_str(&indent);
        out.push_str(&line);
        out.push('\n');
    }
}

/// Write one layer node (and all its descendants) into `out`.
///
/// Each layer gets one header line at `depth*2` spaces of indentation.
/// `Picture` layers additionally emit their commands at `depth+1`.
/// Container layers recurse into children in their stored order (deterministic,
/// no hash iteration).
fn write_layer(out: &mut String, tree: &LayerTree, id: LayerId, depth: usize) {
    use flui_layer::Layer;

    let Some(node) = tree.get(id) else {
        return;
    };
    let indent = "  ".repeat(depth);

    // One header line describing this layer with its defining parameter.
    match node.layer() {
        Layer::Picture(p) => {
            out.push_str(&indent);
            match p.bounds() {
                Some(b) => {
                    let _ = writeln!(
                        out,
                        "Picture bounds=({},{} {}x{})",
                        f(b.left()),
                        f(b.top()),
                        f(b.width()),
                        f(b.height()),
                    );
                }
                None => out.push_str("Picture bounds=none\n"),
            }
            // Emit commands one level deeper.
            write_display_list(out, p.picture(), depth + 1);
        }
        Layer::ClipRect(c) => {
            let r = c.clip_rect();
            out.push_str(&indent);
            let _ = writeln!(
                out,
                "ClipRect rect=({},{} {}x{}) clip={}",
                f(r.left()),
                f(r.top()),
                f(r.width()),
                f(r.height()),
                fmt_clip(c.clip_behavior()),
            );
        }
        Layer::ClipRRect(c) => {
            // Serialize the full rounded rect (outer bounds + corner radii) so a
            // regression that drops or changes the radii diffs the snapshot
            // instead of passing under an identical outer-rect line.
            out.push_str(&indent);
            let _ = writeln!(
                out,
                "ClipRRect rrect={} clip={}",
                fmt_rrect(&c.clip_rrect()),
                fmt_clip(c.clip_behavior()),
            );
        }
        Layer::ClipPath(c) => {
            // Mirror the command-path summary: clipping geometry shape (bounds +
            // point count) and behavior, so the clip is not reduced to a bare
            // "ClipPath" marker that hides every shape/quality change.
            let path = c.clip_path();
            out.push_str(&indent);
            let _ = writeln!(
                out,
                "ClipPath bounds={} pts={} clip={}",
                fmt_rect(path.compute_bounds()),
                path.commands().len(),
                fmt_clip(c.clip_behavior()),
            );
        }
        Layer::ClipSuperellipse(c) => {
            let r = c.clip_superellipse().outer_rect();
            out.push_str(&indent);
            let _ = writeln!(
                out,
                "ClipSuperellipse rect=({},{} {}x{}) clip={}",
                f(r.left()),
                f(r.top()),
                f(r.width()),
                f(r.height()),
                fmt_clip(c.clip_behavior()),
            );
        }
        Layer::Offset(o) => {
            out.push_str(&indent);
            let offset = o.offset();
            let _ = writeln!(out, "Offset dx={} dy={}", f(offset.dx), f(offset.dy));
        }
        Layer::Transform(_) => {
            // Known blind spot: `TransformLayer` exposes no public matrix getter
            // (only `is_identity`/`transform_point`), so the snapshot records the
            // layer's presence but not its matrix. Two distinct matrices produce
            // the same line; a `TransformLayer::matrix` accessor would let this
            // print the normalized matrix (same `f()` format) and close the gap.
            out.push_str(&indent);
            out.push_str("Transform\n");
        }
        Layer::Opacity(o) => {
            out.push_str(&indent);
            let composite = o.composite();
            let _ = write!(out, "Opacity alpha={}", f(composite.alpha()));
            if composite.blend() != BlendMode::SrcOver {
                let _ = write!(out, " blend={:?}", composite.blend());
            }
            if composite.is_isolated() {
                out.push_str(" isolated");
            }
            out.push('\n');
        }
        Layer::ColorFilter(_) => {
            out.push_str(&indent);
            out.push_str("ColorFilter\n");
        }
        Layer::ImageFilter(_) => {
            out.push_str(&indent);
            out.push_str("ImageFilter\n");
        }
        Layer::ShaderMask(s) => {
            let r = s.bounds();
            out.push_str(&indent);
            let _ = writeln!(
                out,
                "ShaderMask bounds=({},{} {}x{})",
                f(r.left()),
                f(r.top()),
                f(r.width()),
                f(r.height()),
            );
        }
        Layer::BackdropFilter(b) => {
            let r = b.bounds();
            out.push_str(&indent);
            let _ = writeln!(
                out,
                "BackdropFilter bounds=({},{} {}x{})",
                f(r.left()),
                f(r.top()),
                f(r.width()),
                f(r.height()),
            );
        }
        Layer::Leader(_) => {
            out.push_str(&indent);
            out.push_str("Leader\n");
        }
        Layer::Follower(_) => {
            out.push_str(&indent);
            out.push_str("Follower\n");
        }
        Layer::AnnotatedRegion(_) => {
            out.push_str(&indent);
            out.push_str("AnnotatedRegion\n");
        }
        Layer::Crossing(crossing) => {
            out.push_str(&indent);
            let _ = if crossing.is_space() {
                writeln!(out, "Crossing")
            } else {
                writeln!(out, "Crossing parts={}", crossing.parts().len())
            };
        }
        Layer::MeshMotion(_) => {
            out.push_str(&indent);
            out.push_str("MeshMotion\n");
        }
        Layer::PictureMotion(_) => {
            out.push_str(&indent);
            out.push_str("PictureMotion\n");
        }
        Layer::OverPopups(_) => {
            out.push_str(&indent);
            out.push_str("OverPopups\n");
        }
        Layer::Popup(popup) => {
            let r = popup.page();
            out.push_str(&indent);
            let _ = writeln!(
                out,
                "Popup page=({},{} {}x{})",
                f(r.left()),
                f(r.top()),
                f(r.width()),
                f(r.height()),
            );
        }
        Layer::MeshSurface(m) => {
            let r = m.bounds();
            out.push_str(&indent);
            let _ = writeln!(
                out,
                "MeshSurface bounds=({},{} {}x{}) zoom={}x{}",
                f(r.left()),
                f(r.top()),
                f(r.width()),
                f(r.height()),
                f(m.zoom()[0]),
                f(m.zoom()[1]),
            );
        }
    }
    // NOTE: `Layer` is not `#[non_exhaustive]`, so this match is exhaustive by
    // construction — a new variant in `flui-layer` produces a compile error
    // here, which is the desired behaviour (the snapshot must account for it).

    // Recurse into children in their stored order (deterministic).
    for &child_id in node.children() {
        write_layer(out, tree, child_id, depth + 1);
    }
}

/// Serialize the full [`LayerTree`] to a stable indented text form.
///
/// # Format
///
/// Each layer produces one header line indented by `depth * 2` spaces,
/// containing the layer kind plus its defining parameter (clip rect, alpha,
/// offset, …). `Picture` layers additionally list their draw commands one
/// level deeper. `ShaderMask` and
/// `BackdropFilter` draw commands inside a picture recurse into their
/// embedded child `DisplayList`s.
///
/// The format is stable across runs: floats are 2-decimal, children appear in
/// their stored (insertion) order, and no hash-map iteration is involved.
#[must_use]
pub fn serialize_layer_tree(tree: &LayerTree) -> String {
    let mut out = String::new();
    write_layer(&mut out, tree, tree.root(), 0);
    out
}

/// Serialize the subtree rooted at the layer boundary for `node`.
///
/// # Current approximation
///
/// `LayerNode` carries an `element_id: Option<ElementId>` cross-tree
/// reference but **not** a `RenderId`, and `OffsetLayer` (the repaint-boundary
/// carrier) stores no per-node identity. Because there is no O(1) lookup of
/// "the layer whose boundary corresponds to render node `node`", this function
/// currently falls back to [`serialize_layer_tree`] and serializes the whole
/// tree.
///
/// A per-node scoping map (`RenderId → LayerId`) would enable precise subtree
/// snapshots; tracked as a concern for Task 4 / the `FrameRun` integration.
#[must_use]
pub fn serialize_layer_subtree(tree: &LayerTree, _node: RenderId) -> String {
    // No RenderId→LayerId mapping exists yet; fall back to the whole tree.
    serialize_layer_tree(tree)
}

// ── Option<&LayerTree> helpers (shared by FrameRun and PaintRun) ─────────────

/// Serialize a `LayerTree` to stable indented text, or return `"<no layer
/// tree>"` when `tree` is `None`.
///
/// Delegates to [`serialize_layer_tree`]; see its docs for the format contract.
#[must_use]
pub fn snapshot_tree(tree: Option<&LayerTree>) -> String {
    tree.map_or_else(|| "<no layer tree>".to_owned(), serialize_layer_tree)
}

/// Serialize the subtree rooted at the layer boundary for `node`, or return
/// `"<no layer tree>"` when `tree` is `None`.
///
/// Delegates to [`serialize_layer_subtree`]; see its docs for the current
/// approximation (whole-tree fallback until a `RenderId → LayerId` map exists).
#[must_use]
pub fn snapshot_subtree(tree: Option<&LayerTree>, node: RenderId) -> String {
    tree.map_or_else(
        || "<no layer tree>".to_owned(),
        |t| serialize_layer_subtree(t, node),
    )
}
