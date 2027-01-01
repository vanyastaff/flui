//! `RenderCustomPaint`: a box drawn by the application's [`CustomPainter`]s, behind its child and in
//! front of it.

use std::rc::Rc;

use flui_foundation::geometry::{Axis, Offset, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::panic::FirstPanic;
use flui_interaction::pointer::CursorRequest;
use flui_painting::typography::TextLanguage;
use flui_rendering::RenderResult;
use flui_rendering::delegates::{CustomPainter, PainterLanguage};
use flui_rendering::layout::{
    BoxLayout, Hooks, KidsOf, LayoutContext, One, Render, RenderConfig, Room,
};
use flui_rendering::protocol::BoxProtocol;
use flui_semantics::{SemanticsRegion, SemanticsRegions};

use crate::painter_part::PainterPlace;

/// A box that draws by a painter behind its child and by one in front of it, both in its own size.
///
/// It has the size of its child, or the [preferred size](Self::preferred_size) as far as its
/// constraints allow where it has none.
///
/// A position in the box meets the foreground painter first, then the child, then the background
/// painter, by [`CustomPainter::hit_test`]: a painter that says nothing is hit behind the child and
/// not in front of it. What the painters describe by [`CustomPainter::semantics_regions`] is read in
/// the order it is painted.
///
/// While the box is mounted it listens to [`CustomPainter::repaint`] (ADR-0013). A painter in place
/// of another of its type says what the change marks, by [`CustomPainter::should_repaint`] and
/// [`CustomPainter::should_rebuild_semantics`]; any other change of a painter marks both. Another
/// [language](Self::language) paints again a box whose painters write.
#[derive(Debug, RenderConfig)]
pub struct RenderCustomPaint {
    #[affects(part)]
    background: PainterPlace,
    #[affects(part)]
    foreground: PainterPlace,
    #[affects(part)]
    language: PainterLanguage,
    #[affects(layout)]
    preferred_size: Size,
}

impl RenderCustomPaint {
    /// A box drawn by `painter` behind its child and by `foreground_painter` in front of it, of
    /// `preferred_size` where it has no child. An infinite extent takes all the room there is.
    #[must_use]
    pub fn new(
        painter: Option<Rc<dyn CustomPainter>>,
        foreground_painter: Option<Rc<dyn CustomPainter>>,
        preferred_size: Size,
    ) -> Self {
        Self {
            background: PainterPlace::new(painter),
            foreground: PainterPlace::new(foreground_painter),
            language: PainterLanguage::new(None),
            preferred_size,
        }
    }

    /// The language of what the painters write where the text names none (ADR-0574 §2). Unset,
    /// none.
    #[must_use]
    pub fn language(mut self, language: Option<TextLanguage>) -> Self {
        self.language = PainterLanguage::new(language);
        self
    }

    /// The painter behind the child.
    #[must_use]
    pub fn painter(&self) -> Option<&Rc<dyn CustomPainter>> {
        self.background.painter()
    }

    /// The painter in front of the child.
    #[must_use]
    pub fn foreground_painter(&self) -> Option<&Rc<dyn CustomPainter>> {
        self.foreground.painter()
    }

    /// The size it takes without a child.
    #[must_use]
    pub const fn preferred_size(&self) -> Size {
        self.preferred_size
    }
}

impl Inspect for RenderCustomPaint {
    fn kind(&self) -> &'static str {
        "RenderCustomPaint"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        use flui_foundation::inspect::{DebugField, Unit, Value};
        out.field("has_painter", &self.painter().is_some())
            .default(&false);
        out.field(
            "has_foreground_painter",
            &self.foreground_painter().is_some(),
        )
        .default(&false);
        // An infinite extent means "as much as the parent allows".
        let size = self.preferred_size;
        out.field("preferred_width", &size.width)
            .unit(Unit::LogicalPx);
        out.field("preferred_height", &size.height)
            .unit(Unit::LogicalPx);
        // `CustomPainter: Debug` is already a supertrait bound (every
        // implementer must derive/implement it), so this reuses an
        // already-required impl rather than adding a new trait method —
        // lets a mounted-widget test read a concrete painter's resolved
        // field values back out (e.g. a themed color reaching the real
        // painter instance a build produced) without this render object
        // needing to know anything about what a painter actually paints.
        #[expect(
            deprecated,
            reason = "a painter is a user trait object with no typed value"
        )]
        out.value("painter", Value::Debug(DebugField::new(&self.painter())));
        #[expect(
            deprecated,
            reason = "a painter is a user trait object with no typed value"
        )]
        out.value(
            "foreground_painter",
            Value::Debug(DebugField::new(&self.foreground_painter())),
        );
    }
}

impl BoxLayout for RenderCustomPaint {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        if let Some(child) = child {
            let child = child.layout(room)?;
            let size = child.size();
            child.place(Offset::ZERO);
            return Ok(size);
        }
        // All the room there is, asked with no bound, is no content of its own.
        let extent = |axis, preferred: f64| {
            if room.asks(axis).is_some() && !preferred.is_finite() {
                0.0
            } else {
                preferred
            }
        };
        Ok(room.clamp(Size::new(
            extent(Axis::Horizontal, self.preferred_size.width),
            extent(Axis::Vertical, self.preferred_size.height),
        )))
    }
}

/// The cursor of `painter` over `at` where it is hit there; `unsaid` stands in for an answer it does
/// not give.
fn hit(painter: Option<&Rc<dyn CustomPainter>>, at: Offset, unsaid: bool) -> Option<CursorRequest> {
    painter
        .filter(|painter| painter.hit_test(at).unwrap_or(unsaid))
        .map(|painter| painter.mouse_cursor(at))
}

fn regions(painter: Option<&Rc<dyn CustomPainter>>, size: Size) -> Vec<SemanticsRegion> {
    painter.map_or_else(Vec::new, |painter| painter.semantics_regions(size))
}

impl Render for RenderCustomPaint {
    type Children = One<BoxProtocol>;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .paint(|shown, ctx| {
            shown.node.background.paint(ctx, &shown.node.language);
            ctx.paint_child();
            shown.node.foreground.paint(ctx, &shown.node.language);
        })
        .hit_over_child(|shown, at| hit(shown.node.foreground_painter(), at, false))
        .hit_under_child(|shown, at| hit(shown.node.painter(), at, true))
        .semantics_regions(|shown| SemanticsRegions {
            before_children: regions(shown.node.painter(), shown.size),
            after_children: regions(shown.node.foreground_painter(), shown.size),
            ..SemanticsRegions::default()
        });
}

/// Both painters go, though the first may panic as it does.
impl Drop for RenderCustomPaint {
    fn drop(&mut self) {
        let mut failure = FirstPanic::new();
        self.background.clear(&mut failure);
        self.foreground.clear(&mut failure);
        failure.resume();
    }
}
