//! What a build profile says of each view: how often it built, why, how often it was skipped,
//! and what keeps it from being skipped.

use std::cell::OnceCell;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::CreationSite;
use flui_objects::{RenderFlex, RenderSizedBox};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::{BuildOwner, BuildProfile, ViewBuilds, WidgetsBinding};
use flui_view::element::ElementKind;
use flui_view::{
    BoxedView, BuildContext, IntoView, LifecycleContext, RebuildHandle, RebuildReason,
    RenderObjectContext, RenderView, StatefulView, StatelessView, View, ViewExt as _, ViewState,
};

#[derive(Clone)]
struct Column(Vec<BoxedView>);

impl RenderView for Column {
    type Protocol = BoxProtocol;
    type RenderObject = RenderFlex;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        RenderFlex::column()
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn has_children(&self) -> bool {
        !self.0.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        self.0.iter().for_each(visitor);
    }
}

impl View for Column {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::render_variable(self)
    }
}

#[derive(Clone)]
struct Leaf;

impl RenderView for Leaf {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        RenderSizedBox::shrink()
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

impl View for Leaf {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::render_variable(self)
    }
}

/// A row whose fields compare, its site among them.
#[derive(Clone, StatelessView)]
struct Row {
    label: &'static str,
    #[view(site)]
    site: CreationSite,
}

impl Row {
    #[track_caller]
    fn new(label: &'static str) -> Self {
        Self {
            label,
            site: CreationSite::here(),
        }
    }
}

impl StatelessView for Row {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        assert_ne!(self.label, "");
        Leaf
    }
}

/// A button whose callback nothing can compare.
#[derive(Clone, StatelessView)]
struct Button {
    label: &'static str,
    r#on_tap: Rc<dyn Fn()>,
}

impl StatelessView for Button {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        (self.r#on_tap)();
        Row::new(self.label)
    }
}

/// A view that states its own equality, over a callback nothing else can compare.
#[derive(Clone, StatelessView)]
struct Labelled {
    label: &'static str,
    on_tap: Rc<dyn Fn()>,
}

impl PartialEq for Labelled {
    fn eq(&self, other: &Self) -> bool {
        self.label == other.label && Rc::ptr_eq(&self.on_tap, &other.on_tap)
    }
}

impl StatelessView for Labelled {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        (self.on_tap)();
        Leaf
    }
}

/// A view that takes longer to build than all the others.
#[derive(Clone, PartialEq, StatelessView)]
struct Slow;

const SLOW: Duration = Duration::from_millis(100);

impl StatelessView for Slow {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        std::thread::sleep(SLOW);
        Leaf
    }
}

/// A view that declines to be compared.
#[derive(Clone, PartialEq, StatelessView)]
#[view(always_rebuild)]
struct Declines;

impl StatelessView for Declines {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Leaf
    }
}

/// A view the derive has no fields to name in.
#[derive(Clone, StatelessView)]
enum Choice {
    One,
}

impl StatelessView for Choice {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let Self::One = self;
        Leaf
    }
}

/// A child the page hands on as the allocation it got.
#[derive(Clone, StatelessView)]
struct Kept {
    on_tap: Rc<dyn Fn()>,
}

impl StatelessView for Kept {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        (self.on_tap)();
        Leaf
    }
}

/// An equal child that also builds by the handle its state leaves outside.
#[derive(Clone, StatefulView)]
struct Own {
    handle: Rc<OnceCell<RebuildHandle>>,
}

impl PartialEq for Own {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.handle, &other.handle)
    }
}

struct OwnState;

impl StatefulView for Own {
    type State = OwnState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        assert!(self.handle.set(ctx.rebuild_handle()).is_ok(), "one state");
        OwnState
    }
}

impl ViewState<Own> for OwnState {
    fn build(&self, _view: &Own, _ctx: &dyn BuildContext) -> impl IntoView {
        Leaf
    }
}

/// Rebuilds for its own sake alone, by the handle its state leaves outside.
#[derive(Clone, StatefulView)]
struct Page {
    handle: Rc<OnceCell<RebuildHandle>>,
    kept: BoxedView,
    own: Own,
}

struct PageState;

impl StatefulView for Page {
    type State = PageState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        assert!(self.handle.set(ctx.rebuild_handle()).is_ok(), "one state");
        PageState
    }
}

impl ViewState<Page> for PageState {
    fn build(&self, view: &Page, _ctx: &dyn BuildContext) -> impl IntoView {
        Column(vec![
            Row::new("first").boxed(),
            Row::new("second").boxed(),
            Button {
                label: "buy",
                on_tap: Rc::new(|| {}),
            }
            .boxed(),
            Slow.boxed(),
            Labelled {
                label: "labelled",
                on_tap: Rc::new(|| ()),
            }
            .boxed(),
            Declines.boxed(),
            Choice::One.boxed(),
            view.kept.clone(),
            view.own.clone().boxed(),
        ])
    }
}

struct Window {
    binding: WidgetsBinding,
    page: Page,
}

impl Window {
    fn new() -> Self {
        Self {
            binding: binding(),
            page: Page {
                handle: Rc::default(),
                kept: Kept {
                    on_tap: Rc::new(|| ()),
                }
                .boxed(),
                own: Own {
                    handle: Rc::default(),
                },
            },
        }
    }

    fn mounted() -> Self {
        let window = Self::new();
        window.mount();
        window
    }

    fn mount(&self) {
        self.binding
            .attach_root_widget(&self.page)
            .expect("a fresh binding takes a root");
        self.binding.draw_frame();
    }

    /// Builds the page again, and what that asks of its children.
    fn rebuild(&self) {
        self.page
            .handle
            .get()
            .expect("the page is mounted")
            .schedule(RebuildReason::StateChange);
        self.binding.draw_frame();
    }

    fn profile(&self) -> Rc<BuildProfile> {
        profile(&self.binding)
    }
}

fn binding() -> WidgetsBinding {
    let binding = WidgetsBinding::new();
    binding.set_pipeline_owner(PipelineCell::new(PipelineOwner::new(
        flui_rendering::TextContextHandle::standalone(),
    )));
    binding
}

fn profile(binding: &WidgetsBinding) -> Rc<BuildProfile> {
    binding.with_build_owner(BuildOwner::profile_builds)
}

/// What `profile` counted of the views named `name`, in the order they were created.
fn views(profile: &BuildProfile, name: &str) -> Vec<ViewBuilds> {
    let mut views: Vec<ViewBuilds> = profile
        .views()
        .into_iter()
        .filter(|view| view.view.ends_with(&format!("::{name}")))
        .collect();
    views.sort_by_key(|view| view.created_at.map(|at| (at.line(), at.column())));
    views
}

fn only(profile: &BuildProfile, name: &str) -> ViewBuilds {
    let mut views = views(profile, name);
    assert_eq!(views.len(), 1, "{name}: {views:?}");
    views.remove(0)
}

fn causes(view: &ViewBuilds) -> Vec<(RebuildReason, u64)> {
    view.causes().collect()
}

/// Two rebuilds of the page build the view whose callback cannot be compared twice, for its
/// parent's sake, and skip the equal ones.
///
/// Fails when a creation site keeps a view from being compared: the rows then build.
#[test]
fn a_profile_says_why_each_view_built_and_what_keeps_it_from_being_skipped() {
    let window = Window::mounted();
    let profile = window.profile();
    window.rebuild();
    window.rebuild();

    let button = only(&profile, "Button");
    assert_eq!((button.builds, button.skips), (2, 0));
    assert_eq!(causes(&button), [(RebuildReason::ParentUpdate, 2)]);
    assert_eq!(
        button.uncompared,
        CreationSite::KEPT.then_some("on_tap"),
        "the field, as a person writes it"
    );

    // One in the button and two in the page, each apart where the build keeps their sites.
    let rows = views(&profile, "Row");
    assert_eq!(rows.len(), if CreationSite::KEPT { 3 } else { 1 });
    for row in &rows {
        assert_eq!((row.builds, row.uncompared), (0, None), "{row:?}");
        assert_eq!(row.skips, if CreationSite::KEPT { 2 } else { 6 });
        assert_eq!(row.time, Duration::ZERO);
        assert_eq!(row.created_at.is_some(), CreationSite::KEPT);
    }
}

/// An offer that builds nothing is a skip, though the view itself cannot be compared: the page
/// hands on the allocation the element holds.
#[test]
fn a_view_handed_on_as_it_was_is_a_skip() {
    let window = Window::mounted();
    let profile = window.profile();
    window.rebuild();
    let kept = only(&profile, "Kept");
    assert_eq!((kept.builds, kept.skips), (0, 1));
    assert_eq!(kept.uncompared, CreationSite::KEPT.then_some("on_tap"));
}

/// An equal view handed to an element that builds in that pass anyway skipped no build.
#[test]
fn an_equal_view_for_an_element_that_builds_anyway_is_no_skip() {
    let window = Window::mounted();
    let profile = window.profile();
    let own = window.page.own.handle.get().expect("it is mounted");
    own.schedule(RebuildReason::AnimationTick);
    window.rebuild();
    let built = only(&profile, "Own");
    assert_eq!((built.builds, built.skips), (1, 0));
    assert!(causes(&built).contains(&(RebuildReason::AnimationTick, 1)));

    window.rebuild();
    let skipped = only(&profile, "Own");
    assert_eq!((skipped.builds, skipped.skips), (1, 1));
}

/// Every view that is not compared says why: a build of the program that keeps no creation sites
/// names no reason.
#[test]
fn every_view_that_is_not_compared_says_why() {
    let window = Window::new();
    let profile = window.profile();
    window.mount();
    for (view, why) in [
        ("Button", "on_tap"),
        ("Choice", "enum"),
        ("Declines", "always_rebuild"),
        ("Column", "hand_written"),
    ] {
        assert_eq!(
            only(&profile, view).uncompared,
            CreationSite::KEPT.then_some(why),
            "{view}"
        );
    }
    for view in ["Slow", "Labelled"] {
        assert_eq!(
            only(&profile, view).uncompared,
            None,
            "{view} is `PartialEq`"
        );
    }
}

/// The views of this crate that decide for themselves when to be rebuilt name no reason to be
/// given what they have.
#[test]
fn a_view_that_compares_itself_names_no_reason() {
    use flui_view::element::{
        LayoutBuilder, PinnedPersistentHeaderView, SliverLayoutBuilder,
        SliverPersistentHeaderDelegate,
    };

    struct Header;
    impl SliverPersistentHeaderDelegate for Header {
        fn build(&self, _ctx: &dyn BuildContext, _shrink: f64, _overlaps: bool) -> BoxedView {
            Leaf.boxed()
        }

        fn min_extent(&self) -> f64 {
            10.0
        }

        fn max_extent(&self) -> f64 {
            20.0
        }
    }

    let header = PinnedPersistentHeaderView::new(Rc::new(Header));
    let named = [
        LayoutBuilder::new(|_, _| Leaf).uncompared(),
        SliverLayoutBuilder::new(|_, _| Leaf).uncompared(),
        header.uncompared(),
        flui_view::Memo::new(Slow).uncompared(),
    ];
    assert_eq!(named, [None; 4]);
}

/// A first build is counted for its mount, and the time is the view's own: the page's build
/// does not hold what its slow child took.
#[test]
fn a_views_time_is_its_own() {
    let window = Window::new();
    let profile = window.profile();
    window.mount();

    let slow = only(&profile, "Slow");
    assert_eq!(
        (slow.builds, causes(&slow)),
        (1, vec![(RebuildReason::InitialMount, 1)])
    );
    assert!(slow.time >= SLOW, "{slow:?}");
    let page = only(&profile, "Page");
    assert!(page.time < SLOW, "{page:?}");
}

/// Each profile counts from when it was asked for, and a dropped one takes nothing with it.
#[test]
fn each_profile_counts_from_when_it_was_asked_for() {
    let window = Window::mounted();
    let first = window.profile();
    window.rebuild();
    let second = window.profile();
    window.rebuild();
    assert_eq!(only(&first, "Button").builds, 2);
    assert_eq!(only(&second, "Button").builds, 1);

    drop(first);
    window.rebuild();
    assert_eq!(only(&second, "Button").builds, 2);
}

/// A view that panics in saying what keeps it from being compared costs its name alone.
#[test]
fn a_view_that_panics_in_naming_its_field_is_still_counted() {
    #[derive(Clone)]
    struct Throws;

    impl StatelessView for Throws {
        fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
            Leaf
        }
    }

    impl View for Throws {
        fn create_element(self: Rc<Self>) -> ElementKind {
            ElementKind::stateless(self)
        }

        fn uncompared(&self) -> Option<&'static str> {
            panic!("a view's own code");
        }
    }

    let binding = binding();
    let profile = profile(&binding);
    binding
        .attach_root_widget(&Throws)
        .expect("a fresh binding takes a root");
    binding.draw_frame();
    let throws = only(&profile, "Throws");
    assert_eq!((throws.builds, throws.uncompared), (1, None));
}
