//! The tabbed root layout and its selection controller.
//!
//! Implementation notes: each tab's subtree is nested as
//! `HeroMode(enabled: active, child: Offstage(offstage: !active,
//! child: TickerMode(enabled: active, child: ExcludeFocus(excluding: !active,
//! child: …))))`. A tab that had the focus as it was left takes it back.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_sdk::foundation::{
    BuildPhase, ChangeNotifier, CreationSite, Listenable, MutatedDuringBuild,
};
use flui_sdk::geometry::EdgeInsets;
use flui_sdk::painting::styling::BoxDecoration;
use flui_sdk::rendering::objects::StackFit;
use flui_sdk::view::BoxedView;
use flui_sdk::view::environment::MediaQuery;
use flui_sdk::view::prelude::*;
use flui_sdk::view::{AnimatedView, impl_animated_view};
use flui_sdk::widgets::__private::slot_focus::{SlotFocus, SlotFocusHost, SlotsShown};
use flui_sdk::widgets::{
    DecoratedBox, ExcludeFocus, HeroMode, Offstage, Padding, Positioned, PreferredSizeView,
    SizedBox, Stack, TickerMode,
};

use crate::CupertinoColor;
use crate::CupertinoTabBar;
use crate::CupertinoTheme;
use crate::ObstructingPreferredSizeView;

/// Coordinates tab selection between a [`CupertinoTabBar`] and a
/// [`CupertinoTabScaffold`]. A `ChangeNotifier` wrapping
/// an index, as a shared owner-local handle (every
/// `.clone()` observes and mutates the *same* index — unlike
/// `flui_sdk::foundation::ValueNotifier<T>`, whose `Clone` deep-copies the
/// value; this controller is handed to both the scaffold and the tab bar's
/// `on_tap` closure and both must see one shared index).
///
/// ```
/// use flui_cupertino::CupertinoTabController;
///
/// let controller = CupertinoTabController::new(0);
/// assert_eq!(controller.index(), 0);
/// controller.set_index(1).expect("no build is running");
/// assert_eq!(controller.index(), 1);
/// ```
#[derive(Clone)]
pub struct CupertinoTabController {
    index: Rc<Cell<usize>>,
    notifier: Rc<ChangeNotifier>,
    /// Active scaffold build-phase bindings held as unique `Rc<BuildPhase>`
    /// handles so same-frame handoffs, shared controllers, and swaps only
    /// unbind their own scaffold's binding (ADR-0074 §5.2).
    build_phases: Rc<RefCell<Vec<Rc<BuildPhase>>>>,
}

impl CupertinoTabController {
    /// A controller starting at `initial_index`.
    #[must_use]
    pub fn new(initial_index: usize) -> Self {
        Self {
            index: Rc::new(Cell::new(initial_index)),
            notifier: Rc::new(ChangeNotifier::new()),
            build_phases: Rc::new(RefCell::new(Vec::new())),
        }
    }

    /// The index of the currently selected tab.
    #[must_use]
    pub fn index(&self) -> usize {
        self.index.get()
    }

    /// Selects `index`, notifying listeners if it actually changed.
    ///
    /// # Errors
    ///
    /// [`MutatedDuringBuild`] while the scaffold using this controller is
    /// building: the index is unchanged and no listener is notified.
    pub fn set_index(&self, index: usize) -> Result<(), MutatedDuringBuild> {
        let building = self
            .build_phases
            .borrow()
            .iter()
            .any(|phase| phase.is_building());
        MutatedDuringBuild::check(building, "CupertinoTabController")?;
        let previous = self.index.replace(index);
        if previous != index {
            self.notifier.notify_listeners();
        }
        Ok(())
    }

    fn bind_build_phase(&self, phase: BuildPhase) -> Rc<BuildPhase> {
        let handle = Rc::new(phase);
        self.build_phases.borrow_mut().push(Rc::clone(&handle));
        handle
    }

    fn unbind_build_phase(&self, handle: &Rc<BuildPhase>) {
        self.build_phases
            .borrow_mut()
            .retain(|bound| !Rc::ptr_eq(bound, handle));
    }

    fn same_controller(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.index, &other.index)
    }
}

impl std::fmt::Debug for CupertinoTabController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CupertinoTabController")
            .field("index", &self.index())
            .finish_non_exhaustive()
    }
}

impl Listenable for CupertinoTabController {
    fn listen(
        &self,
        listener: flui_sdk::foundation::ListenerCallback,
    ) -> flui_sdk::foundation::Subscription {
        self.notifier.listen(listener)
    }
    fn listen_with_recovery(
        &self,
        relay: flui_sdk::foundation::ListenerObserver,
    ) -> flui_sdk::foundation::Subscription {
        self.notifier.listen_with_recovery(relay)
    }
}

/// A per-tab content builder: `(ctx, tab_index) -> content`. `Rc`-based
/// (owner-local, per ADR-0027).
type TabBuilder = Rc<dyn Fn(&dyn BuildContext, usize) -> BoxedView>;

/// A tabbed iOS application's root layout: a [`CupertinoTabBar`] at the
/// bottom and the active tab's content above it.
///
/// - Every tab mounts a slot up front, but a tab's content is built the first
///   time it becomes active. A visited tab keeps its mounted subtree, and
///   later scaffold rebuilds call its builder again to reconcile updated
///   configuration.
/// - A tab that is not active is disabled for heroes and tickers and hidden
///   with `Offstage`, not unmounted, so its state (a counter, a scroll
///   position, a nested navigator stack) survives a switch away and back,
///   and its animations stop advancing while it is hidden.
/// - The obstructed height is the bar's height plus `MediaQuery`
///   `padding.bottom`. A bar whose
///   [`should_fully_obstruct`](crate::ObstructingPreferredSizeView::should_fully_obstruct)
///   answer is `true` pads the content up by it and consumes the bottom
///   padding; one that answers `false` (the default, translucent bar) lets the
///   content run under the bar and publishes the height as the content's
///   `MediaQuery` `padding.bottom`. Neither applies while the on-screen
///   keyboard inset is already taller than the bar, so the content is not
///   padded twice.
/// - [`resize_to_avoid_bottom_inset`](Self::resize_to_avoid_bottom_inset)
///   defaults to `true`, with the same contract as
///   [`CupertinoPageScaffold`](crate::CupertinoPageScaffold)'s.
/// - The background resolves from
///   [`CupertinoThemeData::scaffold_background_color`](crate::CupertinoThemeData::scaffold_background_color)
///   unless overridden.
/// - The [`CupertinoTabController`] is required. A scaffold that created its
///   own would hand callers no way to switch tabs programmatically, and the
///   package has no state restoration for it to serve.
///
/// # Not implemented
///
/// The scaffold has no state restoration
/// and no text-scaling suppression on the tab bar,
/// because `MediaQueryData` has no no-scaling variant.
///
/// Flutter reference: `flutter/flutter@3.50.1 packages/flutter/lib/src/cupertino/tab_scaffold.dart`.
///
/// ```
/// use flui_cupertino::{CupertinoTabBar, CupertinoTabBarItem, CupertinoTabController, CupertinoTabScaffold};
/// use flui_sdk::view::prelude::*;
/// use flui_sdk::widgets::{Icon, IconData, SizedBox};
///
/// let controller = CupertinoTabController::new(0);
/// let tab_bar = CupertinoTabBar::new(vec![
///     CupertinoTabBarItem::new(Icon::new(IconData::new(0xF3A1))).label("Home"),
///     CupertinoTabBarItem::new(Icon::new(IconData::new(0xF3A2))).label("Settings"),
/// ]);
/// let _scaffold = CupertinoTabScaffold::new(tab_bar, controller, |_ctx, _index| {
///     SizedBox::shrink().into_view().boxed()
/// });
/// ```
#[derive(Clone)]
pub struct CupertinoTabScaffold {
    tab_bar: CupertinoTabBar,
    controller: CupertinoTabController,
    tab_builder: TabBuilder,
    background_color: Option<CupertinoColor>,
    resize_to_avoid_bottom_inset: bool,
    site: CreationSite,
}

impl CupertinoTabScaffold {
    /// A scaffold showing `tab_bar` at the bottom and `tab_builder`'s output
    /// for `controller`'s current index above it, with the theme's
    /// `scaffold_background_color` and `resize_to_avoid_bottom_inset: true`.
    #[must_use]
    #[track_caller]
    pub fn new(
        tab_bar: CupertinoTabBar,
        controller: CupertinoTabController,
        tab_builder: impl Fn(&dyn BuildContext, usize) -> BoxedView + 'static,
    ) -> Self {
        Self {
            tab_bar,
            controller,
            tab_builder: Rc::new(tab_builder),
            background_color: None,
            resize_to_avoid_bottom_inset: true,
            site: CreationSite::here(),
        }
    }

    /// Overrides the resolved background. Defaults to
    /// [`crate::CupertinoThemeData::scaffold_background_color`].
    #[must_use]
    pub fn background_color(mut self, color: impl Into<CupertinoColor>) -> Self {
        self.background_color = Some(color.into());
        self
    }

    /// Whether content should size itself to avoid the window's bottom
    /// inset. Defaults to `true`.
    #[must_use]
    pub fn resize_to_avoid_bottom_inset(mut self, resize: bool) -> Self {
        self.resize_to_avoid_bottom_inset = resize;
        self
    }
}

impl std::fmt::Debug for CupertinoTabScaffold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CupertinoTabScaffold")
            .field("tab_count", &self.tab_bar.items().len())
            .field("current_index", &self.controller.index())
            .finish_non_exhaustive()
    }
}

impl_animated_view!(CupertinoTabScaffold, site = site);

impl AnimatedView for CupertinoTabScaffold {
    /// Rebuilds whenever the controller's index changes.
    fn listenable(&self) -> std::rc::Rc<dyn Listenable> {
        Rc::clone(&self.controller.notifier) as std::rc::Rc<dyn Listenable>
    }
}

impl StatefulView for CupertinoTabScaffold {
    type State = CupertinoTabScaffoldState;

    /// The controller is bound to the build phase as the state is born, so
    /// the scaffold's first build already refuses its writes.
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let build_phase = ctx.build_phase();
        let phase_binding = self.controller.bind_build_phase(build_phase.clone());
        CupertinoTabScaffoldState {
            should_build_tab: RefCell::new(Vec::new()),
            tab_focus: RefCell::new(Vec::new()),
            shown: SlotsShown::new(ctx),
            build_phase,
            bound_controller: self.controller.clone(),
            phase_binding,
        }
    }
}

/// Persistent state for [`CupertinoTabScaffold`]: which tabs have ever been
/// built, grown or truncated to match the tab count on every build and
/// never reset for an index that already
/// built once.
pub struct CupertinoTabScaffoldState {
    should_build_tab: RefCell<Vec<bool>>,
    /// What each tab remembers of the focus.
    tab_focus: RefCell<Vec<SlotFocus>>,
    shown: SlotsShown,
    /// The build phase of this scaffold's element tree, which the view's
    /// controller is bound to.
    build_phase: BuildPhase,
    /// The controller currently bound to `build_phase`, so `dispose` can
    /// unbind it when the scaffold unmounts.
    bound_controller: CupertinoTabController,
    /// Handle identifying this state's entry in `bound_controller.build_phases`.
    phase_binding: Rc<BuildPhase>,
}

impl std::fmt::Debug for CupertinoTabScaffoldState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CupertinoTabScaffoldState")
            .finish_non_exhaustive()
    }
}

impl ViewState<CupertinoTabScaffold> for CupertinoTabScaffoldState {
    fn did_update_view(
        &mut self,
        old_view: &CupertinoTabScaffold,
        new_view: &CupertinoTabScaffold,
    ) {
        if !old_view.controller.same_controller(&new_view.controller) {
            self.bound_controller
                .unbind_build_phase(&self.phase_binding);
            self.bound_controller = new_view.controller.clone();
            self.phase_binding = new_view
                .controller
                .bind_build_phase(self.build_phase.clone());
        }
    }

    fn dispose(&mut self) {
        self.bound_controller
            .unbind_build_phase(&self.phase_binding);
    }

    fn build(&self, view: &CupertinoTabScaffold, ctx: &dyn BuildContext) -> impl IntoView {
        let current_index = view.controller.index();
        let tab_count = view.tab_bar.items().len();
        let theme = CupertinoTheme::of(ctx);

        // The bar may change size while keeping its controller. Validate the
        // selection against this build's count; an invalid configuration must
        // recover through ErrorView instead of silently hiding every tab.
        assert!(
            current_index < tab_count,
            "CupertinoTabScaffold's current index {current_index} is out of bounds for \
             the tab bar with {tab_count} tabs"
        );

        let (tab_focus, gone) = {
            let mut tabs = self.tab_focus.borrow_mut();
            let kept = tab_count.min(tabs.len());
            let gone = tabs.split_off(kept);
            tabs.resize_with(tab_count, SlotFocus::new);
            (tabs.clone(), gone)
        };
        let kept = tab_focus.iter().enumerate();
        let kept = kept.map(|(index, tab)| (tab, index == current_index));
        let gone = gone.iter().map(|tab| (tab, false));
        self.shown.follow(kept.chain(gone));

        let tab_layers: Vec<BoxedView> = {
            let flags: Vec<bool> = {
                let mut should_build = self.should_build_tab.borrow_mut();
                should_build.resize(tab_count, false);
                if let Some(flag) = should_build.get_mut(current_index) {
                    *flag = true;
                }
                should_build.clone()
            };

            flags
                .into_iter()
                .enumerate()
                .map(|(index, build_tab)| {
                    let active = index == current_index;
                    let content = if build_tab {
                        (view.tab_builder)(ctx, index)
                    } else {
                        SizedBox::shrink().boxed()
                    };
                    // `Offstage` alone would leave the controls of a tab out of sight
                    // to the Tab key.
                    let content = ExcludeFocus::new(SlotFocusHost::new(&tab_focus[index], content))
                        .excluding(!active);
                    HeroMode::new(
                        Offstage::new()
                            .offstage(!active)
                            .child(TickerMode::new(content).enabled(active)),
                    )
                    .enabled(active)
                    .boxed()
                })
                .collect()
        };

        let media = MediaQuery::maybe_of(ctx).unwrap_or_default();
        let tab_bar_height = view.tab_bar.preferred_size().height;

        let mut reduced = media.clone();
        let mut content_padding_bottom = 0.0;

        if view.resize_to_avoid_bottom_inset {
            reduced.remove_bottom_view_inset();
            content_padding_bottom = media.view_insets.bottom;
        }

        // Only pad content with the tab bar's height if it isn't already
        // entirely obstructed by the keyboard (or another view inset): don't
        // double-pad.
        if !view.resize_to_avoid_bottom_inset || tab_bar_height > media.view_insets.bottom {
            let bottom_padding = tab_bar_height + media.padding().bottom;
            if view.tab_bar.should_fully_obstruct(ctx) {
                // Opaque: directly stop content higher, and the bar's own
                // height is fully consumed out of the republished padding.
                content_padding_bottom = bottom_padding;
                reduced.remove_bottom_padding();
            } else {
                // Translucent: content may draw behind the bar; hint the
                // obstructed area via padding instead of shifting content.
                reduced.set_padding_bottom(bottom_padding);
            }
        }

        let content = MediaQuery::new(
            reduced,
            Padding::new(EdgeInsets::new(0.0, 0.0, content_padding_bottom, 0.0))
                .child(Stack::new(tab_layers).fit(StackFit::Expand)),
        );

        let background = view
            .background_color
            .map_or(theme.scaffold_background_color, |color| color.resolve(ctx));

        // The tab bar's own `current_index`/`on_tap` are overridden here via
        // `Clone` + builder methods; the tab bar has no `copy_with`. The
        // original handler is captured first so the override can still chain into it.
        let original_on_tap = view.tab_bar.on_tap_handler();
        let controller = view.controller.clone();
        let bar = view
            .tab_bar
            .clone()
            .current_index(current_index)
            .on_tap(move |ctx, index| {
                // A refusal is reported by the controller; the tap still
                // reaches the bar's own handler.
                let _ = controller.set_index(index);
                if let Some(original) = &original_on_tap {
                    original(ctx, index);
                }
            });

        DecoratedBox::new(BoxDecoration::with_color(background)).child(Stack::new(vec![
            content.boxed(),
            Positioned::new(bar)
                .left(0.0)
                .right(0.0)
                .bottom(0.0)
                .boxed(),
        ]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CupertinoTabBarItem;
    use flui_sdk::widgets::{Icon, IconData};
    use flui_testing::scenario::{TestWindow, Tester};
    use std::cell::Cell;

    type ContextBuild = Rc<dyn Fn(&dyn BuildContext) -> BoxedView>;

    #[derive(Clone, StatelessView)]
    struct ContextHost(ContextBuild);

    impl StatelessView for ContextHost {
        fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
            (self.0)(ctx)
        }
    }

    #[test]
    fn reentrant_should_build_access_inside_tab_builder_does_not_panic_on_refcell_borrow() {
        let controller = CupertinoTabController::new(0);
        let state_slot: Rc<RefCell<Option<Rc<CupertinoTabScaffoldState>>>> =
            Rc::new(RefCell::new(None));
        let slot_for_builder = Rc::clone(&state_slot);
        let ran = Rc::new(Cell::new(false));
        let ran_for_builder = Rc::clone(&ran);

        let bar = CupertinoTabBar::new(vec![
            CupertinoTabBarItem::new(Icon::new(IconData::new(0xF3A1))).label("A"),
            CupertinoTabBarItem::new(Icon::new(IconData::new(0xF3A2))).label("B"),
        ]);
        let view = CupertinoTabScaffold::new(bar, controller, move |_ctx, _index| {
            if let Some(state) = slot_for_builder.borrow().as_ref() {
                assert!(
                    state.should_build_tab.try_borrow_mut().is_ok(),
                    "CupertinoTabScaffoldState::should_build_tab must not be borrowed across user tab_builder"
                );
                ran_for_builder.set(true);
            }
            SizedBox::shrink().into_view().boxed()
        });
        let build_phase = BuildPhase::new();
        let state = Rc::new(CupertinoTabScaffoldState {
            should_build_tab: RefCell::new(Vec::new()),
            tab_focus: RefCell::new(Vec::new()),
            shown: SlotsShown::new(ctx),
            phase_binding: Rc::new(build_phase.clone()),
            build_phase,
            bound_controller: view.controller.clone(),
        });
        *state_slot.borrow_mut() = Some(Rc::clone(&state));

        let state_for_host = Rc::clone(&state);
        let t = Tester::mount_in(
            ContextHost(Rc::new(move |ctx| {
                state_for_host.build(&view, ctx).into_view().boxed()
            })),
            TestWindow::default(),
        );
        assert!(
            ran.get(),
            "tab_builder executed without holding should_build_tab borrow"
        );
        t.finish();
    }

    #[test]
    fn tab_scaffold_listenable_is_pointer_equal_and_unbind_is_token_scoped() {
        let controller = CupertinoTabController::new(0);
        let tab_bar = CupertinoTabBar::new(vec![
            CupertinoTabBarItem::new(Icon::new(IconData::new(0xE88A))).label("A"),
            CupertinoTabBarItem::new(Icon::new(IconData::new(0xE88A))).label("B"),
        ]);
        let scaffold = CupertinoTabScaffold::new(tab_bar, controller.clone(), |_ctx, _idx| {
            SizedBox::shrink().into_view().boxed()
        });
        assert!(
            Rc::ptr_eq(&scaffold.listenable(), &scaffold.listenable()),
            "repeated CupertinoTabScaffold::listenable() calls must be pointer-equal"
        );

        let phase_a = BuildPhase::new();
        let phase_b = BuildPhase::new();
        let handle_a = controller.bind_build_phase(phase_a);
        let handle_b = controller.bind_build_phase(phase_b.clone());
        // Unbinding scaffold A must not wipe scaffold B's active build-phase guard.
        controller.unbind_build_phase(&handle_a);
        let guard = phase_b.enter();
        assert!(controller.set_index(1).is_err());
        drop(guard);
        controller.unbind_build_phase(&handle_b);
        assert!(controller.set_index(1).is_ok());
    }
}
