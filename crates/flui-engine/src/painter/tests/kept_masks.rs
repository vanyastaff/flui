//! A clip mask is kept for the draws after the one that cut it, and found by
//! its contours (ADR-0499 §6).

use super::{
    clip_frames::{Rendered, Stage},
    *,
};
use crate::{
    device::domain::SubmissionSerial,
    record::{
        budget::RecordingBudget,
        clip_chain::{ClipChain, ClipOp},
        clip_contour::ClipContours,
        clip_geometry::{ValidatedAffine, ValidatedClip},
    },
    replay::clip_mask::{
        kept::{KeptMasks, MaskKey},
        sheet::SheetMask,
    },
    resources::{
        memory::{MemoryHolder as _, MemoryLedger, evict_to},
        texture_pool::TexturePool,
    },
};
use flui_foundation::{
    MemoryHolderKind,
    geometry::{Offset, Point},
    memory::MemoryPressureLevel,
};
use flui_painting::{
    paint::{Clip, Paint, Path},
    styling::Color,
};

const SIZE: (u32, u32) = (96, 64);

/// A triangle, which no scissor and no slot is, at `at`, filled red.
fn triangle(painter: &mut FramePainter, at: (f64, f64)) {
    let mut path = Path::new();
    path.move_to(Point::new(1.0, 2.0));
    path.line_to(Point::new(25.0, 8.0));
    path.line_to(Point::new(10.0, 27.0));
    path.close();
    painter.save();
    painter.translate(Offset::new(at.0, at.1));
    painter.clip_path_operation(&path, Clip::AntiAlias, ClipOp::Intersect);
    painter.draw_rect(
        Rect::from_ltrb(0.0, 0.0, 30.0, 30.0),
        &Paint::fill(Color::rgb(255, 0, 0)),
    );
    painter.restore();
}

fn frame(stage: &mut Stage, at: &[(f64, f64)]) -> Rendered {
    stage
        .next_frame(|painter| {
            for &at in at {
                triangle(painter, at);
            }
        })
        .expect("the frame draws")
}

/// The red of `frame`'s pixels in the 30 by 30 at `at`.
fn cut_at(frame: &Rendered, at: (u32, u32)) -> Vec<u8> {
    (at.1..at.1 + 30)
        .flat_map(|y| (at.0..at.0 + 30).map(move |x| (y * SIZE.0 + x) as usize * 4))
        .map(|pixel| frame.pixels[pixel])
        .collect()
}

/// A clip that stands still, moves by whole pixels or stands twice in a frame
/// is drawn with the mask there is, and with the pixels of a mask of its own.
/// One that moves by a part of a pixel is cut anew.
///
/// Red-check: with `KeptMasks::find` finding nothing, the second frame draws a
/// mask.
/// ```diff
/// src/replay/clip_mask/kept.rs
/// -        let mask = self.masks.get_mut(&key)?;
/// +        let mask = self.masks.get_mut(&key).filter(|_| false)?;
/// ```
/// With the points of a contour not on their grid, 41.3 differs from 4.3 by more
/// than 37 in its last bits, and the last frame draws two.
/// ```diff
/// src/record/clip_contour.rs
/// -        let pixel = on_grid(self.to_pixels.transform_point2(at));
/// +        let pixel = self.to_pixels.transform_point2(at);
/// ```
#[test]
fn a_clip_that_moves_by_whole_pixels_keeps_its_mask() {
    let mut stage = Stage::new(SIZE);
    let first = frame(&mut stage, &[(4.0, 6.0)]);
    assert_eq!(first.work.clip_masks, 1);
    let cut = cut_at(&first, (4, 6));
    assert!(
        cut.contains(&0) && cut.contains(&255) && cut.iter().any(|&red| red != 0 && red != 255),
        "the triangle has an inside, an outside and an edge"
    );
    /// The row, where the triangles stand, the masks the frame draws.
    type Row = (&'static str, &'static [(f64, f64)], u64);
    let rows: [Row; 6] = [
        ("stands still", &[(4.0, 6.0)], 0),
        ("moves by whole pixels", &[(41.0, 17.0)], 0),
        ("stands twice", &[(4.0, 6.0), (50.0, 30.0)], 0),
        ("moves by half a pixel", &[(41.5, 17.0)], 1),
        ("moves by tenths of a pixel", &[(4.3, 6.7)], 1),
        (
            "and by whole pixels from there",
            &[(41.3, 17.7), (60.3, 33.7)],
            0,
        ),
    ];
    let mut failures = Vec::new();
    for (row, at, masks) in rows {
        let drawn = frame(&mut stage, at);
        if drawn.work.clip_masks != masks {
            failures.push(format!("{row}: {} masks", drawn.work.clip_masks));
        }
        for &(x, y) in at {
            if x.fract() == 0.0 && cut_at(&drawn, (x as u32, y as u32)) != cut {
                failures.push(format!("{row}: other pixels at {x}, {y}"));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");

    let mut fresh = Stage::new(SIZE);
    let twice = frame(&mut fresh, &[(4.0, 6.0), (50.0, 30.0)]);
    assert_eq!(
        twice.work.clip_masks, 1,
        "two copies in one frame share one"
    );
    assert_eq!(cut_at(&twice, (50, 30)), cut);
}

/// A mask of a frame that was not submitted holds nothing, so the next frame
/// draws its own, and the one after it reads that; a mask the lost frame only
/// read stays.
///
/// Red-check: with `KeptMasks::end_frame` keeping what an unsubmitted frame
/// drew, a mask is kept after the first frame.
/// ```diff
/// src/replay/clip_mask/kept.rs
/// -        self.give_back(|sheet| sheet.mask_owner != MaskOwner::Submitted);
/// ```
#[test]
fn a_mask_of_a_lost_frame_is_not_read() {
    let mut stage = Stage::new(SIZE);
    stage
        .lost_frame(|painter| triangle(painter, (4.0, 6.0)))
        .expect("the frame encodes");
    assert_eq!(stage.kept_masks(), 0);
    let drawn = frame(&mut stage, &[(4.0, 6.0)]);
    assert_eq!(drawn.work.clip_masks, 1);
    let cut = cut_at(&drawn, (4, 6));
    assert!(cut.contains(&255));

    stage
        .lost_frame(|painter| triangle(painter, (4.0, 6.0)))
        .expect("the frame encodes");
    let after = frame(&mut stage, &[(4.0, 6.0)]);
    assert_eq!(after.work.clip_masks, 0);
    assert_eq!(cut_at(&after, (4, 6)), cut);
}

/// A mask outlives eight draws that do not use it, whether they draw anything
/// or not. The ninth takes it once every window of the draw has had its frame,
/// and its texture is the next mask's then: a clip that changes in every frame
/// holds nine.
///
/// Red-check: with `KEPT_DRAWS` one less, the mask is gone after eight draws.
/// ```diff
/// src/replay/clip_mask/kept.rs
/// -const KEPT_DRAWS: u64 = 8;
/// +const KEPT_DRAWS: u64 = 7;
/// ```
/// With `KeptMasks::end_draw` called by `KeptMasks::end_frame` too, the ninth
/// draw's first window takes it.
/// ```diff
/// src/replay/clip_mask/kept.rs
/// +        self.end_draw();
///          self.give_back(|sheet| sheet.mask_owner != MaskOwner::Submitted);
/// ```
/// With no call of it, the mask outlives any number of draws.
/// ```diff
/// src/painter/memory.rs
/// -        self.replay.clips.kept.end_draw();
/// ```
#[test]
fn a_mask_no_draw_uses_goes_back_to_the_pool() {
    let mut stage = Stage::new(SIZE);
    let _ = frame(&mut stage, &[(4.0, 6.0)]);
    for _ in 0..8 {
        let _ = frame(&mut stage, &[]);
        assert_eq!(stage.kept_masks(), 1);
    }
    // The ninth draw has two windows, and the second reads the mask.
    stage.painter().defer_memory_pass(true);
    let _ = frame(&mut stage, &[]);
    assert_eq!(frame(&mut stage, &[(4.0, 6.0)]).work.clip_masks, 0);
    stage.painter().memory_pass();
    stage.painter().defer_memory_pass(false);
    for draw in 1..=9 {
        assert_eq!(stage.kept_masks(), 1, "before draw {draw}");
        stage.painter().begin_draw();
        stage.painter().close_draw_memory();
    }
    assert_eq!(stage.kept_masks(), 0);
    for step in 1..16 {
        let at = f64::from(step) / 64.0;
        let work = frame(&mut stage, &[(4.0 + at, 6.0)]).work;
        assert_eq!(work.clip_masks, 1, "step {step}");
        if step > 10 {
            assert_eq!(work.texture_creations, 0, "step {step}");
        }
    }
    assert_eq!(stage.kept_masks(), 9);
}

/// The contours of a rectangle `right` pixels wide on a mask of 32 by 32.
fn rectangle(right: f64) -> ClipContours {
    let clip = ClipChain::default()
        .append(
            ValidatedClip::rect(Rect::from_ltrb(1.5, 1.5, right, 20.5)).expect("finite"),
            ValidatedAffine::try_new(glam::DMat4::IDENTITY).expect("finite"),
            ClipOp::Intersect,
            false,
            &mut RecordingBudget::default_frame(),
        )
        .expect("within budget");
    let mut contours = ClipContours::default();
    clip.contours_into(glam::DVec2::ZERO, (32, 32), usize::MAX, &mut contours)
        .expect("finite");
    contours
}

/// The mask of `contours`, alone in its texture.
fn alone(key: MaskKey, contours: &ClipContours) -> [SheetMask; 1] {
    [SheetMask::new(key, contours.clone(), (32, 32), false)]
}

/// Two contours whose hashes agree are still two masks, and the second is
/// drawn for its frame alone.
///
/// Red-check: without the comparison of the contours in `KeptMasks::find`, the
/// narrow rectangle is given the mask of the wide one.
/// ```diff
/// src/replay/clip_mask/kept.rs
/// -        if !readable || !mask.contours.cut_alike(contours) {
/// +        if !readable {
/// ```
#[test]
fn a_mask_is_found_by_its_contours_and_not_by_their_hash() {
    let mut pool = TexturePool::with_capacity(crate::tests::support::noop_device(), 8);
    let mut mask = || pool.acquire(32, 32, wgpu::TextureFormat::R8Unorm);
    let (wide, narrow) = (rectangle(30.5), rectangle(10.5));
    let key = MaskKey::of(&wide);
    let mut kept = KeptMasks::default();
    kept.begin_replay();
    assert!(kept.keep(mask(), alone(key, &wide)).is_none());
    assert!(kept.find(key, &wide).is_some());
    assert!(kept.find(key, &narrow).is_none());
    assert!(
        kept.keep(mask(), alone(key, &narrow)).is_some(),
        "the place is taken"
    );
    kept.commit();
    assert!(kept.find(key, &wide).is_some());
    assert!(kept.find(key, &narrow).is_none());
}

/// What one replay of a frame draws another of the same frame does not read:
/// a caller may give each an encoder and submit them in an order of its own.
///
/// Red-check: with `MaskOwner::Open` readable from any replay, the second finds it.
/// ```diff
/// src/replay/clip_mask/kept.rs
/// -            MaskOwner::Open(replay) => replay == self.replay,
/// +            MaskOwner::Open(_) => true,
/// ```
#[test]
fn a_replay_does_not_read_what_another_of_its_frame_drew() {
    let mut pool = TexturePool::with_capacity(crate::tests::support::noop_device(), 8);
    let contours = rectangle(30.5);
    let key = MaskKey::of(&contours);
    let mut kept = KeptMasks::default();
    kept.begin_replay();
    let mask = pool.acquire(32, 32, wgpu::TextureFormat::R8Unorm);
    assert!(kept.keep(mask, alone(key, &contours)).is_none());
    assert!(kept.find(key, &contours).is_some());
    kept.begin_replay();
    assert!(kept.find(key, &contours).is_none());
    kept.commit();
    assert!(kept.find(key, &contours).is_some());
}

/// The memory ledger counts a mask once: as lent by the layer pool while the
/// frame that draws it is open, and as kept from then on. Under moderate
/// pressure the masks the last draw used stay within the budget, as any cache
/// does, and critical pressure takes them.
///
/// Red-check: with `KeptMasks::report` counting the masks of an open frame,
/// that frame holds twice the bytes.
/// ```diff
/// src/replay/clip_mask/kept.rs
/// -        let bytes = self.submitted().fold(0_u64, |sum, (_, sheet)| {
/// +        let bytes = self.sheets.iter().fold(0_u64, |sum, (_, sheet)| {
/// ```
/// With the kept masks left out of the painter's holders, the frames after it
/// hold none.
/// ```diff
/// src/painter/memory.rs
/// -        let mut holders: [&mut dyn MemoryHolder; 15] = [
/// +        let mut holders: [&mut dyn MemoryHolder; 14] = [
/// @@
/// -            &mut self.replay.clips.kept,
/// ```
/// With `ClipReplayState::reclaim` giving every mask back, none is left after
/// moderate pressure.
/// ```diff
/// src/replay/clip.rs
///          self.frame_masks.clear();
/// -        self.kept.end_frame();
/// +        self.kept = Default::default();
///          self.bindings.clear();
///          self.bindings.shrink_to_fit();
/// ```
#[test]
fn the_ledger_counts_a_kept_mask_and_takes_it_back() {
    let mut stage = Stage::new(SIZE);
    let layers = MemoryHolderKind::LayerTextures;
    let before = stage.painter().memory_snapshot().holder(layers);
    // The box around the triangle, whole pixels, a byte each.
    let mask = 24 * 25;
    let open = stage
        .lost_frame(|painter| triangle(painter, (4.0, 6.0)))
        .expect("the frame encodes");
    assert_eq!(open.holder(layers) - before, mask);
    for _ in 0..2 {
        let _ = frame(&mut stage, &[(4.0, 6.0)]);
        assert_eq!(
            stage.painter().memory_snapshot().holder(layers) - before,
            mask
        );
    }
    stage.painter().reclaim(MemoryPressureLevel::Moderate);
    assert_eq!(frame(&mut stage, &[(4.0, 6.0)]).work.clip_masks, 0);
    stage.painter().reclaim(MemoryPressureLevel::Critical);
    assert_eq!(stage.kept_masks(), 0);
    assert_eq!(frame(&mut stage, &[(4.0, 6.0)]).work.clip_masks, 1);
}

/// Over the budget the mask the oldest draw used goes first, one the current
/// draw used or drew stays, and the bytes of one that went stay counted until
/// the submissions that read it are done.
///
/// Red-check: with `KeptMasks::oldest` answering nothing, all four stay.
/// ```diff
/// src/replay/clip_mask/kept.rs
/// -            .filter(|used| *used < now)
/// +            .filter(|_| false)
/// ```
/// With `used < before` left out of `KeptMasks::evict_oldest`, the current draw's
/// go as well.
/// ```diff
/// src/replay/clip_mask/kept.rs
/// -            .filter(|(_, sheet)| sheet.used < before)
/// +            .filter(|_| true)
/// ```
/// With `dropped` left alone, no byte is retired.
/// ```diff
/// src/replay/clip_mask/kept.rs
/// -                self.dropped.add(MemoryClass::Cache, bytes);
/// ```
#[test]
fn the_budget_takes_the_mask_used_longest_ago() {
    let mut pool = TexturePool::with_capacity(crate::tests::support::noop_device(), 8);
    let mut ledger = MemoryLedger::default();
    let mut kept = KeptMasks::default();
    let clips = [30.5, 25.5, 20.5, 15.5].map(rectangle);
    let key = MaskKey::of;
    let bytes = 32 * 32;
    for contours in &clips {
        ledger.advance_tick();
        kept.begin_draw(ledger.tick());
        kept.begin_replay();
        let mask = pool.acquire(32, 32, wgpu::TextureFormat::R8Unorm);
        assert!(kept.keep(mask, alone(key(contours), contours)).is_none());
        kept.commit();
        kept.end_frame();
    }
    ledger.sweep(SubmissionSerial::default(), SubmissionSerial::new(4));
    // The current draw reads the first and has drawn the last.
    assert!(kept.find(key(&clips[0]), &clips[0]).is_some());
    assert_eq!(ledger.measure(&mut [&mut kept]).cache, 4 * bytes);

    let left = |kept: &KeptMasks| {
        clips
            .each_ref()
            .map(|contours| kept.holds(key(contours), contours))
    };
    let _ = evict_to(&mut ledger, &mut [&mut kept], 3 * bytes);
    assert_eq!(left(&kept), [true, false, true, true]);
    let _ = evict_to(&mut ledger, &mut [&mut kept], 0);
    assert_eq!(left(&kept), [true, false, false, true]);
    assert_eq!(kept.edges_held(), clips[0].edges().len() * 2);
    assert_eq!(ledger.measure(&mut [&mut kept]).cache, 4 * bytes);
    ledger.sweep(SubmissionSerial::new(4), SubmissionSerial::new(4));
    assert_eq!(ledger.measure(&mut [&mut kept]).cache, 2 * bytes);
}

/// Places whose triangles are cut in different ways, a part of a pixel off each time.
const APART: [(f64, f64); 6] = [
    (0.1, 0.2),
    (32.3, 0.4),
    (63.6, 1.7),
    (1.2, 32.9),
    (31.8, 33.3),
    (64.5, 31.6),
];

/// The masks that a pass asks for are drawn in one, and each cuts as one drawn alone does. A later frame
/// finds each of them there.
///
/// Red-check: read a mask from the first texel of its texture.
/// ```diff
/// src/shaders/include/clip_mask_read.wgsl
/// -coverage = textureLoad(final_clip_mask, texel + final_clip_consumer.place_extent.xy, 0).r;
/// +coverage = textureLoad(final_clip_mask, texel, 0).r;
/// ```
/// Begin a mask between two tiles.
/// ```diff
/// src/replay/clip_mask/sheet.rs
/// -mask.room = (room(mask.pixels.0), room(mask.pixels.1));
/// +let _ = (room, &mask.pixels);
/// ```
/// Forget where a kept mask lies.
/// ```diff
/// src/replay/clip_mask/kept.rs
/// -            at: mask.at,
/// -            whole: mask.whole,
/// -        })
/// +            at: [0; 2],
/// +            whole: mask.whole,
/// +        })
/// ```
#[test]
fn masks_of_one_pass_share_a_texture() {
    let mut stage = Stage::new(SIZE);
    let together = frame(&mut stage, &APART);
    assert_eq!(together.work.clip_masks, 1);
    assert_eq!(stage.kept_masks(), APART.len());
    let again = frame(&mut stage, &APART);
    assert_eq!(again.work.clip_masks, 0);
    assert!(again.pixels == together.pixels);

    let mut one_by_one = vec![0_u8; together.pixels.len()];
    for at in APART {
        let alone = frame(&mut Stage::new(SIZE), &[at]);
        assert_eq!(alone.work.clip_masks, 1);
        // Red over nothing: the reds do not lie over each other.
        for (all, own) in one_by_one.iter_mut().zip(&alone.pixels) {
            *all = (*all).max(*own);
        }
    }
    let worst = one_by_one.iter().zip(&together.pixels);
    let worst = worst.map(|(one, all)| one.abs_diff(*all)).max();
    assert_eq!(worst, Some(0));
}

/// Two clips of a pass that are cut along the same contours are one mask, asked for before it is drawn.
///
/// Red-check: look for it among the masks that are drawn alone.
/// ```diff
/// src/replay/clip_mask/sheet.rs
/// -        let is_it = |mask: &SheetMask| mask.key == key && mask.contours.cut_alike(contours);
/// +        let is_it = |mask: &SheetMask| mask.key == key && !mask.contours.cut_alike(contours);
/// ```
#[test]
fn a_clip_that_stands_twice_in_a_pass_is_one_mask() {
    let work = |at: &[(f64, f64)]| {
        let mut stage = Stage::new(SIZE);
        let work = frame(&mut stage, at).clip_work;
        assert_eq!(stage.kept_masks(), at.len().min(2));
        work
    };
    let one = work(&[(4.5, 6.0)]);
    let two = work(&[(4.5, 6.0), (4.25, 33.0)]);
    let with_a_copy = work(&[(4.5, 6.0), (4.25, 33.0), (50.5, 30.0)]);
    // The contours of the copy are laid out, and nothing is cut for it.
    assert!((with_a_copy - two) * 4 < one, "{one}, {two}, {with_a_copy}");
}

/// A texture of which one small part is still in use is let go, and what is used is drawn once more.
///
/// Red-check: keep a texture for any mask in it.
/// ```diff
/// src/replay/clip_mask/kept.rs
/// -        self.give_back(|sheet| sheet.texels * 2 < sheet.drawn_texels);
/// +        self.give_back(|sheet| sheet.texels == 0);
/// ```
#[test]
fn a_texture_is_not_held_for_one_small_mask_in_it() {
    let mut stage = Stage::new(SIZE);
    let _ = frame(&mut stage, &APART);
    let drawn: Vec<_> = (0..20)
        .map(|_| frame(&mut stage, &APART[..1]).work.clip_masks)
        .collect();
    assert_eq!(drawn.iter().sum::<u64>(), 1, "{drawn:?}");
    assert_eq!(stage.kept_masks(), 1);
}

/// A wide mask and a tall one leave most of a texture empty, so each takes one of its own.
///
/// Red-check: read both from the first.
/// ```diff
/// src/replay/clip.rs
/// -let view = textures[mask.sheet as usize].view();
/// +let view = textures[0].view();
/// ```
#[test]
fn masks_of_unlike_shapes_take_two_textures() {
    let size = (704, 704);
    let sliver = |painter: &mut FramePainter, corners: [(f64, f64); 3]| {
        let mut path = Path::new();
        path.move_to(Point::new(corners[0].0, corners[0].1));
        path.line_to(Point::new(corners[1].0, corners[1].1));
        path.line_to(Point::new(corners[2].0, corners[2].1));
        path.close();
        painter.save();
        painter.clip_path_operation(&path, Clip::AntiAlias, ClipOp::Intersect);
        painter.draw_rect(
            Rect::from_ltrb(0.0, 0.0, 704.0, 704.0),
            &Paint::fill(Color::rgb(255, 0, 0)),
        );
        painter.restore();
    };
    let wide = [(2.0, 1.0), (700.0, 3.0), (30.0, 11.0)];
    let tall = [(1.0, 40.0), (12.0, 60.0), (5.0, 702.0)];
    let draw = |stage: &mut Stage, slivers: &[[(f64, f64); 3]]| {
        stage
            .next_frame(|painter| slivers.iter().for_each(|&at| sliver(painter, at)))
            .expect("the frame draws")
    };
    let mut stage = Stage::new(size);
    let both = draw(&mut stage, &[wide, tall]);
    assert_eq!(both.work.clip_masks, 2);
    assert_eq!(draw(&mut stage, &[wide, tall]).work.clip_masks, 0);
    let [wide, tall] = [wide, tall].map(|at| draw(&mut Stage::new(size), &[at]).pixels);
    let apart = wide.iter().zip(&tall).map(|(wide, tall)| wide.max(tall));
    assert!(apart.eq(&both.pixels));
}

/// A mask that was drawn and not kept counts for its texture: one small mask beside it does not hold it.
///
/// Red-check: count what is kept alone.
/// ```diff
/// src/replay/clip_mask/kept.rs
/// -            drawn_texels: drawn,
/// +            drawn_texels: texels.min(drawn),
/// ```
#[test]
fn a_mask_that_is_not_kept_holds_no_texture() {
    let mut pool = TexturePool::with_capacity(crate::tests::support::noop_device(), 8);
    let (first, large, small) = (rectangle(30.5), rectangle(20.5), rectangle(10.5));
    let mut kept = KeptMasks::default();
    kept.begin_replay();
    let mut texture = || pool.acquire(128, 64, wgpu::TextureFormat::R8Unorm);
    // The place of the large one is taken.
    let taken = MaskKey::of(&first);
    assert!(kept.keep(texture(), alone(taken, &first)).is_none());
    let masks = [
        SheetMask::new(taken, large, (64, 64), false),
        SheetMask::new(MaskKey::of(&small), small, (32, 32), false),
    ];
    assert!(kept.keep(texture(), masks).is_none());
    kept.commit();
    assert_eq!(kept.len(), 2);
    kept.end_draw();
    assert_eq!(kept.len(), 1);
}
