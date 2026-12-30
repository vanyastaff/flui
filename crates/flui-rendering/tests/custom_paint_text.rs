//! A custom painter shapes text through the text context its paint call
//! lends, and the loan records the painting node, so a font registered later
//! paints it again; a painter that never asks is not recorded.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{DevicePixelRatio, Offset, Point, Rect, Size};
use flui_objects::{RenderCustomPaint, RenderFlex};
use flui_painting::paint::Paint;
use flui_painting::styling::Color;
use flui_painting::typography::{TextLanguage, TextSpan, TextStyle};
use flui_painting::{Canvas, DrawOp, TextConstraints, TextPainter};
use flui_rendering::layout::Mounted;
use flui_rendering::{
    PipelineOwner, TextContextHandle,
    constraints::BoxConstraints,
    delegates::{CustomPaintContext, CustomPainter},
    error::RenderError,
    testing::{DrawList, SceneHost, box_node, tree, update_render_object},
};

const PROBE_MONO: &[u8] = include_bytes!("../../flui-painting/assets/fonts/probe-mono-100.ttf");
const ROBOTO: &[u8] = include_bytes!("../../flui-painting/assets/fonts/Roboto-Regular.ttf");

/// Paints its label, shaped through the context's text loan.
#[derive(Debug)]
struct LabelPainter(&'static str);

impl CustomPainter for LabelPainter {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let width = ctx.size().width;
        let mut label = TextPainter::new()
            .with_text(TextSpan::new(self.0))
            .with_text_direction(TextDirection::Ltr);
        ctx.text()
            .expect("the paint pass lends the text context")
            .measurement()
            .layout(&mut label, TextConstraints::of_width(0.0, width))
            .expect("the label lays out");
        label.paint(ctx.canvas(), Offset::ZERO);
    }

    fn should_repaint(&self, _old_delegate: &dyn CustomPainter) -> bool {
        false
    }
}

/// Fills its box and never asks for text.
#[derive(Debug)]
struct FillPainter;

impl CustomPainter for FillPainter {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let area = Rect::from_origin_size(Point::ZERO, ctx.size());
        ctx.canvas().draw_rect(area, &Paint::fill(Color::RED));
    }

    fn should_repaint(&self, _old_delegate: &dyn CustomPainter) -> bool {
        false
    }
}

/// Records whether its loan was refused as busy.
#[derive(Debug)]
struct LoanOutcome(Rc<Cell<Option<bool>>>);

impl CustomPainter for LoanOutcome {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let busy = matches!(ctx.text(), Err(RenderError::TextContextBusy));
        self.0.set(Some(busy));
    }

    fn should_repaint(&self, _old_delegate: &dyn CustomPainter) -> bool {
        false
    }
}

fn custom_paint(painter: impl CustomPainter) -> Mounted<RenderCustomPaint> {
    Mounted::new(RenderCustomPaint::new(
        Some(Rc::new(painter)),
        None,
        Size::new(120.0, 24.0),
    ))
}

/// A pipeline over `text` with `spec` mounted under loose root constraints.
fn mount(
    text: &TextContextHandle,
    spec: tree::TreeNode,
) -> (PipelineOwner, tree::RenderLabelRegistry) {
    let mut owner = PipelineOwner::new(text.clone());
    let (root, labels) = tree::mount(&mut owner, spec);
    owner.set_root_id(Some(root));
    owner.set_root_constraints(Some(BoxConstraints::loose(Size::new(400.0, 400.0))));
    (owner, labels)
}

fn label_and_fill() -> tree::TreeNode {
    box_node(Mounted::new(RenderFlex::column()))
        .child(box_node(custom_paint(LabelPainter("42 %"))).label("label"))
        .child(box_node(custom_paint(FillPainter)).label("fill"))
}

fn needs_paint(owner: &PipelineOwner, id: flui_foundation::RenderId) -> bool {
    owner
        .render_tree()
        .get(id)
        .expect("the node is live")
        .needs_paint()
}

/// The painter's label reaches the frame as a text command. Fails if the
/// paint pass lends a painter no text context, or the shaped label is not
/// drawn on the node's canvas.
#[test]
fn a_custom_painter_draws_text_through_its_context() {
    let text = TextContextHandle::standalone();
    let (mut owner, _) = mount(&text, label_and_fill());
    let mut scene = SceneHost::new();
    scene
        .run_frame(&mut owner)
        .expect("the frame paints")
        .expect("the first frame produces a layer tree");
    let commands = DrawList::of_scene(Some(scene.version()), |_| true);
    assert_eq!(
        commands.texts(),
        ["42 %"],
        "the label is drawn as text: {commands:?}"
    );
    assert!(
        !commands.rects().is_empty(),
        "the fill painter still draws: {commands:?}"
    );
}

/// Only the painter that asked for text is recorded, and registering a face
/// marks it, and not its sibling, for paint again. Fails if paint lends an
/// unrecorded source (the label would keep its old shaping), or if every
/// painter is recorded whether it asks or not.
#[test]
fn a_font_change_repaints_only_the_painter_that_shaped_text() {
    let text = TextContextHandle::standalone();
    let (mut owner, labels) = mount(&text, label_and_fill());
    let label = labels.get("label").expect("labelled");
    let fill = labels.get("fill").expect("labelled");
    let result = SceneHost::new().run_frame(&mut owner);
    result.expect("the first frame paints");
    assert_eq!(
        owner.text_measurer_count(),
        1,
        "the label painter alone measured text"
    );

    owner.drain_pending_dirty();
    assert!(!needs_paint(&owner, label), "no font changed yet");

    text.with(|text| text.fonts().register_font(PROBE_MONO))
        .expect("the probe face loads");
    owner.drain_pending_dirty();

    assert!(
        needs_paint(&owner, label),
        "the painter that shaped text repaints"
    );
    assert!(
        !needs_paint(&owner, fill),
        "a painter that never asked for text is not marked"
    );
}

/// Paints `U+015F`, which Roboto draws with a comma in Romanian, in the language around it: at once
/// or within a bounded drawing.
#[derive(Debug)]
struct CedillaPainter {
    is_bounded: bool,
}

impl CedillaPainter {
    fn write(ctx: &mut CustomPaintContext<'_>) {
        let style = TextStyle::new().with_font_family("Roboto");
        let mut label = TextPainter::new()
            .with_text(TextSpan::styled("\u{15f}", style))
            .with_text_direction(TextDirection::Ltr);
        ctx.text()
            .expect("the paint pass lends the text context")
            .measurement()
            .layout(&mut label, TextConstraints::of_width(0.0, 100.0))
            .expect("the label lays out");
        label.paint(ctx.canvas(), Offset::ZERO);
    }
}

impl CustomPainter for CedillaPainter {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        if self.is_bounded {
            let area = Rect::from_origin_size(Point::ZERO, ctx.size());
            ctx.draw_within(area, Self::write);
        } else {
            Self::write(ctx);
        }
    }

    fn should_repaint(&self, _old_delegate: &dyn CustomPainter) -> bool {
        false
    }
}

/// Another language paints again a node whose painter wrote, whatever its `should_repaint` says,
/// and no other. The same language marks nothing.
///
/// Red-check: `CustomPaintContext::text` lends the context in no language:
///
/// ```diff
/// src/delegates/custom_paint_context.rs
/// -        Ok(lend_text(source)?.in_language(language))
/// +        lend_text(source).inspect(|_| _ = language)
/// ```
///
/// Red-check: `PainterLanguage::update` marks paint for a painter that never wrote:
///
/// ```diff
/// src/delegates/painter_language.rs
/// -        if self.is_asked.get() {
/// +        if self.is_asked.get() || true {
/// ```
///
/// Red-check: a bounded drawing is handed no language:
///
/// ```diff
/// src/delegates/custom_paint_context.rs
/// -        let language = self.language;
/// +        let language = None;
/// ```
#[test]
fn another_language_repaints_only_the_painter_that_wrote() {
    let tag = |tag: &str| Some(tag.parse::<TextLanguage>().expect("a language"));
    let update = |owner: &mut PipelineOwner, id, painter: Rc<dyn CustomPainter>, language| {
        let size = Size::new(120.0, 24.0);
        let mut next = RenderCustomPaint::new(Some(painter), None, size).language(language);
        update_render_object::<Mounted<RenderCustomPaint>>(owner, id, |node| {
            node.update(&mut next)
        });
        owner.drain_pending_dirty();
        needs_paint(owner, id)
    };
    for is_bounded in [false, true] {
        let text = TextContextHandle::standalone();
        text.with(|text| text.fonts().register_font(ROBOTO))
            .expect("the fixture font loads");
        let column = box_node(Mounted::new(RenderFlex::column()))
            .child(box_node(custom_paint(CedillaPainter { is_bounded })).label("label"))
            .child(box_node(custom_paint(FillPainter)).label("fill"));
        let (mut owner, labels) = mount(&text, column);
        let label = labels.get("label").expect("labelled");
        let fill = labels.get("fill").expect("labelled");
        let mut scene = SceneHost::new();
        let mut drawn = |owner: &mut PipelineOwner| {
            scene.run_frame(owner).expect("the frame paints");
            let mut glyphs = Vec::new();
            for command in DrawList::of_scene(Some(scene.version()), |_| true) {
                if let DrawOp::Paragraph { paragraph, .. } = command.op {
                    for run in paragraph.runs() {
                        glyphs.extend(run.glyphs().iter().map(|glyph| glyph.id));
                    }
                }
            }
            glyphs
        };
        let none = drawn(&mut owner);
        assert_eq!(none.len(), 1, "one letter");

        let label_painter = || Rc::new(CedillaPainter { is_bounded });
        assert!(update(&mut owner, label, label_painter(), tag("ro")));
        assert!(
            !update(&mut owner, fill, Rc::new(FillPainter), tag("ro")),
            "a painter that never wrote is not marked"
        );
        let romanian = drawn(&mut owner);
        assert_ne!(romanian, none, "bounded: {is_bounded}");

        assert!(!update(&mut owner, label, label_painter(), tag("ro")));
        assert!(update(&mut owner, label, label_painter(), tag("tr")));
        assert_eq!(drawn(&mut owner), none, "Turkish has the common form");
    }
}

/// A painter whose loan meets one already held gets the typed refusal, and
/// its node is not poisoned for it. Fails if the paint loan borrows the
/// shared context unconditionally (a panic) or ignores the competing loan.
#[test]
fn a_painter_that_finds_the_context_lent_is_refused_as_busy() {
    let text = TextContextHandle::standalone();
    let outcome = Rc::new(Cell::new(None));
    let (mut owner, _) = mount(&text, box_node(custom_paint(LoanOutcome(outcome.clone()))));
    let mut scene = SceneHost::new();
    let result = text.with(|_| scene.run_frame(&mut owner));
    result.expect("a refused loan does not fail the frame");
    assert_eq!(outcome.get(), Some(true), "the loan was refused as busy");
}

/// A context built apart from a paint pass draws, and refuses text with a
/// typed error instead of panicking.
#[test]
fn a_context_without_text_refuses_the_loan() {
    let mut canvas = Canvas::new();
    let mut ctx =
        CustomPaintContext::without_text(&mut canvas, Size::new(10.0, 10.0), DevicePixelRatio::ONE);
    assert!(matches!(
        ctx.text(),
        Err(RenderError::TextContextUnavailable)
    ));
    FillPainter.paint(&mut ctx);
    assert_eq!(canvas.finish().iter().len(), 1, "the painter still draws");
}

/// A painter that says it writes no text is lent none in a paint pass: its box follows no language,
/// so what it wrote would stay as it was after a change of one.
#[test]
fn a_painter_that_writes_none_is_refused_the_loan() {
    #[derive(Debug)]
    struct Silent(Rc<Cell<bool>>);

    impl CustomPainter for Silent {
        fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
            self.0.set(matches!(
                ctx.text(),
                Err(RenderError::TextContextUnavailable)
            ));
        }

        fn writes_text(&self) -> bool {
            false
        }

        fn should_repaint(&self, _old_delegate: &dyn CustomPainter) -> bool {
            false
        }
    }

    let is_refused = Rc::new(Cell::new(false));
    let silent = custom_paint(Silent(Rc::clone(&is_refused)));
    let (mut owner, _) = mount(&TextContextHandle::standalone(), box_node(silent));
    (SceneHost::new().run_frame(&mut owner)).expect("a refused loan does not fail the frame");
    assert!(is_refused.get());
}
