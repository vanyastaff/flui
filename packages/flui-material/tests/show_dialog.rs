//! `show_dialog` end-to-end coverage — a page of a real `Router`, mounted
//! under a [`Theme`] and pumped through a real [`Vsync`] clock, opens the
//! dialog through its `PageHandle`, driving the `PopupRoute` machinery
//! `show_dialog` is built on.

use crate::common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::{lay_out_animated, tight};
use flui_material::{AlertDialog, Theme, ThemeData, show_dialog};
use flui_sdk::animation::Vsync;
use flui_sdk::painting::styling::Color;
use flui_sdk::view::environment::VsyncScope;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    Center, ColoredBox, GestureDetector, PageHandle, Routable, Router, Semantics, Text,
};
use flui_testing::a11y::Role;

/// `PopupRoute`'s framework-default transition (300 ms, the default every
/// `flui-widgets` route builder picks), since `show_dialog` pushes a
/// `PopupRoute`.
const TRANSITION: Duration = Duration::from_millis(300);
/// The per-pump virtual-time step.
const FRAME: Duration = Duration::from_millis(50);
/// Enough pumps to carry `TRANSITION` past its end, with margin for this
/// file's tests to settle a *second* transition (a barrier-tap pop's reverse
/// run) within the same per-phase budget: one whole `TRANSITION / FRAME`,
/// plus one frame because the first pump after a controller starts only
/// anchors `t = 0` (a ticker's first tick delivers elapsed 0), plus one more
/// frame for the reverse transition's post-completion route removal to land.
/// Asserted below rather than merely hoped: changing either duration keeps
/// this budget correct instead of silently under-pumping.
const PUMPS: usize = (TRANSITION.as_millis() / FRAME.as_millis()) as usize + 2;

const _: () = assert!(
    (PUMPS as u128) * FRAME.as_millis() > TRANSITION.as_millis(),
    "PUMPS * FRAME must carry the transition past its end"
);

/// The home page: counts how many times its `State` was created (proving
/// whether a dialog push/pop tore it down and rebuilt it) and how many taps
/// its own content received (proving whether a barrier absorbed them).
#[derive(Clone, StatefulView)]
struct HomePage {
    created: Rc<Cell<u32>>,
    taps: Arc<AtomicUsize>,
}

struct HomePageState;

impl ViewState<HomePage> for HomePageState {
    fn build(&self, view: &HomePage, _ctx: &dyn BuildContext) -> impl IntoView {
        let taps = Arc::clone(&view.taps);
        GestureDetector::new()
            .on_tap(move |_ctx| {
                taps.fetch_add(1, Ordering::SeqCst);
            })
            .child(ColoredBox::new(Color::rgb(10, 20, 30)))
    }
}

impl StatefulView for HomePage {
    type State = HomePageState;

    /// State creation — called exactly once when the element is
    /// created, never again across rebuilds. Incrementing `created` here
    /// (rather than relying on a hypothetical rebuild hook) is what makes
    /// `created.get() == 1` after a dialog's push/dismiss round-trip prove
    /// the page's element was never torn down and recreated.
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        self.created.set(self.created.get() + 1);
        HomePageState
    }
}

/// The one screen these apps show.
#[derive(Routable, Clone, Debug, PartialEq)]
enum Screen {
    #[route("/")]
    Home,
}

/// The home page's route, as its page builder resolved it.
type PageSlot = Rc<RefCell<Option<PageHandle>>>;

fn app(vsync: &Vsync, home: impl Fn() -> BoxedView + 'static) -> (impl View, PageSlot) {
    let slot = PageSlot::default();
    let page = Rc::clone(&slot);
    let router = Router::new(Screen::Home, move |_route: &Screen, ctx| {
        *page.borrow_mut() = PageHandle::of(ctx);
        home()
    });
    (
        Theme::new(ThemeData::light(), VsyncScope::new(vsync.clone(), router)),
        slot,
    )
}

fn page(slot: &PageSlot) -> PageHandle {
    slot.borrow()
        .clone()
        .expect("the home page built on its route")
}

/// A dialog pushed with `show_dialog` covers the page with a dismissible
/// barrier: the page beneath stops receiving taps while it is up, a tap on
/// the barrier (away from the dialog itself) dismisses it, and the page's
/// own `State` survives the whole round-trip untouched — proof `PopupRoute`
/// (`maintain_state: true`, `opaque: false`) never tore the page down.
pub fn dialog_covers_the_page_and_a_barrier_tap_dismisses_it_leaving_page_state_intact() {
    let vsync = Vsync::new();
    let created = Rc::new(Cell::new(0_u32));
    let taps = Arc::new(AtomicUsize::new(0));
    let (app, slot) = app(&vsync, {
        let created = Rc::clone(&created);
        let taps = Arc::clone(&taps);
        move || {
            HomePage {
                created: Rc::clone(&created),
                taps: Arc::clone(&taps),
            }
            .into_view()
            .boxed()
        }
    });
    let mut laid = lay_out_animated(app, tight(800.0, 600.0), vsync);
    let home = page(&slot);

    // Sanity: the home page is tappable before any dialog is shown.
    laid.dispatch_pointer_down(400.0, 300.0);
    laid.dispatch_pointer_up(400.0, 300.0);
    assert_eq!(
        taps.load(Ordering::SeqCst),
        1,
        "home page must be tappable before a dialog"
    );
    assert_eq!(
        created.get(),
        1,
        "home page's State must have been created exactly once so far"
    );

    let _result = show_dialog::<(), _, _>(&home, |_ctx| {
        // A title that forms its own semantics node still names the dialog.
        AlertDialog::new().title(
            Semantics::new()
                .container(true)
                .child(Text::new("Discard changes?")),
        )
    })
    .expect("the home page is on its navigator");
    for _ in 0..PUMPS {
        laid.pump_for(FRAME);
    }
    assert!(!home.is_current(), "the dialog route is now on the stack");

    let material = laid
        .try_find_by_render_type("RenderPhysicalShape")
        .expect("the pushed dialog must mount its Material surface over the page");
    assert!(
        laid.size(material).width > 0.0,
        "the dialog surface must have real geometry, not a zero-sized stub"
    );

    // The barrier absorbs the same tap the home page used to receive.
    laid.dispatch_pointer_down(400.0, 300.0);
    laid.dispatch_pointer_up(400.0, 300.0);
    for _ in 0..PUMPS {
        laid.pump_for(FRAME);
    }
    assert_eq!(
        taps.load(Ordering::SeqCst),
        1,
        "the modal barrier must absorb the pointer — the home page must not see a second tap \
         while the dialog is up"
    );
    assert!(
        !home.is_current(),
        "a tap over the dialog's own footprint must not dismiss it"
    );

    // A tap well outside the dialog's centered footprint (its content is
    // narrower than the 800px canvas, inset at least 40px from every edge)
    // hits the barrier itself and dismisses the default-dismissible dialog.
    laid.dispatch_pointer_down(5.0, 5.0);
    laid.dispatch_pointer_up(5.0, 5.0);
    for _ in 0..PUMPS {
        laid.pump_for(FRAME);
    }
    assert!(
        home.is_current(),
        "show_dialog's default barrier_dismissible(true) must let a barrier tap pop the dialog"
    );

    // The page beneath is tappable again, and its `State` was never
    // recreated across the whole push/dismiss round-trip.
    laid.dispatch_pointer_down(400.0, 300.0);
    laid.dispatch_pointer_up(400.0, 300.0);
    assert_eq!(
        taps.load(Ordering::SeqCst),
        2,
        "the home page must be tappable again once the dialog is dismissed"
    );
    assert_eq!(
        created.get(),
        1,
        "the home page's State must survive the dialog's entire push/dismiss lifecycle \
         (PopupRoute.maintainState => true keeps the page mounted throughout)"
    );
}

/// While a dialog is up, a screen reader reaches only the dialog: it is one
/// modal `AlertDialog` node, and the page beneath — still painted behind the
/// barrier — is absent from the tree. Dismissing the dialog makes the page
/// reachable again.
pub fn a_shown_dialog_hides_the_page_beneath_from_assistive_technology() {
    let vsync = Vsync::new();
    let (app, slot) = app(&vsync, || {
        Center::new()
            .child(Text::new("Page body"))
            .into_view()
            .boxed()
    });
    let mut laid = lay_out_animated(app, tight(800.0, 600.0), vsync);
    let home = page(&slot);
    laid.enable_semantics();
    laid.pump();
    let page_announced = |laid: &common::LaidOut| {
        let tree = laid.a11y_tree().expect("semantics enabled");
        !tree.find_all_by_label("Page body").is_empty()
    };
    assert!(
        page_announced(&laid),
        "the page is announced before a dialog"
    );

    let _result = show_dialog::<(), _, _>(&home, |_ctx| {
        // A title that forms its own semantics node still names the dialog.
        AlertDialog::new().title(
            Semantics::new()
                .container(true)
                .child(Text::new("Discard changes?")),
        )
    })
    .expect("the home page is on its navigator");
    for _ in 0..PUMPS {
        laid.pump_for(FRAME);
    }
    let tree = laid.a11y_tree().expect("semantics enabled");
    let dialog = tree
        .find(Role::AlertDialog)
        .unwrap_or_else(|error| panic!("{error}\n{}", tree.describe()));
    assert!(dialog.raw().is_modal(), "{}", tree.describe());
    let titles = tree.find_all_by_label("Discard changes?");
    assert_eq!(titles.len(), 1, "{}", tree.describe());
    assert_eq!(
        dialog.raw().labelled_by(),
        &[titles[0].id()],
        "the dialog is named by its title\n{}",
        tree.describe()
    );
    assert!(
        !page_announced(&laid),
        "the page beneath a dialog must not be reachable\n{}",
        tree.describe()
    );

    // A barrier tap away from the dialog's footprint dismisses it.
    laid.dispatch_pointer_down(5.0, 5.0);
    laid.dispatch_pointer_up(5.0, 5.0);
    for _ in 0..PUMPS {
        laid.pump_for(FRAME);
    }
    assert!(home.is_current(), "the dialog was dismissed");
    assert!(
        page_announced(&laid),
        "the page is reachable again once the dialog is gone"
    );
}

/// Under Android's conventions a dialog's barrier is a button named by the
/// localized "Dismiss", as Flutter 3.50.1's `DialogRoute` names it, and its
/// action closes the dialog with no value, as a tap on the barrier does.
pub fn a_dialog_barrier_is_a_dismiss_button_that_closes_it() {
    use flui_protocol::input::{GestureOptions, InputPath, InputPolicy};
    use flui_protocol::wire::Role;
    use flui_sdk::platform::TargetPlatform;
    use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find, matcher};

    let slot = PageSlot::default();
    let page_slot = Rc::clone(&slot);
    let router = Router::new(Screen::Home, move |_route: &Screen, ctx| {
        *page_slot.borrow_mut() = PageHandle::of(ctx);
        Center::new()
            .child(Text::new("Page body"))
            .into_view()
            .boxed()
    });
    let mut t = Tester::mount_in(
        Theme::new(ThemeData::light(), router),
        TestWindow::new(WindowSpec::new(800, 600).platform(TargetPlatform::Android)),
    );
    let home = page(&slot);
    let result = show_dialog::<u32, _, _>(&home, |_ctx| {
        AlertDialog::new().title(Text::new("Discard changes?"))
    })
    .expect("the home page is on its navigator");
    t.wait_settled();
    let dialog = find::role(Role::Dialog);
    t.expect(&dialog, matcher::name("Discard changes?"));

    let barrier = find::button("Dismiss");
    t.expect(&barrier, matcher::count(1));
    let mut semantic = GestureOptions::default();
    semantic.via = Some(InputPolicy::require(InputPath::Semantic));
    // The barrier's centre is under the dialog: a screen reader's click needs
    // no hit test there, so the pointer checks are skipped.
    semantic.force = true;
    t.with(semantic).tap(&barrier);
    t.wait_settled();
    t.expect(&dialog, matcher::gone());
    assert!(home.is_current(), "the dialog was dismissed");
    assert!(
        matches!(result.try_take(), Some(Ok(None))),
        "a dismissal closes the dialog with no value"
    );
    t.finish();
}
