//! What the step a person is at came to, what it changed of the window, and what the chosen element
//! said about itself then.

use std::rc::Rc;

use flui::painting::typography::{TextSpan, TextStyle};
use flui::prelude::*;
use flui::view::ValueKey;
use flui::widgets::SelectionArea;
use flui_driver::protocol::tree::{ElementRef, WindowId};
use flui_driver::trace::{DifferenceLine, Sign};

use super::facts_pane::{PropertyRow, Section, Title, heading};
use crate::deck::{Deck, element_id};
use crate::facts::step::{cut, summary, times};
use crate::facts::{Facts, Property, announced};
use crate::recording::{Moment, Side};
use crate::tree::TreeKind;

/// How high a row is until it is laid out.
const ROW: f64 = 20.0;

/// How many rows are built together. A selection reaches what is built, so a step of no more than
/// these is selected and copied whole.
const TOGETHER: usize = 100;

/// The pane of a step.
#[derive(Clone, PartialEq, StatelessView)]
pub(super) struct StepPane {
    pub(super) deck: Deck,
}

impl StatelessView for StepPane {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let deck = &self.deck;
        let place = deck.place.get(ctx);
        let Some(step) = deck.steps().get(place.step) else {
            return super::Notice::new("The trace holds no step.").boxed();
        };
        let mut before = vec![Title(summary(step)).boxed()];
        if let Some(why) = &step.failure {
            before.extend(section("Failure", [Property::new("why", why.as_str())]));
        }
        before.extend(section("Time", times(step)));
        before.extend(section("Answer", step.answer.iter().cloned()));
        let mut after = Vec::new();
        // The one before it stays on the deck until this one is read. What the step changed is the
        // same on both sides of it.
        let moment = deck.moment.get(ctx);
        let moment = moment.filter(|moment| moment.place.step == place.step);
        if let Some(moment) = &moment {
            before.extend(self.of_difference(moment));
            let difference = moment.difference.as_ref();
            if difference.is_some_and(|difference| difference.elements.truncated) {
                let cut = "the window held more elements than the trace read";
                after.push(PropertyRow(Property::new("cut", cut)).boxed());
            }
        }
        if let Some(moment) = moment.as_ref().filter(|moment| moment.place == place) {
            let unread = moment.unread.iter();
            let unread = unread.map(|why| Property::new("not read", why.as_str()));
            after.extend(unread.map(|told| PropertyRow(told).boxed()));
            after.extend(self.of_element(moment, ctx));
        }
        SelectionArea::new(Rows {
            step: ValueKey::new(place.step),
            deck: deck.clone(),
            before: before.into(),
            changes: moment,
            after: after.into(),
        })
        .boxed()
    }
}

/// The rows of what is `told` under `title`; none where there is nothing to tell.
fn section(title: &str, told: impl IntoIterator<Item = Property>) -> Vec<BoxedView> {
    let mut told = told
        .into_iter()
        .map(|told| PropertyRow(told).boxed())
        .peekable();
    let title = told.peek().map(|_| Section(title.to_owned()).boxed());
    title.into_iter().chain(told).collect()
}

impl StepPane {
    /// What is said over the elements that the step changed.
    fn of_difference(&self, moment: &Moment) -> Vec<BoxedView> {
        let Some(difference) = &moment.difference else {
            return Vec::new();
        };
        let privacy = self.deck.recording.trace().header().privacy;
        let nothing = difference.without_lines(privacy);
        let nothing = nothing.map(|nothing| PropertyRow(Property::new("changed", nothing)).boxed());
        let title = Section("What it changed".to_owned()).boxed();
        [title].into_iter().chain(nothing).collect()
    }

    /// What the chosen element said about itself.
    fn of_element(&self, moment: &Moment, ctx: &dyn BuildContext) -> Vec<BoxedView> {
        let look = &self.deck.look;
        let Some((chosen, window)) = look.chosen_node(ctx).zip(moment.window) else {
            return Vec::new();
        };
        let is_seen = chosen.window() == window;
        // Whether an element is there is told by a trace that says which were.
        let nodes = match &moment.nodes {
            None if is_seen => {
                let unknown = "The trace does not hold the window's elements here".to_owned();
                return vec![Section(unknown).boxed()];
            }
            nodes => nodes.as_ref().filter(|_| is_seen),
        };
        let node = nodes.and_then(|nodes| nodes.get(&element_id(&chosen)?));
        let Some(node) = node else {
            let gone = format!("{} is not in the window here", chosen.handle());
            return vec![Section(gone).boxed()];
        };
        let facts = Facts {
            tree: TreeKind::Semantics,
            kind: node.native_role.clone(),
            properties: announced(node),
            node: chosen,
        };
        let rows = facts.properties.clone().into_iter();
        let rows = rows.filter(|property| !property.is_default);
        let elements = self.deck.elements;
        let heading = heading(&facts, ctx, move |ctx| elements.set(ctx, true));
        let rows = rows.map(|property| PropertyRow(property).boxed());
        [heading].into_iter().chain(rows).collect()
    }
}

/// The rows of the pane, built as they are scrolled to: a step may have changed thousands of
/// elements.
#[derive(Clone, StatelessView)]
struct Rows {
    /// Another step is read from its start.
    #[view(key)]
    step: ValueKey<usize>,
    deck: Deck,
    before: Rc<[BoxedView]>,
    /// The moment whose changed elements stand between the other rows.
    changes: Option<Rc<Moment>>,
    after: Rc<[BoxedView]>,
}

impl Rows {
    /// The lines of what the step changed.
    fn lines(&self) -> &[DifferenceLine] {
        let moment = self.changes.as_ref();
        let difference = moment.and_then(|moment| moment.difference.as_ref());
        difference.map_or(&[], |difference| &difference.lines)
    }

    /// The row at `at`.
    fn row(&self, at: usize) -> Option<BoxedView> {
        let Some(at) = at.checked_sub(self.before.len()) else {
            return self.before.get(at).cloned();
        };
        let lines = self.lines();
        let Some(line) = lines.get(at) else {
            return self.after.get(at - lines.len()).cloned();
        };
        let change = ChangeRow {
            deck: self.deck.clone(),
            window: self.changes.as_ref()?.window?,
            line: line.clone(),
        };
        Some(change.boxed())
    }
}

impl StatelessView for Rows {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let rows = self.clone();
        let count = self.before.len() + self.lines().len() + self.after.len();
        #[expect(clippy::cast_precision_loss, reason = "a hundred at most")]
        let height = ROW * count.clamp(1, TOGETHER) as f64;
        ListView::builder(count.div_ceil(TOGETHER), height, move |part| {
            let first = part * TOGETHER;
            let end = count.min(first + TOGETHER);
            let top = if first == 0 { 12.0 } else { 0.0 };
            let bottom = if end == count { 12.0 } else { 4.0 };
            let together: Vec<BoxedView> = (first..end).filter_map(|at| rows.row(at)).collect();
            let together = Column::new(together)
                .spacing(4.0)
                .cross_axis_alignment(CrossAxisAlignment::Stretch);
            let together = Padding::only(12.0, top, 12.0, bottom).child(together);
            Some(together.boxed())
        })
    }
}

/// An element that is otherwise, which a click chooses where it is.
#[derive(Clone, PartialEq, StatelessView)]
struct ChangeRow {
    deck: Deck,
    window: WindowId,
    line: DifferenceLine,
}

impl StatelessView for ChangeRow {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let theme = Theme::of(ctx);
        let colors = &theme.color_scheme;
        let Self { deck, window, line } = self;
        let (side, ink) = match line.sign {
            Sign::Before => (Side::Before, colors.error),
            Sign::Offers => (Side::After, colors.on_surface_variant),
            _ => (Side::After, colors.primary),
        };
        let style = |color| TextStyle::new().with_font_size(12.0).with_color(color);
        let said = TextSpan::styled(format!("{} ", line.sign), style(ink)).with_child(
            TextSpan::styled(cut(line.text.clone()), style(colors.on_surface)),
        );
        let element = ElementRef {
            window: *window,
            element: line.element,
        };
        let deck = deck.clone();
        RawButton::new(Align::new(Alignment::CENTER_LEFT).child(Text::rich(said)))
            .on_pressed(move |ctx| deck.choose(ctx, side, element))
    }
}
