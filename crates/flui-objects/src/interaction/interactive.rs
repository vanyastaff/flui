//! `RenderInteractive`: the one render object of a control's behaviours.
//!
//! A control answers pointer contacts, tracks the mouse, describes itself to
//! assistive technology and marks keyboard focus. Composed from wrappers,
//! each of those is a render object of its own around the child:
//! [`RenderListener`], [`RenderMouseRegion`], [`RenderSemanticsAnnotations`]
//! and two decorated boxes for the ring. This object lays out, paints and
//! hit-tests once for the four (ADR-0322 §1).
//!
//! It does not restate what those objects know. Each behaviour is a *part*:
//! the configuration of the object that carries it alone, asked the same
//! questions, whose fields say what a change of them marks. A part that is
//! absent registers nothing, describes nothing and paints nothing.
//!
//! Like its parts, it stores only data-plane identities (ADR-0027): the
//! handlers live with the element that owns it.

use std::rc::Rc;

use flui_foundation::geometry::{Point, Rect};
use flui_foundation::inspect::{Fields, Inspect};
use flui_rendering::delegates::CustomPainter;
use flui_rendering::layout::{Hit, Hooks, Render, RenderConfig, Through};

use super::drawing::Drawing;
use super::{FocusRingStyle, PaintOrder, RenderListener, RenderMouseRegion};
use crate::{RenderSemanticsAnnotations, SubtreeAnchor};

/// A single-child box of its child's size that is hit as its pointer part
/// says, carries the targets of its pointer and mouse parts on one hit
/// entry, describes its semantics part, paints its drawing under or over the
/// child and its focus ring over both.
#[derive(Debug, RenderConfig)]
pub struct RenderInteractive {
    #[affects(part)]
    pointer: RenderListener,
    /// The next hit reads it.
    #[affects(part = none)]
    mouse: Option<RenderMouseRegion>,
    /// Out of line: a control mounted while its window collects no
    /// semantics has no part, and holds no room for one.
    #[affects(part = semantics)]
    semantics: Option<Box<RenderSemanticsAnnotations>>,
    /// What the control draws beside its child. Out of line: a control draws only while a state
    /// or a press shows.
    #[affects(part = paint)]
    drawing: Option<Box<Drawing>>,
    #[affects(paint)]
    focus_ring: Option<Box<FocusRingStyle>>,
    #[affects(none)]
    anchor: Option<SubtreeAnchor>,
}

impl RenderInteractive {
    /// An object with its pointer part alone: `pointer` decides where the
    /// object is hit and which contacts it delivers.
    #[must_use]
    pub const fn new(pointer: RenderListener) -> Self {
        Self {
            pointer,
            mouse: None,
            semantics: None,
            drawing: None,
            focus_ring: None,
            anchor: None,
        }
    }

    /// The same, with the mouse part `mouse`: the target of enter, hover and
    /// exit, and the cursor. Where the object is hit is the pointer part's
    /// alone; the mouse part's own behaviour and opacity are not read.
    #[must_use]
    pub fn with_mouse(mut self, mouse: Option<RenderMouseRegion>) -> Self {
        self.mouse = mouse;
        self
    }

    /// The same, described to assistive technology by the part `semantics`.
    #[must_use]
    pub fn with_semantics(mut self, semantics: Option<RenderSemanticsAnnotations>) -> Self {
        self.semantics = semantics.map(Box::new);
        self
    }

    /// The same, with `painter` drawing in the box, under the child or over it as `order` says,
    /// and under the focus ring. The object reads nothing of the painter but its picture: where
    /// the painter is hit, its cursor and its semantics are not asked (ADR-0593 §2).
    #[must_use]
    pub fn with_drawing(
        mut self,
        painter: Option<Rc<dyn CustomPainter>>,
        order: PaintOrder,
    ) -> Self {
        self.drawing = painter.map(|painter| Box::new(Drawing::new(painter, order)));
        self
    }

    /// The same, with a focus ring in `style` painted over the child, inside
    /// the box.
    #[must_use]
    pub fn with_focus_ring(mut self, style: Option<FocusRingStyle>) -> Self {
        self.focus_ring = style.map(Box::new);
        self
    }

    /// The same, named in `anchor` while it is mounted, so its owner can
    /// measure it.
    #[must_use]
    pub fn with_anchor(mut self, anchor: Option<SubtreeAnchor>) -> Self {
        self.anchor = anchor;
        self
    }

    /// The pointer part: the hit-test behaviour and the pointer, scroll,
    /// pan-zoom and smart-zoom targets.
    #[must_use]
    pub const fn pointer(&self) -> &RenderListener {
        &self.pointer
    }

    /// The mouse part.
    #[must_use]
    pub const fn mouse(&self) -> Option<&RenderMouseRegion> {
        self.mouse.as_ref()
    }

    /// The semantics part.
    #[must_use]
    pub fn semantics(&self) -> Option<&RenderSemanticsAnnotations> {
        self.semantics.as_deref()
    }

    /// The painter of what the control draws, if it draws.
    #[must_use]
    pub fn painter(&self) -> Option<&Rc<dyn CustomPainter>> {
        self.drawing.as_deref().map(Drawing::painter)
    }
}

impl Inspect for RenderInteractive {
    fn kind(&self) -> &'static str {
        "RenderInteractive"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("behavior", &self.pointer.behavior());
        out.field(
            "has_pointer_target",
            &self.pointer.targets().pointer.is_some(),
        )
        .default(&false);
        out.field("has_mouse_part", &self.mouse.is_some())
            .default(&false);
        out.field("has_semantics_part", &self.semantics.is_some())
            .default(&false);
        out.field("has_drawing", &self.drawing.is_some())
            .default(&false);
        out.field("focus_ring", &self.focus_ring.is_some())
            .default(&false);
        // The semantics part's own description, so the `Configuration` seam sees what it
        // annotates.
        if let Some(semantics) = &self.semantics {
            semantics.inspect(out);
        }
    }
}

impl Render for RenderInteractive {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .fills_without_child()
        // The ring is painted last, after the child and inside the box, so a
        // neighbour painted later cannot cover it.
        .paint(|shown, ctx| {
            let drawing = shown.node.drawing.as_deref();
            if let Some(drawing) = drawing {
                drawing.paint_at(PaintOrder::UnderChild, ctx);
            }
            ctx.paint_child();
            if let Some(drawing) = drawing {
                drawing.paint_at(PaintOrder::OverChild, ctx);
            }
            if let Some(style) = shown.node.focus_ring.as_deref() {
                let rect = Rect::from_origin_size(Point::ZERO, shown.size);
                let ratio = ctx.device_pixel_ratio();
                style.paint_inside(ctx.canvas(), rect, ratio);
            }
        })
        .hit(|node| Hit::behind_child(node.pointer.behavior()))
        .targets(|node| {
            let targets = node.pointer.targets().clone();
            match &node.mouse {
                Some(mouse) => targets
                    .with_mouse(mouse.target().cloned())
                    .with_cursor(mouse.cursor().clone()),
                None => targets,
            }
        })
        .claims_presses(|node| node.pointer.claims_presses())
        .semantics(|node, semantics| {
            if let Some(part) = &node.semantics {
                part.describe(semantics);
            }
        })
        .excludes_semantics(|node| {
            node.semantics
                .as_deref()
                .is_some_and(RenderSemanticsAnnotations::excludes_semantics)
        })
        .identity(|node| node.anchor.as_ref());
}
