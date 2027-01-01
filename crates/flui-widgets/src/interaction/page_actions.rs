//! The actions a page says are its own ([`Actions::of_page`], ADR-0557 §5):
//! what a menu bar performs an intent with where no widget has the focus, or
//! no action from the focused one up to the bar is bound to it.
//!
//! [`Actions::of_page`]: super::Actions::of_page

use flui_foundation::ShortSort as _;
use std::any::TypeId;
use std::cell::{Cell, RefCell};
use std::cmp::Reverse;
use std::rc::{Rc, Weak};

use flui_interaction::focus::FocusNode;
use flui_view::prelude::*;
use flui_view::{BoxedView, ProvidedSlot, ProvidedValue};

use super::actions::{ActionChain, EnclosingActions};
use super::focus::enclosing_focus_parent;
use super::hidden_scope::HiddenScope;
use crate::navigator::PageHandle;

/// The marked scopes below one menu bar.
#[derive(Default)]
pub(crate) struct PageMarks {
    marks: RefCell<Vec<Rc<PageMark>>>,
    /// How many moves of the focus ended in a mark.
    moves: Cell<u64>,
}

/// One marked [`Actions`](super::Actions).
pub(crate) struct PageMark {
    /// The bindings of the scope and those above it, as last built.
    chain: RefCell<Option<ActionChain>>,
    /// The page the scope is on.
    page: RefCell<Option<PageHandle>>,
    /// The nearest node of the focus around the scope.
    around: RefCell<Weak<FocusNode>>,
    is_hidden: Cell<bool>,
    is_mounted: Cell<bool>,
    /// The last move of the focus that ended in the scope, 0 before the first,
    /// and how many scopes lay between: of two scopes, one in the other, the
    /// inner had the focus.
    had_focus: Cell<(u64, Reverse<usize>)>,
}

impl PageMark {
    /// The bindings of the scope, those it had last once it went away.
    pub(super) fn bindings(&self) -> Option<ActionChain> {
        self.chain.borrow().clone()
    }

    /// Whether the scope is inside `node`.
    fn is_inside(&self, node: &Rc<FocusNode>) -> bool {
        let around = self.around.borrow().upgrade();
        around.is_some_and(|around| {
            Rc::ptr_eq(&around, node) || around.ancestors().any(|outer| Rc::ptr_eq(&outer, node))
        })
    }

    pub(super) fn is_mounted(&self) -> bool {
        self.is_mounted.get()
    }

    fn is_shown(&self) -> bool {
        let page = self.page.borrow().clone();
        !self.is_hidden.get() && page.is_some_and(|page| page.is_current())
    }

    fn depth(&self) -> usize {
        let page = self.page.borrow().clone();
        page.map_or(0, |page| page.depth())
    }
}

impl PageMarks {
    /// The marks of the pages the user sees, those of the innermost navigator
    /// first, and of one page the one that had the focus last.
    pub(crate) fn shown(&self) -> ShownMarks {
        let mut marks = self.marks.borrow().clone();
        marks.retain(|mark| mark.is_shown());
        marks.sort_short_by_key(|mark| Reverse((mark.depth(), mark.had_focus.get())));
        ShownMarks(marks)
    }

    /// The focus went to a widget with the bindings `at`.
    pub(crate) fn focused(&self, at: &ActionChain) {
        let marks = self.marks.borrow().clone();
        let mut moves = None;
        for mark in &marks {
            let chain = mark.bindings();
            if let Some(between) = chain.and_then(|chain| at.scopes_to(&chain)) {
                let moves = *moves.get_or_insert_with(|| self.moves.get() + 1);
                self.moves.set(moves);
                mark.had_focus.set((moves, Reverse(between)));
            }
        }
    }
}

/// The marks of the pages that were shown when a menu bar was asked.
#[derive(Clone, Default)]
pub(crate) struct ShownMarks(Vec<Rc<PageMark>>);

impl ShownMarks {
    /// Those inside `node`.
    pub(crate) fn inside(&self, node: &Rc<FocusNode>) -> Self {
        let marks = self.0.iter().filter(|mark| mark.is_inside(node));
        Self(marks.cloned().collect())
    }

    /// The scope that performs an intent of type `intent`, also one that went
    /// away since. None where two scopes of a page do and neither ever had the
    /// focus: either would be a guess.
    pub(crate) fn binding(&self, intent: TypeId) -> Option<&Rc<PageMark>> {
        let mut bound = self.0.iter().filter(|mark| {
            let chain = mark.bindings();
            chain.is_some_and(|chain| chain.binds_nearest(intent))
        });
        let first = bound.next()?;
        let (moves, _) = first.had_focus.get();
        let rival = bound.next().filter(|next| next.depth() == first.depth());
        if moves == 0 && rival.is_some() {
            tracing::debug!(
                target: "flui.a11y",
                "two scopes of one page perform a menu's command, and neither had the focus yet"
            );
            return None;
        }
        Some(first)
    }
}

/// The marks of a menu bar, for the scopes in its content.
#[derive(Clone)]
struct MarksOfBar(Weak<PageMarks>);

impl ProvidedValue for MarksOfBar {
    fn update_should_notify(&self, old: &Self) -> bool {
        !Weak::ptr_eq(&self.0, &old.0)
    }
}

/// Collects the marked scopes of its child in `marks`.
#[derive(Clone)]
pub(crate) struct PageMarkScope {
    marks: Rc<PageMarks>,
    child: BoxedView,
}

impl PageMarkScope {
    pub(crate) fn new(marks: Rc<PageMarks>, child: BoxedView) -> Self {
        Self { marks, child }
    }
}

impl View for PageMarkScope {
    fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

impl StatelessView for PageMarkScope {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.child.clone()
    }

    fn provide(&self, _ctx: &dyn BuildContext, values: &mut ProvidedSlot<'_>) {
        values.value(MarksOfBar(Rc::downgrade(&self.marks)));
    }
}

/// The content of a marked scope, which draws and takes nothing of its own.
#[derive(Clone, StatefulView)]
pub(super) struct MarkedContent {
    child: BoxedView,
}

impl MarkedContent {
    pub(super) fn new(child: BoxedView) -> Self {
        Self { child }
    }
}

pub(super) struct MarkedContentState {
    mark: Rc<PageMark>,
    marks: Weak<PageMarks>,
}

impl MarkedContentState {
    fn forget(&self) {
        let Some(marks) = self.marks.upgrade() else {
            return;
        };
        let gone = {
            let mut marks = marks.marks.borrow_mut();
            let at = marks.iter().position(|mark| Rc::ptr_eq(mark, &self.mark));
            at.map(|at| marks.remove(at))
        };
        drop(gone);
    }
}

impl StatefulView for MarkedContent {
    type State = MarkedContentState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        MarkedContentState {
            mark: Rc::new(PageMark {
                chain: RefCell::new(None),
                page: RefCell::new(None),
                around: RefCell::default(),
                is_hidden: Cell::new(false),
                is_mounted: Cell::new(true),
                had_focus: Cell::new((0, Reverse(0))),
            }),
            marks: Weak::new(),
        }
    }
}

impl MarkedContentState {
    /// Mark the page `ctx` is on in the menu bar above it.
    fn place(&mut self, ctx: &dyn LifecycleContext) {
        drop(self.mark.chain.replace(EnclosingActions::depend_on(ctx)));
        self.mark.is_hidden.set(HiddenScope::is_hidden(ctx));
        drop(self.mark.page.replace(PageHandle::get_of(ctx)));
        let around = Rc::downgrade(&enclosing_focus_parent(ctx));
        drop(self.mark.around.replace(around));
        let marks = ctx.depend_on::<MarksOfBar, _>(|marks| marks.0.clone());
        let marks = marks.unwrap_or_default();
        if !Weak::ptr_eq(&marks, &self.marks) {
            self.forget();
            self.marks = marks;
            if let Some(marks) = self.marks.upgrade() {
                marks.marks.borrow_mut().push(Rc::clone(&self.mark));
            }
        }
    }
}

impl ViewState<MarkedContent> for MarkedContentState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.place(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.place(ctx);
    }

    fn dispose(&mut self) {
        self.mark.is_mounted.set(false);
        self.forget();
    }

    fn build(&self, view: &MarkedContent, _ctx: &dyn BuildContext) -> impl IntoView {
        view.child.clone()
    }
}
