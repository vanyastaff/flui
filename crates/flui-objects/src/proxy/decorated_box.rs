//! [`RenderDecoratedBox`]: paints a [`BoxDecoration`] around its child.
//!
//! The decoration paints either behind the child (`DecorationPosition::Background`,
//! the default) or in front of it (`Foreground`). The child is hit first, wherever it lies in
//! the box; where it is not, the box is hit in the shape of the decoration, whose rounded
//! corners leave out the rect's corners.
//!
//! The decoration's fill and border can be read at paint from a source its owner writes
//! ([`RenderDecoratedBox::with_fill_and_border`]): the box repaints at each change and lays nothing
//! out.

use std::borrow::Cow;

use flui_foundation::inspect::{DebugField, Fields, Inspect, Value};
use flui_interaction::pointer::HitTestBehavior;
use flui_painting::styling::{BoxDecoration, DecorationPaintOptions, FillAndBorder};
use flui_painting::{LiveValue, PaintValue};
use flui_rendering::layout::{Hit, Hooks, Render, RenderConfig, Through, Watched};

use crate::decoration_paint::{StoredDecoration, decorated};
use crate::decoration_position::DecorationPosition;

/// A render object that paints a [`BoxDecoration`] before or after its
/// child, and is hit where the decoration is.
#[derive(Debug, RenderConfig)]
pub struct RenderDecoratedBox {
    #[affects(paint)]
    decoration: StoredDecoration,
    #[affects(paint)]
    position: DecorationPosition,
    /// Kept on the render object rather than on the decoration.
    #[affects(paint)]
    anti_alias: bool,
    /// The fill and the border read at paint in place of the decoration's,
    /// boxed so plain and color-only boxes carry a single pointer slot.
    #[affects(paint)]
    fill_and_border: Option<Box<Watched<LiveValue<FillAndBorder>>>>,
}

const _: () = assert!(std::mem::size_of::<RenderDecoratedBox>() <= 40);

impl RenderDecoratedBox {
    /// Paints `decoration` behind the child.
    #[must_use]
    pub fn new(decoration: BoxDecoration) -> Self {
        Self {
            decoration: StoredDecoration::from(decoration),
            position: DecorationPosition::Background,
            anti_alias: true,
            fill_and_border: None,
        }
    }

    /// Whether the decoration is painted behind the child or in front of it.
    #[must_use]
    pub const fn with_position(mut self, position: DecorationPosition) -> Self {
        self.position = position;
        self
    }

    /// Whether the background's edges are anti-aliased, as they are by default.
    ///
    /// Reaches the background fill only: the border, shadow and image passes
    /// keep the default; what they should do when it is off is unspecified.
    #[must_use]
    pub const fn with_anti_alias(mut self, anti_alias: bool) -> Self {
        self.anti_alias = anti_alias;
        self
    }

    /// Paints `value` in place of the decoration's fill and border: at once when it is fixed, and
    /// read from its source at each paint when it is live (ADR-0423 §3).
    #[must_use]
    pub fn with_fill_and_border(mut self, value: impl Into<PaintValue<FillAndBorder>>) -> Self {
        match value.into() {
            PaintValue::Fixed(FillAndBorder { fill, border }) => {
                self.decoration = self.decoration.with_fill_and_border(fill, border);
                self.fill_and_border = None;
            }
            PaintValue::Live(live) => self.fill_and_border = Some(Box::new(Watched::new(live))),
        }
        self
    }

    /// The decoration as it paints now, a live fill and border read from their source.
    #[must_use]
    pub fn decoration(&self) -> Cow<'_, BoxDecoration> {
        let base = self.decoration.to_cow();
        let Some(live) = &self.fill_and_border else {
            return base;
        };
        let FillAndBorder { fill, border } = live.source().get();
        Cow::Owned(base.into_owned().set_color(Some(fill)).set_border(border))
    }
}

impl Inspect for RenderDecoratedBox {
    fn kind(&self) -> &'static str {
        "RenderDecoratedBox"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        #[expect(
            deprecated,
            reason = "BoxDecoration is a composite with no typed value"
        )]
        out.value(
            "decoration",
            Value::Debug(DebugField::new(&*self.decoration())),
        );
        out.field("position", &self.position)
            .default(&DecorationPosition::Background);
        out.field("anti_alias", &self.anti_alias).default(&true);
    }
}

impl Render for RenderDecoratedBox {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .paint(|shown, ctx| {
            let node = shown.node;
            let options = DecorationPaintOptions::with_anti_alias(node.anti_alias);
            let live = node
                .fill_and_border
                .as_deref()
                .map(|live| live.source().get());
            node.decoration
                .paint_around_child(ctx, live.as_ref(), node.position, options);
        })
        .hit(|_| Hit::behind_child(HitTestBehavior::Opaque))
        .hit_self(|shown, at| shown.node.decoration.hit_test(decorated(shown.size), at));
}
