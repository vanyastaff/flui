//! `show_dialog` end to end: a page of a real `Router`, mounted under a [`Theme`] in a window
//! whose frames run on its own clock, opens the dialog through its `PageHandle`, driving the
//! `PopupRoute` machinery `show_dialog` is built on.
//!
//! The page's tap target and the modal barrier publish no node of their own (`ModalRoute`
//! gives the barrier no dismiss action), so their taps are aimed at points of the window: its
//! centre, which the page fills and the dialog covers, and a corner the centred dialog leaves to
//! its barrier.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_material::{AlertDialog, Dialog, Theme, ThemeData, show_dialog};
use flui_objects::RenderPhysicalModel;
use flui_protocol::geometry::{LogicalPoint, LogicalRect};
use flui_protocol::wire::Role;
use flui_rendering::layout::Mounted;
use flui_sdk::geometry::EdgeInsets;
use flui_sdk::painting::styling::Color;
use flui_sdk::view::environment::MediaQuery;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    Center, ColoredBox, GestureDetector, PageHandle, Routable, Router, Semantics, SizedBox, Text,
};
use flui_testing::scenario::gesture::tap_at;
use flui_testing::scenario::matcher::{count, exists, gone, name};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

/// The window's centre: on the page, and under the dialog while it is up.
const CENTRE: LogicalPoint = LogicalPoint::new(400.0, 300.0);
/// A corner the dialog, inset at least 40 px from every edge, leaves to its barrier.
const CORNER: LogicalPoint = LogicalPoint::new(5.0, 5.0);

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

fn app(home: impl Fn() -> BoxedView + 'static) -> (impl View, PageSlot) {
    let slot = PageSlot::default();
    let page = Rc::clone(&slot);
    let router = Router::new(Screen::Home, move |_route: &Screen, ctx| {
        *page.borrow_mut() = PageHandle::of(ctx);
        home()
    });
    (Theme::new(ThemeData::light(), router), slot)
}

fn page(slot: &PageSlot) -> PageHandle {
    slot.borrow()
        .clone()
        .expect("the home page built on its route")
}

fn mount(app: impl View) -> Tester {
    Tester::mount_in(app, TestWindow::new(WindowSpec::new(800, 600)))
}

/// The dialog these tests show, its title forming its own semantics node.
fn discard_dialog(home: &PageHandle) {
    let _result = show_dialog::<(), _, _>(home, |_ctx| {
        // A title that forms its own semantics node still names the dialog.
        AlertDialog::new().title(
            Semantics::new()
                .container(true)
                .child(Text::new("Discard changes?")),
        )
    })
    .expect("the home page is on its navigator");
}

/// A dialog pushed with `show_dialog` covers the page with a dismissible
/// barrier: the page beneath stops receiving taps while it is up, a tap on
/// the barrier (away from the dialog itself) dismisses it, and the page's
/// own `State` survives the whole round-trip untouched — proof `PopupRoute`
/// (`maintain_state: true`, `opaque: false`) never tore the page down.
#[test]
fn dialog_covers_the_page_and_a_barrier_tap_dismisses_it_leaving_page_state_intact() {
    let created = Rc::new(Cell::new(0_u32));
    let taps = Arc::new(AtomicUsize::new(0));
    let (app, slot) = app({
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
    let mut t = mount(app);
    let home = page(&slot);

    // Sanity: the home page is tappable before any dialog is shown.
    t.perform(&tap_at(CENTRE));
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

    discard_dialog(&home);
    t.settle();
    assert!(!home.is_current(), "the dialog route is now on the stack");

    let material = t
        .frame()
        .only::<Mounted<RenderPhysicalModel>>()
        .expect("the pushed dialog must mount its Material surface over the page");
    assert!(
        material.size.is_some_and(|size| size.width > 0.0),
        "the dialog surface must have real geometry, not a zero-sized stub"
    );

    // The dialog and its barrier absorb the same tap the home page used to receive.
    t.perform(&tap_at(CENTRE));
    t.settle();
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

    // A tap well outside the dialog's centred footprint hits the barrier itself and dismisses
    // the default-dismissible dialog.
    t.perform(&tap_at(CORNER));
    t.settle();
    assert!(
        home.is_current(),
        "show_dialog's default barrier_dismissible(true) must let a barrier tap pop the dialog"
    );

    // The page beneath is tappable again, and its `State` was never
    // recreated across the whole push/dismiss round-trip.
    t.perform(&tap_at(CENTRE));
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
    t.finish();
}

/// While a dialog is up, a screen reader reaches only the dialog: it is one
/// dialog node named by its title, and the page beneath — still painted behind
/// the barrier — is absent from the tree. Dismissing the dialog makes the page
/// reachable again. The window's tree (`Node`) carries the dialog's role and
/// name but not its modal flag or the title node that labels it, so those are
/// read as their effects: the page gone, and the dialog's name.
#[test]
fn a_shown_dialog_hides_the_page_beneath_from_assistive_technology() {
    let (app, slot) = app(|| {
        Center::new()
            .child(Text::new("Page body"))
            .into_view()
            .boxed()
    });
    let mut t = mount(app);
    let home = page(&slot);
    let page_body = find::text("Page body");
    t.expect(&page_body, exists());

    discard_dialog(&home);
    t.settle();
    let dialog = find::role(Role::Dialog);
    t.expect(&dialog, name("Discard changes?"));
    t.expect(
        &find::text("Discard changes?").within(dialog).all(),
        count(1),
    );
    t.expect(&page_body, gone());

    // A barrier tap away from the dialog's footprint dismisses it.
    t.perform(&tap_at(CORNER));
    t.settle();
    assert!(home.is_current(), "the dialog was dismissed");
    t.expect(&page_body, exists());
    t.finish();
}

/// Under Android's conventions a dialog's barrier is a button named by the
/// localized "Dismiss", as Flutter 3.50.1's `DialogRoute` names it, and its
/// action closes the dialog with no value, as a tap on the barrier does.
#[test]
fn a_dialog_barrier_is_a_dismiss_button_that_closes_it() {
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
        matches!(result.try_take(), Some(None)),
        "a dismissal closes the dialog with no value"
    );
    t.finish();
}

/// A dialog opened from a subtree with a local `Theme` override inherits that
/// local `Theme` rather than falling back to the outer app `Theme`.
#[test]
fn show_dialog_inherits_local_theme_override_from_opening_page() {
    #[derive(Clone, StatelessView)]
    struct LocalThemedCapture {
        slot: PageSlot,
    }
    impl StatelessView for LocalThemedCapture {
        fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
            *self.slot.borrow_mut() = PageHandle::of(ctx);
            Text::new("Inner")
        }
    }

    let inner_slot = PageSlot::default();
    let local_theme = ThemeData::dark();
    let expected_primary = local_theme.color_scheme.primary;
    let light_primary = ThemeData::light().color_scheme.primary;
    assert_ne!(
        expected_primary, light_primary,
        "dark and light themes must differ to distinguish inherited theme"
    );

    let capture_slot = Rc::clone(&inner_slot);
    let local_for_page = local_theme;
    let router = Router::new(Screen::Home, move |_route: &Screen, _ctx| {
        Theme::new(
            local_for_page.clone(),
            LocalThemedCapture {
                slot: Rc::clone(&capture_slot),
            },
        )
        .boxed()
    });
    let mut t = mount(Theme::new(ThemeData::light(), router));
    let inner_page = page(&inner_slot);

    let seen_primary: Rc<RefCell<Option<Color>>> = Rc::default();
    let seen = Rc::clone(&seen_primary);
    let _result = show_dialog::<(), _, _>(&inner_page, move |ctx| {
        *seen.borrow_mut() = Some(Theme::of(ctx).color_scheme.primary);
        AlertDialog::new().title(Text::new("Themed dialog"))
    })
    .expect("open dialog from locally themed page");
    t.wait_settled();

    assert_eq!(
        *seen_primary.borrow(),
        Some(expected_primary),
        "dialog must inherit the local Theme override of the opening page subtree"
    );
    t.finish();
}

/// Changing the root `Theme` mounted above `Router` updates an already-open
/// dialog immediately (the navigator boundary resets `CapturedThemes` so root
/// themes are not frozen onto popups), mutating a local `Theme` override below
/// `Router` notifies `PageHandle::of` subscribers so newly opened dialogs see
/// the updated local theme, and multiple distinct `InheritedTheme` types plus
/// nested overrides preserve inner-wins ordering across popup replay.
#[test]
fn root_theme_change_reaches_open_dialog_while_local_override_updates_page_handle() {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
    struct DialogBadgeToken(u8);

    #[derive(Clone)]
    struct DialogBadgeTheme {
        token: DialogBadgeToken,
        child: flui_view::BoxedView,
    }

    flui_view::impl_inherited_view!(DialogBadgeTheme);

    impl flui_view::InheritedView for DialogBadgeTheme {
        type Data = DialogBadgeToken;

        fn data(&self) -> &Self::Data {
            &self.token
        }

        fn update_should_notify(&self, old: &Self) -> bool {
            self.token != old.token
        }

        fn child(&self) -> &flui_view::BoxedView {
            &self.child
        }
    }

    impl flui_sdk::widgets::InheritedTheme for DialogBadgeTheme {
        fn wrap(
            &self,
            _ctx: &dyn BuildContext,
            child: flui_view::BoxedView,
        ) -> flui_view::BoxedView {
            Self {
                token: self.token,
                child,
            }
            .boxed()
        }
    }

    impl DialogBadgeTheme {
        fn provide(token: DialogBadgeToken, child: impl IntoView) -> flui_view::BoxedView {
            let inner = Self {
                token,
                child: child.into_view().boxed(),
            };
            flui_sdk::widgets::InheritedThemeCapture::new::<Self, DialogBadgeToken>(
                Rc::new(token),
                |tok, _ctx, child| {
                    Self {
                        token: **tok,
                        child,
                    }
                    .boxed()
                },
                inner,
            )
            .boxed()
        }

        fn of(ctx: &dyn BuildContext) -> DialogBadgeToken {
            ctx.depend_on::<Self, _>(|t| t.token).unwrap_or_default()
        }
    }

    fn theme_with_primary(primary: Color) -> ThemeData {
        let mut td = ThemeData::light();
        td.color_scheme.primary = primary;
        td
    }

    // PartialEq so a parent rebuild skips `CapturePage` unless `PageHandle::of`
    // registered a real dependency on `CapturedThemesScope`.
    #[derive(Clone, StatelessView)]
    struct CapturePage {
        id: u8,
        slot: PageSlot,
        builds: Rc<Cell<u32>>,
    }

    impl PartialEq for CapturePage {
        fn eq(&self, other: &Self) -> bool {
            self.id == other.id
        }
    }

    impl StatelessView for CapturePage {
        fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
            self.builds.set(self.builds.get() + 1);
            *self.slot.borrow_mut() = PageHandle::of(ctx);
            Text::new("Captured")
        }
    }

    #[derive(Clone, StatefulView)]
    struct RootThemeHost {
        dark: Rc<Cell<bool>>,
        local_primary: Rc<Cell<Color>>,
        badge: Rc<Cell<u8>>,
        toggle: Rc<flui_sdk::foundation::ChangeNotifier>,
        slot: PageSlot,
        local_slot_a: PageSlot,
        local_builds_a: Rc<Cell<u32>>,
        local_slot_b: PageSlot,
    }

    struct RootThemeHostState {
        _sub: flui_sdk::foundation::Subscription,
    }

    impl StatefulView for RootThemeHost {
        type State = RootThemeHostState;
        fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
            let rebuild = ctx.rebuild_handle();
            let sub = self.toggle.listen(Rc::new(move || {
                rebuild.schedule(flui_view::RebuildReason::StateChange);
            }));
            RootThemeHostState { _sub: sub }
        }
    }

    #[derive(Clone, StatefulView)]
    struct DynamicLocalSubtree {
        local_primary: Rc<Cell<Color>>,
        badge: Rc<Cell<u8>>,
        toggle: Rc<flui_sdk::foundation::ChangeNotifier>,
        slot: PageSlot,
        builds: Rc<Cell<u32>>,
    }

    struct DynamicLocalSubtreeState {
        _sub: flui_sdk::foundation::Subscription,
    }

    impl StatefulView for DynamicLocalSubtree {
        type State = DynamicLocalSubtreeState;
        fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
            let rebuild = ctx.rebuild_handle();
            let sub = self.toggle.listen(Rc::new(move || {
                rebuild.schedule(flui_view::RebuildReason::StateChange);
            }));
            DynamicLocalSubtreeState { _sub: sub }
        }
    }

    impl ViewState<DynamicLocalSubtree> for DynamicLocalSubtreeState {
        fn build(&self, view: &DynamicLocalSubtree, _ctx: &dyn BuildContext) -> impl IntoView {
            let outer_shadowed = theme_with_primary(Color::rgb(200, 10, 10));
            let inner_active = theme_with_primary(view.local_primary.get());
            // Outer Theme (shadowed) -> DialogBadgeTheme (second distinct type) ->
            // inner Theme (must win deduplication and wrapping order).
            Theme::new(
                outer_shadowed,
                DialogBadgeTheme::provide(
                    DialogBadgeToken(view.badge.get()),
                    Theme::new(
                        inner_active,
                        CapturePage {
                            id: 1,
                            slot: Rc::clone(&view.slot),
                            builds: Rc::clone(&view.builds),
                        },
                    ),
                ),
            )
        }
    }

    impl ViewState<RootThemeHost> for RootThemeHostState {
        fn build(&self, view: &RootThemeHost, _ctx: &dyn BuildContext) -> impl IntoView {
            let theme = if view.dark.get() {
                ThemeData::dark()
            } else {
                ThemeData::light()
            };
            let slot = Rc::clone(&view.slot);
            let a = Rc::clone(&view.local_slot_a);
            let builds_a = Rc::clone(&view.local_builds_a);
            let b = Rc::clone(&view.local_slot_b);
            let lp = Rc::clone(&view.local_primary);
            let badge = Rc::clone(&view.badge);
            let toggle = Rc::clone(&view.toggle);
            let router = Router::new(Screen::Home, move |_route: &Screen, ctx| {
                *slot.borrow_mut() = PageHandle::of(ctx);
                flui_sdk::widgets::Column::new((
                    DynamicLocalSubtree {
                        local_primary: Rc::clone(&lp),
                        badge: Rc::clone(&badge),
                        toggle: Rc::clone(&toggle),
                        slot: Rc::clone(&a),
                        builds: Rc::clone(&builds_a),
                    },
                    Theme::new(
                        ThemeData::dark(),
                        CapturePage {
                            id: 2,
                            slot: Rc::clone(&b),
                            builds: Rc::new(Cell::new(0)),
                        },
                    ),
                ))
                .boxed()
            });
            Theme::new(theme, router)
        }
    }

    let seed_teal = Color::rgb(0, 150, 136);
    let seed_amber = Color::rgb(255, 160, 0);
    let dark = Rc::new(Cell::new(false));
    let local_primary = Rc::new(Cell::new(seed_teal));
    let badge = Rc::new(Cell::new(7));
    let toggle = Rc::new(flui_sdk::foundation::ChangeNotifier::new());
    let slot = PageSlot::default();
    let local_slot_a = PageSlot::default();
    let local_builds_a = Rc::new(Cell::new(0));
    let local_slot_b = PageSlot::default();

    let mut t = mount(RootThemeHost {
        dark: Rc::clone(&dark),
        local_primary: Rc::clone(&local_primary),
        badge: Rc::clone(&badge),
        toggle: Rc::clone(&toggle),
        slot: Rc::clone(&slot),
        local_slot_a: Rc::clone(&local_slot_a),
        local_builds_a: Rc::clone(&local_builds_a),
        local_slot_b: Rc::clone(&local_slot_b),
    });
    let home = page(&slot);
    let handle_a_before = page(&local_slot_a);
    let handle_b = page(&local_slot_b);
    assert_ne!(
        handle_a_before, handle_b,
        "PageHandle equality must account for captured local Theme overrides"
    );
    assert_eq!(local_builds_a.get(), 1);

    // Mutate only the local override inside the Router page (root `dark` stays false):
    // memoized `CapturePage` must rebuild through its `PageHandle::of` dependency on
    // `CapturedThemesScope` and capture the updated inner `Theme` + `DialogBadgeTheme`.
    local_primary.set(seed_amber);
    badge.set(19);
    toggle.notify_listeners();
    t.wait_settled();
    let handle_a_after = page(&local_slot_a);
    assert!(
        local_builds_a.get() >= 2,
        "PageHandle::of must subscribe to CapturedThemesScope so local theme edits rebuild memoized readers"
    );
    assert_ne!(
        handle_a_before, handle_a_after,
        "mutating local overrides must update the captured PageHandle"
    );

    let seen_local: Rc<RefCell<Option<(Color, DialogBadgeToken)>>> = Rc::default();
    let sl = Rc::clone(&seen_local);
    let dialog_handle_slot: Rc<RefCell<Option<PageHandle>>> = Rc::default();
    let dhs = Rc::clone(&dialog_handle_slot);
    let (local_dialog, _) = handle_a_after
        .push_popup_with_handle(flui_sdk::widgets::PopupRoute::<()>::new(
            move |ctx, _, _| {
                *dhs.borrow_mut() = PageHandle::of(ctx);
                *sl.borrow_mut() = Some((
                    Theme::of(ctx).color_scheme.primary,
                    DialogBadgeTheme::of(ctx),
                ));
                AlertDialog::new()
                    .title(Text::new("Local override dialog"))
                    .boxed()
            },
        ))
        .expect("open local dialog");
    t.wait_settled();
    assert_eq!(
        *seen_local.borrow(),
        Some((seed_amber, DialogBadgeToken(19))),
        "popup must see the inner mutated Theme (overriding outer red Theme) and the second distinct InheritedTheme"
    );

    // Open a second-level popup from inside the first popup's `PageHandle`: captured
    // local themes must re-install `InheritedThemeCapture` and reach nested popups too!
    let first_popup_handle = dialog_handle_slot
        .borrow()
        .clone()
        .expect("first popup PageHandle");
    let seen_nested: Rc<RefCell<Option<(Color, DialogBadgeToken)>>> = Rc::default();
    let sn = Rc::clone(&seen_nested);
    let (nested_dialog, _) = first_popup_handle
        .push_popup_with_handle(flui_sdk::widgets::PopupRoute::<()>::new(
            move |ctx, _, _| {
                *sn.borrow_mut() = Some((
                    Theme::of(ctx).color_scheme.primary,
                    DialogBadgeTheme::of(ctx),
                ));
                AlertDialog::new()
                    .title(Text::new("Nested local override dialog"))
                    .boxed()
            },
        ))
        .expect("open nested local dialog");
    t.wait_settled();
    assert_eq!(
        *seen_nested.borrow(),
        Some((seed_amber, DialogBadgeToken(19))),
        "second-level Material popup must also inherit the captured local Theme and DialogBadgeTheme"
    );
    nested_dialog.dismiss().expect("dismiss nested dialog");
    local_dialog.dismiss().expect("dismiss local dialog");
    t.wait_settled();

    let seen_primary: Rc<RefCell<Option<Color>>> = Rc::default();
    let seen = Rc::clone(&seen_primary);
    let _result = show_dialog::<(), _, _>(&home, move |ctx| {
        *seen.borrow_mut() = Some(Theme::of(ctx).color_scheme.primary);
        AlertDialog::new().title(Text::new("Live theme dialog"))
    })
    .expect("open dialog");
    t.wait_settled();
    assert_eq!(
        *seen_primary.borrow(),
        Some(ThemeData::light().color_scheme.primary)
    );

    // Switch the root Theme above Router from light to dark while the dialog stays open.
    dark.set(true);
    toggle.notify_listeners();
    t.wait_settled();
    assert_eq!(
        *seen_primary.borrow(),
        Some(ThemeData::dark().color_scheme.primary),
        "already-open dialog must receive live root Theme changes without being shadowed"
    );
    t.finish();
}

/// A shown dialog keeps clear of the window's safe area, one with no inset of its own included,
/// while its barrier covers the whole window.
///
/// Red-check: put on the page without a `SafeArea`, the dialog reaches under the status bar.
/// ```diff
/// src/dialog.rs
/// -            SafeArea::new(SafeDialog {
/// +            flui_sdk::widgets::Center::new().child(SafeDialog {
/// ```
#[test]
fn a_shown_dialog_keeps_clear_of_the_safe_area() {
    let (app, slot) = app(|| Text::new("Page body").boxed());
    let safe_area = EdgeInsets::new(50.0, 0.0, 30.0, 0.0);
    let mut t = Tester::mount_in(
        app,
        TestWindow::new(WindowSpec::new(400, 800).safe_area(safe_area)),
    );
    let home = page(&slot);
    let seen: Rc<Cell<Option<EdgeInsets>>> = Rc::default();
    let reader = Rc::clone(&seen);
    let _result = show_dialog::<(), _, _>(&home, move |ctx| {
        reader.set(MediaQuery::padding_of(ctx));
        Dialog::new()
            .inset_padding(EdgeInsets::ZERO)
            .child(SizedBox::new(400.0, 800.0).child(Text::new("A tall dialog")))
    })
    .expect("the home page is on its navigator");
    t.settle();
    assert_eq!(
        t.rect(&find::role(Role::Dialog)),
        LogicalRect::new(0.0, 50.0, 400.0, 720.0)
    );
    assert_eq!(
        seen.get(),
        Some(EdgeInsets::ZERO),
        "the builder reads what the dialog has left to keep clear of"
    );
    // The barrier is under the status bar too.
    t.perform(&tap_at(LogicalPoint::new(200.0, 20.0)));
    t.settle();
    assert!(home.is_current(), "a tap on the barrier closes the dialog");
    t.finish();
}
