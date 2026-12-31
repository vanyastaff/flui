//! The filters that one segment shows draw their passes together (ADR-0429 §4).
//!
//! A blurred picture takes a pass for what it holds and several for its blur, and a layer under a camera
//! one for what it holds and one that turns it. The pictures a segment shows go through theirs side by
//! side: pass by pass, each has a tile of the texture that pass writes. What they hold lies side by side in one
//! texture too: once the lists of the frame are joined, the draws of each picture are moved by whole pixels to a
//! tile of it ([`pack_inputs`]). A picture that has to stay where it is drawn shares a texture with others
//! like it that lie apart. Each keeps a filter and a clip of its own.

use smallvec::SmallVec;

use super::{
    blur_plan::{MAX_PASSES, Texels},
    command_ir::{
        ChainStep, DrawItem, FilterFrame, FilterOp, ImageFilterPass, SealedSegment, ShownContent,
    },
    ink::PixelBox,
    layer_share::{are_cheaper_together, pixels_of},
    pixel_shift::PixelShift,
    sheet_layout::{Tile, lay_out},
    step_plan::StepPlan,
};
use crate::pixel_space::AttachmentOrigin;

/// How many inputs a picture is held against, the latest: a page of pictures fills one at a time.
const MOST_INPUTS: usize = 4;

/// Most pictures of one input: each that comes is held against all of them.
const MOST_PARTS: usize = 256;

/// The longest side any device gives a texture (that of WebGL 2).
pub(crate) const SIDE_OF_ANY: u32 = 2048;

/// The longest side of an input several pictures share, on an attachment as long as `side`: a page of
/// cards turned under a camera is spread by as much as they come nearer, and takes some more than it. Its
/// texels are counted by themselves.
fn longest_beside(side: u32) -> u32 {
    side.max((side + side / 4).min(SIDE_OF_ANY))
}

/// How a filter whose passes others share is drawn.
#[derive(Clone, Debug)]
pub(crate) struct SharedPasses {
    /// The filter whose turn draws all of them: the first.
    pub(crate) sheet: ShownContent,
    /// How many of the items from that one on share its passes, on the first; one while it is alone.
    pub(crate) members: u32,
    pub(crate) input: SheetInput,
}

/// The texture that holds what a filter reads.
#[derive(Clone, Debug)]
pub(crate) enum SheetInput {
    /// One the filter draws into, over `frame`, with those that joined it.
    Holds {
        frame: FilterFrame,
        /// Those pictures, its own first; none where others may not be drawn beside it.
        parts: SmallVec<[InputPart; 1]>,
    },
    /// That of an earlier filter.
    Of {
        holder: ShownContent,
        /// How far right and down its picture lies there from where it is drawn.
        moved: [i64; 2],
    },
    /// One that [`pack_inputs`] gives the picture a tile of, over the pixels its filter reads.
    Waits(PixelBox),
}

/// The filters whose passes the segment being placed shows. One of fewer passes than another is done in the
/// first of them.
#[derive(Clone, Debug)]
pub(crate) struct OpenSheet {
    sheet: ShownContent,
    /// The place of the first among the items.
    first: Option<usize>,
    /// The places of the latest that hold an input.
    inputs: SmallVec<[usize; MOST_INPUTS]>,
    /// How many texels what its pictures hold takes, which is there until the first pass of all is drawn.
    texels: f64,
}

impl OpenSheet {
    /// The first of its sheet, `op`, which is `content`.
    pub(crate) fn begin(op: &mut FilterOp, content: ShownContent) -> Self {
        let input = op.take_held_input();
        let texels = input.texels();
        op.shared = Some(SharedPasses {
            sheet: content,
            members: 1,
            input,
        });
        Self {
            sheet: content,
            first: None,
            inputs: SmallVec::new(),
            texels,
        }
    }

    /// Has `op` share the passes, and what an earlier input among `items` holds too, where one may take it.
    /// Answers whether it does: not where the inputs would hold more texels than `limit`, the attachment.
    pub(crate) fn join(
        &mut self,
        op: &mut FilterOp,
        items: &mut [DrawItem],
        limit: (u32, u32),
    ) -> bool {
        let room = texels_of(limit) - self.texels;
        let input = op.take_held_input();
        let taken = self.inputs.iter().rev().find_map(|&at| {
            let DrawItem::Filter(holder) = &mut items[at] else {
                panic!("BUG: an input is of a filter");
            };
            let content = holder.shown_as?;
            let grown = holder.take_input_of(&input, &op.input, limit, room)?;
            Some((grown, content))
        });
        let texels = taken.map_or_else(|| input.texels(), |(grown, _)| grown);
        let input = match taken {
            Some((_, holder)) => SheetInput::Of {
                holder,
                moved: [0; 2],
            },
            None => input,
        };
        // Where there is no room, it keeps what it holds for the sheet it begins.
        op.shared = Some(SharedPasses {
            sheet: self.sheet,
            members: 0,
            input,
        });
        if texels > room {
            return false;
        }
        let first = self.first.map(|first| &mut items[first]);
        let Some(DrawItem::Filter(first)) = first else {
            panic!("BUG: a sheet begins at a filter");
        };
        let first = first.shared.as_mut();
        first.expect("BUG: the first of a sheet counts it").members += 1;
        self.texels += texels;
        true
    }

    /// The latest filter of the sheet, `op`, stands at `at`.
    pub(crate) fn placed(&mut self, at: usize, op: &DrawItem) {
        self.first.get_or_insert(at);
        let DrawItem::Filter(op) = op else {
            panic!("BUG: a filter stands where it was placed");
        };
        let shared = op.shared.as_ref();
        if !shared.is_some_and(|shared| matches!(shared.input, SheetInput::Holds { .. })) {
            return;
        }
        if self.inputs.len() == MOST_INPUTS {
            self.inputs.remove(0);
        }
        self.inputs.push(at);
    }
}

/// Has the filters of `items`, whose passes the sheets of several lists drew until the lists were joined, share
/// them anew, all in one sheet as long as what its pictures hold is no more texels than `attachment`.
pub(crate) fn share_passes(items: &mut [DrawItem], attachment: (u32, u32)) {
    let mut open: Option<OpenSheet> = None;
    for at in 0..items.len() {
        let (before, rest) = items.split_at_mut(at);
        let Some(DrawItem::Filter(op)) = rest.first_mut() else {
            continue;
        };
        let (Some(content), Some(shared)) = (op.shown_as, &op.shared) else {
            continue;
        };
        if let SheetInput::Of { holder, .. } = shared.input {
            follow(op, holder, before);
            continue;
        }
        if !(open.as_mut()).is_some_and(|open| open.join(op, before, attachment)) {
            open = Some(OpenSheet::begin(op, content));
        }
        if let Some(open) = &mut open {
            open.placed(at, &rest[0]);
        }
    }
}

/// Has `op`, whose picture the input of the earlier filter `holder` holds, go with it to the sheet and the input
/// that one is of now.
fn follow(op: &mut FilterOp, holder: ShownContent, before: &mut [DrawItem]) {
    // The holder stands close before, the first of the sheet far.
    let shared = shared_of(before.iter_mut().rev(), holder);
    let sheet = shared.sheet;
    let input = match shared.input {
        SheetInput::Holds { .. } => holder,
        SheetInput::Of {
            holder: taken_by, ..
        } => taken_by,
        SheetInput::Waits(_) => panic!("BUG: a picture that waits for its tile holds no other"),
    };
    shared_of(before.iter_mut(), sheet).members += 1;
    op.shared = Some(SharedPasses {
        sheet,
        members: 0,
        input: SheetInput::Of {
            holder: input,
            moved: [0; 2],
        },
    });
}

/// How the filter that makes `content` is drawn.
fn shared_of<'a>(
    mut items: impl Iterator<Item = &'a mut DrawItem>,
    content: ShownContent,
) -> &'a mut SharedPasses {
    items
        .find_map(|item| match item {
            DrawItem::Filter(op) if op.shown_as == Some(content) => op.shared.as_mut(),
            _ => None,
        })
        .expect("BUG: a sheet and an input begin at an earlier filter")
}

impl SheetInput {
    /// The texels it adds to a sheet.
    fn texels(&self) -> f64 {
        match self {
            Self::Holds { frame, .. } => texels_of(frame.dim),
            Self::Of { .. } => 0.0,
            Self::Waits(own) => own.area(),
        }
    }
}

fn texels_of((width, height): (u32, u32)) -> f64 {
    f64::from(width) * f64::from(height)
}

impl FilterOp {
    /// Whether its passes may be drawn with those of others ([`StepPlans::of`]).
    pub(crate) fn takes_a_sheet(&self) -> bool {
        self.step_plans(u32::MAX).is_some()
    }

    /// The passes of its chain, in textures of at most `limit` texels a side.
    pub(crate) fn step_plans(&self, limit: u32) -> Option<StepPlans> {
        StepPlans::of(&self.passes, &self.steps().ok()?, limit)
    }

    fn input_frame(&self) -> FilterFrame {
        FilterFrame {
            origin: self.fb_origin,
            dim: self.fb_dim,
        }
    }

    /// The input it draws into, with the pictures of others that are there already.
    fn take_held_input(&mut self) -> SheetInput {
        match self.shared.take() {
            Some(SharedPasses {
                input: input @ (SheetInput::Holds { .. } | SheetInput::Waits(_)),
                ..
            }) => input,
            _ => self.own_input(),
        }
    }

    /// The input it draws into, as others may join it.
    fn own_input(&self) -> SheetInput {
        match self.part() {
            Some(part) if self.input.can_move() => SheetInput::Waits(part.own),
            part => SheetInput::Holds {
                frame: self.input_frame(),
                parts: part.into_iter().collect(),
            },
        }
    }

    /// The pixels it reads, and all that what it draws covers, where that may be drawn beside others: in one
    /// segment.
    fn part(&self) -> Option<InputPart> {
        let guard = self.step_plans(u32::MAX)?.guard();
        let own = pixels_of(self.input_frame().bounds().inflate(guard, guard));
        if !self.items.is_empty() {
            return None;
        }
        let ink = (self.input.runs.iter())
            .map(|run| run.ink.unwrap_or_else(|| self.input.ink_of(&run.kind)))
            .fold(own, PixelBox::union);
        Some(InputPart { own, ink })
    }

    /// Draws the pictures of `other`, the draws of `drawn`, into this input too, and answers how many texels that adds
    /// to it. It does where both keep their places and neither draws on a pixel the other reads, they are
    /// cheaper together, one texture little longer than
    /// `limit` or itself holds them, it adds no more than `room`, and one segment has room for both.
    fn take_input_of(
        &mut self,
        other: &SheetInput,
        drawn: &SealedSegment,
        limit: (u32, u32),
        room: f64,
    ) -> Option<f64> {
        let SheetInput::Holds {
            frame: more,
            parts: others,
        } = other
        else {
            return None;
        };
        let Some(SharedPasses {
            input: SheetInput::Holds { frame, parts },
            ..
        }) = &mut self.shared
        else {
            panic!("BUG: an input that others may join is held");
        };
        let both = frame.around(*more);
        let grown = texels_of(both.dim) - texels_of(frame.dim);
        if parts.is_empty()
            || others.is_empty()
            || parts.len() + others.len() > MOST_PARTS
            || grown > room
            || !are_cheaper_together(frame.bounds(), more.bounds())
            || both.dim.0 > longest_beside(limit.0).max(frame.dim.0)
            || both.dim.1 > longest_beside(limit.1).max(frame.dim.1)
            || others
                .iter()
                .any(|other| parts.iter().any(|one| one.is_drawn_on_by(*other)))
            || !self.input.append(drawn)
        {
            return None;
        }
        *frame = both;
        parts.extend_from_slice(others);
        Some(grown)
    }
}

/// The tile of a picture in an input ([`pack_inputs`]).
#[derive(Clone, Copy, Debug)]
struct InputTile {
    /// The place of its filter among the items.
    item: usize,
    /// The pixels it reads where it is drawn.
    own: PixelBox,
    sheet: u32,
    at: [u32; 2],
}

impl Tile for InputTile {
    fn extent(&self) -> (u32, u32) {
        self.own.size()
    }

    fn put(&mut self, sheet: u32, at: [u32; 2]) {
        (self.sheet, self.at) = (sheet, at);
    }
}

/// An input being filled with pictures.
#[derive(Clone, Copy, Debug)]
struct PackedInput {
    /// The first of its pictures, which stays where it is drawn, by its place among the items.
    item: usize,
    content: ShownContent,
    /// The pixels that one reads.
    own: PixelBox,
    /// The root pixel of its first texel.
    first: [i64; 2],
    /// Its size so far, over the tiles it holds.
    size: (u32, u32),
    /// Whether another picture lies beside it.
    is_shared: bool,
    /// Whether its segment had no room for a picture.
    is_full: bool,
}

/// Room to lay the pictures of a sheet out in. Empty between sheets, but for `order`.
#[derive(Default, Debug)]
pub(crate) struct InputLayout {
    tiles: Vec<InputTile>,
    /// Those whose input was full, which are laid out again.
    refused: Vec<InputTile>,
    order: Vec<u32>,
    sizes: Vec<(u32, u32)>,
    packed: Vec<Option<PackedInput>>,
}

/// Lays the pictures that the filters of each sheet read side by side in as few textures as hold them, of at most
/// `longest` texels a side: the draws of all but the first of each move there, by whole pixels, into its
/// segment. `items` are those of a frame whose lists are joined, with what each draw is cut by named.
///
/// Where they lie on the screen, pictures on each other would take a texture each, and small ones far apart one with
/// little in it.
pub(crate) fn pack_inputs(items: &mut [DrawItem], longest: u32, layout: &mut InputLayout) {
    for item in &mut *items {
        match item {
            DrawItem::OpacityLayer(layer) => pack_inputs(&mut layer.items, longest, layout),
            DrawItem::Filter(op) => pack_inputs(&mut op.items, longest, layout),
            DrawItem::Spatial(op) => {
                for surface in op.payload.surfaces_mut() {
                    pack_inputs(&mut surface.items, longest, layout);
                }
            }
            DrawItem::Segment(_)
            | DrawItem::Backdrop(_)
            | DrawItem::PathShadow(_)
            | DrawItem::PicturePart(_) => {}
        }
    }
    for first in 0..items.len() {
        if let DrawItem::Filter(op) = &items[first]
            && op.shares_passes() == SharesPasses::First
            && let Some(SharedPasses { sheet, members, .. }) = op.shared
        {
            pack_sheet(&mut items[first..], (sheet, members), longest, layout);
        }
    }
}

/// [`pack_inputs`] of the one sheet that begins at the first of `items`.
fn pack_sheet(
    items: &mut [DrawItem],
    (sheet, members): (ShownContent, u32),
    longest: u32,
    layout: &mut InputLayout,
) {
    let of_sheet = (items.iter_mut().enumerate())
        .filter_map(|(at, item)| match item {
            DrawItem::Filter(op) if op.shared.as_ref()?.sheet == sheet => Some((at, op)),
            _ => None,
        })
        .take(members as usize);
    for (item, op) in of_sheet {
        let frame = op.input_frame();
        let shared = op.shared.as_mut().expect("BUG: a filter of a sheet shares");
        let SheetInput::Waits(own) = shared.input else {
            continue;
        };
        // A texture of its own until another picture joins it.
        shared.input = SheetInput::Holds {
            frame,
            parts: SmallVec::new(),
        };
        let (width, height) = own.size();
        if width.max(height) <= longest {
            layout.tiles.push(InputTile {
                item,
                own,
                sheet: 0,
                at: [0; 2],
            });
        }
    }
    // The first tile of each input goes in, so each round leaves fewer.
    while !layout.tiles.is_empty() {
        lay_out(
            &mut layout.tiles,
            longest,
            &mut layout.order,
            &mut layout.sizes,
        );
        layout.packed.resize(layout.sizes.len(), None);
        for tile in layout.tiles.drain(..) {
            let packed = &mut layout.packed[tile.sheet as usize];
            if !put_beside(items, tile, packed) {
                layout.refused.push(tile);
            }
        }
        layout.sizes.clear();
        layout.packed.clear();
        std::mem::swap(&mut layout.tiles, &mut layout.refused);
    }
}

/// Has the picture of `tile` begin the input that `packed` tells of, or moves its draws there. Answers whether it
/// did: not where the segment they go to has no room for them.
fn put_beside(items: &mut [DrawItem], tile: InputTile, packed: &mut Option<PackedInput>) -> bool {
    let (before, rest) = items.split_at_mut(tile.item);
    let Some(DrawItem::Filter(op)) = rest.first_mut() else {
        panic!("BUG: a tile is of a filter");
    };
    let own = [tile.own.left as i64, tile.own.top as i64];
    let (width, height) = tile.own.size();
    let end = (tile.at[0] + width, tile.at[1] + height);
    let Some(packed) = packed else {
        *packed = Some(PackedInput {
            item: tile.item,
            content: (op.shown_as).expect("BUG: a segment shows a filter of a sheet"),
            own: tile.own,
            first: [0, 1].map(|axis: usize| own[axis] - i64::from(tile.at[axis])),
            size: end,
            is_shared: false,
            is_full: false,
        });
        return true;
    };
    if packed.is_full {
        return false;
    }
    let DrawItem::Filter(holder) = &mut before[packed.item] else {
        panic!("BUG: an input is of a filter");
    };
    let moved = [0, 1].map(|axis: usize| packed.first[axis] + i64::from(tile.at[axis]) - own[axis]);
    // What a picture draws past the pixels it reads would show in the tile beside it.
    op.input.cut_to(tile.own, PixelBox::EVERYWHERE);
    if !packed.is_shared {
        holder.input.cut_to(packed.own, PixelBox::EVERYWHERE);
    }
    if !holder.input.append_moved(&op.input, PixelShift::by(moved)) {
        packed.is_full = true;
        return false;
    }
    packed.is_shared = true;
    packed.size = (packed.size.0.max(end.0), packed.size.1.max(end.1));
    let shared = op.shared.as_mut().expect("BUG: a filter of a sheet shares");
    shared.input = SheetInput::Of {
        holder: packed.content,
        moved,
    };
    let held = holder.shared.as_mut();
    held.expect("BUG: a filter of a sheet shares").input = SheetInput::Holds {
        frame: FilterFrame {
            origin: AttachmentOrigin {
                x: packed.first[0],
                y: packed.first[1],
            },
            dim: packed.size,
        },
        parts: SmallVec::new(),
    };
    true
}

/// A picture of an input.
#[derive(Clone, Copy, Debug)]
pub(crate) struct InputPart {
    /// The pixels its filter reads. What it draws past them is seen by none.
    own: PixelBox,
    /// Those and all it draws on.
    ink: PixelBox,
}

impl InputPart {
    /// Whether one of the two draws on a pixel the other reads.
    fn is_drawn_on_by(self, other: Self) -> bool {
        self.own.meets(other.ink) || self.ink.meets(other.own)
    }
}

impl FilterFrame {
    /// The frame over both.
    fn around(self, other: Self) -> Self {
        let end = |start: i64, length: u32| start + i64::from(length);
        let span = |one: (i64, u32), two: (i64, u32)| {
            let start = one.0.min(two.0);
            let length = end(one.0, one.1).max(end(two.0, two.1)) - start;
            (start, u32::try_from(length).unwrap_or(u32::MAX))
        };
        let (left, width) = span((self.origin.x, self.dim.0), (other.origin.x, other.dim.0));
        let (top, height) = span((self.origin.y, self.dim.1), (other.origin.y, other.dim.1));
        Self {
            origin: AttachmentOrigin { x: left, y: top },
            dim: (width, height),
        }
    }
}

/// Where one pass of a filter writes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PassPlace {
    extent: (u32, u32),
    /// Its texture, counted from the first of its pass.
    pub(crate) sheet: u32,
    /// Its first texel there.
    pub(crate) at: [u32; 2],
}

impl PassPlace {
    pub(crate) fn new(extent: (u32, u32)) -> Self {
        Self {
            extent,
            sheet: 0,
            at: [0; 2],
        }
    }
}

impl Tile for PassPlace {
    fn extent(&self) -> (u32, u32) {
        self.extent
    }

    fn put(&mut self, sheet: u32, at: [u32; 2]) {
        (self.sheet, self.at) = (sheet, at);
    }
}

/// The passes of a chain that may share them, step by step.
#[derive(Clone, Debug)]
pub(crate) struct StepPlans(SmallVec<[StepPlan; 1]>);

impl StepPlans {
    /// Those of `chain` over `steps`, in textures of at most `limit` texels a side. `None` for a chain whose
    /// passes are drawn by themselves: one with no step, one with a fragment program, and two whose map reads
    /// past its tile. One that moves what an earlier step made has another tile there. One before a blur that
    /// tiles what it is given carries the edge of the layer on, which the end of a texture of its own does.
    pub(crate) fn of(chain: &[ImageFilterPass], steps: &[ChainStep], limit: u32) -> Option<Self> {
        let (first, rest) = chain.split_first()?;
        let carries_an_edge_on =
            first.moves_its_input() && rest.iter().any(ImageFilterPass::tiles_its_input);
        if carries_an_edge_on || rest.iter().any(ImageFilterPass::moves_its_input) {
            return None;
        }
        let plans = (chain.iter().zip(steps)).map(|(pass, step)| StepPlan::of(pass, step, limit));
        plans.collect::<Option<_>>().map(Self)
    }

    /// The place of each pass before it is laid out.
    pub(crate) fn places(&self) -> SmallVec<[PassPlace; MAX_PASSES]> {
        (self.0.iter())
            .flat_map(StepPlan::sizes)
            .map(PassPlace::new)
            .collect()
    }

    /// What the last pass leaves in its tile.
    pub(crate) fn makes(&self) -> Texels {
        self.0.last().expect("BUG: a chain has a step").makes
    }

    /// How many texels past the frame its first step reads the reads reach.
    fn guard(&self) -> f64 {
        self.0.first().map_or(0.0, StepPlan::guard)
    }
}

/// One filter of a sheet.
#[derive(Clone, Debug)]
pub(crate) struct FilterTile {
    pub(crate) plans: StepPlans,
    /// Its input, counted from the first of the sheet's.
    pub(crate) input: u32,
    /// Where its frame begins there.
    pub(crate) input_at: [u32; 2],
    /// Where each of its passes writes.
    pub(crate) places: SmallVec<[PassPlace; MAX_PASSES]>,
}

impl FilterTile {
    /// Its pass `index`: the step it is of, and its number there.
    pub(crate) fn pass(&self, mut index: usize) -> (&StepPlan, usize) {
        for plan in &self.plans.0 {
            if index < plan.len() {
                return (plan, index);
            }
            index -= plan.len();
        }
        panic!("BUG: a filter has as many places as passes");
    }
}

/// Whether the passes of a filter are drawn with others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SharesPasses {
    /// It draws its own.
    No,
    /// It draws those of all.
    First,
    /// An earlier filter draws them.
    DrawnBefore,
}

impl FilterOp {
    /// Whether an earlier filter draws what it reads, into its own input.
    pub(crate) fn is_held_by_another(&self) -> bool {
        (self.shared.as_ref()).is_some_and(|shared| matches!(shared.input, SheetInput::Of { .. }))
    }

    pub(crate) fn shares_passes(&self) -> SharesPasses {
        match &self.shared {
            None | Some(SharedPasses { members: 1, .. }) => SharesPasses::No,
            Some(shared) if Some(shared.sheet) == self.shown_as => SharesPasses::First,
            Some(_) => SharesPasses::DrawnBefore,
        }
    }
}

/// The filters of the sheet that begins at the first of `items`, `members` of them, in their order.
pub(crate) fn filters_of(
    items: &mut [DrawItem],
    sheet: ShownContent,
    members: u32,
) -> impl Iterator<Item = &mut FilterOp> {
    items
        .iter_mut()
        .filter_map(move |item| match item {
            DrawItem::Filter(op) if op.shared.as_ref()?.sheet == sheet => Some(&mut **op),
            _ => None,
        })
        .take(members as usize)
}

#[cfg(test)]
mod tests {
    use super::longest_beside;

    /// Past what every device holds, a shared input is as long as its attachment at the most: one
    /// longer than the device's limit drops all the filters that read it.
    #[test]
    fn a_shared_input_is_longer_than_its_attachment_within_what_every_device_holds() {
        let sides = [640, 1920, 2048, 2560];
        assert_eq!(sides.map(longest_beside), [800, 2048, 2048, 2560]);
    }
}
