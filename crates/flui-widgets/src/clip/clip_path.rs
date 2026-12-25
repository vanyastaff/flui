//! [`ClipPath`] — clips its child to an arbitrary [`Path`] computed from the
//! child's bounds.

use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_foundation::geometry::Size;
use flui_objects::{ClipSourceToken, PathClip, RenderClipPath};
use flui_painting::paint::{Clip, Path};
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// The user-supplied clip-shape function: maps the laid-out box size to the
/// [`Path`] to clip against. It is owner-local under ADR-0027; render storage
/// receives only a data-plane target token.
pub(crate) type PathClipper = Rc<dyn Fn(Size) -> Path>;

/// Clips its child to a custom [`Path`] derived from the child's size.
///
/// The path factory is a closure `Fn(Size) -> Path`.
/// Layout is a pass-through — only painting is clipped. `clip_behavior`
/// defaults to [`Clip::AntiAlias`].
#[derive(Clone)]
pub struct ClipPath {
    clipper: PathClipper,
    clip_source_token: ClipSourceToken,
    clip_behavior: Clip,
    child: Child,
    site: CreationSite,
}

impl ClipPath {
    /// Clip to the path returned by `clipper` for the laid-out size, with
    /// the default anti-aliased clip behavior.
    ///
    /// # Clip identity
    ///
    /// **Each call mints a NEW clip identity, and that costs an invalidation.**
    /// Rust cannot compare two closures, so the render object is told the clip
    /// changed whenever the identity does — and under the ordinary pattern of
    /// building a view fresh on every rebuild, that is every frame the
    /// surrounding tree rebuilds. Under a retained repaint boundary the cost
    /// is a composited-layer update: the clip layer is rebuilt in place and
    /// the clipped subtree is not repainted. Without a retained capture to
    /// patch (the first frame, or a boundary that is repainting anyway) it is
    /// a full repaint of the subtree.
    ///
    /// Two ways to avoid even that, in order of preference:
    ///
    /// * Build the `ClipPath` once and `clone()` it. A clone shares the
    ///   identity, so an update reports no impact.
    /// * Hold a [`ClipSourceToken`] alongside your own state and pass it to
    ///   [`with_source`](Self::with_source), which reuses it. Use this when
    ///   the closure must be rebuilt (it captures changing state) but the clip
    ///   it produces has not actually changed.
    ///
    /// The caller has to decide this, so the decision is made visible at the
    /// call site.
    #[track_caller]
    pub fn new(clipper: impl Fn(Size) -> Path + 'static) -> Self {
        Self::with_source(ClipSourceToken::fresh(), clipper)
    }

    /// Like [`new`](Self::new), but reuses an existing clip identity.
    ///
    /// Supplying the same token across rebuilds tells the render object the
    /// clip is unchanged, so nothing is invalidated. Supplying a fresh one
    /// says it changed. See [`new`](Self::new)'s *Clip identity* section.
    #[track_caller]
    pub fn with_source(source: ClipSourceToken, clipper: impl Fn(Size) -> Path + 'static) -> Self {
        Self {
            clipper: Rc::new(clipper),
            clip_source_token: source,
            clip_behavior: Clip::AntiAlias,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// This clip's source identity, for reuse across a rebuild.
    #[must_use]
    pub fn source(&self) -> ClipSourceToken {
        self.clip_source_token.clone()
    }

    /// Set the clip behavior (anti-aliasing / save-layer policy).
    #[must_use]
    pub fn clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = clip_behavior;
        self
    }

    /// Set the clipped child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

/// Installs `clipper` in the owner lane, over the target that `shown` holds where there is one,
/// and answers the clip under the identity `source`.
///
/// The closure is always the live one, while the identity alone says whether the clip is another.
/// A rebuild that reuses a token to avoid an invalidation still carries a new closure, which may
/// capture different state, and the next paint and the next hit run that one.
pub(crate) fn install_path_clipper(
    ctx: &RenderObjectContext<'_>,
    shown: Option<&PathClip>,
    clipper: &PathClipper,
    source: &ClipSourceToken,
) -> PathClip {
    let clipper = Rc::clone(clipper);
    let clipper = move |size| clipper(size);
    let clip = if let Some(target) = shown.and_then(PathClip::target) {
        if let Err(error) = ctx.replace_path_clipper(target.clone(), clipper) {
            tracing::warn!(?error, "path clipper replacement failed");
        }
        PathClip::new(target.clone())
    } else {
        match ctx.register_path_clipper(clipper) {
            Ok(target) => PathClip::new(target),
            Err(error) => {
                tracing::debug!(
                    ?error,
                    "mounted without an active interaction lane; the path clipper is not asked"
                );
                PathClip::default()
            }
        }
    };
    clip.with_source(source.clone())
}

/// Takes the function behind `clip` out of the owner lane, at the unmount of what shows it.
pub(crate) fn release_path_clipper(ctx: &RenderObjectContext<'_>, clip: &PathClip) {
    if let Some(target) = clip.target()
        && let Err(error) = ctx.unregister_path_clipper(target.clone())
    {
        tracing::debug!(?error, "path clipper unregistration failed");
    }
}

impl std::fmt::Debug for ClipPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClipPath")
            .field("clip_behavior", &self.clip_behavior)
            .finish_non_exhaustive()
    }
}

impl ConfiguredView for ClipPath {
    type Protocol = BoxProtocol;
    type Render = RenderClipPath;

    fn configure(
        &self,
        ctx: &RenderObjectContext<'_>,
        shown: Option<&RenderClipPath>,
    ) -> RenderClipPath {
        let shown = shown.map(RenderClipPath::shape);
        let path = install_path_clipper(ctx, shown, &self.clipper, &self.clip_source_token);
        RenderClipPath::of(path, self.clip_behavior)
    }

    fn unmounted(&self, ctx: &RenderObjectContext<'_>, last: &RenderClipPath) {
        release_path_clipper(ctx, last.shape());
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(ClipPath, site = site);
