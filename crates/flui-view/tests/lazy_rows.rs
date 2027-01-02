//! The rows the tests of a lazy host build: each shows a datum, may carry a key, and may lend the
//! test the capability to hold it.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use flui_foundation::{ElementId, ValueKey, ViewKey};
use flui_objects::{RenderSizedBox, RenderSliverToBoxAdapter};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::protocol::{BoxProtocol, SliverProtocol};
use flui_view::element::{ElementKind, ItemBuilder};
use flui_view::testing::lazy_page::LazyPage;
use flui_view::{
    BoxedView, BuildContext, GlobalKey, IntoView, KeepAliveHandle, KeepAliveLease,
    LifecycleContext, RenderObjectContext, RenderView, StatefulView, StatelessView, View, ViewExt,
    ViewState,
};

/// A render view that shows `datum`: its box asks for that many pixels of width.
#[derive(Clone)]
pub(crate) struct WidthBox {
    pub(crate) datum: usize,
}

impl RenderView for WidthBox {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> RenderSizedBox {
        RenderSizedBox::new(Some(self.datum as f64), None)
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        render_object: &mut RenderSizedBox,
    ) -> RenderUpdateImpact {
        render_object.set_size(Some(self.datum as f64), None)
    }
}

impl View for WidthBox {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::render_variable(self)
    }
}

/// The datum the box below `child` shows.
pub(crate) fn datum_at(page: &LazyPage, child: ElementId) -> usize {
    let id = page.render_id(child).expect("the row has a render object");
    page.pipeline.with(|pipeline| {
        let width_box: &RenderSizedBox =
            pipeline.render_object(id).expect("the row is a `WidthBox`");
        width_box.width().expect("a row asks for a width") as usize
    })
}

/// The leases the rows of a list may take, by datum.
#[derive(Clone, Default)]
pub(crate) struct Leases {
    handles: Rc<RefCell<BTreeMap<usize, KeepAliveHandle>>>,
}

impl Leases {
    fn handle(&self, datum: usize) -> KeepAliveHandle {
        self.handles.borrow()[&datum].clone()
    }

    /// Holds the row that shows `datum`, which was built.
    pub(crate) fn hold(&self, datum: usize) -> KeepAliveLease {
        self.handle(datum).hold()
    }

    /// Pins the row that shows `datum`, which was built.
    pub(crate) fn pin(&self, datum: usize) -> KeepAliveLease {
        self.handle(datum).pin()
    }
}

/// What tells a [`Row`] from its siblings.
#[derive(Clone)]
pub(crate) enum RowKey {
    /// Its datum.
    Datum(ValueKey<usize>),
    /// A key of the whole tree.
    Global(GlobalKey<RowState>),
}

/// A component over the [`WidthBox`] of its datum.
#[derive(Clone, Default)]
pub(crate) struct Row {
    pub(crate) datum: usize,
    pub(crate) key: Option<RowKey>,
    pub(crate) leases: Leases,
    /// Set while the row's element cannot be made.
    pub(crate) fails: Rc<Cell<bool>>,
}

/// The state of a [`Row`]: the leases it took itself, which leave with it.
#[derive(Default)]
pub(crate) struct RowState;

impl StatefulView for Row {
    type State = RowState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> RowState {
        let handle = ctx.keep_alive_handle();
        self.leases.handles.borrow_mut().insert(self.datum, handle);
        RowState
    }
}

impl ViewState<Row> for RowState {
    fn build(&self, view: &Row, _ctx: &dyn BuildContext) -> impl IntoView {
        WidthBox { datum: view.datum }.boxed()
    }
}

impl View for Row {
    fn create_element(self: Rc<Self>) -> ElementKind {
        assert!(!self.fails.get(), "the row cannot be made");
        ElementKind::stateful(self)
    }

    fn key(&self) -> Option<&dyn ViewKey> {
        match self.key.as_ref()? {
            RowKey::Datum(key) => Some(key),
            RowKey::Global(key) => Some(key),
        }
    }
}

/// A list whose row `i` shows the datum `data[i]`, keyed by it when `keyed`.
pub(crate) fn rows(data: &[usize], keyed: bool, leases: &Leases) -> ItemBuilder<usize> {
    let (data, leases) = (data.to_vec(), leases.clone());
    Rc::new(move |index| {
        let &datum = data.get(index)?;
        let row = Row {
            datum,
            key: keyed.then(|| RowKey::Datum(ValueKey::new(datum))),
            leases: leases.clone(),
            fails: Rc::default(),
        };
        Some(row.boxed())
    })
}

/// The indices a builder was called with, in order.
#[derive(Clone, Default)]
pub(crate) struct Calls {
    indices: Rc<RefCell<Vec<usize>>>,
}

impl Calls {
    /// The indices since the last call.
    pub(crate) fn take(&self) -> Vec<usize> {
        self.indices.take()
    }

    /// A builder of a [`WidthBox`] at every index `holds` accepts, recorded here.
    pub(crate) fn builder(&self, holds: impl Fn(usize) -> bool + 'static) -> ItemBuilder<usize> {
        let calls = self.clone();
        Rc::new(move |index| {
            calls.indices.borrow_mut().push(index);
            holds(index).then(|| WidthBox { datum: index }.boxed())
        })
    }
}

/// The [`BoxedView`] at every index, for a list whose rows a test tells by index alone.
pub(crate) fn numbered() -> ItemBuilder<usize> {
    Rc::new(|index| -> Option<BoxedView> { Some(WidthBox { datum: index }.boxed()) })
}

/// A sliver over the box `child`.
#[derive(Clone)]
pub(crate) struct Adapter {
    pub(crate) child: BoxedView,
}

impl RenderView for Adapter {
    type Protocol = SliverProtocol;
    type RenderObject = RenderSliverToBoxAdapter;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> RenderSliverToBoxAdapter {
        RenderSliverToBoxAdapter::new()
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut RenderSliverToBoxAdapter,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn has_children(&self) -> bool {
        true
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        visitor(&self.child);
    }
}

impl View for Adapter {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::render_variable(self)
    }
}

/// A component that shows `child`.
#[derive(Clone)]
pub(crate) struct Component {
    child: BoxedView,
}

impl Component {
    pub(crate) const fn over(child: BoxedView) -> Self {
        Self { child }
    }
}

impl StatelessView for Component {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.child.clone()
    }
}

impl View for Component {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateless(self)
    }
}
