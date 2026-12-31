//! The atlas over scripted rasterizers, which show what it does with each
//! answer, and over the engine's own. Placing is bookkeeping, so the devices
//! are wgpu's no-op ones but for the test that reads the texture back.

use std::cell::Cell;
use std::sync::Arc;

use flui_painting::glyphs::{
    FaceKey, FieldFineness, FontRasterizer, GlyphContent, GlyphImage, GlyphKey, GlyphRasterizer,
    SubpixelBin,
};
use rustc_hash::FxHashMap;

use super::{FontSource, GlyphAtlas, GlyphPlacements, GlyphSlotKind, MAX_BLANKS, UNREAD_DRAWS};
use crate::resources::memory::{MemoryClass, MemoryHolder, MemoryLedger, evict_aged, evict_to};
use crate::tests::support::Numbers;

fn atlas<R: GlyphRasterizer>(limit: u32, rasterizer: R) -> GlyphAtlas<R> {
    let (device, queue) = crate::tests::support::noop_device_and_queue_of_limit(limit);
    let pipelines = crate::tests::support::pipeline_set(&device, wgpu::TextureFormat::Rgba8Unorm);
    GlyphAtlas::new(
        device,
        queue,
        &pipelines.glyph_atlas_bind_group_layout,
        rasterizer,
    )
}

/// The byte at `at` of the bitmap of `key`: never clear.
fn texel(key: u32, at: u32) -> u8 {
    (key.wrapping_mul(97).wrapping_add(at) as u8).max(1)
}

/// Every key is a bitmap of a size its script gives, `None` for one it has no
/// bitmap for, and each is counted.
struct Scripted<F> {
    size: F,
    content: GlyphContent,
    calls: FxHashMap<u32, u32>,
}

impl<F: Fn(u32) -> Option<[u32; 2]>> Scripted<F> {
    fn new(content: GlyphContent, size: F) -> Self {
        Self {
            size,
            content,
            calls: FxHashMap::default(),
        }
    }

    fn calls(&self) -> u32 {
        self.calls.values().sum()
    }
}

impl<F: Fn(u32) -> Option<[u32; 2]>> GlyphRasterizer for Scripted<F> {
    type Key = u32;

    fn rasterize(&mut self, key: u32) -> Option<GlyphImage> {
        *self.calls.entry(key).or_default() += 1;
        let [width, height] = (self.size)(key)?;
        let bytes = if self.content == GlyphContent::Mask {
            1
        } else {
            4
        };
        let texels = (0..width * height * bytes)
            .map(|at| texel(key, at))
            .collect();
        Some(
            GlyphImage::try_new(0, 0, width, height, self.content, texels)
                .expect("a bitmap has valid bytes"),
        )
    }
}

/// Every key is a square mask of `side` texels.
fn squares(side: u32) -> Scripted<impl Fn(u32) -> Option<[u32; 2]>> {
    Scripted::new(GlyphContent::Mask, move |_| Some([side, side]))
}

/// Draws `key` in a recording of its own, and answers what it placed.
fn record<R: GlyphRasterizer>(atlas: &mut GlyphAtlas<R>, key: R::Key) -> GlyphPlacements {
    atlas.log_slots();
    assert!(atlas.slot(key).is_some(), "the glyph is placed");
    atlas.take_slot_log().expect("a placed glyph keeps the log")
}

fn send<R: GlyphRasterizer>(atlas: &mut GlyphAtlas<R>) {
    atlas
        .send(|copies| {
            drop(copies.finish());
            Ok(())
        })
        .expect("the copies are taken");
}

const FACE: FaceKey = FaceKey {
    blob_id: 1,
    index: 0,
};

fn font_rasterizer() -> FontRasterizer {
    let mut rasterizer = FontRasterizer::new();
    rasterizer
        .fonts_mut()
        .register_face(FACE, Arc::new(flui_painting::fonts::ROBOTO_REGULAR))
        .expect("Roboto is a face");
    rasterizer
}

fn key(glyph_id: u16, size: f32) -> GlyphKey {
    GlyphKey::new(FACE, glyph_id, size, SubpixelBin::Zero)
}

#[test]
fn rasterized_glyphs_land_and_equal_keys_share_a_slot() {
    let mut atlas = atlas(4096, font_rasterizer());
    let first: Vec<_> = (1..=200)
        .map(|gid| atlas.slot(key(gid, 18.0)).expect("placed"))
        .collect();
    let held = atlas.len();
    for (gid, before) in (1..=200).zip(&first) {
        let again = atlas.slot(key(gid, 18.0)).expect("placed");
        assert_eq!(again.texel, before.texel, "glyph {gid}");
        assert_eq!(again.size, before.size, "glyph {gid}");
    }
    assert_eq!(atlas.len(), held, "the second pass hits the cache");
    assert!(
        first.iter().all(|slot| slot.kind == GlyphSlotKind::Mask),
        "Roboto is masks"
    );
    assert!(
        first.iter().filter(|slot| !slot.is_empty()).count() > 100,
        "most glyphs have ink"
    );
}

/// A log names each tile once, with the texels of each distinct glyph drawn
/// from it. A glyph that misses because its page is full, which room freed
/// later could place, leaves no log, so what was drawn without it is not kept
/// to replay; one that misses the same way every frame (the rasterizer has no
/// bitmap for it, or it is larger than the device allows) leaves the log as
/// it is.
#[test]
fn a_glyph_the_atlas_cannot_place_leaves_no_slot_log() {
    // Key 0 is wider than the device, key 1 has no bitmap, key 2 and 3 are
    // small, key 4 is blank, the others take a cell each.
    let mut atlas = atlas(
        512,
        Scripted::new(GlyphContent::Mask, |key| match key {
            0 => Some([513, 1]),
            1 => None,
            2 | 3 => Some([3, key]),
            4 => Some([0, 0]),
            _ => Some([120, 120]),
        }),
    );
    let texels = |atlas: &mut GlyphAtlas<_>| {
        atlas
            .take_slot_log()
            .map(|log| log.0.iter().map(|read| read.texels).collect::<Vec<_>>())
    };
    atlas.log_slots();
    for key in [2, 2, 4, 3, 2] {
        assert!(atlas.slot(key).is_some(), "glyph {key} is placed");
    }
    assert_eq!(texels(&mut atlas), Some(vec![5 * 4 + 5 * 5]), "one tile");

    for (row, key) in [("wider than the device", 0), ("no bitmap", 1)] {
        atlas.log_slots();
        assert!(atlas.slot(2).is_some());
        assert!(atlas.slot(key).is_none(), "{row}: precondition: not placed");
        assert_eq!(texels(&mut atlas), Some(vec![5 * 4]), "{row}: repeats");
    }

    atlas.log_slots();
    let full = (10..40).find(|&key| atlas.slot(key).is_none());
    assert!(full.is_some(), "precondition: large glyphs fill the page");
    assert_eq!(atlas.take_slot_log(), None, "a full page leaves no log");
    assert_eq!(atlas.take_slot_log(), None, "the log ended");
}

/// A glyph larger than the device allows takes no room, and its next bitmap,
/// one that fits, is placed.
#[test]
fn a_device_oversized_glyph_is_asked_for_again() {
    for extent in [[511, 1], [1, 511]] {
        let asked = Cell::new(false);
        let mut atlas = atlas(
            512,
            Scripted::new(GlyphContent::Mask, |key| {
                Some(if key == 0 && !asked.replace(true) {
                    extent
                } else {
                    [1, 1]
                })
            }),
        );
        let healthy = atlas.slot(1).expect("a glyph of one texel");
        assert!(atlas.slot(0).is_none(), "{extent:?}: no room with a border");
        assert_eq!(atlas.churn().evictions, 0, "{extent:?}");
        assert_eq!(
            atlas.slot(1).map(|slot| slot.texel),
            Some(healthy.texel),
            "{extent:?}: the other glyph stays"
        );
        assert_eq!(atlas.slot(0).map(|slot| slot.size), Some([1, 1]));
    }
}

/// Letters as fields twice as fine, or canonical where asked for a compact one.
struct ThinLetters(u32);

impl GlyphRasterizer for ThinLetters {
    type Key = u32;

    fn rasterize(&mut self, key: u32) -> Option<GlyphImage> {
        let content = GlyphContent::Msdf(FieldFineness::Twice);
        Scripted::new(content, |_| Some([2 * self.0; 2])).rasterize(key)
    }

    fn rasterize_compact(&mut self, key: u32) -> Option<GlyphImage> {
        let content = GlyphContent::Msdf(FieldFineness::Once);
        Scripted::new(content, |_| Some([self.0; 2])).rasterize(key)
    }
}

/// No letter stays missing for the finer fields of others: once one finds no room, the window owes a frame, and
/// in it every field is canonical, for which the page has room (ADR-0620 §3).
///
/// Red-check: a page without room keeps the finer fields it has
/// ```diff
/// src/resources/glyph_atlas.rs
/// -            self.fields = Fields::Starved;
/// +            self.fields = Fields::Crowded;
/// ```
#[test]
fn a_page_without_room_for_finer_fields_holds_every_letter_as_a_canonical_one() {
    let mut atlas = atlas(1024, ThinLetters(56));
    // Room for 64 finer ones of 114 texels with their borders, and for 256 canonical ones of 58.
    let letters = 0..200;
    let mut frames = 0;
    let finer = loop {
        let finer: Vec<_> = (letters.clone())
            .filter_map(|key| atlas.slot(key))
            .map(|slot| slot.kind.is_finer())
            .collect();
        atlas.next_draw();
        frames += 1;
        assert!(frames > 1 || (finer[0] && finer.len() < letters.len()));
        if !atlas.owes_repaint() {
            break finer;
        }
        assert!(frames < 3, "one more frame shows them all");
    };
    assert_eq!(
        finer.len(),
        letters.len(),
        "every letter is shown after {frames} frames"
    );
    assert!(!finer.contains(&true), "as a canonical field");
    atlas.reset();
    assert!(atlas.slot(0).is_some_and(|slot| slot.kind.is_finer()));
}

/// A page that grows to its largest keeps each glyph where it is, asks the
/// rasterizer for nothing and sends each texel once: what the texture had
/// goes to the next one by a copy.
///
/// Red-check: take a tile the page copied for one never sent, and it is sent again from its CPU texels.
/// ```diff
/// src/resources/glyph_atlas/page_texture.rs
/// -            tile.sent = Some(tile.block);
/// -            used = used.with(tile.block.cells());
/// +            tile.sent = None;
/// +            used = used.with(tile.block.cells());
/// ```
#[test]
fn a_page_that_grows_moves_no_glyph_and_sends_no_texel_again() {
    const SIDE: u32 = 250;
    let mut atlas = atlas(4096, squares(SIDE));
    let mut slots = Vec::new();
    for key in 0..256 {
        slots.push(atlas.slot(key).expect("the page grows").texel);
        send(&mut atlas);
    }
    let churn = atlas.churn();
    assert_eq!(atlas.page_bytes(), 4096 * 4096);
    assert_eq!(churn.mask_grows, 7, "from no texture to the largest");
    assert_eq!(atlas.rasterizer_mut().calls(), 256);
    assert_eq!(
        churn.written_bytes,
        256 * u64::from(SIDE + 2) * u64::from(SIDE + 2),
        "each glyph with its border, once"
    );
    for (key, texel) in slots.iter().enumerate() {
        assert_eq!(atlas.slot(key as u32).map(|slot| slot.texel), Some(*texel));
    }
    let textures = atlas.take_texture_creations();
    assert_eq!(textures, 7);
}

/// A recording keeps the generations of its tiles while the page grows, and
/// loses them when the tile goes or moves.
///
/// Red-check: let `retain` ignore the generation, and the recording made before the reset is retained
/// over the glyph placed after it.
/// ```diff
/// src/resources/glyph_atlas/reads.rs
/// -            .all(|read| pages[read.page as usize].generation(read.tile) == Some(read.generation));
/// +            .all(|read| pages[read.page as usize].generation(read.tile).is_some());
/// ```
/// Red-check: leave the generation of a moved tile, and the recording draws from where it lay.
/// ```diff
/// src/resources/glyph_atlas/tiles.rs
/// -                    tile.generation = generation;
/// +                    let _ = generation;
/// ```
#[test]
fn a_recording_is_kept_until_its_tile_goes_or_moves() {
    let mut atlas = atlas(2048, squares(500));
    let first = record(&mut atlas, 0);
    let generation = atlas.generation_of(0);
    for key in 1..9 {
        assert!(atlas.slot(key).is_some());
    }
    assert_eq!(atlas.page_bytes(), 2048 * 2048, "precondition: it grew");
    assert_eq!(atlas.generation_of(0), generation, "a grown page keeps it");
    assert!(atlas.retain(&first));

    // The last tile lies off the half of the page that is left.
    let last = record(&mut atlas, 8);
    let was = atlas.slot(8).expect("placed").texel;
    for _ in 0..3 {
        atlas.next_draw();
    }
    assert!(atlas.retain(&last), "nothing moved yet");
    assert!(atlas.slot(0).is_some());
    atlas.next_draw();
    let now = atlas.reads.now().draw;
    assert!(atlas.evict_oldest(MemoryClass::Cache, now, 1).bytes > 0);
    assert!(
        atlas.retain(&first),
        "its tile lies inside the smaller page"
    );
    assert!(!atlas.retain(&last), "its tile lies elsewhere");
    let moved = atlas.slot(8).expect("the glyph is held");
    assert_ne!(moved.texel, was, "precondition: the tile moved");
    assert_eq!(atlas.rasterizer_mut().calls[&8], 1, "with its texels");

    atlas.reset();
    let again = record(&mut atlas, 0);
    assert!(!atlas.retain(&first), "a new placement, a new generation");
    assert!(atlas.retain(&again));

    atlas.log_slots();
    assert!(atlas.slot(0).is_some());
    atlas.reset();
    assert_eq!(atlas.take_slot_log(), None, "drawn on a page that went");
}

/// What a scope that was rewound read alone can go within the frame; what the
/// frame read before it, by a glyph or by a kept recording, stays, and so
/// does what the frame reads again after it.
///
/// Red-check: take the marks of the scope for the frame's, and the glyph after the rewind finds no room.
/// ```diff
/// src/resources/glyph_atlas.rs
/// -        self.reads.release_scope(&mut self.pages);
/// +        self.reads.commit_scope();
/// ```
/// Red-check: give back every mark, and it takes a tile an instance names.
/// ```diff
/// src/resources/glyph_atlas/reads.rs
/// -        if let Some(before) = page.read(place.tile, texels, self.now)
/// +        if let before = page.read(place.tile, texels, self.now).unwrap_or(0)
/// ```
/// Red-check: open no span at the rewind, and it takes the tile of the glyph drawn again.
/// ```diff
/// src/resources/glyph_atlas/reads.rs
/// -        self.span += 1;
/// -        for (page, tile, before) in self.scope.marks.drain(..) {
/// +        for (page, tile, before) in self.scope.marks.drain(..) {
/// ```
#[test]
fn a_rewound_scope_gives_back_only_what_it_alone_read() {
    for drawn_again in [false, true] {
        // Four cells a side, one glyph each.
        let mut atlas = atlas(512, squares(120));
        let recordings: Vec<_> = (0..16).map(|key| record(&mut atlas, key)).collect();
        atlas.next_draw();

        for (key, recording) in recordings.iter().enumerate().skip(1) {
            if key % 2 == 0 {
                assert!(atlas.retain(recording));
            } else if key != 5 {
                assert!(atlas.slot(key as u32).is_some());
            }
        }
        atlas.begin_scope();
        for key in 0..16 {
            assert!(atlas.slot(key).is_some(), "the scope draws them all");
        }
        atlas.release_scope();

        let mut gone = vec![5];
        if drawn_again {
            assert!(atlas.slot(0).is_some());
        } else {
            gone.push(0);
        }
        for new in 0..gone.len() as u32 {
            assert!(
                atlas.slot(100 + new).is_some(),
                "the room of a tile it alone read"
            );
        }
        assert!(atlas.slot(110).is_none(), "the others are the frame's");
        for key in 0..16 {
            assert_eq!(
                atlas.generation_of(key).is_none(),
                gone.contains(&key),
                "glyph {key}, drawn again {drawn_again}"
            );
        }
    }
}

/// A frame holds the tiles it reads, though they were read before in the same
/// draw: the windows of one executor turn share a draw.
///
/// Red-check: open no span as a frame ends, and a new glyph takes the tile of the glyph the open frame
/// drew.
/// ```diff
/// src/resources/glyph_atlas/reads.rs
/// -        self.now.frame += 1;
/// -        self.span += 1;
/// +        self.now.frame += 1;
/// ```
#[test]
fn a_frame_holds_what_the_one_before_it_read_too() {
    // Sixteen cells, one glyph each.
    let mut atlas = atlas(512, squares(120));
    for key in 0..16 {
        assert!(atlas.slot(key).is_some());
    }
    atlas.end_frame();
    let held = atlas.generation_of(0);
    assert!(atlas.slot(0).is_some());
    for key in 100..115 {
        assert!(atlas.slot(key).is_some(), "the other tiles may go");
    }
    assert!(atlas.slot(115).is_none(), "the open frame read each");
    assert_eq!(atlas.generation_of(0), held);
}

/// What a frame of `keys` did, and the closing of it.
#[derive(Debug, PartialEq, Eq)]
struct Closed {
    left_out: Vec<u32>,
    rasterized: u32,
    evicted: u64,
    owes_repaint: bool,
}

fn draw<F: Fn(u32) -> Option<[u32; 2]>>(
    atlas: &mut GlyphAtlas<Scripted<F>>,
    keys: impl IntoIterator<Item = u32>,
) -> Closed {
    let (calls, evicted) = (atlas.rasterizer_mut().calls(), atlas.churn().evictions);
    let left_out = keys
        .into_iter()
        .filter(|&key| atlas.slot(key).is_none())
        .collect();
    atlas.next_draw();
    Closed {
        left_out,
        rasterized: atlas.rasterizer_mut().calls() - calls,
        evicted: atlas.churn().evictions - evicted,
        owes_repaint: atlas.owes_repaint(),
    }
}

/// Text of more glyphs than the largest page holds leaves the same glyphs out
/// of every frame, each rasterized once a frame however often it is drawn,
/// and no frame lets another glyph go or owes a repaint for them. A window
/// that draws its own small text in turn changes nothing of that.
///
/// Red-check: clean the page for a dropped glyph without looking at what was read of a tile, and each
/// frame rasterizes the glyphs its end let go.
/// ```diff
/// src/resources/glyph_atlas/tiles.rs
/// -                tile.read < tile.filled && tile.read < self.cell * self.cell / 2
/// +                true
/// @@
/// -            let left = (unread + at as u32 + 1).saturating_sub(self.cells_for(texels));
/// +            let left = unread + at as u32 + 1;
/// ```
#[test]
fn text_larger_than_the_page_leaves_the_same_glyphs_out() {
    const TEXT: u32 = 18 * 16;
    for other in [0, 1, 8] {
        // Sixteen cells of sixteen glyphs.
        let mut atlas = atlas(512, squares(29));
        let mut before = Vec::new();
        for turn in 0..8 {
            let shown = draw(&mut atlas, (0..TEXT).chain(0..TEXT));
            let row = format!("beside {other} glyphs, turn {turn}");
            assert!(!shown.owes_repaint, "{row}");
            assert!(
                shown.left_out.len() >= 2 * 2 * 16,
                "{row}: the page is full"
            );
            if turn > 1 {
                assert_eq!(shown.left_out, before, "{row}");
                assert_eq!(
                    (shown.rasterized as usize, shown.evicted),
                    (before.len() / 2, 0),
                    "{row}: only they are asked for, once a frame"
                );
            }
            before = shown.left_out;
            let beside = draw(&mut atlas, 1000..1000 + other);
            if turn > 0 {
                assert_eq!(beside.rasterized, 0, "{row}: the other window's own");
            }
        }
    }
}

/// Text at rest that reads nearly every cell of the largest page is
/// rasterized once: a tile the frame reads little of stays where nothing else
/// lies on it.
///
/// Red-check: let the least read tile go whenever few cells are free, and its glyph is rasterized in
/// every frame.
/// ```diff
/// src/resources/glyph_atlas/tiles.rs
/// -                !tile.was_needed(draw)
/// +                true
/// @@
/// -            let left = (unread + at as u32 + 1).saturating_sub(self.cells_for(texels));
/// +            let left = unread + at as u32 + 1;
/// ```
#[test]
fn text_at_rest_on_a_full_page_is_not_packed_anew() {
    // Fifteen cells of four glyphs and one of a single glyph.
    let mut atlas = atlas(1024, squares(125));
    let first = draw(&mut atlas, 0..61);
    assert_eq!((first.left_out.len(), first.rasterized), (0, 61));
    assert_eq!(atlas.page_bytes(), 1024 * 1024, "precondition");
    for frame in 1..6 {
        let shown = draw(&mut atlas, 0..61);
        assert_eq!((shown.rasterized, shown.evicted), (0, 0), "frame {frame}");
    }
}

/// Glyphs that fit the page only once it is packed anew: the frame that finds
/// no room for them makes it, the next one draws them all, and those after it
/// rasterize nothing.
///
/// Red-check: clean only the tiles read less than a quarter, and the new glyphs stay out for good.
/// ```diff
/// src/resources/glyph_atlas/tiles.rs
/// -                tile.read < tile.filled && tile.read < self.cell * self.cell / 2
/// +                tile.read < tile.filled && tile.read < self.cell * self.cell / 4
/// ```
#[test]
fn a_page_with_room_between_its_glyphs_is_packed_anew_for_dropped_ones() {
    // Sixteen glyphs to a cell, five of which stay on the screen.
    let mut atlas = atlas(1024, squares(60));
    assert_eq!(draw(&mut atlas, 0..256).left_out.len(), 0);
    let text = || (0..256).filter(|key| key % 16 < 5).chain(1000..1128);
    let first = draw(&mut atlas, text());
    assert_eq!(first.left_out.len(), 128, "precondition: no cell is unread");
    assert!(first.owes_repaint, "{first:?}");
    let second = draw(&mut atlas, text());
    assert_eq!((second.left_out.len(), second.owes_repaint), (0, false));
    let third = draw(&mut atlas, text());
    assert_eq!((third.rasterized, third.evicted), (0, 0));
}

/// A glyph of four cells dropped by a frame that also dropped a small one is
/// drawn by the next, though that frame first draws again what went. On a
/// page the text reads whole it stays out, and nothing goes for it.
///
/// Red-check: let a new tile take the cells held back for it, and the large glyph stays out.
/// ```diff
/// src/resources/glyph_atlas/tiles.rs
/// -        let taken = self.taken().with(kept);
/// +        let taken = self.taken();
/// ```
/// Red-check: let a small glyph dropped after it take its place in memory, and it stays out too.
/// ```diff
/// src/resources/glyph_atlas/tiles.rs
/// -            self.texels += u64::from(texels);
/// +            self.blocks.clear();
/// +            self.texels += u64::from(texels);
/// ```
#[test]
fn a_large_glyph_gets_a_place_unless_the_page_is_read_whole() {
    const LARGE: u32 = 1000;
    // One glyph to a cell, every other one read: the next frame draws two again and has the cells
    // it cleared to put them in, which are the large one's.
    let size = |key| Some([if key == LARGE { 300 } else { 200 }; 2]);
    let mut atlas = self::atlas(1024, Scripted::new(GlyphContent::Mask, size));
    assert_eq!(draw(&mut atlas, 0..16).left_out.len(), 0);
    let text = || (0..16).filter(|key| key % 2 == 0).chain([LARGE]);
    assert_eq!(draw(&mut atlas, text()).left_out, [LARGE], "precondition");
    assert_eq!(draw(&mut atlas, text()).left_out.len(), 0);

    let size = |key| Some([if key == LARGE { 300 } else { 125 }; 2]);
    // Four glyphs to a cell.
    let mut atlas = self::atlas(1024, Scripted::new(GlyphContent::Mask, size));
    assert_eq!(draw(&mut atlas, 0..64).left_out.len(), 0);
    let text = || (0..64).filter(|key| key % 4 == 0).chain([LARGE, 100]);
    let first = draw(&mut atlas, text());
    assert_eq!(first.left_out, [LARGE, 100], "precondition");
    assert!(first.owes_repaint);
    let text = || (0..64).filter(|key| key % 4 == 0).chain([100, LARGE]);
    assert_eq!(draw(&mut atlas, text()).left_out.len(), 0);
    let third = draw(&mut atlas, text());
    assert_eq!((third.rasterized, third.evicted), (0, 0));

    let mut atlas = self::atlas(1024, Scripted::new(GlyphContent::Mask, size));
    for frame in 0..4 {
        let shown = draw(&mut atlas, (0..64).chain([LARGE]));
        assert_eq!(shown.left_out, [LARGE], "frame {frame}");
        assert_eq!((shown.evicted, shown.owes_repaint), (0, false));
    }
}

/// Two windows that draw in turn hold more glyphs than the budget: each glyph
/// is rasterized once, since the budget's order takes nothing read lately.
/// Once one of them stops, its share goes.
///
/// Red-check: spare nothing from the budget, and each draw throws out the other window's text.
/// ```diff
/// src/resources/glyph_atlas.rs
/// -            IDLE_EVICTION_DRAWS
/// +            0
/// ```
#[test]
fn windows_that_draw_in_turn_over_the_budget_keep_their_glyphs() {
    let mut atlas = atlas(1024, squares(200));
    let mut ledger = MemoryLedger::default();
    let draw = |atlas: &mut GlyphAtlas<_>, ledger: &mut MemoryLedger, window: u32| {
        ledger.advance_tick();
        atlas.begin_draw(ledger.tick());
        for key in 0..3 {
            assert!(atlas.slot(window * 3 + key).is_some());
        }
        atlas.end_frame();
        let mut holders: [&mut dyn MemoryHolder; 1] = [atlas];
        let _ = evict_aged(ledger, &mut holders);
        let _ = evict_to(ledger, &mut holders, 0);
    };
    for turn in 0..200 {
        draw(&mut atlas, &mut ledger, turn % 2);
    }
    assert_eq!(atlas.rasterizer_mut().calls(), 6, "each glyph once");
    let both = atlas.page_bytes();
    for _ in 0..200 {
        draw(&mut atlas, &mut ledger, 0);
    }
    assert!(atlas.page_bytes() < both, "the idle window's share went");
    assert_eq!(atlas.rasterizer_mut().calls(), 6, "the other kept its own");
}

/// With no budget to press it, a page stays as it is for a minute of draws
/// that read none of it, and then gives its memory back, all of it where
/// nothing is read; the draws that go on reading a tile keep it.
///
/// Red-check: answer no `max_age`, and the page keeps the size it grew to.
/// ```diff
/// src/resources/glyph_atlas.rs
/// -        (class == MemoryClass::Cache).then_some(UNREAD_DRAWS)
/// +        let _ = class;
/// +        None
/// ```
#[test]
fn a_page_nobody_reads_gives_its_memory_back() {
    for (row, still_read) in [("nothing is read", false), ("one glyph is", true)] {
        let mut atlas = atlas(4096, squares(500));
        let mut ledger = MemoryLedger::default();
        let mut now = |atlas: &mut GlyphAtlas<_>, draws: u64| {
            for _ in 0..draws {
                ledger.advance_tick();
                atlas.begin_draw(ledger.tick());
                if still_read {
                    assert!(atlas.slot(0).is_some());
                }
                atlas.end_frame();
                let _ = evict_aged(&ledger, &mut [atlas]);
            }
            atlas.page_bytes()
        };
        for key in 0..9 {
            assert!(atlas.slot(key).is_some());
        }
        let grown = atlas.page_bytes();
        assert_eq!(grown, 2048 * 2048, "{row}: precondition");
        assert_eq!(now(&mut atlas, UNREAD_DRAWS), grown, "{row}: too soon");
        let left = if still_read { 1024 * 512 } else { 0 };
        assert_eq!(now(&mut atlas, 1), left, "{row}");
        send(&mut atlas);
        assert!(!atlas.is_resized());
        assert!(atlas.slot(1).is_some(), "{row}: and it is drawn anew");
    }
}

/// The pages are cache whole, and a texture that went is counted until the
/// submissions that may read it are done.
#[test]
fn the_pages_are_reported_as_cache_and_a_dropped_texture_as_retiring() {
    let mut atlas = atlas(4096, squares(500));
    let mut ledger = MemoryLedger::default();
    assert_eq!(ledger.measure(&mut [&mut atlas]).cache, 0, "no texture yet");
    assert!(atlas.slot(0).is_some());
    send(&mut atlas);
    let cell = 512 * 512;
    let memory = ledger.measure(&mut [&mut atlas]);
    assert_eq!((memory.pinned, memory.cache), (0, cell));
    let [none, first] = [0, 1].map(crate::device::domain::SubmissionSerial::new);
    ledger.sweep(none, first);
    assert!(atlas.slot(1).is_some());
    send(&mut atlas);
    let memory = ledger.measure(&mut [&mut atlas]);
    assert_eq!(memory.cache, 3 * cell, "the larger page and the one it was");
    ledger.sweep(first, first);
    assert_eq!(ledger.measure(&mut [&mut atlas]).cache, 2 * cell);
}

/// A submission the domain refuses leaves an atlas that holds nothing, so no
/// recording of it is drawn, and draws the next frame anew.
#[test]
fn a_refused_copy_empties_the_atlas() {
    let mut atlas = atlas(4096, squares(500));
    let recording = record(&mut atlas, 0);
    send(&mut atlas);
    assert!(atlas.slot(1).is_some());
    let refused = atlas.send(|_| Err(crate::error::Error::Timeout));
    assert!(matches!(refused, Err(crate::error::Error::Timeout)));
    assert_eq!((atlas.len(), atlas.page_bytes()), (0, 0));
    assert!(!atlas.retain(&recording));
    atlas.next_draw();
    assert!(atlas.slot(0).is_some() && atlas.slot(1).is_some());
    send(&mut atlas);
    assert_eq!(atlas.page_bytes(), 2 * 512 * 512);
}

/// Two sources whose keys are equal keep a glyph each. Forgetting one drops
/// its glyphs and its rasterizer, not the other's, and a tile that goes later
/// takes along only the glyphs that were placed on it.
///
/// Red-check: let a tile that goes take its keys out of every source, and it takes the other source's
/// glyph, or the one placed again, out of its table.
/// ```diff
/// src/resources/glyph_atlas.rs
/// -            let Some(source) = self.sources.iter_mut().find(|held| held.name == source) else {
/// -                continue;
/// -            };
/// -            if let std::collections::hash_map::Entry::Occupied(glyph) = source.glyphs.entry(key)
/// -                && glyph.get().slot.kind.page() == kind
/// -                && glyph.get().place.is_some_and(|place| place.tile == tile)
/// -            {
/// -                glyph.remove();
/// -            }
/// +            let _ = (source, tile, kind);
/// +            for held in &mut self.sources {
/// +                held.glyphs.remove(&key);
/// +            }
/// ```
#[test]
fn each_font_source_has_its_own_glyphs() {
    let side = |side| Scripted::new(GlyphContent::Mask, move |_| Some([side, side]));
    // Sixteen cells of one glyph each.
    let mut atlas: GlyphAtlas<Scripted<_>> = atlas(512, side(100_u32));
    let ordinary = atlas.slot(0).expect("placed");
    atlas.select_source(FontSource::Plugin, false, || side(90));
    let plugin = atlas.slot(0).expect("placed");
    assert_eq!((ordinary.size, plugin.size), ([100, 100], [90, 90]));

    atlas.select_source(FontSource::Ordinary, false, || unreachable!("it has one"));
    assert_eq!(atlas.slot(0).map(|slot| slot.texel), Some(ordinary.texel));
    assert_eq!(atlas.rasterizer_mut().calls(), 1);

    atlas.next_draw();
    atlas.select_source(FontSource::Plugin, true, || side(80));
    let again = atlas.slot(0).expect("placed again");
    assert_eq!(again.size, [80, 80], "by the new rasterizer");
    atlas.next_draw();
    // The page fills, so the tiles of the first draw go, the oldest first.
    for key in 1..=15 {
        assert!(atlas.slot(key).is_some());
    }
    assert!(atlas.churn().evictions >= 2, "precondition: both went");
    assert_eq!(atlas.slot(0).map(|slot| slot.texel), Some(again.texel));
    assert_eq!(atlas.rasterizer_mut().calls[&0], 1, "it kept its place");
    atlas.select_source(FontSource::Ordinary, false, || unreachable!("it has one"));
    assert_eq!(atlas.len(), 0, "the ordinary glyph went with its tile");
}

/// The pages number their tiles apart: the mask tile a key was on before its
/// source was reset does not take along the colour glyph the key names now,
/// though each is the first of its page.
#[test]
fn a_key_drawn_again_in_colour_outlives_the_mask_it_was() {
    let all = |content| Scripted::new(content, |_| Some([100, 100]));
    let mut atlas = atlas(512, all(GlyphContent::Mask));
    assert!(atlas.slot(0).is_some());
    atlas.next_draw();
    atlas.select_source(FontSource::Ordinary, true, || all(GlyphContent::Color));
    let color = atlas.slot(0).expect("placed");
    atlas.next_draw();
    let first = atlas.reads.now().draw.before(1);
    assert!(atlas.evict_oldest(MemoryClass::Cache, first, 1).bytes > 0);
    assert_eq!(atlas.churn().evictions, 1, "precondition: the mask went");
    assert_eq!(atlas.slot(0).map(|slot| slot.texel), Some(color.texel));
    assert_eq!(atlas.rasterizer_mut().calls[&0], 1, "it kept its place");
}

/// Glyphs without ink take no tile, so no tile takes them along: once there
/// are too many they are all asked for again, and the others stay.
#[test]
fn glyphs_without_ink_are_bounded() {
    let mut atlas = atlas(
        512,
        Scripted::new(GlyphContent::Mask, |key| {
            Some(if key == 0 { [9, 9] } else { [0, 0] })
        }),
    );
    for key in 0..=2 * MAX_BLANKS as u32 + 1 {
        assert_eq!(atlas.slot(key).expect("held").is_empty(), key != 0);
        assert!(atlas.len() <= MAX_BLANKS + 1, "at {key}");
    }
    assert_eq!(atlas.page_bytes(), 128 * 128);
    assert!(atlas.slot(0).is_some());
    assert_eq!(atlas.rasterizer_mut().calls[&0], 1);
}

/// Whatever a page went through, its texture holds each glyph where its slot
/// is, with clear texels around it: over frames of random glyphs a page grows
/// and its tiles are copied, at its limit new glyphs are laid over the texels
/// of tiles that went, and between frames it gets smaller and its tiles move.
///
/// Red-check: leave out `owe_all`, and a glyph has what an older tile left beside it.
/// ```diff
/// src/resources/glyph_atlas/page_texture.rs
/// -                texels.owe_all();
/// ```
/// Red-check: copy a tile from its new place, and a glyph shows another's texels.
/// ```diff
/// src/resources/glyph_atlas/page_texture.rs
/// -                    at(&old.texture, corner(from, cell)),
/// +                    at(&old.texture, corner(tile.block, cell)),
/// ```
#[test]
fn the_texture_holds_each_glyph_where_its_slot_is() {
    const LIMIT: u32 = 1024;
    let Some((device, queue)) = crate::tests::support::try_test_device_with_limits(
        "glyph page",
        wgpu::Limits {
            max_texture_dimension_2d: LIMIT,
            ..wgpu::Limits::default()
        },
    ) else {
        return;
    };
    let size = |key: u32| {
        Some(match key % 9 {
            0 => [300, 40 + key % 200],
            row => [8 + (key * 37) % (20 * row), 9 + (key * 53) % (25 * row)],
        })
    };
    for content in [GlyphContent::Mask, GlyphContent::Color] {
        let pipelines =
            crate::tests::support::pipeline_set(&device, wgpu::TextureFormat::Rgba8Unorm);
        let mut atlas = GlyphAtlas::new(
            Arc::clone(&device),
            Arc::clone(&queue),
            &pipelines.glyph_atlas_bind_group_layout,
            Scripted::new(content, size),
        );
        let submit = |atlas: &mut GlyphAtlas<_>| {
            atlas
                .send(|copies| {
                    let _ = queue.submit(copies.finish());
                    Ok(())
                })
                .expect("the copies are submitted");
        };
        let (mut numbers, mut moved, mut shrunk) = (Numbers::new(0x5EED), 0, 0);
        for step in 0..48 {
            // A few frames of much text, then more of little, so that tiles go
            // unread and a smaller page can hold the rest.
            let glyphs = if step % 12 < 6 { 24 } else { 3 };
            for flush in 0..2 {
                for _ in 0..glyphs {
                    let _ = atlas.slot(numbers.below(400));
                }
                submit(&mut atlas);
                holds_its_glyphs(&atlas, content, &device, &queue, (step, flush));
            }
            atlas.next_draw();
            if step % 12 > 8 {
                let before = atlas.reads.now().draw.before(2);
                let bytes = atlas.evict_oldest(MemoryClass::Cache, before, 1).bytes;
                shrunk += u32::from(bytes > 0);
                moved += atlas.pages.iter().filter(|page| page.moved()).count();
                submit(&mut atlas);
                holds_its_glyphs(&atlas, content, &device, &queue, (step, 2));
            }
        }
        assert!(
            atlas.churn().evictions > 100 && shrunk > 3 && moved > 0,
            "precondition: {:?}, {shrunk} shrinks, {moved} moved",
            atlas.churn()
        );
    }
}

/// Asserts that the texture of the page of `content` shows every glyph the
/// atlas has a place for, and two clear texels around it: a turned glyph is
/// sampled up to the second.
fn holds_its_glyphs<R: GlyphRasterizer<Key = u32>>(
    atlas: &GlyphAtlas<R>,
    content: GlyphContent,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    at: (u32, u32),
) {
    let kind = GlyphSlotKind::from_content(content).page();
    let page = &atlas.pages[kind as usize];
    let Some(texture) = atlas.textures[kind as usize].texture() else {
        assert_eq!(atlas.len(), 0, "{at:?}: glyphs without a texture");
        return;
    };
    let bytes = page.bytes_per_texel;
    let (width, height) = (texture.width(), texture.height());
    let shown =
        crate::tests::support::readback_texels(device, queue, texture, width, height, bytes);
    for (&key, glyph) in &atlas.sources[0].glyphs {
        let place = glyph.place.expect("every glyph of the script has ink");
        let corner = page.corner(place.tile);
        let [left, top] = [0, 1].map(|axis| corner[axis] + place.at[axis]);
        let [glyph_width, glyph_height] = glyph.slot.size;
        for y in 0..glyph_height + 4 {
            let start = ((top + y - 2) * width + left - 2) * bytes;
            let row = &shown[start as usize..][..((glyph_width + 4) * bytes) as usize];
            let expected = |at: usize| {
                let x = at as u32 / bytes;
                let inside =
                    (2..glyph_width + 2).contains(&x) && (2..glyph_height + 2).contains(&y);
                if inside {
                    texel(
                        key,
                        ((y - 2) * glyph_width + x - 2) * bytes + at as u32 % bytes,
                    )
                } else {
                    0
                }
            };
            if let Some(wrong) = (0..row.len()).find(|&at| row[at] != expected(at)) {
                panic!(
                    "{content:?} at {at:?}: glyph {key} of {:?} in row {y} of its box, byte {wrong}: {} for {}",
                    glyph.slot.size,
                    row[wrong],
                    expected(wrong)
                );
            }
        }
    }
}
