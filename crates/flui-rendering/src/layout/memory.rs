//! What a node remembers between frames, and what its layout asks for in return.
//!
//! A layout may run more than once in a frame, or be thrown away. So a body changes nothing: it
//! leaves a draft, the memory it would have next and at most one proposal, and the last draft of
//! the frame is taken over once, when the layout of the frame has ended (ADR-0521 §5, §7).

use std::any::Any;
use std::fmt;
use std::rc::Rc;

use flui_foundation::RenderId;
use flui_foundation::geometry::DevicePixelRatio;
use flui_foundation::inspect::{Fields, Inspect};

use super::box_layout::Walk;
use super::{Render, RenderConfig};
use crate::error::{RenderError, RenderResult};

/// How often in a row a node may ask for another layout of itself before it waits for one from
/// outside.
const RUNS_ASKED_IN_A_ROW: u8 = 8;

/// What a node remembers from frame to frame: a phase, the size it was at. A configuration names
/// it with `#[remembers(..)]` beside `#[derive(RenderConfig)]`, and a node begins with the default.
pub trait Memory: Default + PartialEq + Inspect + fmt::Debug + 'static {}

impl<M: Default + PartialEq + Inspect + fmt::Debug + 'static> Memory for M {}

/// The answer to a [proposal](LayoutContext::propose).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a proposal is taken or it is not (ADR-0521 §5)"
)]
pub enum Verdict {
    /// The proposal is done, and the node adopts the memory of the same run.
    Taken,
    /// Nothing was done. The node keeps its memory and is laid out again in the next frame.
    Again,
}

/// Whoever may take or refuse what a layout proposes.
///
/// It is called once a frame after its last layout, with the render tree not borrowed. What it starts
/// or moves marks nodes through their handles, and a layout marked so is for the next frame. It does
/// not edit the render tree: this frame could not paint the edit without laying it out
/// ([`RenderError::PaintBeforeLayout`]), and is tried again.
pub trait Decides<M>: 'static {
    /// Acts on `asked`, or refuses it. A panic refuses it too.
    fn decide(&self, asked: M) -> Verdict;
}

/// A record that several nodes are laid out by, such as the widest cell of a column that many tables
/// share, and that each of them adds what it measured to.
///
/// It is called inside the layout pass, so that the nodes of one frame agree in it: a node that read the
/// record before it changed is marked for layout, and laid out in the next pass. So the record only
/// grows, or the passes of a frame would not end, and gathering the same twice changes nothing.
pub trait Gathers<M>: 'static {
    /// Adds what the layout of `by` measured, and marks the other nodes where that changes their
    /// layout. A panic fails the layout of `by`.
    fn gather(&self, measured: M, by: RenderId);
}

/// What one run of a [`BoxLayout`](super::BoxLayout) sees and leaves beside its room and children.
///
/// It is the same in a layout and in a question about a size, so a body answers both alike. What a
/// question leaves is dropped.
#[derive(Debug)]
pub struct LayoutContext<'p, T: Render> {
    memory: &'p MemoryOf<T>,
    outcome: &'p mut Outcome<T>,
    walk: &'p (dyn Walk + 'p),
}

pub(super) type MemoryOf<T> = <<T as RenderConfig>::Recall as Recall>::Memory;

impl<'p, T: Render> LayoutContext<'p, T> {
    pub(super) const fn new(
        memory: &'p MemoryOf<T>,
        outcome: &'p mut Outcome<T>,
        walk: &'p (dyn Walk + 'p),
    ) -> Self {
        Self {
            memory,
            outcome,
            walk,
        }
    }

    /// The device pixels to a logical one, for a border or a stroke whose width the body resolves
    /// to whole device pixels (ADR-0425 §5). The read is recorded: a change of the ratio lays the
    /// box out again and drops the answers the read went into. A body that does not ask is laid out
    /// again for no ratio.
    #[must_use]
    pub fn device_pixel_ratio(&self) -> DevicePixelRatio {
        self.walk.device_pixel_ratio()
    }
}

/// Of a configuration with `#[remembers(M)]`.
impl<'p, T, M> LayoutContext<'p, T>
where
    T: Render + RenderConfig<Recall = Remembered<M>>,
    M: Memory,
{
    /// The memory the node began the frame with, however often it was laid out since.
    #[must_use]
    pub const fn memory(&self) -> &'p M {
        self.memory
    }

    /// Has the node remember `next`, and laid out again in the next frame where it differs, since
    /// the body may answer otherwise from there.
    pub fn remember(&mut self, next: M) {
        self.outcome.draft.remember(self.memory, next, true);
    }

    /// Has the node remember `next`, from which the body answers the room it has as it does now: the
    /// same size, line and places. It is laid out again only where its answer to a question was
    /// used, since that may have been about another room.
    pub fn remember_settled(&mut self, next: M) {
        self.outcome.draft.remember(self.memory, next, false);
    }

    /// Asks `to` for something outside the node: to start a motion, to move a position. It is
    /// asked once, when the layout of the frame has ended, by the last run alone.
    ///
    /// # Errors
    ///
    /// [`RenderError::ContractViolation`] at a second proposal of one run.
    pub fn propose<A: 'static>(
        &mut self,
        to: &Rc<impl Decides<A> + ?Sized>,
        asked: A,
    ) -> RenderResult<()> {
        if self.outcome.draft.proposal.is_some() {
            return Err(RenderError::contract_violation(
                std::any::type_name::<T>(),
                "made a second proposal in one layout",
            ));
        }
        let to = Rc::clone(to);
        self.outcome.draft.proposal = Some(Box::new(move || to.decide(asked)));
        Ok(())
    }
}

/// Of a node in a render tree.
impl<T: Render> LayoutContext<'_, T> {
    /// Gives `measured` to a record that several nodes are laid out by, once this layout has ended and
    /// before another begins. One that fails gives nothing, and neither does a question.
    ///
    /// What the frame does once is [proposed](Self::propose) in its place: a layout that runs twice
    /// gives twice.
    ///
    /// # Errors
    ///
    /// [`RenderError::ContractViolation`] at a second one of a run.
    pub fn contribute<A: 'static>(
        &mut self,
        to: &Rc<impl Gathers<A> + ?Sized>,
        measured: A,
    ) -> RenderResult<()> {
        if self.outcome.contribution.is_some() {
            return Err(RenderError::contract_violation(
                std::any::type_name::<T>(),
                "made a second contribution in one layout",
            ));
        }
        let to = Rc::clone(to);
        self.outcome.contribution = Some(Box::new(move |by| to.gather(measured, by)));
        Ok(())
    }
}

/// Of a configuration with `#[keeps(G)]`.
impl<T, G> LayoutContext<'_, T>
where
    T: Render + RenderConfig<Left = Option<G>>,
{
    /// Leaves `left` for the hooks of the node, which read it by
    /// [`LaidOutNode::kept`](super::LaidOutNode::kept), in place of what the run left before.
    ///
    /// It is shown with the size and the places of the same layout. One that fails leaves what is
    /// shown, and what a question leaves is dropped. After a layout that leaves nothing the hooks read
    /// nothing. Its `Drop` runs inside a layout.
    pub fn keep(&mut self, left: G) {
        self.outcome.left = Some(left);
    }
}

/// What `#[keeps(..)]` gives a node room for: nothing, or an `Option` of what it names.
#[doc(hidden)]
pub trait Leaves: Default + fmt::Debug + 'static {
    type Value;

    fn value(&self) -> Option<&Self::Value>;
}

impl Leaves for () {
    type Value = ();

    fn value(&self) -> Option<&()> {
        None
    }
}

impl<G: fmt::Debug + 'static> Leaves for Option<G> {
    type Value = G;

    fn value(&self) -> Option<&G> {
        self.as_ref()
    }
}

/// What one run of a body leaves beside the size and the places.
pub(super) struct Outcome<T: Render> {
    /// For the end of the layout of the frame.
    pub(super) draft: Draft<MemoryOf<T>>,
    /// For the hooks.
    pub(super) left: T::Left,
    /// For a record it shares with other nodes, as soon as the layout has ended.
    pub(super) contribution: Option<Contribution>,
}

/// Hands to a [`Gathers`] what the layout of the node measured.
pub(super) type Contribution = Box<dyn FnOnce(RenderId)>;

impl<T: Render> fmt::Debug for Outcome<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Outcome")
            .field("draft", &self.draft)
            .field("left", &self.left)
            .field("contributes", &self.contribution.is_some())
            .finish()
    }
}

impl<T: Render> Outcome<T> {
    pub(super) fn new() -> Self {
        Self {
            draft: Draft::new(),
            left: T::Left::default(),
            contribution: None,
        }
    }
}

/// What a run leaves for the end of the layout.
pub(super) struct Draft<M> {
    next: Option<M>,
    /// Whether the body may answer otherwise from `next`.
    runs_again: bool,
    proposal: Option<Box<dyn FnOnce() -> Verdict>>,
    /// Whether the configuration it was made from has been replaced.
    is_void: bool,
}

impl<M> fmt::Debug for Draft<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Draft")
            .field("remembers", &self.next.is_some())
            .field("proposes", &self.proposal.is_some())
            .finish_non_exhaustive()
    }
}

impl<M> Draft<M> {
    pub(super) const fn new() -> Self {
        Self {
            next: None,
            runs_again: false,
            proposal: None,
            is_void: false,
        }
    }

    const fn is_empty(&self) -> bool {
        self.next.is_none() && self.proposal.is_none()
    }
}

impl<M: PartialEq> Draft<M> {
    fn remember(&mut self, now: &M, next: M, runs_again: bool) {
        self.runs_again = runs_again && *now != next;
        self.next = (*now != next).then_some(next);
    }
}

/// A draft on its way from the node to whoever decides on it, and back.
///
/// It leaves the node for the call, since that is user code and may reach the render tree.
pub struct DueDraft {
    draft: Box<dyn Any>,
    proposal: Option<Box<dyn FnOnce() -> Verdict>>,
    is_void: bool,
    /// Whether a layout above rests on what the node answered to a question.
    was_asked: bool,
    /// Whether something else asked for a layout of the same frame.
    is_frame_asked_outside: bool,
}

impl fmt::Debug for DueDraft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DueDraft").finish_non_exhaustive()
    }
}

impl DueDraft {
    pub(crate) const fn of_a_node_asked(mut self, was_asked: bool) -> Self {
        self.was_asked = was_asked;
        self
    }

    pub(crate) const fn of_a_frame_asked_outside(mut self, is_asked: bool) -> Self {
        self.is_frame_asked_outside = is_asked;
        self
    }

    /// Whether its configuration was replaced, so that nobody is to hear of it.
    pub(crate) const fn is_void(&self) -> bool {
        self.is_void
    }

    /// Asks for the proposal, if there is one.
    pub(crate) fn decide(&mut self) -> Verdict {
        self.proposal
            .take()
            .map_or(Verdict::Taken, |decide| decide())
    }
}

/// What a node did with a decided draft.
#[derive(Debug)]
pub struct Settled {
    pub(crate) rerun: Rerun,
    /// What the draft replaced, whose `Drop` is user code.
    pub(crate) retired: Box<dyn Any>,
}

/// Whether a node with a decided draft is laid out again for its own sake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rerun {
    /// It rests until something outside marks it.
    Rests,
    /// It is laid out in the next frame.
    NextFrame,
    /// It asked in [`RUNS_ASKED_IN_A_ROW`] frames running, and is not heard again until something
    /// outside marks it.
    Spent,
}

/// What a node keeps of its memory: nothing, or a [`Remembered`].
#[doc(hidden)]
pub trait Recall: Default + fmt::Debug + 'static {
    /// The memory lent to a run.
    type Memory: Default + PartialEq + fmt::Debug + 'static;

    /// Whether a run may leave a draft.
    #[doc(hidden)]
    const KEEPS_DRAFTS: bool = false;

    #[doc(hidden)]
    fn memory(&self) -> &Self::Memory;

    /// Takes the draft of a run in place of the one before. Answers whether the owner has yet to
    /// be told that one waits here.
    #[doc(hidden)]
    #[expect(
        private_interfaces,
        reason = "only the derive names an implementor, and only this crate calls it"
    )]
    fn leave(&mut self, _draft: Draft<Self::Memory>) -> bool {
        false
    }

    /// Has the draft that waits come to nothing, and answers whether there was one. It is dropped where
    /// it is replaced or handed over, since its `Drop` is user code.
    #[doc(hidden)]
    fn void_draft(&mut self) -> bool {
        false
    }

    /// The node is in a tree, whose owner knows of no draft here. Answers whether one waits.
    #[doc(hidden)]
    fn arrive(&mut self) -> bool {
        false
    }

    /// Whether the node asked for a layout it has not had yet, or has one whose draft waits.
    #[doc(hidden)]
    fn has_asked(&self) -> bool {
        false
    }

    #[doc(hidden)]
    fn take_draft(&mut self) -> Option<DueDraft> {
        None
    }

    #[doc(hidden)]
    fn settle(&mut self, _due: DueDraft, _verdict: Verdict) -> Option<Settled> {
        None
    }

    #[doc(hidden)]
    fn inspect(&self, _out: &mut Fields<'_>) {}
}

/// The recall of a configuration without `#[remembers(..)]`.
impl Recall for () {
    type Memory = ();

    fn memory(&self) -> &() {
        self
    }
}

/// The recall of a configuration with `#[remembers(M)]`.
#[derive(Debug)]
pub struct Remembered<M> {
    memory: M,
    draft: Option<Box<Draft<M>>>,
    /// Whether the owner knows that a draft may wait here.
    is_named: bool,
    /// Whether the node asked for the layout of this frame itself.
    has_asked: bool,
    /// In how many frames running it did, with nothing else asking for a layout in them.
    asked: u8,
}

impl<M: Default> Default for Remembered<M> {
    fn default() -> Self {
        Self {
            memory: M::default(),
            draft: None,
            is_named: false,
            has_asked: false,
            asked: 0,
        }
    }
}

impl<M: Memory> Recall for Remembered<M> {
    type Memory = M;

    const KEEPS_DRAFTS: bool = true;

    fn memory(&self) -> &M {
        &self.memory
    }

    #[expect(private_interfaces, reason = "as in the trait")]
    fn leave(&mut self, draft: Draft<M>) -> bool {
        let is_new = !draft.is_empty();
        // What it replaces is dropped last, with the node complete.
        let _before = std::mem::replace(&mut self.draft, is_new.then(|| Box::new(draft)));
        // The frame may lay the node out again, so whether it asked for nothing is known at its end.
        (is_new || self.has_asked) && !std::mem::replace(&mut self.is_named, true)
    }

    fn void_draft(&mut self) -> bool {
        (self.draft.as_mut()).is_some_and(|draft| !std::mem::replace(&mut draft.is_void, true))
    }

    fn arrive(&mut self) -> bool {
        self.is_named = self.draft.is_some();
        self.is_named
    }

    fn has_asked(&self) -> bool {
        self.has_asked
    }

    fn take_draft(&mut self) -> Option<DueDraft> {
        self.is_named = false;
        let Some(mut draft) = self.draft.take() else {
            self.has_asked = false;
            self.asked = 0;
            return None;
        };
        let proposal = draft.proposal.take();
        let is_void = draft.is_void;
        Some(DueDraft {
            draft,
            proposal,
            is_void,
            was_asked: false,
            is_frame_asked_outside: false,
        })
    }

    fn settle(&mut self, due: DueDraft, verdict: Verdict) -> Option<Settled> {
        let mut draft = due.draft.downcast::<Draft<M>>().ok()?;
        let asks = match verdict {
            Verdict::Again => true,
            Verdict::Taken => {
                if let Some(next) = &mut draft.next {
                    std::mem::swap(&mut self.memory, next);
                }
                // From another memory it may answer another way.
                draft.runs_again || (due.was_asked && draft.next.is_some())
            }
        };
        // Asking for a frame keeps nobody awake where others ask for one too.
        if !std::mem::replace(&mut self.has_asked, false) || due.is_frame_asked_outside {
            self.asked = 0;
        }
        let rerun = if !asks {
            Rerun::Rests
        } else if self.asked == RUNS_ASKED_IN_A_ROW {
            Rerun::Spent
        } else {
            self.asked += 1;
            self.has_asked = true;
            Rerun::NextFrame
        };
        Some(Settled {
            rerun,
            retired: draft,
        })
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        self.memory.inspect(out);
    }
}
