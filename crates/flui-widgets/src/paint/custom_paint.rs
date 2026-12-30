//! [`CustomPaint`] — delegates drawing to user-supplied [`CustomPainter`]s.

use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_foundation::geometry::Size;
use flui_objects::RenderCustomPaint;
use flui_rendering::delegates::CustomPainter;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

use crate::Directionality;

/// Provides a canvas for a background and/or foreground [`CustomPainter`] to
/// draw on, around an optional child.
///
/// Paint order is background painter → child →
/// foreground painter. Sizes to the child when present, else to
/// [`Self::size`] (default [`Size::ZERO`]) constrained by the incoming
/// layout constraints.
///
/// What a painter writes through [`CustomPaintContext::text`] is in the language of the locale, as a
/// [`Text`](crate::Text) here is, and is painted again as that changes. One that
/// [writes none](CustomPainter::writes_text) depends on no locale.
///
/// [`CustomPaintContext::text`]: flui_rendering::delegates::CustomPaintContext::text
#[derive(Clone, Debug)]
pub struct CustomPaint {
    painter: Option<Rc<dyn CustomPainter>>,
    foreground_painter: Option<Rc<dyn CustomPainter>>,
    size: Size,
    child: Child,
    site: CreationSite,
}

impl Default for CustomPaint {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl CustomPaint {
    /// Creates a `CustomPaint` with no painters, a zero preferred size, and
    /// no child.
    #[track_caller]
    pub fn new() -> Self {
        Self {
            painter: None,
            foreground_painter: None,
            size: Size::default(),
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Sets the painter that draws behind the child.
    #[must_use]
    pub fn painter(mut self, painter: impl CustomPainter + 'static) -> Self {
        self.painter = Some(Rc::new(painter));
        self
    }

    /// Sets the painter that draws in front of the child.
    #[must_use]
    pub fn foreground_painter(mut self, painter: impl CustomPainter + 'static) -> Self {
        self.foreground_painter = Some(Rc::new(painter));
        self
    }

    /// Sets the size to use when there is no child.
    #[must_use]
    pub fn size(mut self, size: Size) -> Self {
        self.size = size;
        self
    }

    /// Sets the child to paint around.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl ConfiguredView for CustomPaint {
    type Protocol = BoxProtocol;
    type Render = RenderCustomPaint;

    fn configure(
        &self,
        ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderCustomPaint>,
    ) -> RenderCustomPaint {
        let writes = |painter: &Option<Rc<dyn CustomPainter>>| {
            painter
                .as_ref()
                .is_some_and(|painter| painter.writes_text())
        };
        let language = (writes(&self.painter) || writes(&self.foreground_painter))
            .then(|| Directionality::language_of_render_object(ctx))
            .flatten();
        RenderCustomPaint::new(
            self.painter.clone(),
            self.foreground_painter.clone(),
            self.size,
        )
        .language(language)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(CustomPaint, site = site);
