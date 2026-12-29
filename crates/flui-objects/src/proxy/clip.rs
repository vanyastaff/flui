//! The clips: `RenderClipRect`, `RenderClipRRect`, `RenderClipRSuperellipse`, `RenderClipOval`
//! and `RenderClipPath`, one configuration over a [`ClipShape`].
//!
//! A shape is data and answers what it cuts for a size. The picture, the hits and the semantics
//! are cut by that one answer ([`Hooks::clip`]). A path that a function of the application gives
//! is no exception: the function stays in the owner lane, and the shape holds its
//! [`PathClipTarget`].

use std::{fmt, rc::Rc};

use flui_foundation::geometry::{Point, RRect, RSuperellipse, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_interaction::pointer::PathClipTarget;
use flui_painting::{
    paint::{Clip, Path},
    styling::{BorderRadius, BorderRadiusExt},
};
use flui_rendering::{
    RenderUpdateImpact,
    layout::{Hooks, Render, RenderConfig, Through},
    traits::PaintClip,
};

#[derive(Debug)]
struct ClipSourceMarker;

/// Stable identity for one widget-owned closure clip source.
///
/// A source token lets a render object distinguish a cloned widget
/// configuration from a separately constructed one without exposing callback
/// pointers or an integer identity protocol. Cloning the token preserves source
/// identity; call [`Self::fresh`] when constructing a new source.
///
/// # It answers a question Rust cannot
///
/// Two closures cannot be compared, so "did the clip change" has no structural
/// answer for a callback-shaped clip source, and this token is the substitute:
/// a new identity means a changed clip, and the render object reports a
/// composited-layer update — under a retained repaint boundary the clip layer
/// is patched in place and the clipped subtree is not repainted; without a
/// retained capture to patch it is a full repaint. That still makes minting
/// one **not free** — under the ordinary pattern of building a view fresh on
/// every rebuild, a token minted in the constructor invalidates the clip every
/// frame the surrounding tree rebuilds.
///
/// Prefer a clip that is DATA where the shape allows it: `ClipRect`,
/// `ClipOval` and `ClipRRect` take values compared with `==`, so they need no
/// token and cannot have this cost. This exists for `ClipPath`, where the
/// shape genuinely is a function the caller supplies.
///
/// The representation is deliberately private and has no accessor or raw-value
/// constructor.
///
/// ```
/// use flui_objects::ClipSourceToken;
///
/// let source = ClipSourceToken::fresh();
/// assert_eq!(source, source);
/// assert_ne!(source, ClipSourceToken::fresh());
/// ```
///
/// `tests/compile_fail/clip_source_token_has_no_public_field.rs` pins the diagnostic (the facade's `tests/thread_boundary_ui.rs`).
///
/// Minting a token through its public constructor is allowed:
///
/// ```
/// use flui_objects::ClipSourceToken;
///
/// let _ = ClipSourceToken::fresh();
/// ```
///
/// `tests/compile_fail/clip_source_token_has_no_raw_value.rs` pins the diagnostic (the facade's `tests/thread_boundary_ui.rs`).
///
/// Cloning a token preserves its opaque identity:
///
/// ```
/// use flui_objects::ClipSourceToken;
///
/// let raw = ClipSourceToken::fresh().clone();
/// # let _ = raw;
/// ```
#[derive(Clone)]
pub struct ClipSourceToken(Rc<ClipSourceMarker>);

impl fmt::Debug for ClipSourceToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ClipSourceToken(..)")
    }
}

impl PartialEq for ClipSourceToken {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for ClipSourceToken {}

impl ClipSourceToken {
    /// Allocates a new source identity.
    #[must_use]
    pub fn fresh() -> Self {
        Self(Rc::new(ClipSourceMarker))
    }
}

/// What a [`RenderClip`] cuts its child to, as a function of the box's size.
///
/// A shape is compared by `==`: an equal one marks nothing, and another one updates the clip's
/// layer and the semantics without a repaint of the child. So a shape that depends on the size
/// is a value with a method here, and needs no closure and no identity:
///
/// ```
/// use flui_foundation::geometry::{Point, Rect, Size};
/// use flui_objects::{ClipShape, RenderClip};
/// use flui_painting::paint::Clip;
/// use flui_rendering::traits::PaintClip;
///
/// /// The part of the box above a share of its height.
/// #[derive(Debug, Clone, PartialEq)]
/// struct Top(f64);
///
/// impl ClipShape for Top {
///     const KIND: &'static str = "RenderClipTop";
///
///     fn cut(&self, size: Size, behavior: Clip) -> PaintClip {
///         let rect = Rect::from_xywh(0.0, 0.0, size.width, size.height * self.0);
///         PaintClip::Rect { rect, behavior }
///     }
/// }
///
/// let clip = RenderClip::of(Top(0.5), Clip::HardEdge);
/// assert_eq!(clip.shape(), &Top(0.5));
/// ```
pub trait ClipShape: Clone + PartialEq + fmt::Debug + 'static {
    /// The name of the render object in diagnostics.
    const KIND: &'static str;

    /// The clip of a box of `size` whose corner is the origin.
    fn cut(&self, size: Size, behavior: Clip) -> PaintClip;

    /// Whether the shape is another than the whole box its kind cuts to by default.
    fn is_custom(&self) -> bool {
        true
    }
}

fn whole_box(size: Size) -> Rect {
    Rect::from_origin_size(Point::ZERO, size)
}

/// A rectangle: this one, or the whole box.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RectClip(pub Option<Rect>);

impl ClipShape for RectClip {
    const KIND: &'static str = "RenderClipRect";

    fn cut(&self, size: Size, behavior: Clip) -> PaintClip {
        PaintClip::Rect {
            rect: self.0.unwrap_or_else(|| whole_box(size)),
            behavior,
        }
    }

    fn is_custom(&self) -> bool {
        self.0.is_some()
    }
}

/// The ellipse inscribed in this rectangle, or in the whole box.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct OvalClip(pub Option<Rect>);

impl ClipShape for OvalClip {
    const KIND: &'static str = "RenderClipOval";

    fn cut(&self, size: Size, behavior: Clip) -> PaintClip {
        let bounds = self.0.unwrap_or_else(|| whole_box(size));
        PaintClip::RRect {
            rrect: RRect::from_rect_elliptical(bounds, bounds.width() * 0.5, bounds.height() * 0.5)
                .into(),
            behavior,
        }
    }

    fn is_custom(&self) -> bool {
        self.0.is_some()
    }
}

/// The whole box with rounded corners.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RRectClip(pub BorderRadius);

impl ClipShape for RRectClip {
    const KIND: &'static str = "RenderClipRRect";

    fn cut(&self, size: Size, behavior: Clip) -> PaintClip {
        PaintClip::RRect {
            rrect: RRect::from_rect_and_corners(
                whole_box(size),
                self.0.top_left,
                self.0.top_right,
                self.0.bottom_right,
                self.0.bottom_left,
            )
            .into(),
            behavior,
        }
    }

    fn is_custom(&self) -> bool {
        self.0 != BorderRadius::ZERO
    }
}

/// The whole box as a superellipse: its corners blend continuously into the edges.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RSuperellipseClip(pub BorderRadius);

impl ClipShape for RSuperellipseClip {
    const KIND: &'static str = "RenderClipRSuperellipse";

    fn cut(&self, size: Size, behavior: Clip) -> PaintClip {
        PaintClip::RSuperellipse {
            rsuperellipse: RSuperellipse::from_rect_and_corners(
                whole_box(size),
                self.0.top_left,
                self.0.top_right,
                self.0.bottom_right,
                self.0.bottom_left,
            )
            .into(),
            behavior,
        }
    }

    fn is_custom(&self) -> bool {
        self.0 != BorderRadius::ZERO
    }
}

/// The path a function of the application gives for the size; without a target, the whole box.
///
/// Two of these are equal when their targets and their [identities](Self::with_source) are. The
/// path itself is kept beside the function in the owner lane: a paint asks for it anew, and a hit
/// reads what the paint drew. For assistive technology a clip by a path ends at the whole box.
#[derive(Clone, PartialEq, Default)]
pub struct PathClip {
    target: Option<PathClipTarget>,
    source: Option<ClipSourceToken>,
}

impl PathClip {
    /// The path of the function registered as `target`.
    #[must_use]
    pub fn new(target: PathClipTarget) -> Self {
        Self {
            target: Some(target),
            source: None,
        }
    }

    /// The same path under an identity: another one says that the function gives another path
    /// though its target is the same.
    #[must_use]
    pub fn with_source(mut self, source: ClipSourceToken) -> Self {
        self.source = Some(source);
        self
    }

    /// The function's target in the owner lane.
    #[must_use]
    pub const fn target(&self) -> Option<&PathClipTarget> {
        self.target.as_ref()
    }

    /// The identity of what the function gives.
    #[must_use]
    pub const fn source(&self) -> Option<&ClipSourceToken> {
        self.source.as_ref()
    }
}

impl fmt::Debug for PathClip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PathClip")
            .field("has_target", &self.target.is_some())
            .field("source", &self.source)
            .finish()
    }
}

impl ClipShape for PathClip {
    const KIND: &'static str = "RenderClipPath";

    fn cut(&self, size: Size, behavior: Clip) -> PaintClip {
        match self.target.clone() {
            Some(target) => PaintClip::PathTarget {
                target,
                size,
                behavior,
            },
            None => PaintClip::Path {
                path: Path::rectangle(whole_box(size)),
                behavior,
            },
        }
    }

    fn is_custom(&self) -> bool {
        self.target.is_some()
    }
}

/// Clips its child to a [`ClipShape`]: what is outside the shape is not painted, not hit and not
/// shown to assistive technology. Under [`Clip::None`] the child is whole in all three.
///
/// The layout is the child's. A change of the shape or of the behaviour updates the clip's layer
/// under a repaint boundary, and paints nothing again.
///
/// ```
/// use flui_foundation::geometry::{Rect, Size};
/// use flui_objects::{RectClip, RenderClipRect, RenderColoredBox};
/// use flui_painting::paint::Clip;
/// use flui_rendering::layout::Mounted;
/// use flui_rendering::testing::{Probe, RenderTester, box_node};
///
/// let left = RectClip(Some(Rect::from_xywh(0.0, 0.0, 20.0, 40.0)));
/// let run = RenderTester::mount(
///     box_node(Mounted::new(RenderClipRect::of(left, Clip::HardEdge)))
///         .child(box_node(RenderColoredBox::red(40.0, 40.0)).label("child")),
/// )
/// .with_size(Size::new(40.0, 40.0))
/// .run_frame();
/// assert_eq!(run.hit_first(10.0, 20.0), Some(run.id("child")));
/// assert_eq!(run.hit_first(30.0, 20.0), None);
/// ```
#[derive(Debug, Clone, PartialEq, RenderConfig)]
pub struct RenderClip<S: ClipShape> {
    #[affects(by = behavior_change)]
    behavior: Clip,
    #[affects(by = shape_change)]
    shape: S,
}

/// The layer, and the semantics where the clip begins or ends to cut them.
pub(crate) fn behavior_change(shown: &Clip, next: &Clip) -> RenderUpdateImpact {
    if shown == next {
        RenderUpdateImpact::NONE
    } else if (*shown == Clip::None) == (*next == Clip::None) {
        RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
    } else {
        RenderUpdateImpact::COMPOSITED_LAYER_UPDATE | RenderUpdateImpact::SEMANTICS
    }
}

fn shape_change<S: PartialEq>(shown: &S, next: &S) -> RenderUpdateImpact {
    if shown == next {
        RenderUpdateImpact::NONE
    } else {
        RenderUpdateImpact::COMPOSITED_LAYER_UPDATE | RenderUpdateImpact::SEMANTICS
    }
}

impl<S: ClipShape> RenderClip<S> {
    /// A clip to `shape`.
    #[must_use]
    pub const fn of(shape: S, behavior: Clip) -> Self {
        Self { behavior, shape }
    }

    /// How the edge of the shape is drawn; [`Clip::None`] cuts nothing.
    #[must_use]
    pub const fn clip_behavior(&self) -> Clip {
        self.behavior
    }

    /// The shape the child is cut to.
    #[must_use]
    pub const fn shape(&self) -> &S {
        &self.shape
    }
}

impl<S: ClipShape + Default> RenderClip<S> {
    /// A clip to the whole box.
    #[must_use]
    pub fn new(behavior: Clip) -> Self {
        Self::of(S::default(), behavior)
    }
}

impl<S: ClipShape> Render for RenderClip<S> {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .clip(|shown| Some(shown.node.shape.cut(shown.size, shown.node.behavior)));
}

impl<S: ClipShape> Inspect for RenderClip<S> {
    fn kind(&self) -> &'static str {
        S::KIND
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("clip_behavior", &self.behavior);
        out.field("custom_clipper", &self.shape.is_custom())
            .default(&false);
    }
}

/// Clips to a rectangle.
pub type RenderClipRect = RenderClip<RectClip>;

/// Clips to a rounded rectangle.
pub type RenderClipRRect = RenderClip<RRectClip>;

/// Clips to a rounded superellipse.
pub type RenderClipRSuperellipse = RenderClip<RSuperellipseClip>;

/// Clips to an ellipse.
pub type RenderClipOval = RenderClip<OvalClip>;

/// Clips to a path.
pub type RenderClipPath = RenderClip<PathClip>;
