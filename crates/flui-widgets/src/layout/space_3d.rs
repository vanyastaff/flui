//! [`Space3d`]: live widgets that stand in one 3D space (ADR-0591).

use flui_foundation::CreationSite;
use flui_foundation::geometry::Matrix4;
use flui_objects::{BackFace, Placement3d, RenderSpace3d};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::traits::TransformMotion;
use flui_view::element::ElementKind;
use flui_view::{BoxedView, IntoView, RenderObjectContext, RenderView, View, ViewExt};

use crate::__private::SaltingChildKey as _;
use crate::RepaintBoundary;

/// One widget in a [`Space3d`], and where it stands.
#[derive(Clone, Debug)]
pub struct Plane3d {
    placement: Placement3d,
    child: BoxedView,
}

impl Plane3d {
    /// `child` in the middle of the space, facing the viewer.
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            placement: Placement3d::new(Matrix4::IDENTITY, BackFace::Mirrored),
            child: RepaintBoundary::new()
                .salting_child_key()
                .child(child)
                .boxed(),
        }
    }

    /// Stands the child by `pose`, from its own plane, with its middle at the origin, into the space:
    /// `x` points right, `y` down and `z` towards the viewer. The factor on the right acts first, so
    /// `rotation_y(a) * translation(0.0, 0.0, r)` steps out by `r` and then turns about the middle of
    /// the space. A group of planes that moves as one has its pose as the factor on the left of each.
    #[must_use]
    pub const fn pose(mut self, pose: Matrix4) -> Self {
        self.placement.pose = pose;
        self
    }

    /// Shows, hits and speaks the child from its front alone: one side of a card that flips.
    ///
    /// The child stays mounted, and Tab still reaches what is on it: an
    /// [`ExcludeFocus`](crate::ExcludeFocus) around the side turned away keeps the keyboard out.
    #[must_use]
    pub const fn hidden_from_behind(mut self) -> Self {
        self.placement.back = BackFace::Hidden;
        self
    }
}

/// Stands live widgets in one 3D space, looked at by one camera: a cube, a carousel, a deck of cards,
/// a card with two sides.
///
/// The nearer plane covers the farther, and is the one a pointer hits, wherever they stand in the list.
/// Which is nearer is asked where two boxes share the screen, and not at their middles, so a wide plane
/// that passes behind a narrow one is behind it. Two that cross each show, and are hit, where they are the nearer,
/// and so do bars woven round in a circle. A shadow that falls outside its box is not asked about.
///
/// The space is as large as its largest plane, and a pose does not change that. A turn paints the
/// space again and nothing that stands on its planes. Planes made once and cloned at each step are not
/// built again either. Focus and a screen reader go through the planes in the order of the list.
///
/// One widget that is turned by itself is a [`Transform3d`](crate::Transform3d). A `Transform3d` inside
/// a plane is drawn onto the plane, as anything else is.
///
/// ```
/// use std::f64::consts::PI;
///
/// use flui_foundation::geometry::Matrix4;
/// use flui_widgets::{Plane3d, SizedBox, Space3d};
///
/// // A card half way through its turn: one side shows at a time.
/// let turned = 0.4 * PI;
/// let front = Plane3d::new(SizedBox::new(200.0, 120.0)).hidden_from_behind();
/// let back = Plane3d::new(SizedBox::new(200.0, 120.0))
///     .pose(Matrix4::rotation_y(PI))
///     .hidden_from_behind();
/// let card = Space3d::new([front, back])
///     .perspective(800.0)
///     .pose(Matrix4::rotation_y(turned));
/// # let _ = card;
/// ```
#[derive(Clone, Debug)]
pub struct Space3d {
    placements: Vec<Placement3d>,
    children: Vec<BoxedView>,
    perspective: Option<f64>,
    pose: Matrix4,
    motion: TransformMotion,
    site: CreationSite,
}

impl Space3d {
    /// A space of `planes`, seen from far away: nothing shrinks with its distance.
    #[track_caller]
    pub fn new(planes: impl IntoIterator<Item = Plane3d>) -> Self {
        let (placements, children) = planes
            .into_iter()
            .map(|plane| (plane.placement, plane.child))
            .unzip();
        Self {
            placements,
            children,
            perspective: None,
            pose: Matrix4::IDENTITY,
            motion: TransformMotion::AtRest,
            site: CreationSite::here(),
        }
    }

    /// Looks at the space from `distance` logical pixels in front of its middle. A distance that is not
    /// finite and positive sets no camera.
    #[must_use]
    pub const fn perspective(mut self, distance: f64) -> Self {
        self.perspective = Some(distance);
        self
    }

    /// Moves all the planes by `pose`, before the camera sees them.
    #[must_use]
    pub const fn pose(mut self, pose: Matrix4) -> Self {
        self.pose = pose;
        self
    }

    /// States whether a run or a gesture is changing a pose or the camera;
    /// [`TransformMotion::AtRest`] by default (ADR-0425 §2).
    #[must_use]
    pub const fn motion(mut self, motion: TransformMotion) -> Self {
        self.motion = motion;
        self
    }

    fn space(&self) -> RenderSpace3d {
        RenderSpace3d::new(self.placements.clone())
            .with_perspective(self.perspective)
            .with_pose(self.pose)
            .with_motion(self.motion)
    }
}

impl RenderView for Space3d {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSpace3d;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> RenderSpace3d {
        self.space()
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        render_object: &mut RenderSpace3d,
    ) -> RenderUpdateImpact {
        render_object.set_space(self.space())
    }

    fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        self.children.iter().for_each(visitor);
    }
}

impl View for Space3d {
    flui_view::__adopt_element!(flui_view::element::RenderElement<Self>);

    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::render_variable(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }

    fn declared_at(&self) -> CreationSite {
        CreationSite::here()
    }
}
