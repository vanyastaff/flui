//! Evaluating a wait condition over the published tree.
//!
//! A condition names elements, frames, settledness or events. The tree part is evaluated here,
//! against the tree as it is when asked; the runtime supplies what the tree cannot
//! know ([`WaitFacts`]). Evaluation changes nothing the application sees, so the owner can run it
//! after every frame without a borrow outliving the call. A look that builds the tree emits the
//! `tracing` events of its translation (two nodes that claim the focus, the `BUG:` lines of a tree
//! that cannot be published), once for each state of the tree.

use std::fmt;

use accesskit_consumer::TreeState;
use flui_protocol::{
    events::EventName, input::InputCount, input::InputKind, locator::Locator, tree::ElementRef,
    tree::Node, wait::Condition, wait::Expectation, wait::Observation,
};

use super::outline::Outline;
use super::{NoTreeReason, Placement};
use crate::owner::SemanticsOwner;
use crate::stamped::Stamp;

/// The most matched elements one observation carries; the rest are counted.
const OBSERVED_NODES: usize = 16;

/// The kinds of event a window emitted since a wait began: one bit per [`EventName`], in the
/// order of [`EventName::ALL`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EventSet(u32);

const _: () = assert!(
    EventName::ALL.len() <= u32::BITS as usize,
    "BUG: EventSet holds one bit per event name; widen it before the vocabulary outgrows it"
);

impl EventSet {
    /// No event.
    pub const EMPTY: Self = Self(0);

    /// The bit of `kind`: its place in the vocabulary.
    fn bit(kind: EventName) -> u32 {
        let place = EventName::ALL
            .iter()
            .position(|known| *known == kind)
            .expect("BUG: every event kind is in the vocabulary");
        1 << place
    }

    /// Records that an event of `kind` was emitted.
    pub fn insert(&mut self, kind: EventName) {
        self.0 |= Self::bit(kind);
    }

    /// Whether an event of `kind` was emitted.
    #[must_use]
    pub fn contains(self, kind: EventName) -> bool {
        self.0 & Self::bit(kind) != 0
    }
}

/// What a window was delivered: how many inputs of each kind, and how much text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InputCounts {
    /// Of each kind, in the order of the vocabulary.
    kinds: [u64; InputKind::ALL.len()],
    /// UTF-16 code units.
    typed: u64,
}

impl InputCounts {
    /// No input.
    pub const NONE: Self = Self {
        kinds: [0; InputKind::ALL.len()],
        typed: 0,
    };

    /// Counts an input of `kind`.
    pub fn count(&mut self, kind: InputKind) {
        let place = InputKind::ALL
            .iter()
            .position(|known| *known == kind)
            .expect("BUG: every input kind is in the vocabulary");
        self.kinds[place] = self.kinds[place].saturating_add(1);
    }

    /// Counts a text of `units` UTF-16 code units.
    pub fn count_text(&mut self, units: u64) {
        self.typed = self.typed.saturating_add(units);
    }

    /// The kinds counted, each with its number, in the order of the vocabulary.
    pub fn iter(&self) -> impl Iterator<Item = InputCount> {
        InputKind::ALL
            .iter()
            .zip(self.kinds)
            .filter(|&(_, count)| count > 0)
            .map(|(&kind, count)| InputCount::new(kind, count))
    }

    /// How much text was typed, in UTF-16 code units.
    #[must_use]
    pub const fn typed(&self) -> u64 {
        self.typed
    }

    /// Whether at least as many inputs as `sought` names were counted.
    fn holds(&self, sought: InputCount) -> bool {
        sought.count == 0
            || self
                .iter()
                .any(|counted| counted.kind == sought.kind && counted.count >= sought.count)
    }
}

/// What a condition depends on besides the tree, measured by the runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaitFacts {
    /// Frames presented since the wait began.
    pub frames: u64,
    /// Whether the window has nothing pending that could still change it.
    pub settled: bool,
    /// The kinds of event the window emitted since the wait began.
    pub events: EventSet,
    /// The input the platform delivered to the window since an agent was first handed it.
    pub input: InputCounts,
    /// Whether a dialog of the window is open.
    pub dialog: bool,
}

/// Whether `condition` counts frames, so a wait on it must keep frames coming.
#[must_use]
pub fn counts_frames(condition: &Condition) -> bool {
    match condition {
        Condition::Frames(_) => true,
        Condition::All(all) | Condition::Any(all) => all.iter().any(counts_frames),
        _ => false,
    }
}

/// Whether `condition` waits for input, or for the answer of a dialog: another program or a person may
/// send either, so an application with nothing left to do is not one where it can no longer hold.
#[must_use]
pub fn awaits_input(condition: &Condition) -> bool {
    match condition {
        Condition::Input(_) | Condition::Typed(_) | Condition::Dialog(false) => true,
        Condition::All(all) | Condition::Any(all) => all.iter().any(awaits_input),
        _ => false,
    }
}

/// A condition held out for: whether it holds, asked again after each frame and turn.
///
/// What it reads of the tree is read once for each state the tree is in. A turn that left the tree
/// alone decides from what the last look read, so a wait parked on an idle window costs it no walk
/// of the tree; any other costs one walk of the window, over a tree every wait of the turn shares.
pub struct Watch {
    condition: Condition,
    /// What the last look read of the tree; `None` before the first tree.
    reading: Option<Reading>,
}

/// What a condition reads of one tree.
struct Reading {
    /// The state the tree was in.
    of: Stamp,
    /// Where its window was drawn.
    placement: Placement,
    /// Whether each part that names elements holds, in the order the condition writes them; empty
    /// where the tree could not be read.
    parts: Vec<bool>,
    malformed: bool,
    observation: Observation,
}

impl fmt::Debug for Watch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Watch")
            .field("condition", &self.condition)
            .finish_non_exhaustive()
    }
}

impl Watch {
    /// A watch for `condition`, which has read nothing yet.
    #[must_use]
    pub const fn new(condition: Condition) -> Self {
        Self {
            condition,
            reading: None,
        }
    }

    /// The condition.
    #[must_use]
    pub const fn condition(&self) -> &Condition {
        &self.condition
    }

    /// Whether the condition holds now, against the tree `owner` holds, or against none.
    ///
    /// Before the first assembly no element exists: `Appears`, `Gone` and `Matches` then do not
    /// hold (a window that has drawn nothing has not made anything disappear), while `Frames`,
    /// `Settled` and `Event` are decided from `facts` alone. A tree that cannot be read
    /// ([`Self::is_malformed`]) shows as little: the frame that mends it decides. `Matches` holds
    /// when the locator names at least one element and every element it names meets the
    /// expectation, and with `Count` when it names that many. An `Event` holds when `facts` says
    /// an event of its kind was emitted since the wait began, an `Input` when it says at least
    /// as many inputs of its kind were delivered, a `Typed` when it says at least as much text was
    /// typed.
    pub fn holds(
        &mut self,
        owner: Option<&SemanticsOwner>,
        facts: WaitFacts,
        placement: Placement,
    ) -> bool {
        match owner {
            Some(owner) => self.look(owner, placement),
            None => self.reading = None,
        }
        let parts = self.reading.iter().flat_map(|reading| &reading.parts);
        holds(&self.condition, &mut parts.copied(), facts, placement)
    }

    /// The revision the last look read, and the elements the condition's locators matched.
    #[must_use]
    pub fn observed(&self) -> Observation {
        self.reading
            .as_ref()
            .map_or_default(|reading| reading.observation.clone())
    }

    /// Whether the last look found a tree that breaks AccessKit's contract, so nothing the
    /// condition names could be looked for in it.
    #[must_use]
    pub fn is_malformed(&self) -> bool {
        self.reading
            .as_ref()
            .is_some_and(|reading| reading.malformed)
    }

    /// Reads what the condition names of `owner`'s tree, unless the last look read that tree.
    fn look(&mut self, owner: &SemanticsOwner, placement: Placement) {
        let of = owner.tree_stamp();
        if let Some(last) = &self.reading
            && last.of == of
            && last.placement == placement
        {
            return;
        }
        let mut named = Vec::new();
        element_parts(&self.condition, &mut named);
        let mut observation = Observation::default();
        observation.revision = owner.revision();
        let read = if named.is_empty() {
            Ok(Vec::new())
        } else {
            owner.with_published(|state, root_claims_focus| {
                let outline = Outline::new(owner, state, root_claims_focus, placement);
                let tree_reading = TreeReading {
                    owner,
                    state,
                    outline,
                    placement,
                };
                named
                    .iter()
                    .map(|part| tree_reading.meets(part, &mut observation))
                    .collect()
            })
        };
        let malformed = matches!(read, Err(NoTreeReason::Malformed));
        self.reading = Some(Reading {
            of,
            placement,
            parts: read.unwrap_or_default(),
            malformed,
            observation,
        });
    }
}

/// A part of a condition that names elements.
enum ElementPart<'c> {
    Appears(&'c Locator),
    Gone(&'c Locator),
    Matches(&'c Locator, &'c Expectation),
}

/// The parts of `condition` that name elements, in the order it writes them.
fn element_parts<'c>(condition: &'c Condition, parts: &mut Vec<ElementPart<'c>>) {
    match condition {
        Condition::Appears(locator) => parts.push(ElementPart::Appears(locator)),
        Condition::Gone(locator) => parts.push(ElementPart::Gone(locator)),
        Condition::Matches { locator, expect } => {
            parts.push(ElementPart::Matches(locator, expect));
        }
        Condition::All(all) | Condition::Any(all) => {
            for part in all {
                element_parts(part, parts);
            }
        }
        _ => {}
    }
}

/// Whether `condition` holds, given whether each of its [`element_parts`] does: none does before
/// the first tree.
fn holds(
    condition: &Condition,
    parts: &mut impl Iterator<Item = bool>,
    facts: WaitFacts,
    placement: Placement,
) -> bool {
    match condition {
        Condition::Appears(_) | Condition::Gone(_) | Condition::Matches { .. } => {
            parts.next().unwrap_or(false)
        }
        Condition::Settled => facts.settled,
        Condition::Frames(frames) => facts.frames >= u64::from(*frames),
        // Every part is asked, so each takes its own answer.
        Condition::All(all) => {
            let mut all_hold = true;
            for part in all {
                all_hold &= holds(part, parts, facts, placement);
            }
            all_hold
        }
        Condition::Any(any) => {
            let mut one_holds = false;
            for part in any {
                one_holds |= holds(part, parts, facts, placement);
            }
            one_holds
        }
        // An event of another window never reaches this one's wait.
        Condition::Event(filter) => {
            filter
                .window
                .is_none_or(|window| window == placement.window)
                && facts.events.contains(filter.event)
        }
        Condition::Input(sought) => facts.input.holds(*sought),
        Condition::Typed(sought) => facts.input.typed() >= *sought,
        Condition::Dialog(open) => facts.dialog == *open,
        // A condition added later: nothing here can see it.
        _ => false,
    }
}

/// One tree, as the parts of a condition read it.
struct TreeReading<'o, 's> {
    owner: &'o SemanticsOwner,
    state: &'s TreeState,
    outline: Outline<'s>,
    placement: Placement,
}

impl TreeReading<'_, '_> {
    /// Whether `part` holds, what its locator names recorded into `observation`.
    fn meets(&self, part: &ElementPart<'_>, observation: &mut Observation) -> bool {
        let (ElementPart::Appears(locator)
        | ElementPart::Gone(locator)
        | ElementPart::Matches(locator, _)) = part;
        let named = self.outline.named(locator);
        observation.count = observation
            .count
            .saturating_add(u32::try_from(named.len()).unwrap_or(u32::MAX));
        let room = OBSERVED_NODES.saturating_sub(observation.matched.len());
        observation.matched.extend(
            named
                .iter()
                .take(room)
                .map(|&index| self.outline.wire(index)),
        );
        match part {
            ElementPart::Appears(_) => !named.is_empty(),
            ElementPart::Gone(_) => named.is_empty(),
            ElementPart::Matches(_, Expectation::Count(count)) => {
                usize::try_from(*count).is_ok_and(|count| count == named.len())
            }
            ElementPart::Matches(_, expect) => {
                !named.is_empty()
                    && named.into_iter().all(|index| match expect {
                        Expectation::Visible => {
                            let id = self.outline.entry(index).id;
                            let element = ElementRef::new(self.placement.window, id);
                            self.owner.is_shown(self.state, element, self.placement)
                        }
                        _ => meets(
                            expect,
                            &self.outline.wire(index),
                            self.outline.entry(index).disabled,
                        ),
                    })
            }
        }
    }
}

/// Whether `expect` holds of `node`, which is `disabled` itself or through an ancestor: a node alone
/// tells only the first.
fn meets(expect: &Expectation, node: &Node, disabled: bool) -> bool {
    match expect {
        Expectation::Name(name) => node.name.as_deref().is_some_and(|text| name.matches(text)),
        Expectation::Value(value) => node
            .value
            .as_deref()
            .is_some_and(|text| value.matches(text)),
        Expectation::State(state) => {
            state
                .checked
                .is_none_or(|checked| node.checked == Some(checked))
                && state.disabled.is_none_or(|sought| sought == disabled)
                && state.focused.is_none_or(|focused| node.focused == focused)
                && state
                    .expanded
                    .is_none_or(|expanded| node.expanded == Some(expanded))
                && state
                    .selected
                    .is_none_or(|selected| node.selected == Some(selected))
        }
        Expectation::Focused => node.focused,
        Expectation::Description(description) => node
            .description
            .as_deref()
            .is_some_and(|text| description.matches(text)),
        // `Count` is decided on the whole list and `Visible` on the tree; one added later is not
        // met.
        _ => false,
    }
}
