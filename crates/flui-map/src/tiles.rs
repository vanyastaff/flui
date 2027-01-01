//! The tiles a map has, and what it knows of those it has not.

use std::collections::BTreeMap;
use std::time::Duration;

use flui_sdk::painting::paint::Image;
use flui_sdk::scheduler::Instant;

use crate::cut::CutTile;
use crate::grid::Tile;

/// A tile that took longer than this comes in slowly; a faster one is there at once.
const LATE: Duration = Duration::from_millis(100);
/// How long a late tile comes in for.
const COMES_IN: Duration = Duration::from_millis(150);
/// How many tiles tell what one takes as a rule.
const TELLS: usize = 4;
/// How many places without a tile are remembered.
const BLANKS: usize = 4096;
/// The first wait before a tile that failed is asked for again, and before a server that has too
/// much to do is asked for anything. Each further one is twice as long.
const AFTER_A_FAILURE: Duration = Duration::from_secs(5);
const AFTER_TOO_MUCH: Duration = Duration::from_secs(30);
const LONGEST_WAIT: Duration = Duration::from_mins(5);
/// The most the maps of one source keep, in bytes, unless what they show takes more.
pub(crate) const KEEPS: usize = if cfg!(any(
    target_os = "android",
    target_os = "ios",
    target_arch = "wasm32"
)) {
    48 << 20
} else {
    192 << 20
};

/// Why a tile did not come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lack {
    /// The source has none there.
    None,
    /// The server asks for quiet.
    TooMuch,
    /// Anything else: it may come yet.
    Failed,
}

/// What is drawn of a tile.
#[derive(Debug)]
pub(crate) enum Content {
    Picture(Image),
    Shapes(CutTile),
}

impl Content {
    fn held_bytes(&self) -> usize {
        match self {
            Self::Picture(image) => image.held_bytes(),
            Self::Shapes(tile) => tile.held_bytes(),
        }
    }
}

impl From<Image> for Content {
    fn from(image: Image) -> Self {
        Self::Picture(image)
    }
}

#[derive(Debug)]
struct Here {
    content: Content,
    /// What it took at the last look: lines take more once a pattern was drawn along them.
    bytes: usize,
    /// Since when it is coming in, for one that was late.
    since: Option<Instant>,
    /// The last look at the tiles that saw it.
    seen: u64,
}

/// A wait that grows with each failure.
#[derive(Debug, Clone, Copy)]
struct Wait {
    until: Instant,
    times: u32,
}

impl Wait {
    fn after(last: Option<Self>, first: Duration, now: Instant) -> Self {
        let times = last.map_or(0, |last| last.times + 1);
        let wait = first.saturating_mul(1_u32.checked_shl(times).unwrap_or(u32::MAX));
        Self {
            until: now + wait.min(LONGEST_WAIT),
            times,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Lacking {
    ForGood,
    For(Wait),
}

/// What is drawn of the tiles in memory, within a budget.
#[derive(Debug, Default)]
pub(crate) struct Tiles {
    here: BTreeMap<Tile, Here>,
    lacking: BTreeMap<Tile, Lacking>,
    /// No tile is asked for before this is over.
    quiet: Option<Wait>,
    bytes: usize,
    /// The most bytes a tile took on average so far, once there were some to tell by.
    usual: usize,
    looks: u64,
    /// How often a tile came, went or was found to lack.
    changes: u64,
}

impl Tiles {
    /// How much of `tile` is seen, from 0 to 1, or `None` where it is not here.
    pub(crate) fn seen(&self, tile: Tile, now: Instant) -> Option<f32> {
        let here = self.here.get(&tile)?;
        Some(here.since.map_or(1.0, |since| {
            let share = now.saturating_duration_since(since).as_secs_f32();
            (share / COMES_IN.as_secs_f32()).min(1.0)
        }))
    }

    /// Another number once a tile came, went or was found to lack.
    pub(crate) const fn state(&self) -> u64 {
        self.changes
    }

    /// What is drawn of `tile`.
    pub(crate) fn content(&self, tile: Tile) -> Option<&Content> {
        self.here.get(&tile).map(|here| &here.content)
    }

    /// Keeps `content`, which was asked for at `asked`.
    pub(crate) fn keep(
        &mut self,
        tile: Tile,
        content: impl Into<Content>,
        asked: Instant,
        now: Instant,
    ) {
        let content = content.into();
        self.changes += 1;
        // One that was on its way as the server asked for quiet does not end it.
        if self.quiet.is_some_and(|quiet| quiet.until <= asked) {
            self.quiet = None;
        }
        self.lacking.remove(&tile);
        let bytes = content.held_bytes();
        self.bytes += bytes;
        // Half a street over another is neither, so shapes are there at once.
        let comes_in = matches!(content, Content::Picture(_));
        let is_late = now.saturating_duration_since(asked) > LATE;
        let since = (comes_in && is_late).then_some(now);
        let here = Here {
            content,
            bytes,
            since,
            seen: self.looks,
        };
        if let Some(old) = self.here.insert(tile, here) {
            self.bytes -= old.bytes;
        }
        if self.here.len() >= TELLS {
            self.usual = self.usual.max(self.bytes / self.here.len());
        }
    }

    /// How much is here.
    pub(crate) const fn bytes(&self) -> usize {
        self.bytes
    }

    /// How many bytes a tile takes as a rule. It only grows: with a number that fell again, tiles would
    /// be wished for, sent away and wished for anew.
    pub(crate) const fn usual(&self) -> usize {
        self.usual
    }

    /// `tile` did not come.
    pub(crate) fn record_missing(&mut self, tile: Tile, why: Lack, now: Instant) {
        self.changes += 1;
        if self.lacking.len() >= BLANKS {
            self.lacking.clear();
        }
        let last = match self.lacking.get(&tile) {
            Some(Lacking::For(wait)) => Some(*wait),
            Some(Lacking::ForGood) | None => None,
        };
        let lacking = match why {
            Lack::None => Lacking::ForGood,
            Lack::Failed => Lacking::For(Wait::after(last, AFTER_A_FAILURE, now)),
            Lack::TooMuch => {
                // Those under way as the server first said so say it again: that is one time.
                if self.quiet.is_none_or(|quiet| quiet.until <= now) {
                    self.quiet = Some(Wait::after(self.quiet, AFTER_TOO_MUCH, now));
                }
                return;
            }
        };
        self.lacking.insert(tile, lacking);
    }

    /// From when on `tile` may be asked for: `None` where it is here or there is none.
    pub(crate) fn asks_at(&self, tile: Tile, now: Instant) -> Option<Instant> {
        if self.here.contains_key(&tile) {
            return None;
        }
        let own = match self.lacking.get(&tile) {
            Some(Lacking::ForGood) => return None,
            Some(Lacking::For(wait)) => wait.until,
            None => now,
        };
        Some(self.quiet.map_or(own, |quiet| own.max(quiet.until)))
    }

    /// Whether one of `tiles` is coming in. Those that are done with it are told so.
    pub(crate) fn come_in(&mut self, tiles: impl Iterator<Item = Tile>, now: Instant) -> bool {
        let mut coming = false;
        for tile in tiles {
            let Some(here) = self.here.get_mut(&tile) else {
                continue;
            };
            match here.since {
                Some(since) if now.saturating_duration_since(since) < COMES_IN => coming = true,
                _ => here.since = None,
            }
        }
        coming
    }

    /// The map shows or wants `seen` now. Of the others those seen longest ago go, until the rest
    /// is within `budget` bytes. What is seen stays whatever it takes.
    pub(crate) fn look(&mut self, seen: impl Iterator<Item = Tile>, budget: usize) {
        self.looks += 1;
        for tile in seen {
            if let Some(here) = self.here.get_mut(&tile) {
                here.seen = self.looks;
                let bytes = here.content.held_bytes();
                self.bytes = self.bytes - here.bytes + bytes;
                here.bytes = bytes;
            }
        }
        if self.bytes <= budget {
            return;
        }
        let mut others: Vec<_> = (self.here.iter())
            .filter(|(_, here)| here.seen != self.looks)
            .map(|(tile, here)| (here.seen, *tile))
            .collect();
        others.sort_unstable();
        for (_, tile) in others {
            if self.bytes <= budget {
                break;
            }
            if let Some(gone) = self.here.remove(&tile) {
                self.changes += 1;
                self.bytes -= gone.bytes;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use flui_sdk::painting::styling::Color;

    use super::*;
    use crate::cut::{self, Shape};
    use crate::loader::at_once;
    use crate::style::{MapLayer, MapStyle};
    use crate::tile_writer::{self, Is};

    fn tile(x: u32) -> Tile {
        Tile { level: 5, x, y: 0 }
    }

    fn image() -> Image {
        Image::from_rgba8(2, 2, vec![255; 16])
    }

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn a_late_tile_comes_in_and_a_quick_one_is_there() {
        let mut tiles = Tiles::default();
        let start = Instant::now();
        tiles.keep(tile(0), image(), start, start + LATE);
        tiles.keep(tile(1), image(), start, start + SECOND);
        let now = start + SECOND;
        assert_eq!(tiles.seen(tile(0), now), Some(1.0));
        assert_eq!(tiles.seen(tile(1), now), Some(0.0));
        assert_eq!(tiles.seen(tile(2), now), None);
        assert_eq!(tiles.seen(tile(1), now + COMES_IN / 2), Some(0.5));
        let both = || [tile(0), tile(1)].into_iter();
        assert!(tiles.come_in(both(), now + COMES_IN / 2));
        assert!(!tiles.come_in(both(), now + COMES_IN));
        assert_eq!(
            tiles.seen(tile(1), now),
            Some(1.0),
            "it does not begin anew"
        );
    }

    /// Red-check: what a tile takes falls again with those that went.
    /// ```diff
    /// src/tiles.rs
    /// -            self.usual = self.usual.max(self.bytes / self.here.len());
    /// +            self.usual = self.bytes / self.here.len();
    /// ```
    #[test]
    fn what_a_tile_takes_as_a_rule_is_seen_once_and_kept() {
        let mut tiles = Tiles::default();
        let now = Instant::now();
        let large = || Image::from_rgba8(4, 4, vec![255; 64]);
        for x in 0..4 {
            assert_eq!(tiles.usual(), 0, "too few to tell");
            tiles.keep(tile(x), large(), now, now);
        }
        let usual = tiles.usual();
        assert_eq!(usual, large().held_bytes());
        for x in 0..4 {
            tiles.keep(tile(x), image(), now, now);
        }
        assert_eq!(tiles.usual(), usual);
    }

    #[test]
    fn a_failure_is_asked_again_later_each_time_and_a_blank_never() {
        let mut tiles = Tiles::default();
        let now = Instant::now();
        assert_eq!(tiles.asks_at(tile(0), now), Some(now));
        for wait in [5, 10, 20, 40, 80, 160, 300, 300] {
            tiles.record_missing(tile(0), Lack::Failed, now);
            assert_eq!(tiles.asks_at(tile(0), now), Some(now + SECOND * wait));
        }
        tiles.record_missing(tile(1), Lack::None, now);
        assert_eq!(tiles.asks_at(tile(1), now), None);
        assert_eq!(
            tiles.asks_at(tile(2), now),
            Some(now),
            "the others are not held"
        );
    }

    #[test]
    fn a_server_with_too_much_to_do_is_left_alone() {
        let mut tiles = Tiles::default();
        let now = Instant::now();
        // Six were under way.
        for x in 0..6 {
            tiles.record_missing(tile(x), Lack::TooMuch, now);
        }
        let quiet = now + AFTER_TOO_MUCH;
        assert_eq!(tiles.asks_at(tile(9), now), Some(quiet));
        tiles.keep(tile(8), image(), now, now);
        assert_eq!(
            tiles.asks_at(tile(9), now),
            Some(quiet),
            "it was on its way"
        );
        tiles.record_missing(tile(0), Lack::TooMuch, quiet);
        let longer = quiet + AFTER_TOO_MUCH * 2;
        assert_eq!(tiles.asks_at(tile(9), quiet), Some(longer));
        tiles.keep(tile(0), image(), longer, longer);
        tiles.record_missing(tile(1), Lack::TooMuch, longer);
        assert_eq!(
            tiles.asks_at(tile(9), longer),
            Some(longer + AFTER_TOO_MUCH)
        );
    }

    #[test]
    fn those_seen_longest_ago_go_first_and_what_is_shown_stays() {
        let mut tiles = Tiles::default();
        let now = Instant::now();
        let bytes = image().held_bytes();
        for x in 0..4 {
            tiles.keep(tile(x), image(), now, now);
            tiles.look([tile(x)].into_iter(), usize::MAX);
        }
        tiles.look([tile(0)].into_iter(), bytes * 2);
        let here = |tiles: &Tiles| [0, 1, 2, 3].map(|x| tiles.content(tile(x)).is_some());
        assert_eq!(here(&tiles), [true, false, false, true]);
        tiles.look([tile(0), tile(3)].into_iter(), 0);
        assert_eq!(here(&tiles), [true, false, false, true]);
    }

    /// Lines drawn by a pattern take more than they did as they came, and a tile that goes takes off what it
    /// is counted for.
    ///
    /// Red-check: what it takes as it goes.
    /// ```diff
    /// src/tiles.rs
    /// -                self.bytes -= gone.bytes;
    /// +                self.bytes -= gone.content.held_bytes();
    /// ```
    #[test]
    fn a_tile_that_grew_is_counted_right() {
        let road = (Is::Line, vec![], vec![vec![[0, 100], [4096, 100]]]);
        let written = tile_writer::tile(&[("streets", 4096, vec![road])]);
        let style = MapStyle::new(Color::WHITE).layer(MapLayer::lines("streets", 1.0, Color::RED));
        let cut = || at_once(cut::cut(&written, style.picks(), async || {})).expect("a tile");
        let now = Instant::now();
        let mut tiles = Tiles::default();
        for x in 0..2 {
            tiles.keep(tile(x), Content::Shapes(cut()), now, now);
        }
        let came = tiles.bytes;
        for x in 0..2 {
            let Some(Content::Shapes(shapes)) = tiles.content(tile(x)) else {
                panic!("the tile is here");
            };
            let Shape::Lines(mesh) = shapes.shape(0) else {
                panic!("a street");
            };
            assert_ne!(mesh.lengths().len(), 0);
        }
        tiles.look([tile(0)].into_iter(), usize::MAX);
        assert!(tiles.bytes > came, "the one that is seen is counted anew");
        tiles.look([].into_iter(), 0);
        assert_eq!(tiles.bytes, 0);
    }
}
