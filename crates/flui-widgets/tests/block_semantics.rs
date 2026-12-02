//! `BlockSemantics`: a barrier around a dialog hides the page painted before it
//! from assistive technology, and removing it gives the page back.

use flui_semantics::LiveSetting;
use flui_testing::scenario::{Tester, find, matcher};
use flui_view::prelude::*;
use flui_widgets::{BlockSemantics, Column, RawButton, Semantics, SizedBox, Text};

/// The barrier hides the siblings painted before it, a control's node and its
/// action included, up to the nearest semantics boundary: the barrier's child,
/// the siblings after it and what lies outside the boundary stay published.
/// With `blocking(false)` it hides nothing; a default barrier blocks, with a
/// child or without one.
#[test]
fn block_semantics_hides_what_was_painted_before_it() {
    // Each text a node of its own, so a hidden one cannot hide inside a merge.
    let node = |text| Semantics::new().container(true).child(Text::new(text));
    let rows = [
        (
            "blocking",
            BlockSemantics::new()
                .blocking(true)
                .child(node("Discard draft?")),
            true,
        ),
        (
            "not blocking",
            BlockSemantics::new()
                .blocking(false)
                .child(node("Discard draft?")),
            false,
        ),
        ("default, childless", BlockSemantics::default(), true),
    ];
    for (case, barrier, blocking) in rows {
        let mut t = Tester::mount(Column::new((
            node("Mail"),
            Semantics::new().container(true).child(Column::new((
                node("Inbox"),
                RawButton::new(Text::new("Compose")).on_pressed(|_ctx| {}),
                barrier,
                node("Status bar"),
            ))),
        )));
        let behind = || {
            if blocking {
                matcher::gone()
            } else {
                matcher::exists()
            }
        };
        t.expect(&find::text("Inbox"), behind());
        t.expect(&find::button("Compose"), behind());
        let child = if case == "default, childless" {
            matcher::gone()
        } else {
            matcher::exists()
        };
        t.expect(&find::text("Discard draft?"), child);
        for kept in ["Mail", "Status bar"] {
            t.expect(&find::text(kept), matcher::exists());
        }
        t.finish();
    }
}

/// A page with a live region under a dialog that the page opens and the dialog
/// closes; the dialog is a `BlockSemantics`.
#[derive(Clone, StatefulView)]
struct Page;

struct PageState {
    open: Signal<bool>,
}

impl StatefulView for Page {
    type State = PageState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        PageState {
            open: ctx.signal(false),
        }
    }
}

impl ViewState<Page> for PageState {
    fn build(&self, _view: &Page, ctx: &dyn BuildContext) -> impl IntoView {
        let open = self.open;
        let dialog = if open.get(ctx) {
            BlockSemantics::new()
                .child(
                    RawButton::new(Text::new("Close")).on_pressed(move |ctx| open.set(ctx, false)),
                )
                .boxed()
        } else {
            SizedBox::shrink().boxed()
        };
        Column::new((
            Semantics::new()
                .container(true)
                .live_region(LiveSetting::Polite)
                .identifier("unread")
                .label("3 unread")
                .child(SizedBox::new(200.0, 20.0)),
            RawButton::new(Text::new("Open")).on_pressed(move |ctx| open.set(ctx, true)),
            dialog,
        ))
    }
}

/// Closing the dialog publishes the page again as the nodes it was: the live
/// region returns under the id it had before the dialog opened, with its text
/// unchanged, and the page's button takes taps again.
///
/// Whether a platform adapter announces the returning live region is the
/// adapter's: the node left the tree and came back, and AccessKit's Windows
/// and macOS adapters raise a live-region event for a named live node that is
/// added.
#[test]
fn removing_block_semantics_restores_earlier_siblings_with_their_ids_and_text() {
    let mut t = Tester::mount(Page);
    let live = t.read(&find::id("unread"));
    assert_eq!(live.name.as_deref(), Some("3 unread"), "premise: published");

    t.tap(&find::button("Open"));
    t.expect(&find::button("Close"), matcher::exists());
    t.expect(&find::id("unread"), matcher::gone());
    t.expect(&find::button("Open"), matcher::gone());

    t.tap(&find::button("Close"));
    t.expect(&find::button("Close"), matcher::gone());
    let restored = t.read(&find::id("unread"));
    assert_eq!(
        restored.id, live.id,
        "the live region returns as the node it was"
    );
    assert_eq!(restored.name, live.name, "with nothing new to say");
    // The page's control is back with its action.
    t.tap(&find::button("Open"));
    t.expect(&find::id("unread"), matcher::gone());
    t.finish();
}
