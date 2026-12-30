//! The blurs that one segment shows draw their passes together (ADR-0429 §4).
//!
//! A blurred picture takes a pass for what it holds and several for its blur. The pictures a segment
//! shows go through theirs side by side: pass by pass, each has a tile of the texture that pass writes.
//! What they hold lies as it does on the screen, in one texture where the pictures lie apart. Each keeps a
//! blur, a tile mode and a clip of its own.

use smallvec::SmallVec;

use super::{
    blur_plan::{BlurPlan, MAX_PASSES},
    command_ir::{DrawItem, FilterFrame, FilterOp, ShownContent},
    ink::PixelBox,
    layer_share::{are_cheaper_together, pixels_of},
    sheet_layout::Tile,
};
use crate::pixel_space::AttachmentOrigin;

/// How many inputs a picture is held against, the latest: a page of pictures fills one at a time.
const MOST_INPUTS: usize = 4;

/// Most pictures of one input: each that comes is held against all of them.
const MOST_PARTS: usize = 256;

/// How a filter whose passes others share is drawn.
#[derive(Clone, Debug)]
pub(crate) struct SharedBlur {
    /// The filter whose turn draws all of them: the first.
    pub(crate) sheet: ShownContent,
    /// How many of the items from that one on share its passes, on the first; one while it is alone.
    pub(crate) members: u32,
    pub(crate) input: BlurInput,
}

/// The texture that holds what a filter blurs.
#[derive(Clone, Debug)]
pub(crate) enum BlurInput {
    /// One the filter draws into, over `frame`, with those that joined it.
    Holds {
        frame: FilterFrame,
        /// Those pictures, its own first; none where others may not be drawn beside it.
        parts: SmallVec<[InputPart; 1]>,
    },
    /// That of an earlier filter.
    Of(ShownContent),
}

/// The blurs whose passes the segment being placed shows. One of fewer passes than another is done in the
/// first of them.
#[derive(Clone, Debug)]
pub(crate) struct OpenBlurs {
    sheet: ShownContent,
    /// The place of the first among the items.
    first: Option<usize>,
    /// The places of the latest that hold an input.
    inputs: SmallVec<[usize; MOST_INPUTS]>,
    /// How many texels what its pictures hold takes, which is there until the first pass of all is drawn.
    texels: f64,
}

impl OpenBlurs {
    /// The first of its sheet, `op`, which is `content`.
    pub(crate) fn begin(op: &mut FilterOp, content: ShownContent) -> Self {
        op.shared = Some(SharedBlur {
            sheet: content,
            members: 1,
            input: op.own_input(),
        });
        Self {
            sheet: content,
            first: None,
            inputs: SmallVec::new(),
            texels: texels_of(op.fb_dim),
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
        let taken = self.inputs.iter().rev().find_map(|&at| {
            let DrawItem::Filter(holder) = &mut items[at] else {
                panic!("BUG: an input is of a filter");
            };
            let content = holder.shown_as?;
            Some((holder.take_input_of(op, limit, room)?, content))
        });
        let (texels, input) = if let Some((grown, holder)) = taken {
            (grown, BlurInput::Of(holder))
        } else {
            (texels_of(op.fb_dim), op.own_input())
        };
        if texels > room {
            return false;
        }
        op.shared = Some(SharedBlur {
            sheet: self.sheet,
            members: 0,
            input,
        });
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
        if !shared.is_some_and(|shared| matches!(shared.input, BlurInput::Holds { .. })) {
            return;
        }
        if self.inputs.len() == MOST_INPUTS {
            self.inputs.remove(0);
        }
        self.inputs.push(at);
    }
}

fn texels_of((width, height): (u32, u32)) -> f64 {
    f64::from(width) * f64::from(height)
}

impl FilterOp {
    /// Whether a blur is all it does.
    pub(crate) fn only_blurs(&self) -> bool {
        self.blur_plan(u32::MAX).is_some()
    }

    /// The passes of its blur, where that is all it does and its frame is one, in textures of at most
    /// `limit` texels a side.
    pub(crate) fn blur_plan(&self, limit: u32) -> Option<BlurPlan> {
        let [pass] = self.passes.as_slice() else {
            return None;
        };
        BlurPlan::of(pass, self.steps().ok()?.first()?, limit)
    }

    fn input_frame(&self) -> FilterFrame {
        FilterFrame {
            origin: self.fb_origin,
            dim: self.fb_dim,
        }
    }

    /// The input it draws into, as others may join it.
    fn own_input(&self) -> BlurInput {
        let frame = self.input_frame();
        BlurInput::Holds {
            frame,
            parts: self.part().into_iter().collect(),
        }
    }

    /// The pixels it blurs, and all that what it draws covers, where that may be drawn beside others: in one
    /// segment that no mask cuts.
    fn part(&self) -> Option<InputPart> {
        let own = pixels_of(self.input_frame().bounds());
        if !self.items.is_empty() || self.input.holds_a_mask() {
            return None;
        }
        let ink = (self.input.runs.iter())
            .map(|run| run.ink.unwrap_or_else(|| self.input.ink_of(&run.kind)))
            .fold(own, PixelBox::union);
        Some(InputPart { own, ink })
    }

    /// Draws what `other` blurs into this input too, and answers how many texels that adds to it. It does
    /// where neither draws on a pixel the other blurs, they are cheaper together, one texture no larger than
    /// `limit` or itself holds them, it adds no more than `room`, and one segment has room for both.
    fn take_input_of(&mut self, other: &Self, limit: (u32, u32), room: f64) -> Option<f64> {
        let part = other.part()?;
        let Some(SharedBlur {
            input: BlurInput::Holds { frame, parts },
            ..
        }) = &mut self.shared
        else {
            panic!("BUG: an input that others may join is held");
        };
        let both = frame.around(other.input_frame());
        let grown = texels_of(both.dim) - texels_of(frame.dim);
        if parts.is_empty()
            || parts.len() == MOST_PARTS
            || grown > room
            || !are_cheaper_together(frame.bounds(), other.input_frame().bounds())
            || both.dim.0 > limit.0.max(frame.dim.0)
            || both.dim.1 > limit.1.max(frame.dim.1)
            || parts.iter().any(|one| one.is_drawn_on_by(part))
            || !self.input.append(&other.input)
        {
            return None;
        }
        *frame = both;
        parts.push(part);
        Some(grown)
    }
}

/// A picture of an input.
#[derive(Clone, Copy, Debug)]
pub(crate) struct InputPart {
    /// The pixels its filter blurs. What it draws past them is seen by none.
    own: PixelBox,
    /// Those and all it draws on.
    ink: PixelBox,
}

impl InputPart {
    /// Whether one of the two draws on a pixel the other blurs.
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

/// Where one pass of a blur writes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BlurPlace {
    extent: (u32, u32),
    /// Its texture, counted from the first of its pass.
    pub(crate) sheet: u32,
    /// Its first texel there.
    pub(crate) at: [u32; 2],
}

impl BlurPlace {
    pub(crate) fn new(extent: (u32, u32)) -> Self {
        Self {
            extent,
            sheet: 0,
            at: [0; 2],
        }
    }
}

impl Tile for BlurPlace {
    fn extent(&self) -> (u32, u32) {
        self.extent
    }

    fn put(&mut self, sheet: u32, at: [u32; 2]) {
        (self.sheet, self.at) = (sheet, at);
    }
}

/// One blur of a sheet.
#[derive(Clone, Debug)]
pub(crate) struct BlurTile {
    pub(crate) plan: BlurPlan,
    /// Its input, counted from the first of the sheet's.
    pub(crate) input: u32,
    /// Where its frame begins there.
    pub(crate) input_at: [u32; 2],
    /// Where each of its passes writes.
    pub(crate) places: SmallVec<[BlurPlace; MAX_PASSES]>,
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
    pub(crate) fn shares_passes(&self) -> SharesPasses {
        match &self.shared {
            None | Some(SharedBlur { members: 1, .. }) => SharesPasses::No,
            Some(shared) if Some(shared.sheet) == self.shown_as => SharesPasses::First,
            Some(_) => SharesPasses::DrawnBefore,
        }
    }
}

/// The filters of the sheet that begins at the first of `items`, `members` of them, in their order.
pub(crate) fn blurs_of(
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
