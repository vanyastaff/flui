//! `SliverVisibility`: what a hidden sliver keeps of its extent, its hits, its
//! semantics and its animations, in each of its modes.

use std::cell::Cell;
use std::rc::Rc;

use flui_testing::scenario::{TestError, Tester, find, matcher};
use flui_testing::widgets::SharedSignal;
use flui_view::BoxedView;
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
        if interactive {
            t.expect_finding(
                flui_protocol::audit::AuditRule::NoKeyboard,
                "its detector stands alone, with no focus of its own",
            );
        }
        t.finish();
    }
}

/// Records whether the ticker modes above it let animations run, each time
/// they change, around a [`Counter`].
#[derive(Clone, StatelessView)]
struct TickerProbe(Rc<Cell<Option<bool>>>);

impl StatelessView for TickerProbe {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.0.set(Some(TickerMode::is_enabled(ctx)));
        Counter
    }
}

/// A 100-pixel button named `Count n`, `n` its presses, held in its state.
#[derive(Clone, StatefulView)]
struct Counter;

struct CounterState {
    count: Signal<u32>,
}

impl StatefulView for Counter {
    type State = CounterState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        CounterState {
            count: ctx.signal(0),
        }
    }
}

impl ViewState<Counter> for CounterState {
    fn build(&self, _view: &Counter, ctx: &dyn BuildContext) -> impl IntoView {
        let count = self.count;
        SizedBox::new(800.0, HIDDEN_EXTENT).child(
            RawButton::new(Text::new(format!("Count {}", count.get(ctx))))
                .on_pressed(move |ctx| count.update(ctx, |n| *n += 1)),
        )
    }
}

/// A root that builds `content` from `visible`, which the test sets between
/// frames.
#[derive(Clone, StatefulView)]
struct Toggle {
    visible: SharedSignal<bool>,
    content: Rc<dyn Fn(bool) -> BoxedView>,
}

struct ToggleState {
    visible: Signal<bool>,
}

impl StatefulView for Toggle {
    type State = ToggleState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        ToggleState {
            visible: self.visible.bind(ctx),
        }
    }
}

impl ViewState<Toggle> for ToggleState {
    fn build(&self, view: &Toggle, ctx: &dyn BuildContext) -> impl IntoView {
        (view.content)(self.visible.get(ctx))
    }
}

/// Mounts `content`, shown, and returns the switch that hides it.
fn mount_toggle(content: impl Fn(bool) -> BoxedView + 'static) -> (Tester, SharedSignal<bool>) {
    let visible = SharedSignal::new(true);
    let t = Tester::mount(Toggle {
        visible: visible.clone(),
        content: Rc::new(content),
    });
    (t, visible)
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

/// Hidden and shown again on a mounted tree, a retained sliver keeps its
/// state, and its ticker mode follows `visible`; a replaced sliver comes back
/// with fresh state, since the default replacement holds no child where the
/// sliver's state lived.
#[test]
fn toggling_visible_keeps_state_only_in_a_retained_sliver() {
    let rows: [(&str, Mode, bool, Option<bool>); 3] = [
        ("replaced", |s| s, false, None),
        ("offstage", |s| s.maintain_state(true), true, Some(false)),
        (
            "size kept",
            |s| {
                s.maintain_state(true)
                    .maintain_animation(true)
                    .maintain_size(true)
            },
            true,
            Some(true),
        ),
    ];
    // `runs_hidden` is what the probe reads while hidden; `None` where it is
    // unmounted and reads nothing, which the fresh count on return shows.
    for (mode, configure, kept, runs_hidden) in rows {
        let enabled = Rc::new(Cell::new(None));
        let probe = Rc::clone(&enabled);
        let (mut t, visible) = mount_toggle(move |shown| {
            let sliver = SliverToBoxAdapter::new().child(TickerProbe(Rc::clone(&probe)));
            CustomScrollView::new((configure(SliverVisibility::new(sliver)).visible(shown),))
                .boxed()
        });
        t.tap(&find::button("Count 0"));
        t.expect(&find::button("Count 1"), matcher::exists());

        visible.set(false);
        t.pump();
        t.expect(&find::button("Count 1"), matcher::gone());
        if let Some(runs_hidden) = runs_hidden {
            assert_eq!(enabled.get(), Some(runs_hidden), "{mode}: hidden");
        }

        visible.set(true);
        t.pump();
        let back = if kept { "Count 1" } else { "Count 0" };
        t.expect(&find::button(back), matcher::exists());
        assert_eq!(enabled.get(), Some(true), "{mode}: shown again");
        t.finish();
    }
}

/// Hidden in the default mode, a sliver shows its replacement, which takes
/// the extent it has.
#[test]
fn a_hidden_sliver_shows_its_replacement() {
    let presses = Rc::new(Cell::new(0));
    let mut t = Tester::mount(scroll_view(&presses, |s| {
        s.visible(false).replacement(
            SliverToBoxAdapter::new().child(SizedBox::new(800.0, 30.0).child(Text::new("Draft"))),
        )
    }));
    t.expect(&find::text("Draft"), matcher::exists());
    t.expect(&find::button("Hidden"), matcher::gone());
    assert_eq!(t.rect(&find::text("After")).y, 30.0);
    t.finish();
}

/// Hidden, a retained sliver gives up the primary focus a descendant held, so
/// a key no longer reaches it, and traversal skips it; `maintain_focusability`
/// keeps both.
#[test]
fn a_hidden_retained_sliver_gives_up_focus() {
    let rows: [(&str, Mode, bool); 4] = [
        ("offstage", |s| s.maintain_state(true), false),
        (
            "offstage, animating",
            |s| s.maintain_state(true).maintain_animation(true),
            false,
        ),
        (
            "size kept",
            |s| {
                s.maintain_state(true)
                    .maintain_animation(true)
                    .maintain_size(true)
            },
            false,
        ),
        (
            "focusable",
            |s| {
                s.maintain_state(true)
                    .maintain_animation(true)
                    .maintain_size(true)
                    .maintain_semantics(true)
                    .maintain_focusability(true)
            },
            true,
        ),
    ];
    let button = |name: &'static str, presses: Rc<Cell<u32>>| {
        SliverToBoxAdapter::new().child(SizedBox::new(800.0, 50.0).child(
            RawButton::new(Text::new(name)).on_pressed(move |_ctx| presses.set(presses.get() + 1)),
        ))
    };
    for (mode, configure, focusable) in rows {
        let presses = Rc::new(Cell::new(0));
        let hidden_presses = Rc::clone(&presses);
        let (mut t, visible) = mount_toggle(move |shown| {
            let hidden = button("Hidden", Rc::clone(&hidden_presses));
            CustomScrollView::new((
                button("Before", Rc::new(Cell::new(0))),
                configure(SliverVisibility::new(hidden)).visible(shown),
                button("After", Rc::new(Cell::new(0))),
            ))
            .boxed()
        });
        t.press_keys(&["Tab", "Tab"]);
        t.expect(&find::button("Hidden"), matcher::focused());
        t.press_keys(&["Enter"]);
        assert_eq!(
            presses.get(),
            1,
            "{mode}: premise: Enter presses the focused button"
        );

        visible.set(false);
        t.pump();
        // A key reaches the hidden button only while it holds the focus.
        t.press_keys(&["Enter"]);
        let reached = if focusable { 2 } else { 1 };
        assert_eq!(presses.get(), reached, "{mode}: a key after hiding");
        if focusable {
            t.expect(&find::button("Hidden"), matcher::focused());
            t.press_keys(&["Tab"]);
            t.expect(&find::button("After"), matcher::focused());
        } else {
            // From no focus, Tab takes the first node; from `Hidden` it
            // would take `After`.
            t.press_keys(&["Tab"]);
            t.expect(&find::button("Before"), matcher::focused());
            t.press_keys(&["Tab"]);
            t.expect(&find::button("After"), matcher::focused());
        }
        t.finish();
    }
}

/// In a debug build a switch set without the one it requires does not build:
/// the sliver's content is not published. Each row would build and publish
/// it in a mode of its own if its check were missing.
#[cfg(debug_assertions)]
#[test]
fn a_switch_without_the_one_it_requires_does_not_build_in_a_debug_build() {
    let rows: [(&str, Mode, bool); 6] = [
        (
            "every switch",
            |s| {
                s.maintain_state(true)
                    .maintain_animation(true)
                    .maintain_focusability(true)
                    .maintain_size(true)
                    .maintain_semantics(true)
                    .maintain_interactivity(true)
            },
            true,
        ),
        (
            "animation without state",
            |s| s.maintain_animation(true),
            false,
        ),
        (
            "focusability without state",
            |s| s.maintain_focusability(true),
            false,
        ),
        (
            "size without animation",
            |s| s.maintain_state(true).maintain_size(true),
            false,
        ),
        (
            "semantics without size",
            |s| s.maintain_state(true).maintain_semantics(true),
            false,
        ),
        (
            "interactivity without size",
            |s| s.maintain_state(true).maintain_interactivity(true),
            false,
        ),
    ];
    for (case, configure, builds) in rows {
        let mut t = Tester::mount(CustomScrollView::new((configure(SliverVisibility::new(
            SliverToBoxAdapter::new().child(Text::new(case)),
        )),)));
        let published = if builds {
            matcher::exists()
        } else {
            matcher::gone()
        };
        t.expect(&find::text(case), published);
        t.finish();
    }
}
