//! [`BackdropFilter`] — filters what is already painted behind its child —
//! and [`BackdropGroup`], whose grouped filters share one backdrop.

use flui_foundation::CreationSite;
use flui_layer::BackdropGroupKey;
use flui_objects::RenderBackdropFilter;
use flui_painting::paint::{BlendMode, GlassLens, ImageFilter};
use flui_rendering::protocol::BoxProtocol;
use flui_view::LifecycleContext;
use flui_view::prelude::{BuildContext, BuildContextExt, StatefulView, StatelessView, ViewState};
use flui_view::{
    BoxedView, Child, ConfiguredView, InheritedView, IntoView, RenderObjectContext, ViewExt,
    impl_inherited_view, impl_render_view,
};

/// Filters whatever is already painted behind its child — a frosted-glass
/// pane — then paints the child on top.
///
/// The filter covers the child's laid-out box. Layout is a pass-through. With
/// [`grouped`](Self::grouped), the filter samples the backdrop shared by its
/// nearest [`BackdropGroup`] instead of the live one.
///
/// With a [`lens`](Self::lens) it is a pane of glass: rounded, its rim bending what lies behind it
/// and returning light.
///
/// ```
/// use flui_painting::paint::{FilterLength, GlassLens, ImageFilter};
/// use flui_widgets::{BackdropFilter, Text};
///
/// let pane = BackdropFilter::new(ImageFilter::blur(FilterLength::new(4.0)))
///     .lens(GlassLens::new(24.0))
///     .child(Text::new("Now playing"));
/// ```
#[derive(Clone, Debug, StatelessView)]
pub struct BackdropFilter {
    filter: ImageFilter,
    blend_mode: BlendMode,
    enabled: bool,
    grouped: bool,
    lens: Option<GlassLens>,
    child: Child,
    #[view(site)]
    site: CreationSite,
}

impl BackdropFilter {
    /// Filters the backdrop with `filter`, composited with `SrcOver`.
    #[track_caller]
    pub fn new(filter: ImageFilter) -> Self {
        Self {
            filter,
            blend_mode: BlendMode::SrcOver,
            enabled: true,
            grouped: false,
            lens: None,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// How the filtered backdrop composites. Defaults to `SrcOver`.
    #[must_use]
    pub fn blend_mode(mut self, blend_mode: BlendMode) -> Self {
        self.blend_mode = blend_mode;
        self
    }

    /// Whether the filter applies; when `false` the child paints unfiltered.
    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Samples the backdrop shared by the nearest [`BackdropGroup`]; without
    /// one, the filter reads the live backdrop as usual.
    #[must_use]
    pub fn grouped(mut self) -> Self {
        self.grouped = true;
        self
    }

    /// Shows the filtered backdrop through a pane of glass as large as the child's box, inside the
    /// corners of `lens` alone, over what is there whatever the [`blend_mode`](Self::blend_mode).
    /// The child itself is not cut by them.
    #[must_use]
    pub fn lens(mut self, lens: impl Into<Option<GlassLens>>) -> Self {
        self.lens = lens.into();
        self
    }

    /// Set the child painted over the filtered backdrop.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl StatelessView for BackdropFilter {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        RawBackdropFilter {
            filter: self.filter.clone(),
            blend_mode: self.blend_mode,
            enabled: self.enabled,
            group: self.grouped.then(|| BackdropGroup::maybe_of(ctx)).flatten(),
            lens: self.lens,
            child: self.child.clone(),
        }
    }
}

/// The render view a [`BackdropFilter`] builds once its group is resolved.
#[derive(Clone, Debug)]
struct RawBackdropFilter {
    filter: ImageFilter,
    blend_mode: BlendMode,
    enabled: bool,
    group: Option<BackdropGroupKey>,
    lens: Option<GlassLens>,
    child: Child,
}

impl ConfiguredView for RawBackdropFilter {
    type Protocol = BoxProtocol;
    type Render = RenderBackdropFilter;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderBackdropFilter>,
    ) -> RenderBackdropFilter {
        RenderBackdropFilter::new(self.filter.clone())
            .with_blend_mode(self.blend_mode)
            .with_enabled(self.enabled)
            .with_group(self.group.clone())
            .with_lens(self.lens)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(RawBackdropFilter);

/// Lets the [`grouped`](BackdropFilter::grouped) backdrop filters below it
/// sample one shared backdrop.
///
/// On one compositing surface, the group captures the backdrop when its first
/// filter is reached; every grouped filter reads that capture. Overlapping
/// glass panes therefore never filter each other's content, and the backdrop
/// is read once. Content painted between grouped filters is not part of what
/// later ones sample. The group's identity is stable for the widget's
/// lifetime, so rebuilding it does not repaint its filters.
#[derive(Clone, Debug, StatefulView)]
pub struct BackdropGroup {
    child: BoxedView,
    #[view(site)]
    site: CreationSite,
}

impl BackdropGroup {
    /// Groups the backdrop filters in `child`.
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
    }

    /// The nearest group's identity, registering a dependency on it.
    #[must_use]
    pub fn maybe_of(ctx: &dyn BuildContext) -> Option<BackdropGroupKey> {
        ctx.depend_on::<BackdropGroupScope, _>(|scope| scope.key.clone())
    }
}

/// Holds the group's identity for the widget's lifetime.
#[derive(Debug)]
pub struct BackdropGroupState {
    key: BackdropGroupKey,
}

impl StatefulView for BackdropGroup {
    type State = BackdropGroupState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        BackdropGroupState {
            key: BackdropGroupKey::new(),
        }
    }
}

impl ViewState<BackdropGroup> for BackdropGroupState {
    fn build(&self, view: &BackdropGroup, _ctx: &dyn BuildContext) -> impl IntoView {
        BackdropGroupScope {
            key: self.key.clone(),
            child: view.child.clone(),
        }
    }
}

/// Publishes a group's identity to its subtree.
#[derive(Clone, Debug)]
struct BackdropGroupScope {
    key: BackdropGroupKey,
    child: BoxedView,
}

impl InheritedView for BackdropGroupScope {
    type Data = BackdropGroupKey;

    fn data(&self) -> &Self::Data {
        &self.key
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        self.key != old.key
    }
}

impl_inherited_view!(BackdropGroupScope);
