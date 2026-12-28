//! [`Branches`]: where the shell of a branched run keeps the branches it does
//! not show (ADR-0443 §4).

use std::any::type_name;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_interaction::focus::{FocusScopeNode, TraversalEdgeBehavior};
use flui_objects::StackFit;
use flui_painting::paint::Clip;
use flui_view::element::ElementKind;
use flui_view::prelude::*;
use flui_view::{BoxedView, ObjectKey};

use super::__derive::Branched;
use super::registration::Registration;
use super::routable::Routable;
use super::run::{ChildPageBuilder, EntryKey, OutletParts, PageContent, RecordId, RunLevel, Slot};
use crate::Stack;
use crate::interaction::{FocusScope, Visibility};
use crate::layout::SizedBox;
use crate::navigator::lifecycle::Terminal;
use crate::navigator::pop_scope::{PartScopes, PopEntryRegistry, PopEntryScope};
use crate::support::retirement::RetiredValues;

/// Shows the branches of a `#[nest("/prefix", branches)]` run in place of an
/// [`Outlet`](super::Outlet), and keeps those it does not show mounted
/// (ADR-0443 §4): a tab that comes back has its scroll position, its text and
/// every other state its pages held.
///
/// `C` is the child route type of the branched variant, all of whose variants
/// are `#[nest]`. `page` builds the shell of a branch from its value, and the
/// `Outlet` that shell places shows the branch's pages. Each branch is mounted
/// when it is first visited and leaves with the run. A branch that is not
/// shown is laid out but not painted, takes no pointer, focus or Back, and its
/// tickers stand still; a motion track already on its way runs to its end (see
/// `docs/gaps.md`). Its shell is not built again until it is shown,
/// with the `page` of that moment.
///
/// When the focus is inside the branch that hides, the one shown takes it: what
/// had it there last, else the first that can. A focus outside, on the tab
/// bar, stays where it is.
///
/// It has no transitions: a branch takes the place of another at once. Where
/// a prefix has parameters, `/user/1` and `/user/2` are two shells of one
/// branch; the upper one is shown and a pop goes back to the lower.
///
/// A [`PopScope`](crate::PopScope) in the shell of a branch, outside its
/// `Outlet`, is asked and told of the pops of that branch alone, while it is
/// shown.
///
/// It is reported as an `Outlet` is when it is mounted under no shell or under
/// a run of another child type, and takes its place among several for one run.
///
/// ```
/// use flui_widgets::prelude::*;
/// use flui_widgets::{Branches, Nested, Outlet, Routable, Router, Text};
///
/// #[derive(Routable, Debug, Clone, PartialEq)]
/// enum AppRoute {
///     #[nest("/", branches)]
///     Tabs(Nested<TabRoute>),
/// }
///
/// #[derive(Routable, Debug, Clone, PartialEq)]
/// enum TabRoute {
///     #[nest("/")]
///     Feed(Nested<FeedRoute>),
///     #[nest("/search")]
///     Search(Nested<SearchRoute>),
/// }
/// # #[derive(Routable, Debug, Clone, PartialEq)]
/// # enum FeedRoute {
/// #     #[route("/")]
/// #     Index,
/// # }
/// # #[derive(Routable, Debug, Clone, PartialEq)]
/// # enum SearchRoute {
/// #     #[route("/")]
/// #     Index,
/// # }
///
/// let tabs = |_: &AppRoute, _: &dyn BuildContext| {
///     Branches::new(|tab: &TabRoute, _| match tab {
///         TabRoute::Feed(_) => {
///             Outlet::new(|_: &FeedRoute, _| Text::new("Feed").boxed()).boxed()
///         }
///         TabRoute::Search(_) => {
///             Outlet::new(|_: &SearchRoute, _| Text::new("Search").boxed()).boxed()
///         }
///     })
///     .boxed()
/// };
/// let feed = AppRoute::Tabs(Nested::new(TabRoute::Feed(Nested::new(FeedRoute::Index))));
/// let router = Router::new(feed, tabs);
/// # let _ = router;
/// ```
pub struct Branches<C: Routable> {
    page: Terminal<ChildPageBuilder<C>>,
    site: CreationSite,
}

impl<C: Branched> Branches<C> {
    /// The branches of a run, the shell of each built by `page` from the
    /// branch's value.
    #[must_use]
    #[track_caller]
    pub fn new(page: impl Fn(&C, &dyn BuildContext) -> BoxedView + 'static) -> Self {
        Self {
            page: Terminal::new(Rc::new(page)),
            site: CreationSite::here(),
        }
    }
}

impl<C: Routable> Clone for Branches<C> {
    fn clone(&self) -> Self {
        Self {
            page: Terminal::new(Rc::clone(&self.page)),
            site: self.site,
        }
    }
}

impl<C: Routable> fmt::Debug for Branches<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Branches")
            .field("route_type", &type_name::<C>())
            .finish_non_exhaustive()
    }
}

impl<C: Routable> View for Branches<C> {
    flui_view::__adopt_element!(flui_view::element::StatefulElement<Self>);

    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

impl<C: Routable> StatefulView for Branches<C> {
    type State = BranchesState<C>;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        BranchesState {
            registration: Registration::new(
                "Branches",
                OutletParts {
                    navigator: None,
                    page: Terminal::new(Rc::new(RefCell::new(Rc::clone(&self.page)))),
                    transitions: Terminal::new(Rc::new(RefCell::new(None))),
                    transition_duration: Cell::new(None),
                },
            ),
            mounted: RefCell::new(Vec::new()),
            generation: Rc::new(()),
        }
    }
}

/// Persistent state for [`Branches`]. Opaque: it is public only because
/// [`StatefulView::State`] names it.
pub struct BranchesState<C: Routable> {
    registration: Registration<C>,
    /// The branches' shells, in the order they were first shown. Those of a
    /// run that has left stay while the page of its shell runs its exit.
    mounted: RefCell<Vec<MountedSlot>>,
    /// Replaced with the page function: see [`BuiltFrom`].
    generation: Rc<()>,
}

impl<C: Routable> fmt::Debug for BranchesState<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BranchesState")
            .field("route_type", &type_name::<C>())
            .field("registered", &self.registration.is_registered())
            .finish_non_exhaustive()
    }
}

impl<C: Routable> Drop for BranchesState<C> {
    fn drop(&mut self) {
        self.registration.leave();
        drop(RetiredValues(std::mem::take(self.mounted.get_mut())));
    }
}

/// One branch's shell, kept for as long as its run stands.
struct MountedSlot {
    /// The record of the branch's run.
    record: RecordId,
    /// Holds the scope the shell's `Outlet` finds its run through, so the
    /// shell keeps one scope for its life.
    content: PageContent,
    /// The scopes in the shell, asked and told with those of the page around
    /// while it is shown.
    scopes: Rc<PartScopes>,
    /// Remembers what had the focus in the shell.
    focus: Rc<FocusScopeNode>,
    /// How often the shell took the focus over from the one shown before it.
    focused: usize,
    shown: bool,
    built_from: BuiltFrom,
}

/// What a shell was last built from: the page function's generation and the
/// run's bottom entry. A shell that is not shown keeps those it had.
#[derive(Clone)]
struct BuiltFrom {
    generation: Rc<()>,
    bottom: (EntryKey, u64),
}

impl BuiltFrom {
    fn is(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.generation, &other.generation) && self.bottom == other.bottom
    }
}

impl<C: Routable> BranchesState<C> {
    /// Bring the mounted shells to the slots of `level`, in the page whose
    /// scopes are `around`.
    fn follow(&self, level: &dyn RunLevel<C>, around: &PopEntryRegistry) {
        let slots = level.slots();
        let mut mounted = RetiredValues(self.mounted.take());
        // Read before the build below takes it from the shell that hides.
        let focused = mounted
            .0
            .iter()
            .any(|held| held.focus.as_focus_node().has_focus());
        let mut left = RetiredValues(Vec::new());
        let stands = |held: &mut MountedSlot| slots.iter().any(|slot| slot.record == held.record);
        left.0
            .extend(mounted.0.extract_if(.., |held| !stands(held)));
        for slot in slots {
            let Slot {
                run,
                record,
                bottom,
                shown,
            } = slot;
            let built_from = BuiltFrom {
                generation: Rc::clone(&self.generation),
                bottom,
            };
            if let Some(held) = mounted.0.iter_mut().find(|held| held.record == record) {
                if focused && shown && !held.shown {
                    held.focused += 1;
                }
                held.shown = shown;
                held.scopes.set_shown(shown);
                if shown {
                    held.built_from = built_from;
                }
            } else if let Some(content) = level.slot_content(run) {
                let scopes = around.part();
                scopes.set_shown(shown);
                mounted.0.push(MountedSlot {
                    record,
                    content,
                    scopes,
                    focus: branch_focus(),
                    focused: usize::from(focused && shown),
                    shown,
                    built_from,
                });
            }
        }
        let parts = mounted.0.iter();
        let parts = parts.map(|held| (held.record.clone(), Rc::downgrade(&held.scopes)));
        level.keep_parts(parts.collect());
        self.mounted.replace(std::mem::take(&mut mounted.0));
        drop(left);
    }
}

impl<C: Routable> ViewState<Branches<C>> for BranchesState<C> {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.registration.attach(ctx);
    }

    /// Follow the scope if the widget moved under another shell, without the
    /// branches of the run it showed under the one before.
    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        let before = self.registration.level().cloned();
        self.registration.attach(ctx);
        let after = self.registration.level();
        let stays = before
            .as_ref()
            .zip(after)
            .is_some_and(|(a, b)| Rc::ptr_eq(a, b));
        if !stays {
            drop(RetiredValues(std::mem::take(self.mounted.get_mut())));
        }
    }

    fn build(&self, _view: &Branches<C>, ctx: &dyn BuildContext) -> impl IntoView {
        if let Some(level) = self.registration.held() {
            let around = ctx.get::<PopEntryScope, _>(PopEntryScope::registry);
            self.follow(&**level, &around.unwrap_or_default());
        }
        let mounted = self.mounted.borrow();
        if mounted.is_empty() {
            return SizedBox::shrink().boxed();
        }
        let slots: Vec<BoxedView> = mounted
            .iter()
            .map(|slot| {
                let shell = BranchShell {
                    content: Rc::clone(&slot.content),
                    built_from: slot.built_from.clone(),
                };
                BranchSlot {
                    key: slot.record.key(),
                    child: Visibility::new(BranchFocus {
                        focus: Rc::clone(&slot.focus),
                        focused: slot.focused,
                        child: PopEntryScope::new(slot.scopes.registry().clone(), shell).boxed(),
                    })
                    .visible(slot.shown)
                    .maintain_state(true)
                    .boxed(),
                }
                .boxed()
            })
            .collect();
        // The hidden shells take no space, so the one shown is laid out and
        // sized as if it stood alone.
        Stack::new(slots)
            .fit(StackFit::Passthrough)
            .clip_behavior(Clip::None)
            .boxed()
    }

    fn did_update_view(&mut self, _old_view: &Branches<C>, new_view: &Branches<C>) {
        self.generation = Rc::new(());
        // The replaced closure's captures are dropped with nothing borrowed.
        let page = &self.registration.parts().page;
        drop(Terminal::new(page.replace(Rc::clone(&new_view.page))));
    }

    fn dispose(&mut self) {
        self.registration.leave();
    }
}

/// A shell under its run's identity among its siblings.
#[derive(Clone, StatelessView)]
struct BranchSlot {
    #[view(key)]
    key: ObjectKey,
    child: BoxedView,
}

impl StatelessView for BranchSlot {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.child.clone()
    }
}

/// The focus scope of a branch's shell, which Tab leaves for what is around
/// the [`Branches`].
fn branch_focus() -> Rc<FocusScopeNode> {
    let focus = FocusScopeNode::with_debug_label("Branch");
    focus.set_traversal_edge_behavior(TraversalEdgeBehavior::ParentScope);
    focus
}

/// Hosts the focus scope of a shell and moves the focus into it each time
/// `focused` grows: to what had it in the shell last, or to the first that can
/// take it. It stands inside the [`Visibility`] of the shell, so by its update
/// the shell can hold the focus.
#[derive(Clone, StatefulView)]
#[view(always_rebuild)]
struct BranchFocus {
    focus: Rc<FocusScopeNode>,
    focused: usize,
    child: BoxedView,
}

struct BranchFocusState;

impl StatefulView for BranchFocus {
    type State = BranchFocusState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        // A branch shown for the first time is entered as a pushed page is. The
        // request waits for the scope to be hosted.
        if self.focused > 0 {
            self.focus.set_provisional_first_focus();
        }
        BranchFocusState
    }
}

impl ViewState<BranchFocus> for BranchFocusState {
    fn did_update_view(&mut self, old_view: &BranchFocus, new_view: &BranchFocus) {
        if new_view.focused != old_view.focused {
            // A page that came to the branch out of sight asked for the focus
            // too: what the user left goes first.
            new_view.focus.supersede_inner_first_focus();
            new_view.focus.set_first_focus();
        }
    }

    fn build(&self, view: &BranchFocus, _ctx: &dyn BuildContext) -> impl IntoView {
        FocusScope::with_external_node(Rc::clone(&view.focus), view.child.clone())
    }
}

/// The shell of one branch. It is built again only from something else, so an
/// edit of one branch does not build the others.
#[derive(Clone)]
struct BranchShell {
    content: PageContent,
    built_from: BuiltFrom,
}

impl StatelessView for BranchShell {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        (self.content)(ctx)
    }
}

impl View for BranchShell {
    flui_view::__adopt_element!(flui_view::element::StatelessElement<Self>);

    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateless(self)
    }

    fn should_skip_rebuild(&self, previous: &Self) -> bool {
        Rc::ptr_eq(&self.content, &previous.content) && self.built_from.is(&previous.built_from)
    }

    fn uncompared(&self) -> Option<&'static str> {
        None
    }
}
