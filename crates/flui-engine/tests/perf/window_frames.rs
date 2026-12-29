//! What a window's renderer does for the frames of a scene of 1 000 chunks: the raster side of
//! a frame, held with no render object over it (ADR-0396 §5, ADR-0406 §5).
//!
//! Each scenario presents scene versions to a renderer of [`WindowRenderers`] and holds the
//! counters of one frame. Its budget is the shape of that work: a first frame records what it
//! draws, and every later one records what changed and what came into view.

use std::sync::Arc;

use flui_engine::testing::{WindowRenderer, WindowRenderers};
use flui_foundation::geometry::{Offset, RRect, Rect};
use flui_foundation::{RasterCounters, RenderId, SurfaceGeneration};
use flui_layer::testing::{Present, WindowFrame};
use flui_layer::{
    BoundaryContent, Chunk, DamageRegion, FullReason, Placement, SceneNodeId, SceneOp, SceneOwner,
    SceneWriter, SurfaceKey, TextureUpdates,
};
use flui_painting::{Canvas, DisplayList, ShapedParagraph, paint::Paint, styling::Color};
use flui_testing::perf::Held;

use crate::{baselines, paragraph};

const CHUNKS: usize = 1_000;
const WIDTH: u32 = 800;
const HEIGHT: u32 = 600;

/// The columns of [`Page::grid`], whose 1 000 cells are all in view.
const COLUMNS: usize = 40;
const CELL: f64 = 20.0;

/// The whole frames after which a renderer keeps the recording of a chunk it draws: the second
/// draw of a chunk is the one it captures (ADR-0304 §9).
const FRAMES_TO_KEEP: usize = 2;

/// The height of a row of [`Page::list`], of which 15 fill the window.
const ROW: f64 = 40.0;
const ROWS_IN_VIEW: u64 = (HEIGHT as f64 / ROW) as u64;

/// A page of [`CHUNKS`] boundaries of one chunk each over a panel, and the window that shows it.
struct Page {
    owner: SceneOwner,
    panel: SceneNodeId,
    /// The node every item stands in: what a scroll moves.
    items: SceneNodeId,
    nodes: Vec<SceneNodeId>,
    window: WindowRenderer,
}

impl Page {
    /// A page whose item `i` draws `item(i)` at `at(i)`, or `None` on a host with no usable GPU.
    fn new(item: impl Fn(usize) -> DisplayList, at: impl Fn(usize) -> Offset<f64>) -> Option<Self> {
        let renderers = match pollster::block_on(WindowRenderers::try_new()) {
            Ok(renderers) => renderers,
            Err(error) => {
                assert!(
                    std::env::var_os("FLUI_REQUIRE_GPU").is_none(),
                    "FLUI_REQUIRE_GPU is set, but no GPU adapter was available: {error}"
                );
                eprintln!("perf skipped: no GPU adapter ({error})");
                return None;
            }
        };
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let [panel, items] = std::array::from_fn(|_| writer.mint_node());
        let nodes: Vec<_> = (0..CHUNKS).map(|_| writer.mint_node()).collect();
        publish(&mut writer, panel, CHUNKS, panel_of(Color::WHITE));
        for (index, &node) in nodes.iter().enumerate() {
            publish(&mut writer, node, index, item(index));
            place(&mut writer, node, at(index));
        }
        for (node, children) in [(items, &nodes[..]), (root, &[panel, items])] {
            let mut content = BoundaryContent::builder();
            for &child in children {
                content.slot(child);
            }
            writer.push(SceneOp::Publish {
                node,
                content: Arc::new(content.finish()),
            });
        }
        Some(Self {
            owner,
            panel,
            items,
            nodes,
            window: renderers
                .open((WIDTH, HEIGHT))
                .expect("a window's renderer"),
        })
    }

    /// 1 000 cells, 40 to a row, every one in view.
    fn grid() -> Option<Self> {
        Self::new(
            |index| cell(shade(index)),
            |index| {
                Offset::new(
                    (index % COLUMNS) as f64 * CELL,
                    (index / COLUMNS) as f64 * CELL,
                )
            },
        )
    }

    /// 1 000 rows of a line of text, 15 of them in view.
    fn list() -> Option<Self> {
        let text = paragraph();
        Self::new(
            |index| row(&text, shade(index)),
            |index| Offset::new(0.0, index as f64 * ROW),
        )
    }

    /// Presents the page whole until the renderer keeps the recording of every chunk it draws,
    /// as a window that stood for a few frames does.
    fn warm(&mut self) {
        for _ in 0..FRAMES_TO_KEEP {
            self.present(true);
        }
        let (counters, _) = self.present(true);
        assert_eq!(counters.chunks_recorded, 0, "a warm page: {counters:?}");
    }

    /// Applies what is queued and presents it with the damage of its patch, or whole.
    fn present(&mut self, whole: bool) -> (RasterCounters, DamageRegion) {
        let surface = SurfaceKey::new((WIDTH, HEIGHT), SurfaceGeneration::ZERO);
        self.owner.apply(surface).expect("the page applies");
        let damage = if whole {
            DamageRegion::Full(FullReason::FirstFrame)
        } else {
            self.owner.patch_damage()
        };
        let textures = TextureUpdates::default();
        let counters = self
            .window
            .present(WindowFrame::new(self.owner.current(), damage, &textures))
            .expect("the frame draws");
        (counters, damage)
    }
}

/// Queues `drawn` as the one chunk of `node`, painted by render object `painter`.
fn publish(writer: &mut SceneWriter<'_>, node: SceneNodeId, painter: usize, drawn: DisplayList) {
    let version = writer.next_content_version().expect("a content version");
    let mut content = BoundaryContent::builder();
    content.chunk(Arc::new(Chunk::new(
        RenderId::new(painter + 1),
        0,
        version,
        drawn,
    )));
    writer.push(SceneOp::Publish {
        node,
        content: Arc::new(content.finish()),
    });
}

fn place(writer: &mut SceneWriter<'_>, node: SceneNodeId, at: Offset<f64>) {
    writer.push(SceneOp::Place {
        node,
        placement: Placement::try_new(at).expect("a finite offset"),
    });
}

fn shade(index: usize) -> Color {
    Color::rgb((index % 200) as u8, 120, 180)
}

fn panel_of(color: Color) -> DisplayList {
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(WIDTH), 4.0 * CELL),
        &Paint::fill(color),
    );
    canvas.finish()
}

fn cell(color: Color) -> DisplayList {
    let mut canvas = Canvas::new();
    canvas.draw_rrect(
        RRect::from_rect_circular(Rect::from_xywh(1.0, 1.0, CELL - 2.0, CELL - 2.0), 4.0),
        &Paint::fill(color),
    );
    canvas.finish()
}

/// A row whose ink stays inside it, so no row outside the window touches its edge.
fn row(text: &Arc<ShapedParagraph>, color: Color) -> DisplayList {
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 1.0, f64::from(WIDTH), ROW - 2.0),
        &Paint::fill(color),
    );
    canvas.draw_paragraph(text, Offset::new(8.0, 10.0), Color::BLACK);
    canvas.finish()
}

fn hold(scenario: &str, counters: &RasterCounters) -> Held {
    baselines().hold(scenario, &flui_testing::raster_counters(counters))
}

/// How many rects the damage of a partial frame has.
fn rects(damage: DamageRegion) -> usize {
    match damage {
        DamageRegion::Region(region) => region.rects().len(),
        other => panic!("a partial frame, not {other:?}"),
    }
}

/// The first frame of 1 000 chunks records each of them once and draws them in a number of
/// calls they do not set.
#[test]
fn window_first_frame() {
    let Some(mut page) = Page::grid() else { return };
    let (counters, _) = page.present(true);
    let _held = hold("window_first_frame", &counters);
    assert_eq!(counters.chunks_recorded, CHUNKS as u64 + 1);
    assert_eq!(counters.recording_cache_hits, 0);
    assert!(counters.gpu.draws < 10, "{counters:?}");
}

/// A cell of 1 000 that changes its colour is all its frame records, draws and uploads.
#[test]
fn window_recolored_chunk() {
    let Some(mut page) = Page::grid() else { return };
    page.warm();
    let index = CHUNKS / 2;
    publish(
        &mut page.owner.writer(),
        page.nodes[index],
        index,
        cell(Color::RED),
    );
    let (counters, damage) = page.present(false);
    let _held = hold("window_recolored_chunk", &counters);
    assert_eq!(rects(damage), 1);
    assert_eq!(counters.chunks_recorded, 1);
    assert!(counters.gpu.uploaded_bytes > 0, "{counters:?}");
}

/// A panel that changes its colour under five rows of cells is all its frame records: the cells
/// the one rect of its damage reaches are replayed from what the renderer kept, and the others are
/// culled.
#[test]
fn window_panel_under_chunks() {
    let Some(mut page) = Page::grid() else { return };
    page.warm();
    publish(
        &mut page.owner.writer(),
        page.panel,
        CHUNKS,
        panel_of(Color::BLUE),
    );
    let (counters, damage) = page.present(false);
    let _held = hold("window_panel_under_chunks", &counters);
    assert_eq!(rects(damage), 1);
    assert_eq!(counters.region_passes, 1);
    assert_eq!(counters.chunks_recorded, 1);
    // The panel ends at the edge of the fifth row, which its damage touches.
    assert_eq!(counters.recording_cache_hits, 5 * COLUMNS as u64);
}

/// A list of 1 000 rows scrolled by the height of its window records the rows that came into
/// view and no other.
#[test]
fn window_scrolled_one_screen() {
    let Some(mut page) = Page::list() else { return };
    page.warm();
    place(
        &mut page.owner.writer(),
        page.items,
        Offset::new(0.0, -f64::from(HEIGHT)),
    );
    let (counters, _) = page.present(false);
    let _held = hold("window_scrolled_one_screen", &counters);
    assert_eq!(counters.chunks_recorded, ROWS_IN_VIEW, "{counters:?}");
    // The panel, which stands still behind the rows.
    assert_eq!(counters.recording_cache_hits, 1, "{counters:?}");
}
