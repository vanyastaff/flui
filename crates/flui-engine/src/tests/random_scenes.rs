//! Random pages under random edits. After each edit a window that kept every frame before, with
//! its retained image, its recordings and its atlases, shows the pixels of a window that never saw
//! the page until now.
//!
//! What a patch fails to damage, a recording kept past what it was recorded from, a target sized
//! by a part of what it holds or a filter cut short by the damage shows as a pixel the two differ
//! in. A failing case is cut down before it is printed: to the pages that matter, and in them to
//! the items that do.

mod page;
mod stage;

use std::ops::Range;

use flui_foundation::{geometry::Rect, testing::goals::Goals};
use flui_painting::{
    paint::{BlendMode, Clip, TileMode},
    styling::Color,
};

use self::{
    page::{Hand, Ink, Item, Kind, SIDE, Shape, Step, Under, boxes_a_turned_clip, ids, without},
    stage::{Contents, Stage},
};
use super::support::renderer_or_skip;
use crate::headless::HeadlessRenderer;

/// The cases of a run nobody asked for more.
const SEEDS: u64 = 40;
/// Names other cases by their seeds: `40..5000` for a longer run, `260..261` for the one that
/// failed.
const ASKED: &str = "FLUI_RANDOM_SCENES";
const FRAMES: usize = 6;
/// How far a channel may be from the fresh window's: a part of a layer is mixed and cut by its clips
/// on another grid of rounding than all of it.
const LEVELS: u8 = 4;
/// How many pixels may be further away. The edge of a clip that is not blended, or of a shape at
/// four samples, that goes right through the point a pixel is told by falls to either side, by
/// where the target it is drawn on begins.
const TIES: usize = 2;

fn seeds() -> Range<u64> {
    let Ok(asked) = std::env::var(ASKED) else {
        return 0..SEEDS;
    };
    let bounds = asked.split_once("..").map(|(from, to)| {
        let read = |bound: &str| bound.parse().expect("a bound is a number");
        read(from)..read(to)
    });
    bounds.unwrap_or_else(|| panic!("{ASKED} names seeds as 260..261"))
}

/// Where two windows differ the most, and in how many pixels they do.
#[derive(Debug)]
struct Apart {
    #[expect(dead_code, reason = "a failure prints it")]
    levels: u8,
    #[expect(dead_code, reason = "a failure prints it")]
    at: (u32, u32),
    #[expect(dead_code, reason = "a failure prints it")]
    kept: [u8; 4],
    #[expect(dead_code, reason = "a failure prints it")]
    fresh: [u8; 4],
    pixels: usize,
}

fn apart(kept: &[u8], fresh: &[u8]) -> Option<Apart> {
    let pairs = kept.as_chunks::<4>().0.iter().zip(fresh.as_chunks::<4>().0);
    let levels = |(one, other): (&[u8; 4], &[u8; 4])| {
        let away = one.iter().zip(other).map(|(a, b)| a.abs_diff(*b));
        away.max().unwrap_or(0)
    };
    let apart = pairs
        .enumerate()
        .map(|(at, pair)| (levels(pair), at, pair))
        .filter(|&(levels, ..)| levels > LEVELS);
    let pixels = apart.clone().count();
    let (levels, at, (&kept, &fresh)) = apart.max_by_key(|&(levels, ..)| levels)?;
    Some(Apart {
        levels,
        at: (at as u32 % SIDE, at as u32 / SIDE),
        kept,
        fresh,
        pixels,
    })
}

/// How two windows of one page are unlike, if they are. A page no window draws is a failure too.
fn unlike(kept: &Result<Vec<u8>, String>, fresh: &Result<Vec<u8>, String>) -> Option<String> {
    match (kept, fresh) {
        (Ok(kept), Ok(fresh)) => apart(kept, fresh)
            .filter(|apart| apart.pixels > TIES)
            .map(|apart| format!("{apart:?}")),
        (kept, fresh) => {
            let refusal = |frame: &Result<_, String>| frame.as_ref().err().cloned();
            Some(format!(
                "refused: {:?}, {:?}",
                refusal(kept),
                refusal(fresh)
            ))
        }
    }
}

/// What the last of `pages` differs in, shown over the others and alone.
fn fails(renderer: &HeadlessRenderer, contents: &Contents, pages: &[Vec<Item>]) -> Option<String> {
    let mut kept = Stage::new(renderer, contents);
    let shown = pages.iter().map(|page| kept.show(page)).last()?;
    let fresh = Stage::new(renderer, contents).show(pages.last()?);
    unlike(&shown, &fresh)
}

/// The fewest pages and items that still fail, as far as taking one away at a time finds them.
fn cut_down(
    renderer: &HeadlessRenderer,
    contents: &Contents,
    mut pages: Vec<Vec<Item>>,
) -> Vec<Vec<Item>> {
    let still = |pages: &[Vec<Item>]| fails(renderer, contents, pages).is_some();
    loop {
        let mut shorter = false;
        for at in (0..pages.len() - 1).rev() {
            let mut fewer = pages.clone();
            fewer.remove(at);
            if still(&fewer) {
                pages = fewer;
                shorter = true;
            }
        }
        let mut found = Vec::new();
        for page in &pages {
            ids(page, &mut found);
        }
        found.sort_unstable();
        found.dedup();
        for id in found {
            for keeping in [false, true] {
                let fewer: Vec<_> = pages
                    .iter()
                    .map(|page| without(page, id, keeping))
                    .collect();
                if still(&fewer) {
                    pages = fewer;
                    shorter = true;
                    break;
                }
            }
        }
        if !shorter {
            return pages;
        }
    }
}

#[test]
fn a_page_under_edits_shows_what_a_fresh_window_does() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let goals = Goals::new();
    let seeds = seeds();
    // A case run again alone need not meet them.
    let enough = |times| {
        if seeds.end - seeds.start < SEEDS {
            0
        } else {
            times
        }
    };
    let part = goals.must_times(enough(100), "a frame drew a part of the page");
    let whole = goals.must_times(enough(10), "a frame drew the whole page again");
    let contents = Contents::new();
    let mut failed = Vec::new();
    for seed in seeds {
        let mut hand = Hand::new(seed);
        let mut pages = vec![hand.page()];
        if boxes_a_turned_clip(&pages[0]) {
            continue;
        }
        let mut kept = Stage::new(&renderer, &contents);
        let _first = kept.show(&pages[0]);
        for _ in 0..FRAMES {
            let mut page = pages[pages.len() - 1].clone();
            hand.edit(&mut page);
            // The pages after it would keep what it showed.
            if boxes_a_turned_clip(&page) {
                break;
            }
            let shown = kept.show(&page);
            part.reach_if(kept.drew_a_part());
            whole.reach_if(!kept.drew_a_part());
            let fresh = Stage::new(&renderer, &contents).show(&page);
            pages.push(page);
            if unlike(&shown, &fresh).is_some() {
                let pages = cut_down(&renderer, &contents, pages);
                let apart = fails(&renderer, &contents, &pages);
                failed.push(seed);
                eprintln!("seed {seed}: {apart:?}");
                for page in &pages {
                    eprintln!("  page: {page:?}");
                }
                break;
            }
        }
    }
    assert!(failed.is_empty(), "the pages of seeds {failed:?} differ");
}

fn ink(id: usize, shape: Shape, area: Rect<f64>, color: Color) -> Item {
    let mode = BlendMode::SrcOver;
    let ink = Ink {
        shape,
        area,
        color,
        mode,
    };
    Item {
        id,
        kind: Kind::Ink(ink),
    }
}

fn under(id: usize, under: Under, items: Vec<Item>) -> Item {
    Item {
        id,
        kind: Kind::Under(under, items),
    }
}

/// The edges a blur carries on, and the box a program reads its place in, are those of what shows in
/// the layer. A text a clip hides whole is recorded in some frames and not in others, and moves
/// neither.
///
/// Red-check: let `segment_bounds` take a shape whole under `Reach::Geometry`, and the second frame
/// carries the edges of the hidden text on.
/// ```diff
/// src/painter/bounds.rs
/// -            held = held.union(PixelBox::from(drawn).within(scissor));
/// +            held = held.union(if matches!(reach, Reach::Geometry) {
/// +                PixelBox::from(drawn)
/// +            } else {
/// +                PixelBox::from(drawn).within(scissor)
/// +            });
/// ```
#[test]
fn a_filter_does_not_reach_for_text_its_clip_hides() {
    let page = |filter, beside| {
        let hidden = Rect::from_ltrb(14.0, 28.0, 80.0, 48.0);
        let words = ink(1, Shape::Words, hidden, Color::RED);
        let cut = Under::Cut(Rect::from_ltrb(15.0, 0.0, 67.0, 27.0), Clip::HardEdge);
        let shown = Rect::from_ltrb(56.0, 88.0, 84.0, 110.0);
        let shown = ink(2, Shape::Rect, shown, Color::BLUE);
        let corner = Rect::from_ltrb(120.0, 0.0, 128.0, 8.0);
        vec![
            under(3, filter, vec![shown, under(4, cut, vec![words])]),
            ink(5, Shape::Rect, corner, beside),
        ]
    };
    for filter in [
        Under::Blur(4.5, TileMode::Mirror),
        Under::Blur(4.5, TileMode::Repeat),
        Under::Blur(4.5, TileMode::Clamp),
        Under::Shade,
    ] {
        shows_one_picture_in_every_frame(|beside| page(filter, beside));
    }
}

/// Nor does a pane of glass a clip hides whole, whose content shows elsewhere, move the box a program
/// reads its place in.
///
/// Red-check: let `item_bounds` take a pane whole under `Reach::Geometry`, and the third frame draws
/// what the pane holds in other colours.
/// ```diff
/// src/painter/bounds.rs
/// -            Reach::Geometry => op.within_own_clips(),
/// +            Reach::Geometry => Some(op.output_bounds),
/// ```
#[test]
fn a_filter_does_not_reach_for_glass_its_clip_hides() {
    shows_one_picture_in_every_frame(|beside| {
        let shown = Rect::from_ltrb(33.0, 7.0, 81.0, 29.75);
        let shown = ink(1, Shape::Rounded, shown, Color::RED);
        let glass = Under::Glass {
            area: Rect::from_ltrb(10.0, 60.0, 34.0, 80.0),
            filter: [Some(Step::Blur(2.5, TileMode::Decal)), None, None],
            mode: BlendMode::SrcOver,
        };
        let cut = Under::Cut(Rect::from_ltrb(-7.0, -10.0, 40.0, 11.0), Clip::HardEdge);
        let corner = Rect::from_ltrb(36.0, 0.0, 44.0, 8.0);
        let held = under(4, cut, vec![under(2, glass, vec![shown])]);
        vec![
            under(3, Under::Shade, vec![held]),
            ink(5, Shape::Rect, corner, beside),
        ]
    });
}

/// Draws the page under three colours of what is beside the rest: the first frame is whole, the
/// second is captured for the later ones, the third is drawn in part.
#[track_caller]
fn shows_one_picture_in_every_frame(page: impl Fn(Color) -> Vec<Item>) {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let contents = Contents::new();
    let pages = [Color::GREEN, Color::BLACK, Color::BLUE].map(page);
    for shown in 1..=pages.len() {
        let apart = fails(&renderer, &contents, &pages[..shown]);
        assert_eq!(apart, None, "frame {shown} of {:?}", pages[0]);
    }
}

/// The edge of an arc of a stretched oval is told by numbers that are the same in a pixel wherever
/// the target it is drawn on begins: a layer holds only the part of it that is drawn again.
///
/// Red-check: take the width of the edge in `arc_instanced.wgsl` from `dpdx` and `dpdy` of
/// `d_radial`, and the ends of the oval change where the box beside them does.
/// ```diff
/// src/shaders/arc_instanced.wgsl
/// -    let d_radial = (from_centre - 1.0) / slopeOf(outward, across, down);
/// +    let d_radial = (from_centre - 1.0) / max(length(vec2<f32>(dpdx(from_centre), dpdy(from_centre))), 1e-6);
/// ```
#[test]
fn an_arc_has_one_edge_in_part_and_whole() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let contents = Contents::new();
    for step in 0..12_u32 {
        let from = 7.0 + f64::from(step);
        let page = |beside| {
            let arc = Rect::from_xywh(10.3, 40.2, 90.0, 11.0);
            let arc = ink(1, Shape::Slice, arc, Color::RED);
            let beside = ink(
                2,
                Shape::Rect,
                Rect::from_xywh(from, from + 26.0, 9.0, 9.0),
                beside,
            );
            let group = Under::Group {
                alpha: 0.6,
                mode: BlendMode::SrcOver,
                isolated: true,
            };
            vec![under(3, group, vec![arc, beside])]
        };
        // The second frame of a window is drawn whole: what the first recorded is captured in it.
        let pages = [Color::GREEN, Color::BLACK, Color::BLUE].map(page);
        let mut kept = Stage::new(&renderer, &contents);
        let shown = pages.each_ref().map(|page| kept.show(page));
        assert!(kept.drew_a_part(), "step {step}");
        let fresh = Stage::new(&renderer, &contents).show(&pages[2]);
        assert_eq!(unlike(&shown[2], &fresh), None, "step {step}");
    }
}
