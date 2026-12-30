//! Custom painter delegate for custom painting on a canvas.
//!
//! [`CustomPainter`] allows users to implement custom painting behavior
//! without creating a new render object. It provides methods for painting,
//! hit testing, and accessibility.

use std::{any::Any, fmt::Debug};

use flui_foundation::Listenable;
use flui_foundation::geometry::{Offset, Size};
use flui_layer::TrackTime;
use flui_semantics::SemanticsRegion;

use super::CustomPaintContext;

/// A delegate that provides custom painting behavior.
///
/// Implement this trait to define custom painting on a canvas. The delegate
/// is used by `RenderCustomPaint` to paint content before or after its child.
///
/// Flutter's counterpart is `CustomPainter.paint(Canvas, Size)`, whose painter
/// lays a `TextPainter` out in paint against the process's font system. FLUI
/// has none: the UI runtime lends its text context per phase, as a layout
/// context's `text()` does. So [`Self::paint`] receives a
/// [`CustomPaintContext`], in the shape `RenderBox::paint` takes its
/// `PaintContext`: the canvas, the size, the device pixel ratio, and a text loan on demand. A painter
/// that calls [`CustomPaintContext::text`] is recorded with its node, so
/// registering a font paints it again, and so does another language of the
/// application; one that never asks is painted again by neither.
///
/// # Example
///
/// A bar with its label, shaped through the lent text context:
///
/// ```
/// use std::any::Any;
/// use flui_foundation::TextDirection;
/// use flui_foundation::geometry::{Offset, Point, Rect, Size};
/// use flui_painting::{
///     TextConstraints, TextPainter, paint::Paint, styling::Color, typography::TextSpan,
/// };
/// use flui_rendering::delegates::{CustomPaintContext, CustomPainter};
///
/// #[derive(Debug)]
/// struct BarPainter {
///     fraction: f64,
///     label: String,
/// }
///
/// impl CustomPainter for BarPainter {
///     fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
///         let size = ctx.size();
///         let bar = Size::new(size.width * self.fraction, size.height);
///         ctx.canvas().draw_rect(
///             Rect::from_origin_size(Point::ZERO, bar),
///             &Paint::fill(Color::rgb(30, 90, 200)),
///         );
///         let mut label = TextPainter::new()
///             .with_text(TextSpan::new(self.label.clone()))
///             .with_text_direction(TextDirection::Ltr);
///         // Shape while the context is lent, then draw once the loan ends.
///         let shaped = ctx.text().is_ok_and(|mut text| {
///             text.measurement()
///                 .layout(&mut label, TextConstraints::of_width(0.0, size.width))
///                 .is_ok()
///         });
///         if shaped {
///             label.paint(ctx.canvas(), Offset::ZERO);
///         }
///     }
///
///     fn should_repaint(&self, old_delegate: &dyn CustomPainter) -> bool {
///         (old_delegate as &dyn Any)
///             .downcast_ref::<Self>()
///             .is_none_or(|old| old.fraction != self.fraction || old.label != self.label)
///     }
/// }
/// ```
pub trait CustomPainter: Any + Debug {
    /// Paint custom content through `ctx`.
    ///
    /// The canvas coordinate space is configured such that the origin is at
    /// the top left of the box. The area of the box is
    /// [`ctx.size()`](CustomPaintContext::size).
    ///
    /// Paint operations should remain inside the given area. Text is shaped
    /// through [`ctx.text()`](CustomPaintContext::text), which records the
    /// node so that registering a font, or another language, repaints it.
    ///
    /// A frame may call it more than once, to learn how far it draws and then
    /// to draw, so what it draws depends on the painter and `ctx` alone.
    fn paint(&self, ctx: &mut CustomPaintContext<'_>);

    /// Whether it writes text, through [`CustomPaintContext::text`]. Answer `false` for one that never
    /// does: the box that shows it then depends on no language, which costs a page of many such boxes a
    /// record for each, and a loan it asks for all the same is refused with
    /// [`RenderError::TextContextUnavailable`](crate::error::RenderError::TextContextUnavailable).
    ///
    /// It is the same for every value of the type, and `true` where a painter does not say.
    fn writes_text(&self) -> bool {
        true
    }

    /// Whether this painter should repaint when replaced with a new delegate.
    ///
    /// Called when a new instance of the delegate is provided, to check if
    /// the new instance represents different information that requires
    /// repainting.
    ///
    /// # Arguments
    ///
    /// * `old_delegate` - The previous painter delegate
    ///
    /// # Returns
    ///
    /// `true` if the painter should repaint, `false` otherwise.
    /// A painter that shaped text is repainted for a font or a language whatever this says.
    fn should_repaint(&self, old_delegate: &dyn CustomPainter) -> bool;

    /// An optional repaint [`Listenable`]: when it notifies, the hosting
    /// `RenderCustomPaint` requests paint and semantics together, so changed
    /// authored regions update their geometry, attributes and actions without
    /// a widget rebuild. Stable region keys retain their identities.
    ///
    /// The host retains the returned source with its registration and removes
    /// that exact registration on detach, replacement or owner release. It
    /// does not call this getter again to discover the cancellation target.
    /// A changed return value takes effect on the next attachment or replacement.
    /// Defaults to `None` (a static painter that never self-invalidates).
    fn repaint(&self) -> Option<std::rc::Rc<dyn Listenable>> {
        None
    }

    /// The raster side drew each motion track the painter stated
    /// ([`CustomPaintContext::draw_in_moving_color`], [`CustomPaintContext::draw_in_motion`]) that
    /// rests by `at`; the host paints again after it. A painter that keeps its motion drops the
    /// run here, and a run stated since may still be under way, so it compares with `at`.
    ///
    /// A motion that the painter's last paint left out, or that is out of view as it ends, gets no
    /// report: a painter that has to act at the end keeps a timer of its own.
    fn motion_settled(&self, at: TrackTime) {
        let _ = at;
    }

    /// Hit test at the given position.
    ///
    /// The given position is relative to the same coordinate space as the
    /// last [`Self::paint`] call. Return `true` if the position is a "hit",
    /// `false` if it is a miss, and `None` to use the caller's default
    /// behavior.
    ///
    /// The default implementation returns `None`. `RenderCustomPaint`
    /// resolves the tri-state by role: a *background* painter
    /// defaults to hit (`None` → `true`) and a *foreground* painter defaults
    /// to miss (`None` → `false`) — the trait itself is direction-agnostic,
    /// so it cannot pick a single default for both roles.
    fn hit_test(&self, _position: Offset) -> Option<bool> {
        None
    }

    /// The mouse cursor requested when [`Self::hit_test`] hits `position`.
    ///
    /// Defaults to [`flui_interaction::pointer::CursorRequest::Defer`].
    fn mouse_cursor(&self, _position: Offset) -> flui_interaction::pointer::CursorRequest {
        flui_interaction::pointer::CursorRequest::Defer
    }

    /// Describes accessible parts of the content using the committed paint size.
    ///
    /// Keys must be unique within this painter's contribution and stable across
    /// reordering. Each region receives independent geometry and action routing.
    /// The host orders background regions, actual child content, then foreground
    /// regions. Nesting follows the real render tree and its merge/exclude policy.
    fn semantics_regions(&self, _size: Size) -> Vec<SemanticsRegion> {
        Vec::new()
    }

    /// Whether to rebuild semantics when the delegate changes.
    ///
    /// Called when a new instance of the delegate is provided, to check if
    /// the semantics information needs to be rebuilt.
    fn should_rebuild_semantics(&self, _old_delegate: &dyn CustomPainter) -> bool {
        true
    }
}
