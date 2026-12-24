//! What the atlas notes of the glyphs it answers for.
//!
//! A page of text asks for each of its glyphs many times, and only a glyph's
//! first read changes a record: the first of a frame, of a recording, or
//! after a rewind. [`Reads`] counts the spans between those moments, so a
//! glyph read in the open span is answered by one comparison.

use smallvec::SmallVec;

use super::tiles::{self, Now, Page, TileId};
use super::{Glyph, PageKind};
use crate::resources::generation::Generation;
use crate::resources::memory::DrawTick;

/// What a recording read of one tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TileRead {
    page: PageKind,
    tile: TileId,
    generation: Generation,
    /// The texels of the distinct glyphs it drew from it, with their borders.
    pub(super) texels: u32,
}

/// The tiles a recording's glyphs lie on, which [`Reads::retain`] checks and
/// marks read before the recording is drawn again (ADR-0511 §4).
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct GlyphPlacements(pub(super) SmallVec<[TileRead; 2]>);

impl GlyphPlacements {
    /// The bytes the placements hold on the heap.
    pub(crate) fn heap_bytes(&self) -> usize {
        if self.0.spilled() {
            self.0.capacity() * size_of::<TileRead>()
        } else {
            0
        }
    }
}

/// The tiles read while a recording is made.
#[derive(Default)]
struct Log {
    /// Whether a recording is being made.
    open: bool,
    read: Vec<TileRead>,
    /// Whether a glyph missed while the log was open because its page was
    /// full: one the rasterizer cannot draw, or larger than the device
    /// allows, misses the same way every frame and does not count.
    incomplete: bool,
}

impl Log {
    /// Adds the first read of a glyph of `read.texels`.
    fn add(&mut self, read: TileRead) {
        // The tile read last is the likely one: a run's glyphs lie together.
        match self
            .read
            .iter_mut()
            .rev()
            .find(|logged| logged.page == read.page && logged.tile == read.tile)
        {
            Some(logged) => logged.texels = logged.texels.saturating_add(read.texels),
            None => self.read.push(read),
        }
    }
}

/// The marks the open [`crate::painter::ChunkScope`] made.
#[derive(Default)]
struct Scope {
    open: bool,
    /// The tiles it was the first of the frame to read, each with the frame
    /// that read it before, so a rewind can give the marks back
    /// (ADR-0511 §2).
    marks: Vec<(PageKind, TileId, u64)>,
}

/// Who reads the glyphs now, and what each read marks.
pub(super) struct Reads {
    now: Now,
    /// The open span, counted from 1. A u64 at one span per microsecond lasts
    /// 584 000 years.
    span: u64,
    log: Log,
    scope: Scope,
}

impl Reads {
    pub(super) fn new() -> Self {
        Self {
            now: Now {
                frame: 1,
                draw: DrawTick::default(),
            },
            span: 1,
            log: Log::default(),
            scope: Scope::default(),
        }
    }

    pub(super) fn now(&self) -> Now {
        self.now
    }

    /// What follows belongs to `draw`.
    pub(super) fn begin_draw(&mut self, draw: DrawTick) {
        self.now.draw = draw;
        self.span += 1;
    }

    /// Closes the frame: the tiles it read may go.
    pub(super) fn end_frame(&mut self) {
        self.now.frame += 1;
        self.span += 1;
        self.commit_scope();
    }

    /// Whether the open span read the glyph, whose slot is then as it was:
    /// a frame ends with its span, and a tile it read neither goes nor moves.
    #[inline]
    pub(super) fn has(&self, glyph: &Glyph) -> bool {
        glyph.read_in == self.span
    }

    /// Marks the first read of the glyph in the open span, which holds its
    /// tile where it is until the frame ends, and brings its slot to where
    /// the tile lies.
    #[inline(never)]
    pub(super) fn note<K: Copy>(&mut self, glyph: &mut Glyph, pages: &mut [Page<K>; 2]) {
        glyph.read_in = self.span;
        let Some(place) = glyph.place else {
            return;
        };
        let kind = glyph.slot.kind.page();
        let page = &mut pages[kind as usize];
        let texels = tiles::texels_of(glyph.slot.size);
        if let Some(before) = page.read(place.tile, texels, self.now)
            && self.scope.open
        {
            self.scope.marks.push((kind, place.tile, before));
        }
        if self.log.open
            && let Some(generation) = page.generation(place.tile)
        {
            self.log.add(TileRead {
                page: kind,
                tile: place.tile,
                generation,
                texels,
            });
        }
        let [left, top] = page.corner(place.tile);
        glyph.slot.texel = [left + place.at[0], top + place.at[1]];
    }

    /// Notes that what is drawn now lacks a glyph there may be room for in a
    /// later frame, or lies on pages that went: it is not to be kept.
    pub(super) fn spoil_log(&mut self) {
        self.log.incomplete |= self.log.open;
    }

    /// Starts a log of the tiles read, dropping any earlier one.
    pub(super) fn begin_log(&mut self) {
        self.span += 1;
        self.log.read.clear();
        self.log.incomplete = false;
        self.log.open = true;
    }

    /// The tiles read since [`Self::begin_log`], ending the log; `None` when
    /// what was drawn is not to be kept. A tile the current frame read stays,
    /// so every logged one is still where it was.
    pub(super) fn take_log(&mut self) -> Option<GlyphPlacements> {
        let log = &mut self.log;
        let open = std::mem::take(&mut log.open);
        if !open || log.incomplete {
            return None;
        }
        Some(GlyphPlacements(log.read.drain(..).collect()))
    }

    /// Marks every tile of `placements` read, as drawing its glyphs does.
    /// `false` when one of them went or moved since, so nothing recorded
    /// against it can be drawn (ADR-0511 §4).
    ///
    /// The marks are no part of an open scope: a rewind gives back what its
    /// own chunk read, never what a recording before it did.
    pub(super) fn retain<K: Copy>(
        &self,
        placements: &GlyphPlacements,
        pages: &mut [Page<K>; 2],
    ) -> bool {
        let held = placements
            .0
            .iter()
            .all(|read| pages[read.page as usize].generation(read.tile) == Some(read.generation));
        if held {
            for read in &placements.0 {
                let _ = pages[read.page as usize].read(read.tile, read.texels, self.now);
            }
        }
        held
    }

    /// Starts noting the tiles the open [`crate::painter::ChunkScope`] is the
    /// first of the frame to read.
    pub(super) fn begin_scope(&mut self) {
        debug_assert!(!self.scope.open, "BUG: a chunk scope opened inside another");
        self.scope.marks.clear();
        self.scope.open = true;
    }

    /// Keeps the marks of the completed [`crate::painter::ChunkScope`].
    pub(super) fn commit_scope(&mut self) {
        self.scope.open = false;
        self.scope.marks.clear();
    }

    /// Takes back the marks only the rewound [`crate::painter::ChunkScope`]
    /// made.
    pub(super) fn release_scope<K: Copy>(&mut self, pages: &mut [Page<K>; 2]) {
        self.scope.open = false;
        self.span += 1;
        for (page, tile, before) in self.scope.marks.drain(..) {
            pages[page as usize].unread(tile, before);
        }
    }
}
