//! The records of one glyph page: which tiles it has, where they lie, what
//! was drawn from them, and how room is made on it and given back (ADR-0511).
//! No GPU object is here; [`super::page_texture`] brings a texture to these.

use flui_foundation::ShortSort as _;
use std::cmp::Reverse;

use smallvec::SmallVec;

use super::skyline::Skyline;
use super::texels::Texels;
use crate::resources::generation::{Generation, GenerationMint};
use crate::resources::memory::DrawTick;

/// Clear texels on each side of a glyph, its own: a glyph drawn off the pixel
/// grid is sampled up to the outer edge of its border, where a bilinear
/// sample still reads the texel past it.
pub(super) const BORDER: u32 = 1;

/// Clear texels along each edge of a tile, past the borders of its glyphs:
/// the texel past a border is the tile's own, whatever an earlier tile left
/// on the cells beside it.
const RIM: u32 = 1;

/// The texels a glyph of `size` takes with its border.
pub(super) fn texels_of(size: [u32; 2]) -> u32 {
    let [width, height] = size.map(|side| side + 2 * BORDER);
    width * height
}

/// The most cells along a side of a page.
const MOST_CELLS: u32 = 8;

/// The side of a cell in texels where the device's limit gives room for it.
const CELL: u32 = 512;

/// The draws a page looks back on before it lets tiles go that a draw read:
/// two windows at 60 Hz for a second.
const RECENT_DRAWS: u64 = 120;

/// The size of a page in cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Grid {
    pub(super) columns: u32,
    pub(super) rows: u32,
}

impl Grid {
    /// The page without a texture.
    pub(super) const EMPTY: Self = Self {
        columns: 0,
        rows: 0,
    };

    pub(super) fn cells(self) -> u32 {
        self.columns * self.rows
    }

    /// The next size up, wider and taller in turn, to `most` cells a side.
    /// Every cell of this size is the same cell of the next.
    fn grown(self, most: u32) -> Option<Self> {
        let Self { columns, rows } = self;
        if columns == 0 {
            Some(Self {
                columns: 1,
                rows: 1,
            })
        } else if columns <= rows && columns < most {
            Some(Self {
                columns: (columns * 2).min(most),
                rows,
            })
        } else if rows < most {
            Some(Self {
                columns,
                rows: (rows * 2).min(most),
            })
        } else {
            None
        }
    }

    fn holds(self, block: Block) -> bool {
        block.column + block.columns <= self.columns && block.row + block.rows <= self.rows
    }

    /// Every place of a block of `columns` by `rows` cells.
    fn places(self, [columns, rows]: [u32; 2]) -> impl Iterator<Item = Block> {
        let across = (self.columns + 1).saturating_sub(columns);
        let down = (self.rows + 1).saturating_sub(rows);
        (0..down).flat_map(move |row| {
            (0..across).map(move |column| Block {
                column,
                row,
                columns,
                rows,
            })
        })
    }

    /// The first place of a block of `size` cells clear of `taken`.
    fn free_place(self, size: [u32; 2], taken: Cells) -> Option<Block> {
        self.places(size).find(|place| !place.cells().meets(taken))
    }
}

/// A rectangle of cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Block {
    pub(super) column: u32,
    pub(super) row: u32,
    pub(super) columns: u32,
    pub(super) rows: u32,
}

impl Block {
    pub(super) fn cells(self) -> Cells {
        let across = ((1_u64 << self.columns) - 1) << self.column;
        Cells(
            (self.row..self.row + self.rows)
                .fold(0, |cells, row| cells | across << (row * MOST_CELLS)),
        )
    }

    fn area(self) -> u32 {
        self.columns * self.rows
    }
}

/// A set of a page's cells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Cells(u64);

impl Cells {
    pub(super) fn meets(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    pub(super) fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// A tile of a page, by the place of its record, which it keeps when it
/// moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct TileId(u8);

/// The frame being recorded and the draw it belongs to.
#[derive(Clone, Copy, Debug)]
pub(super) struct Now {
    /// The atlas's own count of frames: what this one read stays where it is.
    pub(super) frame: u64,
    /// The memory ledger's count of draws: the age of a tile.
    pub(super) draw: DrawTick,
}

/// A part of the page that fills once and goes whole.
pub(super) struct Tile<K> {
    pub(super) block: Block,
    /// New when the tile opens and when it moves: whatever names texels of
    /// the page holds it.
    generation: Generation,
    /// The last frame that read the tile, 0 for none.
    frame: u64,
    /// The last draw that read it, and how many texels of its glyphs.
    read_at: DrawTick,
    read: u32,
    /// The last draw that read the whole tile, or a quarter of a cell of it,
    /// or opened it.
    needed_at: DrawTick,
    /// The texels its glyphs take with their borders.
    filled: u32,
    glyphs: Vec<K>,
    /// While the tile is open and until its texels are sent.
    pub(super) texels: Option<Texels>,
    /// Where on the page's texture its texels lie, once they were sent.
    pub(super) sent: Option<Block>,
}

impl<K> Tile<K> {
    /// Whether it is a block of cells, which holds one glyph too large for a
    /// cell.
    fn is_large(&self) -> bool {
        self.block.area() > 1
    }

    /// Whether `draw`, or one of the [`RECENT_DRAWS`] before it, needed the
    /// tile where it lies.
    fn was_needed(&self, draw: DrawTick) -> bool {
        self.needed_at >= draw.before(RECENT_DRAWS)
    }
}

/// Where a new glyph goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Place {
    pub(super) tile: TileId,
    /// The corner of the glyph itself in the tile.
    pub(super) at: [u32; 2],
}

/// The glyphs of tiles that went, each with the tile it was on.
pub(super) type Gone<K> = Vec<(TileId, K)>;

/// How many open one-cell tiles a page keeps available for incoming glyphs so
/// a larger glyph opening a fresh cell does not permanently abandon a
/// half-empty tile.
const OPEN_TILES: usize = 4;

/// One glyph page.
pub(super) struct Page<K> {
    pub(super) bytes_per_texel: u32,
    /// The side of a cell in texels.
    pub(super) cell: u32,
    /// The cells a side at the device's limit.
    most: u32,
    grid: Grid,
    tiles: Vec<Option<Tile<K>>>,
    /// The tiles new glyphs go to, and their free room.
    open: SmallVec<[(TileId, Skyline); OPEN_TILES]>,
    /// What found no room in this frame.
    dropped_glyphs: DroppedGlyphs,
    /// The draw whose frame dropped a glyph of several cells, and the free
    /// cells held back for it: a tile of one cell takes them last. The page
    /// gives them up where no such glyph has come for a while.
    kept: Option<(DrawTick, Cells)>,
    /// The last draw that packed tiles anew in vain for a glyph of several
    /// cells, and how many cells that needed. The page does not for a while:
    /// every frame that drops such a glyph would.
    crowded: Option<(DrawTick, u32)>,
    /// The last draw whose end let tiles go for the glyphs of the next: the
    /// cells they left are as good as read by it.
    cleaned: Option<DrawTick>,
}

/// The glyphs a frame found no room for.
#[derive(Debug, Default)]
struct DroppedGlyphs {
    /// The texels of those of one cell.
    texels: u64,
    /// The sizes in cells of the others, each once, the largest first.
    blocks: SmallVec<[[u32; 2]; 2]>,
}

impl DroppedGlyphs {
    fn add(&mut self, cells: [u32; 2], texels: u32) {
        if cells == [1, 1] {
            self.texels += u64::from(texels);
        } else if !self.blocks.contains(&cells) {
            self.blocks.push(cells);
            self.blocks
                .sort_short_by_key(|&[columns, rows]| Reverse(columns * rows));
        }
    }
}

/// How a page gets smaller.
struct Shrink {
    grid: Grid,
    /// The tiles that lie elsewhere after it.
    moves: SmallVec<[(TileId, Block); 8]>,
    /// The tiles that go.
    gone: SmallVec<[TileId; 8]>,
}

impl<K: Copy> Page<K> {
    /// The page of a device whose textures have at most `limit` texels a
    /// side. A quarter of a small limit is a cell, so any page has enough of
    /// them to give one up.
    pub(super) fn new(limit: u32, bytes_per_texel: u32) -> Self {
        let cell = CELL.min(limit / 4).max(8);
        Self {
            bytes_per_texel,
            cell,
            most: (limit / cell).min(MOST_CELLS),
            grid: Grid::EMPTY,
            tiles: Vec::new(),
            open: SmallVec::new(),
            dropped_glyphs: DroppedGlyphs::default(),
            kept: None,
            crowded: None,
            cleaned: None,
        }
    }

    pub(super) fn grid(&self) -> Grid {
        self.grid
    }

    /// Whether the page is as large as the device allows.
    fn at_limit(&self) -> bool {
        self.grid.grown(self.most).is_none()
    }

    /// The largest side of a glyph the page can hold.
    pub(super) fn largest_glyph(&self) -> u32 {
        self.cell * self.most - 2 * (BORDER + RIM)
    }

    /// The bytes of a texture of `grid` cells.
    pub(super) fn bytes_of(&self, grid: Grid) -> u64 {
        u64::from(grid.cells())
            * u64::from(self.cell)
            * u64::from(self.cell)
            * u64::from(self.bytes_per_texel)
    }

    fn held(&self) -> impl Iterator<Item = (TileId, &Tile<K>)> {
        self.tiles
            .iter()
            .enumerate()
            .filter_map(|(at, tile)| Some((TileId(at as u8), tile.as_ref()?)))
    }

    /// Every tile, with whether it is among the open ones.
    pub(super) fn held_mut(&mut self) -> impl Iterator<Item = (bool, &mut Tile<K>)> {
        let open: SmallVec<[TileId; OPEN_TILES]> = self.open.iter().map(|&(id, _)| id).collect();
        self.tiles
            .iter_mut()
            .enumerate()
            .filter_map(move |(at, tile)| {
                let id = TileId(at as u8);
                Some((open.contains(&id), tile.as_mut()?))
            })
    }

    fn tile_mut(&mut self, id: TileId) -> &mut Tile<K> {
        self.tiles[usize::from(id.0)]
            .as_mut()
            .expect("BUG: a glyph names a tile that went")
    }

    /// The cells the tiles lie on.
    fn taken(&self) -> Cells {
        self.held().fold(Cells::default(), |cells, (_, tile)| {
            cells.with(tile.block.cells())
        })
    }

    /// Finds room for `glyph`, a bitmap of `size` texels no side of which
    /// passes [`Self::largest_glyph`]: in the open tile, on free cells, on a
    /// larger page, and at the limit on the cells read longest ago, none of
    /// them in this frame. `None` drops the glyph for the frame. The glyphs
    /// of the tiles that made room are added to `gone`.
    pub(super) fn place(
        &mut self,
        glyph: K,
        size: [u32; 2],
        now: Now,
        mint: &GenerationMint,
        gone: &mut Gone<K>,
    ) -> Option<Place> {
        let boxed = size.map(|side| side + 2 * BORDER);
        let open = self
            .open
            .iter_mut()
            .find_map(|(tile, skyline)| Some((*tile, skyline.place(boxed)?)));
        let (tile, corner) = if let Some(found) = open {
            found
        } else {
            // An atlas whose generations are spent places nothing.
            let generation = mint.next().ok()?;
            let cells = boxed.map(|side| (side + 2 * RIM).div_ceil(self.cell));
            let Some(block) = self.make_room(cells, now.frame, gone) else {
                self.dropped_glyphs.add(cells, texels_of(size));
                return None;
            };
            let tile = self.hold(block, generation, now);
            if cells == [1, 1] {
                let mut skyline = Skyline::new(self.cell - 2 * RIM);
                let corner = skyline
                    .place(boxed)
                    .expect("BUG: an empty cell holds a glyph of one cell");
                if self.open.len() == OPEN_TILES
                    && let Some((fullest, _)) =
                        self.open.iter().enumerate().max_by_key(|(_, (id, _))| {
                            self.tiles[usize::from(id.0)]
                                .as_ref()
                                .map_or(0, |held| held.filled)
                        })
                {
                    self.open.swap_remove(fullest);
                }
                self.open.push((tile, skyline));
                (tile, corner)
            } else {
                (tile, [0, 0])
            }
        };
        let held = self.tile_mut(tile);
        held.glyphs.push(glyph);
        held.filled += texels_of(size);
        Some(Place {
            tile,
            at: corner.map(|side| side + RIM + BORDER),
        })
    }

    /// Writes the texels of a glyph just placed.
    pub(super) fn write(&mut self, place: Place, size: [u32; 2], glyph: &[u8]) {
        self.tile_mut(place.tile)
            .texels
            .as_mut()
            .expect("BUG: a glyph is written to a tile whose texels were sent")
            .write(place.at, size, BORDER, glyph);
    }

    /// A record for a tile on `block`.
    fn hold(&mut self, block: Block, generation: Generation, now: Now) -> TileId {
        let tile = Tile {
            block,
            generation,
            frame: 0,
            read_at: now.draw,
            read: 0,
            needed_at: now.draw,
            filled: 0,
            glyphs: Vec::new(),
            texels: Some(Texels::clear(
                [block.columns * self.cell, block.rows * self.cell],
                self.bytes_per_texel,
            )),
            sent: None,
        };
        let at = if let Some(at) = self.tiles.iter().position(Option::is_none) {
            self.tiles[at] = Some(tile);
            at
        } else {
            self.tiles.push(Some(tile));
            self.tiles.len() - 1
        };
        TileId(at as u8)
    }

    /// Cells for a tile of `size`, in the order of ADR-0511 §2.
    fn make_room(&mut self, size: [u32; 2], frame: u64, gone: &mut Gone<K>) -> Option<Block> {
        let kept = match self.kept {
            Some((_, cells)) if size == [1, 1] => cells,
            _ => Cells::default(),
        };
        let taken = self.taken().with(kept);
        let place = loop {
            if let Some(place) = self.grid.free_place(size, taken) {
                break place;
            }
            let Some(grown) = self.grid.grown(self.most) else {
                break self.unread_longest(size, frame, kept)?;
            };
            self.grid = grown;
        };
        self.kept = self.kept.filter(|(_, cells)| !cells.meets(place.cells()));
        self.evict_on(place.cells(), gone);
        Some(place)
    }

    /// The place of `size` cells whose tiles were read longest ago, none of
    /// them in `frame`; one that meets the `kept` cells comes last.
    fn unread_longest(&self, size: [u32; 2], frame: u64, kept: Cells) -> Option<Block> {
        let read = |place: Block| {
            let cells = place.cells();
            let mut newest = DrawTick::default();
            for (_, tile) in self.on(cells) {
                if tile.frame == frame {
                    return None;
                }
                newest = newest.max(tile.read_at);
            }
            Some(((cells.meets(kept), newest), place))
        };
        let (_, place) = self
            .grid
            .places(size)
            .filter_map(read)
            .min_by_key(|&(age, _)| age)?;
        Some(place)
    }

    /// Lets the tile go, with the texels of it that were not sent.
    fn evict(&mut self, id: TileId, gone: &mut Gone<K>) {
        self.open.retain(|(open, _)| *open != id);
        if let Some(tile) = self.tiles[usize::from(id.0)].take() {
            gone.extend(tile.glyphs.into_iter().map(|glyph| (id, glyph)));
        }
    }

    /// Marks `texels` of the tile's glyphs read. Answers the frame that read
    /// it last where this one had not yet.
    #[inline]
    pub(super) fn read(&mut self, id: TileId, texels: u32, now: Now) -> Option<u64> {
        let worth_keeping = self.cell * self.cell / 4;
        let tile = self.tile_mut(id);
        if tile.read_at != now.draw {
            tile.read_at = now.draw;
            tile.read = 0;
        }
        tile.read = tile.read.saturating_add(texels);
        if tile.read >= worth_keeping.min(tile.filled) {
            tile.needed_at = now.draw;
        }
        let before = std::mem::replace(&mut tile.frame, now.frame);
        (before != now.frame).then_some(before)
    }

    /// Takes back the mark [`Self::read`] answered `before` for.
    pub(super) fn unread(&mut self, id: TileId, before: u64) {
        self.tile_mut(id).frame = before;
    }

    /// Whether `frame` read the tile.
    #[cfg(all(test, feature = "testing"))]
    pub(super) fn was_read(&self, id: TileId, frame: u64) -> bool {
        self.held()
            .any(|(held, tile)| held == id && tile.frame == frame)
    }

    /// The generation of the tile, `None` once it went.
    #[inline]
    pub(super) fn generation(&self, id: TileId) -> Option<Generation> {
        Some(self.tiles.get(usize::from(id.0))?.as_ref()?.generation)
    }

    /// The corner of the tile on the page, in texels.
    #[inline]
    pub(super) fn corner(&self, id: TileId) -> [u32; 2] {
        let block = self.tiles[usize::from(id.0)]
            .as_ref()
            .expect("BUG: a glyph names a tile that went")
            .block;
        [block.column * self.cell, block.row * self.cell]
    }

    /// The share of the page's texels its glyphs take, in permille, rounded
    /// up: 0 is a page without one.
    pub(super) fn occupancy_permille(&self) -> u16 {
        let texels = u64::from(self.grid.cells()) * u64::from(self.cell) * u64::from(self.cell);
        let filled: u64 = self.held().map(|(_, tile)| u64::from(tile.filled)).sum();
        if texels == 0 {
            0
        } else {
            (filled * 1000).div_ceil(texels) as u16
        }
    }

    /// Closes a frame of `draw`, submitted or not: a page at its limit gives
    /// up tiles this draw read little of, for the glyphs the frame dropped
    /// and for those the next one brings (ADR-0511 §2). Answers whether the
    /// frame dropped a glyph and there is room for it now.
    pub(super) fn end_frame(&mut self, draw: DrawTick, gone: &mut Gone<K>) -> bool {
        let dropped_glyphs = std::mem::take(&mut self.dropped_glyphs);
        if !self.at_limit() {
            return false;
        }
        let since = draw.before(RECENT_DRAWS);
        self.kept = self.kept.filter(|&(at, _)| at >= since);
        self.crowded = self.crowded.filter(|&(at, _)| at >= since);
        let in_vain = self.crowded.map_or(u32::MAX, |(_, cells)| cells);
        let area = |[columns, rows]: [u32; 2]| columns * rows;
        let mut blocks = dropped_glyphs.blocks.iter().map(|&size| area(size));
        let block = blocks.find(|&cells| cells < in_vain);
        let missing = self
            .cells_for(dropped_glyphs.texels)
            .saturating_add(block.unwrap_or(0));
        let (room, cleaned) = self.clean(draw, missing, gone);
        let placed = dropped_glyphs
            .blocks
            .iter()
            .any(|&size| self.clear_place(size, draw, room, gone));
        if let Some(cells) = block.filter(|_| !placed) {
            self.crowded = Some((draw, cells));
        }
        if cleaned || placed {
            self.cleaned = Some(draw);
        }
        cleaned && dropped_glyphs.texels > 0 || placed
    }

    /// Lets go of tiles that hold glyphs this draw did not read, the least
    /// read first, where the rest of their glyphs packed anew takes fewer
    /// cells than they do, for `missing` cells of glyphs the frame dropped and
    /// for those the next one brings. Answers the cells the next frame has for
    /// glyphs it does not hold, and whether a tile went.
    ///
    /// Text that stays as it is comes to rest: what is packed anew lies on
    /// tiles the draw reads whole, which are not cleaned again.
    fn clean(&mut self, draw: DrawTick, missing: u32, gone: &mut Gone<K>) -> (u32, bool) {
        let cells = self.grid.cells();
        let wanted = (cells / 8).max(1).saturating_add(missing);
        let mut unread = cells;
        let mut read: SmallVec<[(u32, TileId); 64]> = SmallVec::new();
        for (id, tile) in self.held().filter(|(_, tile)| tile.read_at == draw) {
            unread -= tile.block.area();
            let goes = if missing > 0 {
                // A glyph missing on the screen is worth packing half a tile
                // anew. A tile of several cells has one glyph, so it is read
                // whole.
                tile.read < tile.filled && tile.read < self.cell * self.cell / 2
            } else {
                // Room kept for later is not worth a tile that a window which
                // draws in turn would have to pack again.
                !tile.was_needed(draw)
            };
            if goes {
                read.push((tile.read, id));
            }
        }
        read.sort_short();
        let (mut count, mut room, mut texels) = (0, unread, 0);
        for (at, &(share, _)) in read.iter().enumerate() {
            if room >= wanted {
                break;
            }
            texels += u64::from(share);
            let left = (unread + at as u32 + 1).saturating_sub(self.cells_for(texels));
            if left > room {
                (count, room) = (at + 1, left);
            }
        }
        for &(_, id) in &read[..count] {
            self.evict(id, gone);
        }
        (room, count > 0)
    }

    /// The cells `texels` of glyphs take at most, packed anew: a tile fills
    /// by more than half (ADR-0511 §1).
    fn cells_for(&self, texels: u64) -> u32 {
        let half = u64::from(self.cell * self.cell / 2).max(1);
        u32::try_from(texels.div_ceil(half)).unwrap_or(u32::MAX)
    }

    /// Makes a place for a glyph of `size` cells, which need to lie side by
    /// side: the tiles on the place this draw read least of go, and other new
    /// glyphs take its cells last. A large glyph in use stays, a window that
    /// draws in turn would clear its place again. Answers `false`, and lets
    /// nothing go, where the page has no such place, or `room`, what the next
    /// frame has for glyphs it does not hold, is less: what goes needs up to
    /// as many cells as it had.
    fn clear_place(
        &mut self,
        size: [u32; 2],
        draw: DrawTick,
        room: u32,
        gone: &mut Gone<K>,
    ) -> bool {
        if size[0] * size[1] > room {
            return false;
        }
        let read = |place: &Block| {
            let mut texels = 0;
            for (_, tile) in self.on(place.cells()) {
                if tile.is_large() && tile.was_needed(draw) {
                    return None;
                }
                if tile.read_at == draw {
                    texels += u64::from(tile.read);
                }
            }
            Some(texels)
        };
        let place = self
            .grid
            .places(size)
            .filter_map(|place| Some((read(&place)?, place)))
            .min_by_key(|&(texels, _)| texels);
        let Some((_, place)) = place else {
            return false;
        };
        self.evict_on(place.cells(), gone);
        self.kept = Some((draw, place.cells()));
        true
    }

    /// The tiles that lie on `cells`.
    fn on(&self, cells: Cells) -> impl Iterator<Item = (TileId, &Tile<K>)> {
        self.held()
            .filter(move |(_, tile)| tile.block.cells().meets(cells))
    }

    /// Lets the tiles on `cells` go.
    fn evict_on(&mut self, cells: Cells, gone: &mut Gone<K>) {
        let on: SmallVec<[TileId; 8]> = self.on(cells).map(|(id, _)| id).collect();
        for id in on {
            self.evict(id, gone);
        }
    }

    /// The sizes below the page's own, the largest first, down to none.
    fn smaller(&self) -> SmallVec<[Grid; 8]> {
        let mut sizes: SmallVec<[Grid; 8]> =
            std::iter::successors(Some(Grid::EMPTY), |grid| grid.grown(self.most))
                .take_while(|grid| grid.cells() < self.grid.cells())
                .collect();
        sizes.reverse();
        sizes
    }

    /// How the page gets down to `grid` when only tiles last read before
    /// `before` may go, the oldest first; `None` when the others do not fit
    /// with room for the next glyphs.
    fn shrink_to(&self, grid: Grid, before: DrawTick) -> Option<Shrink> {
        let room = grid.cells().saturating_sub((grid.cells() / 8).max(1));
        let mut newest_first: SmallVec<[(TileId, &Tile<K>); 64]> = self.held().collect();
        newest_first.sort_short_by_key(|(_, tile)| Reverse(tile.read_at));
        let mut shrink = Shrink {
            grid,
            moves: SmallVec::new(),
            gone: SmallVec::new(),
        };
        let mut kept = 0;
        let mut taken = Cells::default();
        let mut moving: SmallVec<[(TileId, &Tile<K>); 64]> = SmallVec::new();
        for (id, tile) in newest_first {
            let area = tile.block.area();
            if kept + area > room {
                if tile.read_at >= before {
                    return None;
                }
                shrink.gone.push(id);
                continue;
            }
            kept += area;
            if grid.holds(tile.block) {
                taken = taken.with(tile.block.cells());
            } else {
                moving.push((id, tile));
            }
        }
        // The large ones first, while there is a block of cells for them.
        moving.sort_short_by_key(|(_, tile)| Reverse(tile.block.area()));
        for (id, tile) in moving {
            let Block { columns, rows, .. } = tile.block;
            match grid.free_place([columns, rows], taken) {
                Some(place) => {
                    taken = taken.with(place.cells());
                    shrink.moves.push((id, place));
                }
                None if tile.read_at >= before => return None,
                None => shrink.gone.push(id),
            }
        }
        Some(shrink)
    }

    /// Whether the open frame `frame` read the page: its instances name
    /// texels of it, so no tile may move.
    fn in_use(&self, frame: u64) -> bool {
        self.held().any(|(_, tile)| tile.frame == frame)
    }

    /// The draw that last read what would have to go for the page to get
    /// smaller: the first draw where nothing would, `None` where it cannot.
    pub(super) fn release_age(&self, frame: u64) -> Option<DrawTick> {
        let next = *self.smaller().first()?;
        if self.in_use(frame) {
            return None;
        }
        let mut ages: SmallVec<[DrawTick; 64]> = std::iter::once(DrawTick::default())
            .chain(self.held().map(|(_, tile)| tile.read_at))
            .collect();
        ages.sort_short();
        // The later the bound, the more may go.
        let kept = ages.partition_point(|age| self.shrink_to(next, age.next()).is_none());
        ages.get(kept)
            .map(|&age| self.cleaned.map_or(age, |at| age.max(at)))
    }

    /// Makes the page smaller by at least `need` bytes, or by what it can,
    /// letting go only tiles last read before `before`. Answers the bytes a
    /// texture of its new size has less.
    pub(super) fn shrink(
        &mut self,
        before: DrawTick,
        need: u64,
        frame: u64,
        mint: &GenerationMint,
        gone: &mut Gone<K>,
    ) -> u64 {
        let held = self.bytes_of(self.grid);
        if held == 0 || self.in_use(frame) || self.cleaned >= Some(before) {
            return 0;
        }
        let mut found = None;
        for grid in self.smaller() {
            let Some(shrink) = self.shrink_to(grid, before) else {
                break;
            };
            found = Some(shrink);
            if held - self.bytes_of(grid) >= need {
                break;
            }
        }
        let Some(shrink) = found else {
            return 0;
        };
        for id in shrink.gone {
            self.evict(id, gone);
        }
        for (id, block) in shrink.moves {
            match mint.next() {
                Ok(generation) => {
                    let tile = self.tile_mut(id);
                    tile.block = block;
                    tile.generation = generation;
                }
                Err(_spent) => self.evict(id, gone),
            }
        }
        self.grid = shrink.grid;
        self.kept = None;
        held - self.bytes_of(self.grid)
    }

    /// Whether a tile lies elsewhere than its texels do.
    pub(super) fn moved(&self) -> bool {
        self.held()
            .any(|(_, tile)| tile.sent.is_some_and(|sent| sent != tile.block))
    }

    /// Lets every tile go, and the page's cells with them.
    pub(super) fn clear(&mut self, gone: &mut Gone<K>) {
        for at in 0..self.tiles.len() {
            self.evict(TileId(at as u8), gone);
        }
        self.grid = Grid::EMPTY;
        self.cleaned = None;
        self.crowded = None;
        self.dropped_glyphs = DroppedGlyphs::default();
        self.kept = None;
    }
}

#[cfg(test)]
mod tests {
    use rustc_hash::FxHashMap;

    use super::*;
    use crate::tests::support::Numbers;

    /// A page with what a caller of it keeps: where each glyph is, and what
    /// the open frame may not lose.
    struct PageFixture {
        page: Page<u32>,
        mint: GenerationMint,
        now: Now,
        placed: FxHashMap<u32, (Place, [u32; 2])>,
        gone: Gone<u32>,
        /// The tiles the open frame read, where they lay.
        held: Vec<(TileId, Generation, [u32; 2])>,
        next: u32,
    }

    impl PageFixture {
        fn new(limit: u32) -> Self {
            Self {
                page: Page::new(limit, 1),
                mint: GenerationMint::default(),
                now: Now {
                    frame: 1,
                    draw: DrawTick::default().next(),
                },
                placed: FxHashMap::default(),
                gone: Vec::new(),
                held: Vec::new(),
                next: 0,
            }
        }

        /// Places a glyph of `size` texels, each its number, and reads it.
        fn place(&mut self, size: [u32; 2]) -> Option<u32> {
            let glyph = self.next;
            let place = self
                .page
                .place(glyph, size, self.now, &self.mint, &mut self.gone);
            self.forget();
            let place = place?;
            self.next += 1;
            let texels = vec![Self::fill(glyph); (size[0] * size[1]) as usize];
            self.page.write(place, size, &texels);
            assert!(self.placed.insert(glyph, (place, size)).is_none());
            self.read(glyph);
            Some(glyph)
        }

        fn fill(glyph: u32) -> u8 {
            (glyph % 251 + 1) as u8
        }

        fn read(&mut self, glyph: u32) {
            let (place, size) = self.placed[&glyph];
            let _ = self.page.read(place.tile, texels_of(size), self.now);
            let generation = self.page.generation(place.tile).expect("the tile is held");
            self.held
                .push((place.tile, generation, self.page.corner(place.tile)));
        }

        /// Takes the glyphs of the tiles that went away: each was placed on
        /// the tile it went with.
        fn forget(&mut self) {
            for (tile, glyph) in self.gone.drain(..) {
                let (place, _) = self.placed.remove(&glyph).expect("it was placed once");
                assert_eq!(place.tile, tile);
            }
        }

        fn end_frame(&mut self) -> bool {
            let owes = self.page.end_frame(self.now.draw, &mut self.gone);
            self.forget();
            self.held.clear();
            self.now.frame += 1;
            owes
        }

        fn next_draw(&mut self) -> bool {
            let owes = self.end_frame();
            self.now.draw = self.now.draw.next();
            owes
        }

        fn shrink(&mut self, before: DrawTick, need: u64) -> u64 {
            let freed = self
                .page
                .shrink(before, need, self.now.frame, &self.mint, &mut self.gone);
            self.forget();
            freed
        }

        /// Tiles lie inside the page, apart, and what the open frame read is
        /// where it was. A glyph and its border share no texel with another,
        /// and the glyph's texels are its own while the CPU has them.
        fn check(&self, row: &str) {
            let mut taken = Cells::default();
            for (_, tile) in self.page.held() {
                let cells = tile.block.cells();
                assert!(self.page.grid.holds(tile.block), "{row}: off the page");
                assert!(!cells.meets(taken), "{row}: two tiles on a cell");
                taken = taken.with(cells);
            }
            for &(tile, generation, corner) in &self.held {
                assert_eq!(self.page.generation(tile), Some(generation), "{row}");
                assert_eq!(self.page.corner(tile), corner, "{row}");
            }
            let glyphs: usize = self.page.held().map(|(_, tile)| tile.glyphs.len()).sum();
            assert_eq!(glyphs, self.placed.len(), "{row}: every glyph is on a tile");
            let mut boxes: Vec<(TileId, [u32; 4])> = self
                .placed
                .values()
                .map(|&(place, size)| {
                    let [left, top] = place.at.map(|side| side - BORDER);
                    let [width, height] = size.map(|side| side + 2 * BORDER);
                    (place.tile, [left, top, left + width, top + height])
                })
                .collect();
            boxes.sort_unstable();
            for (at, &(tile, a)) in boxes.iter().enumerate() {
                let block = self.page.tiles[usize::from(tile.0)]
                    .as_ref()
                    .expect("a placed glyph's tile is held")
                    .block;
                let [right, bottom] = [block.columns, block.rows].map(|c| c * self.page.cell - RIM);
                assert!(
                    a[0] >= RIM && a[1] >= RIM && a[2] <= right && a[3] <= bottom,
                    "{row}: a glyph off its tile, or on its rim"
                );
                for &(_, b) in boxes[at + 1..]
                    .iter()
                    .take_while(|&&(other, b)| other == tile && b[0] < a[2])
                {
                    assert!(a[3] <= b[1] || b[3] <= a[1], "{row}: {a:?} meets {b:?}");
                }
            }
            for (&glyph, &(place, size)) in &self.placed {
                if let Some(texels) = &self.page.tiles[usize::from(place.tile.0)]
                    .as_ref()
                    .expect("a placed glyph's tile is held")
                    .texels
                {
                    let own = texels.read(place.at, size);
                    assert!(
                        own.iter().all(|&texel| texel == Self::fill(glyph)),
                        "{row}: the texels of {glyph}"
                    );
                }
            }
        }
    }

    /// Whatever is placed, read, closed and shrunk in whatever order, no
    /// glyph shares a texel of its own or of its border with another, a tile
    /// the open frame read neither goes nor moves, and a page gets smaller or
    /// lets nothing go.
    #[test]
    fn a_tile_the_open_frame_read_stays_and_no_glyphs_meet() {
        let mut numbers = Numbers::new(0x9e37_79b9_7f4a_7c15);
        let mut seen = [0_u32; 5];
        for limit in [64, 100, 256] {
            for round in 0..36 {
                let mut page_fixture = PageFixture::new(limit);
                let row = format!("limit {limit}, round {round}");
                for step in 0..400 {
                    let row = format!("{row}, step {step}");
                    match numbers.below(20) {
                        0..=9 => {
                            let largest = match numbers.below(12) {
                                0 => page_fixture.page.largest_glyph(),
                                1..=3 => page_fixture.page.cell,
                                _ => page_fixture.page.cell / 4,
                            };
                            let size = [(); 2].map(|()| 1 + numbers.below(largest));
                            let before = page_fixture.placed.len();
                            match page_fixture.place(size) {
                                None => seen[0] += 1,
                                Some(_) if page_fixture.placed.len() <= before => seen[1] += 1,
                                Some(_) => {}
                            }
                        }
                        10..=14 => {
                            let mut glyphs: Vec<u32> =
                                page_fixture.placed.keys().copied().collect();
                            glyphs.sort_unstable();
                            if let Some(&glyph) =
                                glyphs.get(numbers.below(glyphs.len().max(1) as u32) as usize)
                            {
                                page_fixture.read(glyph);
                            }
                        }
                        15 | 16 => {
                            let _ = page_fixture.end_frame();
                        }
                        17 | 18 => {
                            let _ = page_fixture.next_draw();
                        }
                        _ => {
                            let (glyphs, bytes) = (
                                page_fixture.placed.len(),
                                page_fixture.page.bytes_of(page_fixture.page.grid),
                            );
                            let before = page_fixture.now.draw.before(u64::from(numbers.below(6)));
                            let open = !page_fixture.held.is_empty();
                            let kept: Vec<TileId> = page_fixture
                                .page
                                .held()
                                .filter(|(_, tile)| tile.read_at >= before)
                                .map(|(id, _)| id)
                                .collect();
                            let freed =
                                page_fixture.shrink(before, u64::from(numbers.below(3)) * bytes);
                            assert_eq!(
                                bytes - freed,
                                page_fixture.page.bytes_of(page_fixture.page.grid),
                                "{row}"
                            );
                            for id in kept {
                                assert!(
                                    page_fixture.page.generation(id).is_some(),
                                    "{row}: too new"
                                );
                            }
                            if freed == 0 {
                                assert_eq!(
                                    page_fixture.placed.len(),
                                    glyphs,
                                    "{row}: freed nothing"
                                );
                                seen[2] += 1;
                            } else {
                                assert!(!open, "{row}: the open frame names its texels");
                                seen[if page_fixture.placed.len() < glyphs {
                                    3
                                } else {
                                    4
                                }] += 1;
                            }
                        }
                    }
                    page_fixture.check(&row);
                }
            }
        }
        assert!(
            seen.iter().all(|&count| count > 5),
            "drops, evictions, refused shrinks, shrinks that let glyphs go and that keep all: \
             {seen:?}"
        );
    }

    /// The next step of the age a page answers frees bytes, and what it lets
    /// go is no newer than that.
    #[test]
    fn a_page_answers_the_age_that_makes_it_smaller() {
        let mut numbers = Numbers::new(0x2545_f491_4f6c_dd1d);
        let mut answered = 0;
        for round in 0..40 {
            let mut page_fixture = PageFixture::new(256);
            for _ in 0..numbers.below(60) {
                let _ = page_fixture.place([10 + numbers.below(40), 10 + numbers.below(40)]);
                if numbers.below(3) == 0 {
                    let _ = page_fixture.next_draw();
                }
            }
            if !page_fixture.held.is_empty() {
                assert_eq!(
                    page_fixture.page.release_age(page_fixture.now.frame),
                    None,
                    "in use"
                );
                let _ = page_fixture.next_draw();
            }
            let Some(age) = page_fixture.page.release_age(page_fixture.now.frame) else {
                assert_eq!(page_fixture.page.grid, Grid::EMPTY, "round {round}");
                continue;
            };
            answered += 1;
            if age > DrawTick::default() {
                assert_eq!(
                    page_fixture.shrink(age, u64::MAX),
                    0,
                    "round {round}: too soon"
                );
            }
            assert!(page_fixture.shrink(age.next(), 1) > 0, "round {round}");
            page_fixture.check("shrunk");
        }
        assert!(answered > 30, "{answered} pages held a tile");
    }

    /// The text on the screen has a few glyphs on every tile of a full page,
    /// and new glyphs come with each frame: they find room, since a frame's
    /// end lets the tiles go that the text reads least.
    ///
    /// Red-check: let `end_frame` clean nothing, and the fourth frame drops a new glyph.
    /// ```diff
    /// src/resources/glyph_atlas/tiles.rs
    /// -        let (room, cleaned) = self.clean(draw, missing, gone);
    /// +        let (room, cleaned): (u32, bool) = (missing - missing, false);
    /// ```
    #[test]
    fn a_page_read_thinly_drops_nothing() {
        let mut page_fixture = PageFixture::new(1024);
        let mut shown = Vec::new();
        while page_fixture.page.grid.cells() < 16 || page_fixture.page.held().count() < 16 {
            shown.push(page_fixture.place([30, 30]).expect("the page has room"));
        }
        let _ = page_fixture.next_draw();
        // One glyph of each tile stays on the screen.
        shown.retain(|glyph| page_fixture.placed.contains_key(glyph));
        shown.sort_by_key(|glyph| page_fixture.placed[glyph].0.tile);
        shown.dedup_by_key(|glyph| page_fixture.placed[glyph].0.tile);
        assert!(shown.len() >= 14, "precondition: thin on every tile");
        // The page was just filled, by a text that may be drawn again.
        let glyphs = page_fixture.placed.len();
        for _ in 0..RECENT_DRAWS {
            for &glyph in &shown {
                page_fixture.read(glyph);
            }
            let _ = page_fixture.next_draw();
        }
        assert_eq!(
            page_fixture.placed.len(),
            glyphs,
            "too soon to pack it anew"
        );
        for &glyph in &shown {
            page_fixture.read(glyph);
        }
        let _ = page_fixture.next_draw();
        for frame in 0..60 {
            // What went is rasterized again.
            shown.retain(|glyph| page_fixture.placed.contains_key(glyph));
            for &glyph in &shown {
                page_fixture.read(glyph);
            }
            while shown.len() < 16 {
                shown.push(page_fixture.place([30, 30]).expect("a glyph of the text"));
            }
            for new in 0..20 {
                assert!(
                    page_fixture.place([30, 30]).is_some(),
                    "frame {frame}: new glyph {new} is dropped"
                );
            }
            assert!(!page_fixture.next_draw(), "frame {frame}: nothing is owed");
        }
    }

    /// A page of sixteen cells, each a tile of its own glyph, in a draw that
    /// has read none of them yet, with the four glyphs that leave no four
    /// cells side by side once they are read.
    fn page_of_cells() -> (PageFixture, Vec<u32>) {
        let mut page_fixture = PageFixture::new(1024);
        let mut glyphs = Vec::new();
        while page_fixture.page.grid.cells() < 16 || page_fixture.page.held().count() < 16 {
            glyphs.push(page_fixture.place([250, 250]).expect("a cell each"));
        }
        let _ = page_fixture.next_draw();
        let spread: Vec<u32> = glyphs
            .into_iter()
            .filter(|glyph| {
                let corner = page_fixture.page.corner(page_fixture.placed[glyph].0.tile);
                corner.map(|side| side / 256 % 2) == [1, 1]
            })
            .collect();
        assert_eq!(spread.len(), 4);
        (page_fixture, spread)
    }

    /// A glyph of eight cells finds none side by side on a page whose every
    /// part the frame read: the frame's end makes the place, and the frame
    /// after has the glyph, however many smaller ones it asks for first and
    /// though a smaller one was dropped before it.
    #[test]
    fn a_dropped_block_gets_its_place_at_the_frames_end() {
        let (mut page_fixture, spread) = page_of_cells();
        for &glyph in &spread {
            page_fixture.read(glyph);
        }
        let four_cells = [300, 300];
        assert_eq!(
            page_fixture.place(four_cells),
            None,
            "the frame read one of each"
        );
        let eight_cells = [900, 300];
        assert_eq!(
            page_fixture.place(eight_cells),
            None,
            "and two of each eight"
        );
        assert!(page_fixture.next_draw(), "the frame after has room for it");

        // The text is drawn again, what went of it is placed anew, and new
        // glyphs come before the large one.
        for glyph in spread {
            if page_fixture.placed.contains_key(&glyph) {
                page_fixture.read(glyph);
            } else {
                assert!(page_fixture.place([250, 250]).is_some());
            }
        }
        for _ in 0..4 {
            assert!(page_fixture.place([250, 250]).is_some());
        }
        let large = page_fixture.place(eight_cells).expect("its place was kept");

        // The cells are like the others from then on: the first to go once
        // they are the ones read longest ago.
        let _ = page_fixture.next_draw();
        let others: Vec<u32> = page_fixture
            .placed
            .keys()
            .copied()
            .filter(|&g| g != large)
            .collect();
        for &glyph in &others {
            page_fixture.read(glyph);
        }
        let _ = page_fixture.next_draw();
        assert!(page_fixture.place([250, 250]).is_some());
        assert!(!page_fixture.placed.contains_key(&large));
        assert!(
            others
                .iter()
                .all(|glyph| page_fixture.placed.contains_key(glyph))
        );
    }

    /// The text whose glyph a place was made for no longer shows it: two
    /// windows whose glyphs fit the page with those cells come to have them,
    /// though each holds what it read last before it takes them.
    #[test]
    fn a_place_made_for_a_glyph_that_does_not_come_is_given_up() {
        let (mut page_fixture, spread) = page_of_cells();
        for glyph in spread {
            page_fixture.read(glyph);
        }
        assert_eq!(
            page_fixture.place([300, 300]),
            None,
            "each place has a read cell"
        );
        assert!(page_fixture.next_draw(), "a place is made");
        let mut text = Text {
            glyphs: vec![None; 14],
            side: 250,
        };
        for round in 0..RECENT_DRAWS {
            for window in [0..7, 7..14] {
                let placed = text.draw(&mut page_fixture, window);
                let _ = page_fixture.next_draw();
                if round > RECENT_DRAWS / 2 {
                    assert_eq!(placed, 0, "round {round}");
                }
            }
        }
    }

    /// A page packed anew in vain for a glyph is packed anew for it again
    /// after a while: the text may leave more room by then.
    #[test]
    fn a_large_glyph_gets_another_try() {
        let (mut page_fixture, glyphs) = page_of_nines();
        read_of_each_tile(&mut page_fixture, &glyphs, 9);
        assert_eq!(page_fixture.place([300, 300]), None);
        assert!(!page_fixture.next_draw(), "the page is read whole");
        let made = (0..2 * RECENT_DRAWS).any(|_| {
            read_of_each_tile(&mut page_fixture, &glyphs, 3);
            assert_eq!(page_fixture.place([300, 300]), None);
            page_fixture.next_draw()
        });
        assert!(made, "a third of each tile takes ten cells");
        assert!(page_fixture.place([300, 300]).is_some());
    }

    /// The cells a cleaning left are for the next frame, so they are as old as
    /// the draw that cleaned: the page does not get smaller by them first.
    #[test]
    fn a_page_does_not_offer_the_cells_it_cleaned() {
        let (mut page_fixture, glyphs) = page_of_nines();
        read_of_each_tile(&mut page_fixture, &glyphs, 1);
        assert_eq!(page_fixture.place([900, 300]), None);
        assert!(page_fixture.end_frame(), "room is made for eight cells");
        assert!(
            page_fixture.page.held().count() <= 8,
            "half of the page is free"
        );
        let age = page_fixture.page.release_age(page_fixture.now.frame);
        assert_eq!(age, Some(page_fixture.now.draw));
        assert!(page_fixture.place([900, 300]).is_some());
    }

    /// Large glyphs the text no longer shows hold no place: a new one gets
    /// its cells though every four side by side meet one of them.
    #[test]
    fn a_large_glyph_no_draw_needs_gives_its_cells() {
        let (mut page_fixture, spread) = page_of_cells();
        let draw = |page_fixture: &mut PageFixture| {
            for &glyph in &spread {
                page_fixture.read(glyph);
            }
        };
        draw(&mut page_fixture);
        for _ in 0..4 {
            assert!(
                page_fixture.place([300, 200]).is_some(),
                "two cells of one row"
            );
        }
        for _ in 0..=RECENT_DRAWS {
            let _ = page_fixture.next_draw();
            draw(&mut page_fixture);
        }
        assert_eq!(
            page_fixture.place([300, 300]),
            None,
            "each place has a read cell"
        );
        assert!(page_fixture.next_draw(), "a place is made");
        assert!(page_fixture.place([300, 300]).is_some());
    }

    /// A glyph of four cells that had no place while the text took the whole
    /// page gets one as soon as the text leaves four cells, wherever they
    /// lie, and beside a glyph that would take more than those.
    ///
    /// Red-check: clear no place for a while after one was not to be had, and it stays out.
    /// ```diff
    /// src/resources/glyph_atlas/tiles.rs
    /// -        let placed = dropped_glyphs
    /// -            .blocks
    /// +        let placed = self.crowded.is_none() && dropped_glyphs
    /// +            .blocks
    /// ```
    /// Red-check: clear a place only for the largest glyph a frame dropped, and it stays out.
    /// ```diff
    /// src/resources/glyph_atlas/tiles.rs
    /// -            .any(|&size| self.clear_place(size, draw, room, gone));
    /// +            .take(1)
    /// +            .any(|&size| self.clear_place(size, draw, room, gone));
    /// ```
    #[test]
    fn a_large_glyph_waits_neither_for_time_nor_for_a_larger_one() {
        for beside in [None, Some([700, 900])] {
            let (mut page_fixture, spread) = page_of_cells();
            let mut glyphs: Vec<u32> = page_fixture.placed.keys().copied().collect();
            for &glyph in &glyphs {
                page_fixture.read(glyph);
            }
            assert_eq!(page_fixture.place([300, 300]), None);
            assert!(
                !page_fixture.next_draw(),
                "{beside:?}: the page is read whole"
            );

            glyphs.retain(|glyph| !spread.contains(glyph));
            for &glyph in &glyphs {
                page_fixture.read(glyph);
            }
            assert_eq!(beside.and_then(|size| page_fixture.place(size)), None);
            assert_eq!(page_fixture.place([300, 300]), None, "three of each four");
            assert!(page_fixture.next_draw(), "{beside:?}: a place is made");
            assert!(page_fixture.place([300, 300]).is_some(), "{beside:?}");
        }
    }

    /// No place is made for a large glyph where the frame read another: the
    /// two would take turns on the screen. Its cells look the cheapest here,
    /// each other place has two tiles read whole.
    #[test]
    fn a_dropped_block_takes_no_place_of_another() {
        let mut page_fixture = PageFixture::new(1024);
        let large = page_fixture.place([300, 300]).expect("the page is empty");
        let mut cells = Vec::new();
        while page_fixture.page.grid.cells() < 16 || page_fixture.page.held().count() < 13 {
            cells.push(page_fixture.place([250, 250]).expect("a cell each"));
        }
        let _ = page_fixture.next_draw();
        page_fixture.read(large);
        for glyph in cells {
            let [left, top] = page_fixture.page.corner(page_fixture.placed[&glyph].0.tile);
            if (left + top) / 256 % 2 == 1 {
                page_fixture.read(glyph);
            }
        }
        assert_eq!(page_fixture.place([300, 300]), None);
        assert!(page_fixture.next_draw(), "a place is made for it");
        assert!(
            page_fixture.placed.contains_key(&large),
            "not where the other is"
        );
        page_fixture.read(large);
        assert!(page_fixture.place([300, 300]).is_some());
    }

    /// A full page of tiles of nine glyphs each.
    fn page_of_nines() -> (PageFixture, Vec<u32>) {
        let mut page_fixture = PageFixture::new(1024);
        let glyphs: Vec<u32> = (0..144)
            .map(|_| page_fixture.place([80, 80]).expect("the page has room"))
            .collect();
        assert_eq!(
            page_fixture.page.held().count(),
            16,
            "precondition: a full page"
        );
        let _ = page_fixture.next_draw();
        (page_fixture, glyphs)
    }

    /// Reads `count` of the `glyphs` on each tile.
    fn read_of_each_tile(page_fixture: &mut PageFixture, glyphs: &[u32], count: u32) {
        let mut of_tile = FxHashMap::<[u32; 2], u32>::default();
        for &glyph in glyphs {
            let tile = page_fixture.page.corner(page_fixture.placed[&glyph].0.tile);
            let read = of_tile.entry(tile).or_default();
            if *read < count {
                *read += 1;
                page_fixture.read(glyph);
            }
        }
    }

    /// With nothing left out, only tiles read under a quarter are packed
    /// anew: a glyph is not worth rasterizing again for a cell the next frame
    /// may never need.
    #[test]
    fn a_tile_read_a_quarter_stays_while_nothing_is_dropped() {
        for (read, packed) in [(3, false), (2, true)] {
            let (mut page_fixture, glyphs) = page_of_nines();
            for _ in 0..=RECENT_DRAWS {
                let _ = page_fixture.next_draw();
            }
            read_of_each_tile(&mut page_fixture, &glyphs, read);
            assert!(!page_fixture.next_draw(), "nothing was dropped");
            assert_eq!(page_fixture.placed.len() < 144, packed, "{read} of 9 read");
        }
    }

    /// Tiles read whole stay however little is on them: one tile here holds a
    /// single 10×10 glyph (`filled = 100 < worth_keeping`) while the remaining
    /// 15 cells hold cell-sized glyphs to fill the page.
    #[test]
    fn a_tile_read_whole_stays_however_empty() {
        let mut page_fixture = PageFixture::new(1024);
        let glyphs: Vec<u32> = std::iter::once([10, 10])
            .chain(std::iter::repeat_n([250, 250], 15))
            .map(|size| page_fixture.place(size).expect("a cell each"))
            .collect();
        assert_eq!(
            page_fixture.page.held().count(),
            16,
            "precondition: a full page"
        );
        for _ in 0..2 * RECENT_DRAWS {
            let _ = page_fixture.next_draw();
            for &glyph in &glyphs {
                page_fixture.read(glyph);
            }
        }
    }

    /// A page packed anew in vain for one glyph is packed anew for a smaller
    /// one that the frame after drops.
    #[test]
    fn a_smaller_glyph_is_not_held_back_by_a_larger_one() {
        let (mut page_fixture, glyphs) = page_of_nines();
        read_of_each_tile(&mut page_fixture, &glyphs, 9);
        assert_eq!(page_fixture.place([900, 600]), None);
        assert!(!page_fixture.next_draw(), "the page is read whole");
        read_of_each_tile(&mut page_fixture, &glyphs, 3);
        assert_eq!(page_fixture.place([300, 300]), None);
        assert!(
            page_fixture.next_draw(),
            "a third of each tile takes ten cells"
        );
        assert!(page_fixture.place([300, 300]).is_some());
    }

    /// The glyphs of a text, by their numbers on the page; one that went is
    /// placed again when the text is drawn.
    struct Text {
        glyphs: Vec<Option<u32>>,
        side: u32,
    }

    impl Text {
        /// Draws the glyphs `shown`, and answers how many had to be placed.
        fn draw(&mut self, page_fixture: &mut PageFixture, shown: std::ops::Range<usize>) -> usize {
            let mut placed = 0;
            for glyph in &mut self.glyphs[shown] {
                match *glyph {
                    Some(held) if page_fixture.placed.contains_key(&held) => {
                        page_fixture.read(held);
                    }
                    _ => {
                        *glyph = page_fixture.place([self.side; 2]);
                        placed += 1;
                    }
                }
            }
            placed
        }
    }

    /// Windows that draw in turn fill a page together. None of them packs anew
    /// on every draw what it reads a little of: not a tile another one reads
    /// whole, not even beside a glyph too large to ever find its place; nor
    /// tiles each of ten windows has a few glyphs on, which would lie across
    /// two tiles again for another window each time.
    ///
    /// Red-check: compare only what the draw itself read in `clean`, and the second window places its text
    /// on every draw.
    /// ```diff
    /// src/resources/glyph_atlas/tiles.rs
    /// -                !tile.was_needed(draw)
    /// +                tile.needed_at < draw
    /// ```
    /// Red-check: leave `crowded` unset where no place is made, and it does beside the large glyph.
    /// ```diff
    /// src/resources/glyph_atlas/tiles.rs
    /// -            self.crowded = Some((draw, cells));
    /// +            let _ = cells;
    /// ```
    /// Red-check: let a tile that holds little yet open as one nobody needs, and the ten windows place
    /// theirs in turn.
    /// ```diff
    /// src/resources/glyph_atlas/tiles.rs
    /// -            needed_at: now.draw,
    /// +            needed_at: DrawTick::default(),
    /// @@
    /// -        if tile.read >= worth_keeping.min(tile.filled) {
    /// +        if tile.read >= worth_keeping {
    /// ```
    #[test]
    fn windows_that_draw_in_turn_keep_their_glyphs_on_a_full_page() {
        // Sixteen glyphs to a tile. A window reads the glyphs it shares with
        // others and its own.
        let two = [(0..0, 224..256), (0..224, 238..242)];
        let ten = [0, 3, 6, 9, 12, 15, 18, 21, 24, 27].map(|own| (0..224, 224 + own..227 + own));
        for (row, windows, large, most) in [
            ("two", &two[..], false, 0),
            ("two and a large glyph", &two, true, 3),
            ("ten", &ten, false, 40),
        ] {
            let mut page_fixture = PageFixture::new(512);
            let mut text = Text {
                glyphs: vec![None; 256],
                side: 29,
            };
            let mut again = 0;
            let rounds = 3 * RECENT_DRAWS as usize / windows.len();
            for round in 0..rounds {
                for (at, (shared, own)) in windows.iter().enumerate() {
                    let placed = text.draw(&mut page_fixture, shared.clone())
                        + text.draw(&mut page_fixture, own.clone());
                    again += usize::from(round > 0 && placed > 0);
                    assert!(!large || at == 0 || page_fixture.place([130, 130]).is_none());
                    let _ = page_fixture.next_draw();
                }
            }
            assert_eq!(
                page_fixture.page.held().count(),
                16,
                "{row}: precondition: full"
            );
            assert!(again <= most, "{row}: {again} draws placed glyphs again");
        }
    }

    /// Two windows that draw in turn have a large glyph each, and room for
    /// both and their texts: neither clears a place where the other's glyph
    /// lies, so both come to rest on the page.
    ///
    /// Red-check: in `clear_place` spare only what the draw itself read, and each window's glyph is left
    /// out of every second of its frames.
    /// ```diff
    /// src/resources/glyph_atlas/tiles.rs
    /// -                if tile.is_large() && tile.was_needed(draw) {
    /// +                if tile.is_large() && tile.read_at == draw {
    /// ```
    #[test]
    fn windows_that_draw_in_turn_keep_a_large_glyph_each() {
        let windows = [(0..5, [200, 300]), (0..10, [300, 300])];
        let mut page_fixture = PageFixture::new(1024);
        let mut text = Text {
            glyphs: vec![None; 16],
            side: 250,
        };
        let _ = text.draw(&mut page_fixture, 0..16);
        let _ = page_fixture.next_draw();
        let mut large = [None; 2];
        for round in 0..20 {
            for ((shown, size), large) in windows.iter().zip(&mut large) {
                let mut placed = text.draw(&mut page_fixture, shown.clone());
                match *large {
                    Some(held) if page_fixture.placed.contains_key(&held) => {
                        page_fixture.read(held);
                    }
                    _ => {
                        *large = page_fixture.place(*size);
                        placed += 1;
                    }
                }
                let owes = page_fixture.next_draw();
                if round > 5 {
                    assert_eq!((placed, owes), (0, false), "round {round}: {size:?}");
                }
            }
        }
        assert!(large.iter().all(Option::is_some));
    }

    /// Glyphs that fill a tile by a quarter need a cell each wherever they
    /// lie: a place is made for a glyph of four cells where they leave four,
    /// and where they leave three nothing goes, and nothing is owed.
    ///
    /// Red-check: count what goes by its texels, half a cell of them to a cell, and the page of thirteen
    /// makes a place at the end of every frame.
    /// ```diff
    /// src/resources/glyph_atlas/tiles.rs
    /// -        if size[0] * size[1] > room {
    /// -            return false;
    /// -        }
    /// @@
    /// -        let Some((_, place)) = place else {
    /// +        let Some((_, place)) = place.filter(|&(texels, _)| self.cells_for(texels) <= room) else {
    /// ```
    #[test]
    fn a_page_makes_no_place_the_text_has_to_take_back() {
        for (cells, fits) in [(12, true), (13, false)] {
            let mut page_fixture = PageFixture::new(1024);
            let mut text = Text {
                glyphs: vec![None; 16],
                side: 130,
            };
            let _ = text.draw(&mut page_fixture, 0..16);
            let _ = page_fixture.next_draw();
            let mut large = None;
            for frame in 0..8 {
                // Every fourth cell or so goes unread.
                let placed: usize = [0..3, 4..7, 8..11, 12..15 + (cells - 12)]
                    .map(|row| text.draw(&mut page_fixture, row))
                    .iter()
                    .sum();
                large = match large {
                    Some(held) if page_fixture.placed.contains_key(&held) => {
                        page_fixture.read(held);
                        Some(held)
                    }
                    _ => page_fixture.place([300, 300]),
                };
                let owes = page_fixture.next_draw();
                if frame > 1 {
                    assert_eq!((placed, owes), (0, false), "{cells} cells, frame {frame}");
                    assert_eq!(large.is_some(), fits, "{cells} cells, frame {frame}");
                }
            }
        }
    }

    /// Mixed glyph sizes reuse remaining space in recently opened tiles rather
    /// than permanently abandoning a half-empty tile the moment a larger glyph
    /// opens the next cell.
    #[test]
    fn mixed_glyph_sizes_reuse_open_tiles_without_abandoning_half_empty_cells() {
        let mut page_fixture = PageFixture::new(1024);
        // Each 140x140 glyph opens a new 256x256 cell, leaving >100px along
        // both axes for smaller glyphs.
        for _ in 0..3 {
            assert!(page_fixture.place([140, 140]).is_some());
        }
        // Six 100x100 glyphs pack into the spare room of the three open cells
        // (at most 3 fit in any single 256x256 cell beside a 140x140 glyph)
        // without allocating a fourth cell.
        for _ in 0..6 {
            assert!(page_fixture.place([100, 100]).is_some());
        }
        let live_tiles = page_fixture.page.tiles.iter().flatten().count();
        assert_eq!(
            live_tiles, 3,
            "smaller glyphs must pack into the three open cells instead of opening a 4th"
        );
    }
}
