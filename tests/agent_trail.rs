//! What an agent is told of the application's own code by the answer of an act (ADR-0496), for an
//! application written against the facade: `flui::mark!`, a Material button, and the log's layer
//! that keeps marks.

use flui::prelude::*;
use flui::testing::Role;
use flui::testing::scenario::{Connection, Tester};
use flui_protocol::input::TapParams;
use flui_protocol::locator::Locator;
use flui_protocol::method::ElementTap;
use flui_protocol::trail::{MarksUnseen, Trail, TrailKind};
use tracing_subscriber::layer::SubscriberExt as _;

#[derive(Clone, StatefulView)]
struct Shelf;

struct ShelfState {
    books: Signal<u32>,
}

impl StatefulView for Shelf {
    type State = ShelfState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        ShelfState {
            books: ctx.signal(0),
        }
    }
}

impl ViewState<Shelf> for ShelfState {
    fn build(&self, _view: &Shelf, ctx: &dyn BuildContext) -> impl IntoView {
        let books = self.books;
        Center::new().child(Column::new((
            Text::new(format!("{} books", books.get(ctx))),
            ElevatedButton::new(Text::new("Add")).on_pressed(move |ctx| {
                let held = books.peek(ctx, |books| *books)?;
                flui::mark!(held);
                books.set(ctx, held + 1)
            }),
        )))
    }
}

/// The line of this file that holds `code` once.
fn line_of(code: &str) -> u32 {
    let line = include_str!("agent_trail.rs")
        .lines()
        .position(|line| line.trim_start().starts_with(code))
        .unwrap_or_else(|| panic!("a line that starts with `{code}`"));
    u32::try_from(line).expect("a short file") + 1
}

/// The trail a tap on the button answers with.
fn tapped() -> Trail {
    let mut t = Tester::mount(Theme::new(ThemeData::light(), Shelf));
    let tap = TapParams::new(Locator::role(Role::Button));
    let outcome = t
        .connection_mut()
        .call::<ElementTap>(tap)
        .expect("the button is tapped");
    t.finish();
    outcome.trail.expect("an act answers its trail")
}

/// A tap on a catalog's button names the application's lines, in the order they ran, with a mark
/// between the handler and the write; what the button did for itself is counted, not listed.
#[test]
fn a_tap_on_a_material_button_names_the_applications_lines() {
    flui_testing::log_capture::disarm_interest_cache();
    let subscriber = tracing_subscriber::registry().with(flui_log::marks::layer());
    let trail = tracing::subscriber::with_default(subscriber, tapped);

    let ran: Vec<_> = trail
        .entries
        .iter()
        .map(|entry| {
            // A view made by a struct literal keeps no line of its own.
            let line = entry.at.as_ref().map_or(0, |at| {
                assert!(at.file.ends_with("tests/agent_trail.rs"), "{at:?}");
                at.line
            });
            (entry.kind, line)
        })
        .collect();
    assert_eq!(
        ran[..3],
        [
            (TrailKind::Handler, line_of("ElevatedButton::new")),
            (TrailKind::Mark, line_of("flui::mark!(held)")),
            (TrailKind::Write, line_of("books.set(ctx, held + 1)")),
        ],
        "{trail:?}"
    );
    assert_eq!(trail.entries[1].text.as_deref(), Some("held = 0"));
    assert!(
        trail.entries[3..]
            .iter()
            .all(|entry| entry.kind == TrailKind::Build),
        "{trail:?}"
    );
    assert!(trail.framework > 0, "the button's own ink: {trail:?}");
    assert_eq!(trail.marks_unseen, None);
}

/// An application whose log lacks the layer is told apart from code that did not get to a mark.
#[test]
fn an_application_without_the_layer_says_that_marks_are_not_kept() {
    let trail = tapped();
    assert!(
        trail
            .entries
            .iter()
            .all(|entry| entry.kind != TrailKind::Mark)
    );
    assert_eq!(trail.marks_unseen, Some(MarksUnseen::NoLayer));
}
