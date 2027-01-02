//! Pixels of a viewport that holds its scroll in one layer (ADR-0622), against the same rows drawn
//! at the places the scroll gives them, with no layer.
//!
//! Rows 7.3 long in two colours fill a window 32 long at three pixel ratios. Scrolled within its
//! range the window lies on the device grid (ADR-0425 §6), and at its end where the last row meets
//! the window's edge, inside a device pixel. A layer whose own translation is rounded, on top of the
//! edges of what it holds, shows as a row of pixels in the other row's colour.
//!
use flui_engine::HeadlessRenderer;
use flui_foundation::Leaf;
use flui_foundation::geometry::{DevicePixelRatio, Rect, Size};
use flui_objects::{
    HeaderFrameRecord, RenderColoredBox, RenderPinnedHeaderSliver, RenderSliverToBoxAdapter,
    RenderViewport,
};
use flui_painting::paint::Paint;
use flui_painting::styling::Color;
use flui_rendering::constraints::{AxisDirection, BoxConstraints};
use flui_rendering::context::{BoxLayoutContext, PaintContext};
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::testing::{SceneHost, TreeNode, box_node, sliver_node, tree};
use flui_rendering::traits::RenderBox;
use flui_rendering::view::{OffsetWriteCause, ScrollPosition};

/// The window's side, in logical pixels.
const SIDE: f64 = 32.0;
const ROW: f64 = 7.3;
const ROWS: u32 = 21;

fn color(row: u32) -> Color {
    if row.is_multiple_of(2) {
        Color::rgb(255, 0, 0)
    } else {
        Color::rgb(0, 0, 255)
    }
}

/// The rows of a viewport scrolled to `scroll`, drawn where they lie in the window.
/// `pinned`, the first stands at the top edge over the others.
#[derive(Debug)]
struct Rows {
    scroll: f64,
    pinned: bool,
}

impl flui_foundation::inspect::Inspect for Rows {
    fn kind(&self) -> &'static str {
        "Rows"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Rows {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(ctx.constrain(Size::new(SIDE, SIDE)))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Leaf>) {
        let first = u32::from(self.pinned);
        for row in (first..ROWS).chain(0..first) {
            let by = if row < first { 0.0 } else { self.scroll };
            let top = f64::from(row) * ROW - by;
            let place = Rect::from_ltwh(0.0, top, SIDE, ROW);
            ctx.canvas().draw_rect(place, &Paint::fill(color(row)));
        }
    }
}

struct ScrolledView {
    owner: PipelineOwner,
    scene: SceneHost,
    side: u32,
}

impl ScrolledView {
    fn new(root: TreeNode, ratio: f64) -> Self {
        let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
        let (root, _) = tree::mount(&mut owner, root);
        owner.set_root_id(Some(root));
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(SIDE, SIDE))));
        owner.set_device_pixel_ratio(DevicePixelRatio::try_new(ratio).expect("a ratio"));
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a small whole number"
        )]
        let side = (SIDE * ratio) as u32;
        Self {
            owner,
            scene: SceneHost::new(),
            side,
        }
    }

    /// The middle column of a frame, top to bottom.
    fn column(&mut self, renderer: &HeadlessRenderer) -> Vec<[u8; 4]> {
        let layers = (self.scene.run_frame(&mut self.owner))
            .expect("the frame succeeds")
            .expect("the frame paints");
        let pixels = renderer
            .render_layer_tree(&layers, (self.side, self.side))
            .expect("the readback");
        let side = self.side as usize;
        (0..side)
            .map(|row| {
                let at = (row * side + side / 2) * 4;
                <[u8; 4]>::try_from(&pixels[at..at + 4]).expect("an RGBA pixel")
            })
            .collect()
    }
}

/// One window scrolled on and on shows at each offset what the rows drawn with no layer show, at
/// the end of its range too, and so does a header it keeps at its top edge in a space of its own.
pub(super) fn a_scrolled_viewport_shows_its_rows_on_the_pixels_they_have_without_its_layer() {
    // No skip without an adapter: a readback that passes without one proves nothing.
    let renderer =
        pollster::block_on(HeadlessRenderer::try_new()).expect("a GPU adapter for readback");

    let cases = [1.0, 1.25, 1.5].map(|ratio| [(ratio, false), (ratio, true)]);
    for (ratio, pinned) in cases.into_iter().flatten() {
        let (position, writer) = ScrollPosition::with_writer(0.0);
        let mut viewport = box_node(RenderViewport::with_offset(
            AxisDirection::TopToBottom,
            AxisDirection::LeftToRight,
            position.clone(),
        ));
        for row in 0..ROWS {
            let shown = if row.is_multiple_of(2) {
                RenderColoredBox::red(SIDE, ROW)
            } else {
                RenderColoredBox::blue(SIDE, ROW)
            };
            let shown = box_node(shown);
            let sliver = if pinned && row == 0 {
                sliver_node(RenderPinnedHeaderSliver::new(HeaderFrameRecord::new()))
            } else {
                sliver_node(RenderSliverToBoxAdapter::new())
            };
            viewport = viewport.child(sliver.child(shown));
        }
        let mut viewport = ScrolledView::new(viewport, ratio);
        let _ = viewport.column(&renderer);
        // As the viewport sums it, since an offset beside it is laid out on the grid.
        let end = position.max_scroll_extent();
        assert!((end - 121.3).abs() < 1e-9, "off the grid at each ratio");
        // Whole device pixels, as a viewport is laid out at, and the end of the range.
        for scroll in [4.0, 20.0, 60.0, 100.0, end, 36.0] {
            writer.set_pixels(scroll, OffsetWriteCause::Ballistic);
            let rows = box_node(Rows { scroll, pinned });
            assert_eq!(
                viewport.column(&renderer),
                ScrolledView::new(rows, ratio).column(&renderer),
                "scrolled to {scroll} at {ratio}, pinned {pinned}"
            );
        }
    }
}
