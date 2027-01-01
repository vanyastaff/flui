//! Where a view was made and where its type is written: a view made by a `#[track_caller]`
//! constructor reports the caller, the element copies it at mount and the inspector shows it as
//! `created_at`; the derive and the `impl_…_view!` macros report their own line, shown as
//! `declared_at`.

use std::rc::Rc;

use flui_foundation::inspect::SnapshotQuery;
use flui_foundation::{ChangeNotifier, CreationSite, Listenable};
use flui_objects::RenderSizedBox;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::WidgetsBinding;
use flui_view::ElementBase;
use flui_view::prelude::*;
use flui_view::{RenderObjectContext, RenderViewState, StatefulRenderView};

/// Implements `RenderView` for a view that draws nothing.
macro_rules! draws_nothing {
    ($name:ty) => {
        impl RenderView for $name {
            type Protocol = BoxProtocol;
            type RenderObject = RenderSizedBox;

            fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> RenderSizedBox {
                RenderSizedBox::shrink()
            }

            fn update_render_object(
                &self,
                _ctx: &RenderObjectContext<'_>,
                _render_object: &mut RenderSizedBox,
            ) -> RenderUpdateImpact {
                RenderUpdateImpact::NONE
            }
        }
    };
}

#[derive(Clone)]
struct Leaf;

draws_nothing!(Leaf);
flui_view::impl_render_view!(Leaf);

/// A view with a site, filled by its constructor.
#[derive(Clone, StatelessView)]
struct Tracked {
    #[view(site)]
    site: CreationSite,
}

impl Tracked {
    #[track_caller]
    fn new() -> Self {
        Self {
            site: CreationSite::here(),
        }
    }
}

impl StatelessView for Tracked {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Leaf
    }
}

/// The line [`Literal`]'s derive is on.
const LITERAL: u32 = line!() + 2;
/// A view built by struct literal, which has no site.
#[derive(Clone, StatelessView)]
struct Literal;

impl StatelessView for Literal {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Leaf
    }
}

fn mounted<V: View + Clone>(root: &V) -> WidgetsBinding {
    let binding = WidgetsBinding::new();
    binding.set_pipeline_owner(PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    )));
    binding
        .attach_root_widget(root)
        .expect("a fresh binding attaches");
    binding.draw_frame();
    binding
}

/// The element of a tracked view shows the line its constructor was called on, and one whose
/// view has no site shows none.
///
/// Fails without the derive's `creation_site`, or without the copy at mount: the snapshot then
/// has no `created_at`.
#[test]
fn an_element_shows_where_its_view_was_created() {
    let view = Tracked::new();
    let line = line!() - 1;
    let binding = mounted(&view);
    let root = binding
        .inspect_elements(SnapshotQuery::default())
        .expect("the snapshot is taken");
    let node = root
        .find_by_kind("Tracked")
        .unique()
        .expect("one tracked view");
    if CreationSite::KEPT {
        let site = node.fact_as::<&str>("created_at").expect("a site is shown");
        assert!(
            site.contains("creation_site.rs") && site.contains(&format!(":{line}:")),
            "{site} names the constructor call on line {line}"
        );
    }

    let binding = mounted(&Literal);
    let root = binding
        .inspect_elements(SnapshotQuery::default())
        .expect("the snapshot is taken");
    let node = root
        .find_by_kind("Literal")
        .unique()
        .expect("one literal view");
    assert!(
        node.fact("created_at").is_none(),
        "a struct literal has no site"
    );
}

/// The site is read from the view, not remembered by the type.
#[test]
fn the_view_reports_the_site_its_constructor_recorded() {
    let first = Tracked::new();
    let second = Tracked::new();
    if CreationSite::KEPT {
        assert_ne!(
            View::creation_site(&first).line(),
            View::creation_site(&second).line()
        );
    }
    assert_eq!(View::creation_site(&Literal).location(), None);
    let _ = <dyn ElementBase>::creation_site;
}

/// The element of a view shows where the view's type is written, the line of its derive: that
/// leads to the code of a view built by struct literal, which has no site.
#[test]
fn an_element_shows_where_the_type_of_its_view_is_written() {
    let binding = mounted(&Literal);
    let root = binding
        .inspect_elements(SnapshotQuery::default())
        .expect("the snapshot is taken");
    let node = root
        .find_by_kind("Literal")
        .unique()
        .expect("one literal view");
    assert_eq!(
        node.fact_as::<&str>("declared_at").ok().map(line_here),
        CreationSite::KEPT.then_some(LITERAL)
    );
}

/// The line `place` names, which is one of this file.
fn line_here(place: &str) -> u32 {
    let mut parts = place.rsplit(':').skip(1);
    let line = parts.next().expect("a place is file:line:col");
    assert!(
        parts
            .next()
            .is_some_and(|file| file.ends_with("creation_site.rs")),
        "{place}"
    );
    line.parse().expect("a line is a number")
}

/// A view that every `impl_…_view!` macro makes with a site field reports the line it was made
/// on and the line the macro is on, and one made without the field reports the second alone.
#[test]
fn every_view_macro_reports_both_places() {
    fn places(view: &impl View) -> [Option<u32>; 2] {
        [view.creation_site(), view.declared_at()]
            .map(|site| site.location().map(|_| line_here(&site.to_string())))
    }
    let site = CreationSite::here();
    let made = site.line();
    let child = Leaf.boxed();
    let declared = |line: u32| CreationSite::KEPT.then_some(line);
    let expected = |line| [made, declared(line)];

    let provided = Provided {
        child: child.clone(),
        site,
    };
    assert_eq!(places(&provided), expected(PROVIDED));
    let passed = Passed {
        child: child.clone(),
        site,
    };
    assert_eq!(places(&passed), expected(PASSED));
    assert_eq!(places(&SitedChild { child, site }), expected(PLACED));
    assert_eq!(places(&Pulse { site }), expected(PULSE));
    assert_eq!(places(&Gauge { site }), expected(GAUGE));
    assert_eq!(places(&Sited { site }), expected(SITED));
    assert_eq!(places(&Unsited), [None, declared(UNSITED)]);
}

#[derive(Clone)]
struct Provided {
    child: BoxedView,
    site: CreationSite,
}

impl InheritedView for Provided {
    type Data = u32;

    fn data(&self) -> &u32 {
        &7
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, _old: &Self) -> bool {
        false
    }
}

const PROVIDED: u32 = line!() + 1;
flui_view::impl_inherited_view!(Provided, site = site);

#[derive(Clone)]
struct Passed {
    child: BoxedView,
    site: CreationSite,
}

impl ProxyView for Passed {
    fn child(&self) -> &BoxedView {
        &self.child
    }
}

const PASSED: u32 = line!() + 1;
flui_view::impl_proxy_view!(Passed, site = site);

#[derive(Clone)]
struct SitedChild {
    child: BoxedView,
    site: CreationSite,
}

impl ParentDataView for SitedChild {
    type ParentData = BoxParentData;

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn create_parent_data(&self) -> BoxParentData {
        BoxParentData::default()
    }

    fn apply_parent_data(&self, _parent_data: &mut BoxParentData) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

const PLACED: u32 = line!() + 1;
flui_view::impl_parent_data_view!(SitedChild, site = site);

#[derive(Clone)]
struct Pulse {
    site: CreationSite,
}

struct PulseState;

impl StatefulView for Pulse {
    type State = PulseState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> PulseState {
        PulseState
    }
}

impl ViewState<Pulse> for PulseState {
    fn build(&self, _view: &Pulse, _ctx: &dyn BuildContext) -> impl IntoView {
        Leaf
    }
}

impl AnimatedView for Pulse {
    fn listenable(&self) -> Rc<dyn Listenable> {
        Rc::new(ChangeNotifier::new())
    }
}

const PULSE: u32 = line!() + 1;
flui_view::impl_animated_view!(Pulse, site = site);

#[derive(Clone)]
struct Gauge {
    site: CreationSite,
}

struct GaugeState;

impl StatefulRenderView for Gauge {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;
    type State = GaugeState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> GaugeState {
        GaugeState
    }

    fn create_render_object(
        &self,
        _state: &GaugeState,
        _ctx: &RenderObjectContext<'_>,
    ) -> RenderSizedBox {
        RenderSizedBox::shrink()
    }
}

impl RenderViewState<Gauge> for GaugeState {
    fn update_render_object(
        &self,
        _view: &Gauge,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut RenderSizedBox,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

const GAUGE: u32 = line!() + 1;
flui_view::impl_stateful_render_view!(Gauge, site = site);

#[derive(Clone)]
struct Sited {
    site: CreationSite,
}

draws_nothing!(Sited);
const SITED: u32 = line!() + 1;
flui_view::impl_render_view!(Sited, site = site);

#[derive(Clone)]
struct Unsited;

draws_nothing!(Unsited);
const UNSITED: u32 = line!() + 1;
flui_view::impl_render_view!(Unsited);
