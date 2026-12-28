//! A list scrolled under a clip that stays, drawn from the recordings of its rows.

use super::*;

/// The height of a row of [`ScrolledList`], in device pixels.
const ROW_HEIGHT: f64 = 20.0;
/// The width of [`ScrolledList`]'s target.
const LIST_WIDTH: u32 = 96;
/// Where the clip of [`ScrolledList`] begins: inside a row, so its edges
/// cut the rows they cross.
const CLIP_TOP: f64 = 7.0;

/// A list of `rows` boundaries `ROW_HEIGHT` apart, each a box and a label in
/// one chunk, in a list boundary scrolled under a clip of `visible` rows
/// fixed in the root, whose top and bottom edges cut a row each and the
/// glyphs of its label.
struct ScrolledList {
    owner: SceneOwner,
    list: SceneNodeId,
    surface: SurfaceKey,
}

impl ScrolledList {
    fn new(visible: usize, rows: usize) -> Self {
        use flui_layer::{ClipRectLayer, Effect};
        use flui_painting::paint::Clip;

        let height = visible as f64 * ROW_HEIGHT;
        let surface = SurfaceKey {
            size: (LIST_WIDTH, (height + 2.0 * CLIP_TOP) as u32),
            generation: flui_foundation::SurfaceGeneration::ZERO,
        };
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let list = writer.mint_node();
        let mut items = BoundaryContent::builder();
        for index in 0..rows {
            let node = writer.mint_node();
            items.slot(node);
            let mut canvas = Canvas::new();
            let shade = [Color::rgb(255, 230, 200), Color::rgb(200, 230, 255)][index % 2];
            canvas.draw_rect(
                Rect::from_xywh(0.0, 0.0, f64::from(LIST_WIDTH) - 8.0, ROW_HEIGHT - 2.0),
                &Paint::fill(shade),
            );
            paint_text(&mut canvas, &format!("Row {index}"), Offset::new(16.0, 2.0));
            let mut content = BoundaryContent::builder();
            content.chunk(Arc::new(Chunk::new(
                RenderId::new(index + 10),
                0,
                writer.next_content_version().expect("a content version"),
                canvas.finish(),
            )));
            writer.push(SceneOp::Publish {
                node,
                content: Arc::new(content.finish()),
            });
            writer.push(SceneOp::Place {
                node,
                placement: Placement::try_new(Offset::new(0.0, index as f64 * ROW_HEIGHT))
                    .expect("a finite offset"),
            });
        }
        writer.push(SceneOp::Publish {
            node: list,
            content: Arc::new(items.finish()),
        });
        let mut top = BoundaryContent::builder();
        top.push_effect(
            Effect::from(ClipRectLayer::new(
                Rect::from_xywh(0.0, CLIP_TOP, f64::from(LIST_WIDTH), height),
                Clip::HardEdge,
            )),
            RenderId::new(1),
            0,
        );
        top.slot(list);
        top.pop_effect();
        writer.push(SceneOp::Publish {
            node: root,
            content: Arc::new(top.finish()),
        });
        writer.push(SceneOp::Place {
            node: list,
            placement: Placement::try_new(Offset::ZERO).expect("a finite offset"),
        });
        owner.apply(surface).expect("the list applies");
        Self {
            owner,
            list,
            surface,
        }
    }

    /// Scrolls the list `offset` device pixels down its rows and answers the
    /// damage of the patch.
    fn scroll_to(&mut self, offset: f64) -> DamageRegion {
        let mut writer = self.owner.writer();
        writer.push(SceneOp::Place {
            node: self.list,
            placement: Placement::try_new(Offset::new(0.0, -offset)).expect("a finite offset"),
        });
        self.owner.apply(self.surface).expect("the scroll applies");
        self.owner.patch_damage()
    }

    fn version(&self) -> SceneVersion {
        self.owner.current().clone()
    }
}

/// A list scrolled by whole pixels under a fixed clip replays every row it
/// kept from the recording cache, the rows the clip's edges cut included:
/// the scissor is applied at the splice, not keyed (ADR-0306 §2). A frame,
/// full or partial, enters no row the clip hides whole, so a row records
/// only on the draws that admit it after the scroll brings it under the
/// clip. Each frame draws, pixel for pixel, what a capture that records
/// every chunk draws, the glyphs of a row captured while the clip cut it
/// and scrolled into view since included.
///
/// Red-check: with the scissor in the key, the rows each frame brings under
/// an edge record again; with the glyphs a captured chunk's scissor hides
/// culled from its recording, a row scrolled into view lacks them.
#[test]
fn scroll_one_row_under_fixed_clip() {
    const VISIBLE: usize = 10;
    const FRAMES: usize = 40;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    for (row, step) in [("one row a frame", ROW_HEIGHT), ("one pixel a frame", 1.0)] {
        let rows = VISIBLE + 4 + (FRAMES as f64 * step / ROW_HEIGHT).ceil() as usize;
        let mut list = ScrolledList::new(VISIBLE, rows);
        let size = list.surface.size;
        let mut cached = renderer.retained_capture(size).expect("capture");
        let mut recorded = renderer.retained_capture(size).expect("capture");
        recorded.keep_recorded_ir();
        let first = list.version();
        for capture in [&mut cached, &mut recorded] {
            apply(
                capture,
                DamageRegion::Full(flui_layer::FullReason::FirstFrame),
            );
            capture
                .render_scene(&Scene::from_version(first.clone()))
                .expect("the first frame renders");
        }
        // At most one row enters under the clip's bottom edge a frame, and a
        // row records on the draws that admit it and never after.
        let admit = u64::from(DRAWS_TO_ADMIT);
        let entered = (FRAMES as f64 * step / ROW_HEIGHT).ceil() as u64 + 1;
        let mut recorded_after_capture = 0;
        for frame in 1..=FRAMES {
            let damage = list.scroll_to(frame as f64 * step);
            let version = list.version();
            apply(&mut cached, damage);
            cached
                .render_scene(&Scene::from_version(version.clone()))
                .expect("a scrolled frame renders");
            full_frame(&mut recorded, &version, flui_layer::FullReason::DamageOff);
            // The full frame after the first draws, and so captures, every
            // row the clip shows or cuts, the cut ones with part of their
            // labels outside it, which a capture that culls by its scissor
            // would keep none of. From then on those rows replay, and a row
            // the scroll brings under the clip records until it is admitted.
            let counters = cached.counters();
            if frame + 1 == usize::from(DRAWS_TO_ADMIT) {
                assert_eq!(
                    counters.chunks_recorded,
                    VISIBLE as u64 + 1,
                    "{row}: precondition: the capture frame draws the rows the clip shows or cuts"
                );
            }
            if frame >= usize::from(DRAWS_TO_ADMIT) {
                assert!(
                    counters.recording_cache_hits + counters.chunks_recorded > VISIBLE as u64,
                    "{row}, frame {frame}: precondition: every row the clip shows is drawn \
                     ({counters:?})"
                );
                assert!(
                    counters.chunks_recorded <= admit,
                    "{row}, frame {frame}: only the rows the scroll brought in record \
                     ({counters:?})"
                );
                recorded_after_capture += counters.chunks_recorded;
            }
            let pixels = cached.read_rgba().expect("readback");
            assert_eq!(
                pixels_differing(&pixels, &recorded.read_rgba().expect("readback")),
                0,
                "{row}, frame {frame}: the scrolled frame draws as one that records every row"
            );
        }
        assert!(
            recorded_after_capture <= admit * entered,
            "{row}: every row replays once admitted, the cut ones included \
             ({recorded_after_capture} recorded for {entered} rows brought in)"
        );
    }
}
