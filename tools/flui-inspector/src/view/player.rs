//! The player's window: a bar, under it the steps of a trace or the elements of its window, the picture
//! and what the step came to, and all the steps as a strip under them.

use std::sync::Arc;

use flui::painting::typography::{FontWeight, TextOverflow, TextStyle};
use flui::prelude::*;
use flui::scheduler::TaskToken;

use super::film_pane::FilmPane;
use super::picture_pane::PicturePane;
use super::step_pane::StepPane;
use super::steps_pane::StepsPane;
use super::tree_pane::TreePane;
use super::{FACTS_WIDTH, themed};
use crate::deck::Deck;
use crate::recording::{Recording, Side};

/// The player of a trace as an application's root view: what each step of a driver session did to the
/// window, with neither the app nor the session.
#[derive(Debug, Clone, StatefulView)]
#[view(always_rebuild)]
pub struct Player {
    recording: Arc<Recording>,
}

impl Player {
    /// The player of `recording`.
    #[must_use]
    pub fn new(recording: Recording) -> Self {
        Self {
            recording: Arc::new(recording),
        }
    }
}

/// The deck of a mounted [`Player`].
#[derive(Debug)]
pub struct PlayerState {
    deck: Deck,
    /// Reads the trace for as long as the window is there.
    _reading: Option<TaskToken>,
}

impl StatefulView for Player {
    type State = PlayerState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> PlayerState {
        let (deck, reading) = Deck::open(ctx, Arc::clone(&self.recording));
        PlayerState {
            deck,
            _reading: reading,
        }
    }
}

impl ViewState<Player> for PlayerState {
    fn build(&self, _view: &Player, _ctx: &dyn BuildContext) -> impl IntoView {
        themed(Panes {
            deck: self.deck.clone(),
        })
    }
}

/// The bar over the panes, and the strip under them.
#[derive(Clone, PartialEq, StatelessView)]
struct Panes {
    deck: Deck,
}

impl StatelessView for Panes {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let deck = || self.deck.clone();
        Scaffold::new().body(
            Column::new((
                Bar { deck: deck() },
                Divider::new().height(1.0),
                Expanded::new(
                    Row::new((
                        Expanded::new(Listing { deck: deck() }).flex(2),
                        VerticalDivider::new().width(1.0),
                        Expanded::new(PicturePane {
                            look: self.deck.look.clone(),
                        })
                        .flex(3),
                        VerticalDivider::new().width(1.0),
                        SizedBox::width(FACTS_WIDTH).child(StepPane { deck: deck() }),
                    ))
                    .cross_axis_alignment(CrossAxisAlignment::Stretch),
                ),
                Divider::new().height(1.0),
                FilmPane { deck: deck() },
            ))
            .cross_axis_alignment(CrossAxisAlignment::Stretch),
        )
    }
}

/// The steps, or the elements of the window at the one a person is at.
#[derive(Clone, PartialEq, StatelessView)]
struct Listing {
    deck: Deck,
}

impl StatelessView for Listing {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let deck = self.deck.clone();
        if deck.elements.get(ctx) {
            TreePane { look: deck.look }.boxed()
        } else {
            StepsPane { deck }.boxed()
        }
    }
}

/// What the trace is of, and what of it is shown.
#[derive(Clone, PartialEq, StatelessView)]
struct Bar {
    deck: Deck,
}

impl StatelessView for Bar {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let theme = Theme::of(ctx);
        let colors = &theme.color_scheme;
        let small = |color| TextStyle::new().with_font_size(13.0).with_color(color);
        let deck = &self.deck;
        let steps = deck.steps();
        let failed = steps.iter().filter(|step| step.failure.is_some()).count();
        let (told, ink) = match (deck.recording.trace().is_complete(), failed) {
            (true, 0) => (format!("{} steps", steps.len()), colors.on_surface_variant),
            (true, _) => (
                format!("{} steps, {failed} failed", steps.len()),
                colors.error,
            ),
            (false, _) => (
                format!(
                    "{} steps, {failed} failed; the trace ends before its session did",
                    steps.len()
                ),
                colors.error,
            ),
        };
        let name = Row::new((
            Text::new(deck.recording.name())
                .max_lines(1)
                .style(small(colors.on_surface).with_font_weight(FontWeight::BOLD)),
            Flexible::new(
                Text::new(told)
                    .max_lines(1)
                    .overflow(TextOverflow::Ellipsis)
                    .style(small(ink)),
            ),
        ))
        .spacing(8.0)
        .cross_axis_alignment(CrossAxisAlignment::Center);
        let place = deck.place.get(ctx);
        let sides = [Side::Before, Side::After].map(|side| {
            let deck = deck.clone();
            FilterChip::new(Text::new(side.name()))
                .identifier(side.name().to_lowercase())
                .selected(side == place.side)
                .on_selected(move |ctx, _| deck.turn(ctx, side))
        });
        let elements = deck.elements;
        let listed = [("Steps", false), ("Elements", true)].map(|(name, lists)| {
            FilterChip::new(Text::new(name))
                .identifier(name.to_lowercase())
                .selected(lists == elements.get(ctx))
                .on_selected(move |ctx, _| elements.set(ctx, lists))
        });
        let reads = deck.reads;
        let reads = FilterChip::new(Text::new("Readings"))
            .identifier("reads")
            .selected(reads.get(ctx))
            .on_selected(move |ctx, listed| reads.set(ctx, listed));
        let group = |chips: Vec<FilterChip>| {
            Row::new(chips)
                .spacing(6.0)
                .main_axis_size(MainAxisSize::Min)
        };
        Padding::symmetric(12.0, 6.0).child(
            Row::new((
                Expanded::new(name),
                group(listed.into_iter().chain([reads]).collect()),
                group(sides.into()),
            ))
            .spacing(16.0)
            .cross_axis_alignment(CrossAxisAlignment::Center),
        )
    }
}
