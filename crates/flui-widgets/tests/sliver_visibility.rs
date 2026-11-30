//! `SliverVisibility`: what a hidden sliver keeps of its extent, its hits, its
//! semantics and its animations, in each of its modes.

use std::cell::Cell;
use std::rc::Rc;

use flui_testing::scenario::{TestError, Tester, find, matcher};
use flui_view::prelude::*;
use flui_widgets::{
    CustomScrollView, RawButton, SizedBox, SliverToBoxAdapter, SliverVisibility, Text, TickerMode,
};

/// The hidden sliver's height: 100 logical pixels of a button named `Hidden`.
const HIDDEN_EXTENT: f64 = 100.0;

/// A scroll view of the sliver `configure` makes from a 100-pixel button that
/// counts its presses, then a 50-pixel sliver of the text `After`.
fn scroll_view(
    presses: &Rc<Cell<u32>>,
    configure: impl FnOnce(SliverVisibility) -> SliverVisibility,
) -> CustomScrollView {
    let presses = Rc::clone(presses);
    let hidden = SliverToBoxAdapter::new().child(SizedBox::new(800.0, HIDDEN_EXTENT).child(
        RawButton::new(Text::new("Hidden")).on_pressed(move |_ctx| presses.set(presses.get() + 1)),
    ));
    CustomScrollView::new((
        configure(SliverVisibility::new(hidden)),
        SliverToBoxAdapter::new().child(SizedBox::new(800.0, 50.0).child(Text::new("After"))),
    ))
}

type Mode = fn(SliverVisibility) -> SliverVisibility;

/// The modes that do not keep the hidden sliver's size.
const COLLAPSING: [(&str, Mode); 3] = [
    ("replaced", |s| s),
    ("offstage", |s| s.maintain_state(true)),
    ("offstage, animating", |s| {
        s.maintain_state(true).maintain_animation(true)
    }),
];

/// Hidden without `maintain_size`, a sliver takes no extent, so the next
/// sliver starts where it would have; it publishes nothing; and a tap on
/// the next sliver, over where an offstage sliver is still laid out, reaches
/// the next sliver and not the hidden one. Shown, the same sliver takes its
/// extent and its taps.
#[test]
fn a_hidden_sliver_takes_no_extent_and_no_hits() {
    for (mode, configure) in COLLAPSING {
        let presses = Rc::new(Cell::new(0));
        let mut t = Tester::mount(scroll_view(&presses, |s| configure(s).visible(true)));
        assert_eq!(t.rect(&find::text("After")).y, HIDDEN_EXTENT, "{mode}");
        t.tap(&find::button("Hidden"));
        assert_eq!(
            presses.get(),
            1,
            "{mode}: premise: a shown sliver takes taps"
        );
        t.finish();

        let presses = Rc::new(Cell::new(0));
        let mut t = Tester::mount(scroll_view(&presses, |s| configure(s).visible(false)));
        assert_eq!(t.rect(&find::text("After")).y, 0.0, "{mode}: no extent");
        t.expect(&find::button("Hidden"), matcher::gone());
        // The tap checks that the hit test at its point reaches `After`.
        t.tap(&find::text("After"));
        assert_eq!(presses.get(), 0, "{mode}: no hits");
        t.finish();
    }
}

/// Hidden with `maintain_size`, a sliver keeps its extent: the next sliver
/// stays where it was. Its semantics are published only while it is shown,
/// and shown, it takes taps.
#[test]
fn a_hidden_sliver_that_maintains_size_keeps_its_extent() {
    for visible in [false, true] {
        let presses = Rc::new(Cell::new(0));
        let mut t = Tester::mount(scroll_view(&presses, |s| {
            s.visible(visible)
                .maintain_state(true)
                .maintain_animation(true)
                .maintain_size(true)
        }));
        assert_eq!(t.rect(&find::text("After")).y, HIDDEN_EXTENT);
        if visible {
            t.tap(&find::button("Hidden"));
            assert_eq!(presses.get(), 1, "a shown sliver takes taps");
        } else {
            t.expect(&find::button("Hidden"), matcher::gone());
        }
        t.finish();
    }
}

/// Hidden with `maintain_semantics`, a sliver is still published, where it is
/// laid out, while no pointer reaches it; `maintain_interactivity` lets
/// pointers reach it too.
#[test]
fn a_hidden_sliver_that_maintains_semantics_is_still_published() {
    for interactive in [false, true] {
        let presses = Rc::new(Cell::new(0));
        let mut t = Tester::mount(scroll_view(&presses, |s| {
            s.visible(false)
                .maintain_state(true)
                .maintain_animation(true)
                .maintain_size(true)
                .maintain_semantics(true)
                .maintain_interactivity(interactive)
        }));
        let hidden = t.rect(&find::button("Hidden"));
        assert_eq!((hidden.y, hidden.height), (0.0, HIDDEN_EXTENT));
        if interactive {
            t.tap(&find::button("Hidden"));
            assert_eq!(presses.get(), 1, "an interactive hidden sliver takes taps");
        } else {
            match t.try_tap(&find::button("Hidden")) {
                Err(TestError::NotActionable { check, .. }) => {
                    assert_eq!(format!("{check:?}"), "Some(Receives)");
                }
                other => panic!("a hidden sliver takes no hits: {other:?}"),
            }
            assert_eq!(presses.get(), 0, "no press reached the hidden sliver");
        }
        t.finish();
    }
}

/// Records whether the ticker modes above it let animations run.
#[derive(Clone, StatelessView)]
struct TickerProbe(Rc<Cell<Option<bool>>>);

impl StatelessView for TickerProbe {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.0.set(Some(TickerMode::is_enabled(ctx)));
        SizedBox::new(800.0, HIDDEN_EXTENT)
    }
}

/// An offstage sliver mutes the animations of the subtree it keeps while it
/// is hidden, unless `maintain_animation` keeps them running.
#[test]
fn a_hidden_offstage_sliver_mutes_its_animations_unless_it_maintains_them() {
    for (visible, maintain_animation, runs) in [
        (true, false, true),
        (false, false, false),
        (false, true, true),
    ] {
        let enabled = Rc::new(Cell::new(None));
        let t = Tester::mount(CustomScrollView::new((SliverVisibility::new(
            SliverToBoxAdapter::new().child(TickerProbe(Rc::clone(&enabled))),
        )
        .visible(visible)
        .maintain_state(true)
        .maintain_animation(maintain_animation),)));
        assert_eq!(
            enabled.get(),
            Some(runs),
            "visible {visible}, maintain_animation {maintain_animation}"
        );
        t.finish();
    }
}
