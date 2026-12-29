//! [`DecoratedBox`]: paints a [`BoxDecoration`](flui_painting::styling::BoxDecoration) around its child.

use flui_foundation::CreationSite;
use flui_objects::{DecorationPosition, RenderDecoratedBox};
use flui_painting::PaintValue;
use flui_painting::styling::{DecorationGeometry, FillAndBorder};
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

use crate::Directionality;

/// Paints a [`BoxDecoration`](flui_painting::styling::BoxDecoration) (color, border, gradient, shadow, …) before or
/// after painting its child.
///
/// The decoration is painted in the background by default
/// (behind the child); use [`DecoratedBox::foreground`] to paint over the child.
#[derive(Clone, Debug)]
pub struct DecoratedBox {
    decoration: DecorationGeometry,
    fill_and_border: Option<PaintValue<FillAndBorder>>,
    position: DecorationPosition,
    child: Child,
    site: CreationSite,
}

impl DecoratedBox {
    /// Paint `decoration` behind the child (the common case).
    #[track_caller]
    pub fn new(decoration: impl Into<DecorationGeometry>) -> Self {
        Self {
            decoration: decoration.into(),
            fill_and_border: None,
            position: DecorationPosition::Background,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Paint `value` in place of the decoration's fill and border.
    ///
    /// A live value is read from its source at each paint, so an owner that
    /// commits another one repaints the box and builds nothing: how a control
    /// shows its states ([`PaintSource`](flui_painting::PaintSource)).
    ///
    /// ```
    /// use std::rc::Rc;
    ///
    /// use flui_painting::styling::{BoxDecoration, Color, FillAndBorder};
    /// use flui_painting::{PaintRecord, PaintValue, RecordField};
    /// use flui_widgets::DecoratedBox;
    ///
    /// let filled = |fill| FillAndBorder { fill, border: None };
    /// let source = PaintRecord::source((filled(Color::WHITE),), ());
    /// let boxed = DecoratedBox::new(BoxDecoration::new())
    ///     .fill_and_border(PaintValue::live(Rc::clone(&source), RecordField::<0>));
    /// // Later, with `boxed` mounted: it repaints blue.
    /// source.replace_record((filled(Color::BLUE),));
    /// source.notify();
    /// # let _ = boxed;
    /// ```
    #[must_use]
    pub fn fill_and_border(mut self, value: impl Into<PaintValue<FillAndBorder>>) -> Self {
        self.fill_and_border = Some(value.into());
        self
    }

    /// Paint the decoration in the foreground, over the child.
    #[must_use]
    pub fn foreground(mut self) -> Self {
        self.position = DecorationPosition::Foreground;
        self
    }

    /// Set the decorated child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl ConfiguredView for DecoratedBox {
    type Protocol = BoxProtocol;
    type Render = RenderDecoratedBox;

    fn configure(
        &self,
        ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderDecoratedBox>,
    ) -> RenderDecoratedBox {
        let decoration = self.decoration.clone();
        let decoration = decoration.resolve_with(|| Directionality::of_render_object(ctx));
        let render = RenderDecoratedBox::new(decoration).with_position(self.position);
        match &self.fill_and_border {
            Some(value) => render.with_fill_and_border(value.clone()),
            None => render,
        }
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(DecoratedBox, site = site);
