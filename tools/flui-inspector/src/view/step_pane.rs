//! What the step a person is at came to, what it changed of the window, and what the chosen element
//! said about itself then.

use flui::painting::typography::{TextSpan, TextStyle};
use flui::prelude::*;
use flui::widgets::SelectionArea;
use flui_driver::protocol::tree::{ElementRef, WindowId};
use flui_driver::trace::{DifferenceLine, Sign};

use super::facts_pane::{PropertyRow, Section, Title, heading};
use crate::deck::{Deck, element_id};
use crate::facts::step::{answer, summary, times};
use crate::facts::{Facts, Property, announced};
use crate::recording::{Moment, Side};
use crate::tree::TreeKind;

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
        let mut parts = vec![Title(summary(step)).boxed()];
        let mut section = |title: &str, told: Vec<Property>| {
            if !told.is_empty() {
                parts.push(Section(title.to_owned()).boxed());
                parts.extend(told.into_iter().map(|told| PropertyRow(told).boxed()));
            }
        };
        if let Some(why) = &step.failure {
            section("Failure", vec![Property::new("why", why.as_str())]);
        }
        section("Time", times(step));
        section("Answer", answer(step));
        // The one before it stays on the desk until this one is read.
        let moment = deck.moment.get(ctx);
        if let Some(moment) = moment.filter(|moment| moment.place == place) {
            parts.extend(self.changes(&moment));
            parts.extend(
                moment
                    .unread
                    .iter()
                    .map(|why| PropertyRow(Property::new("not read", why.as_str())).boxed()),
            );
            parts.extend(self.of_element(&moment, ctx));
        }
        SelectionArea::new(
            SingleChildScrollView::new().child(
                Padding::all(12.0).child(
                    Column::new(parts)
                        .spacing(4.0)
                        .cross_axis_alignment(CrossAxisAlignment::Stretch),
                ),
            ),
        )
        .boxed()
    }
}

impl StepPane {
    /// What the step changed of the window.
    fn changes(&self, moment: &Moment) -> Vec<BoxedView> {
        let Some((difference, window)) = moment.difference.as_ref().zip(moment.window) else {
            return Vec::new();
        };
        let mut parts = vec![Section("What it changed".to_owned()).boxed()];
        let privacy = self.deck.recording.trace().header().privacy;
        if let Some(nothing) = difference.without_lines(privacy) {
            parts.push(PropertyRow(Property::new("changed", nothing)).boxed());
        }
        let lines = difference.lines.iter().map(|line| {
            ChangeRow {
                deck: self.deck.clone(),
                window,
                line: line.clone(),
            }
            .boxed()
        });
        parts.extend(lines);
        if difference.elements.truncated {
            let cut = "the window held more elements than the trace read";
            parts.push(PropertyRow(Property::new("cut", cut)).boxed());
        }
        parts
    }

    /// What the chosen element said about itself.
    fn of_element(&self, moment: &Moment, ctx: &dyn BuildContext) -> Vec<BoxedView> {
        let look = &self.deck.look;
        let Some(chosen) = look.chosen_node(ctx) else {
            return Vec::new();
        };
        let element = element_id(&chosen).filter(|_| Some(chosen.window()) == moment.window);
        let Some(node) = element.and_then(|element| moment.node(element)) else {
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
            TextSpan::styled(line.text.as_str(), style(colors.on_surface)),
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
