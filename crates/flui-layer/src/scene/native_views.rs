//! Where a version draws the native views of its window (ADR-0577 §4): read from an index of the
//! nodes that draw one, not by the walk that draws, which steps over what a frame's damage does
//! not touch.

use flui_foundation::NativeViewId;
use flui_foundation::geometry::{Matrix4, Rect};
use rustc_hash::FxHashSet;

use super::geometry::{Geometry, GridStep, PaintOrder};
use super::holders::Feature;
use super::version::{Address, EntryAddress, SceneVersion};
use crate::track::TrackTime;

/// Where a frame draws a native view ([`SceneVersion::native_views`]).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct DrawnView {
    /// The view.
    pub view: NativeViewId,
    /// The entry that draws it. Another that draws the same view shows nothing of it.
    pub at: EntryAddress,
    /// Its box in the space of its drawing, in logical pixels.
    pub dst: Rect<f64>,
    /// From that space to the one of the entry.
    pub in_entry: Matrix4,
    /// From the space of its drawing onto the surface, in device pixels.
    pub transform: Matrix4,
    /// The part of the surface the view may show in, in device pixels: its box there, cut by the
    /// rect of each clip above it. A rounded clip or a path cuts no more than its rect here: the
    /// hole the frame draws has its shape. It is never empty.
    pub visible: Rect<f64>,
    /// Where its steps start and end among those of the frame's views.
    steps: (usize, usize),
}

impl DrawnView {
    /// From the view's own space, whose origin is its top left corner, onto the surface, in device
    /// pixels, where the scene has it. What draws the scene stands the view on the pixels of its
    /// hole, up to one from there ([`ShownViews::steps`]).
    #[must_use]
    pub fn from_view(&self) -> Matrix4 {
        self.transform * Matrix4::translation(self.dst.left(), self.dst.top(), 0.0)
    }
}

/// The native views a scene shows at one time ([`SceneVersion::native_views`]), reused from frame to
/// frame.
#[derive(Debug, Clone, Default)]
pub struct ShownViews {
    views: Vec<DrawnView>,
    steps: Vec<GridStep>,
    over: FxHashSet<EntryAddress>,
}

impl ShownViews {
    /// The views, back to front.
    #[must_use]
    pub fn views(&self) -> &[DrawnView] {
        &self.views
    }

    /// The way from the surface to the entry that draws `drawn`, one of [`Self::views`], outermost
    /// first: what tells which device pixels its edges are drawn on.
    #[must_use]
    pub fn steps(&self, drawn: &DrawnView) -> &[GridStep] {
        self.steps.get(drawn.steps.0..drawn.steps.1).unwrap_or(&[])
    }

    /// Whether the effect at `at` has a view under it: a layer that draws its content aside
    /// then keeps apart what is the interface's and what is the view's.
    #[must_use]
    pub fn is_over_a_view(&self, at: EntryAddress) -> bool {
        self.over.contains(&at)
    }

    /// Leaves the views `is_shown` answers `true` for, given each with its [`Self::steps`].
    pub fn retain(&mut self, mut is_shown: impl FnMut(&DrawnView, &[GridStep]) -> bool) {
        let steps = &self.steps;
        self.views.retain(|drawn| {
            let of_it = steps.get(drawn.steps.0..drawn.steps.1).unwrap_or(&[]);
            is_shown(drawn, of_it)
        });
        if self.views.is_empty() {
            self.over.clear();
        }
    }

    /// Leaves none, and keeps the room they took.
    pub fn clear(&mut self) {
        self.views.clear();
        self.steps.clear();
        self.over.clear();
    }
}

impl SceneVersion {
    /// Whether the version draws a native view, attached or not: what its surface keeps alpha
    /// for. It costs nothing in a version that holds none.
    #[must_use]
    pub fn holds_native_views(&self) -> bool {
        self.inner()
            .holders
            .of(Feature::NativeView)
            .next()
            .is_some()
    }

    /// Writes into `out` every native view the scene shows at `at`, in place of what it held.
    ///
    /// Left out is a view no slot reaches, one its clips leave nothing of, and one whose pixels
    /// a layer above takes elsewhere or changes: a perspective, a filter, a shader's mask, a mesh
    /// or a popup, which no view of the system can follow. A view drawn twice is shown where it is
    /// painted last.
    pub fn native_views(&self, at: TrackTime, out: &mut ShownViews) {
        out.clear();
        let geometry = Geometry::shown(self.inner()).at(at);
        let mut found: Vec<(PaintOrder, usize, DrawnView)> = Vec::new();
        for node in self.inner().holders.of(Feature::NativeView) {
            for (nth, (entry, drawn)) in geometry.record(node).content().native_views().enumerate()
            {
                let Some(drawn_in) = geometry.drawn_in_place(Address { node, entry }) else {
                    continue;
                };
                if drawn.transform.has_perspective_row() {
                    continue;
                }
                let placed = drawn_in.placement;
                let transform = placed.transform * drawn.transform;
                let on_surface = transform.transform_rect(&drawn.dst);
                let visible = match placed.clip {
                    Some(clip) => on_surface.intersect(&clip),
                    None => Some(on_surface),
                };
                let Some(visible) = visible.filter(|visible| {
                    visible.is_finite() && visible.width() > 0.0 && visible.height() > 0.0
                }) else {
                    continue;
                };
                let under = drawn_in.under.iter().map(|&at| self.address(at));
                out.over.extend(under);
                let first = out.steps.len();
                out.steps.extend(drawn_in.steps);
                found.push((
                    drawn_in.order,
                    nth,
                    DrawnView {
                        view: drawn.view,
                        at: self.address(Address { node, entry }),
                        dst: drawn.dst,
                        in_entry: drawn.transform,
                        transform,
                        visible,
                        steps: (first, out.steps.len()),
                    },
                ));
            }
        }
        found.sort_by(|(a, nth_a, _), (b, nth_b, _)| (a, nth_a).cmp(&(b, nth_b)));
        for (index, (.., drawn)) in found.iter().enumerate() {
            let again = found[index + 1..]
                .iter()
                .any(|(.., later)| later.view == drawn.view);
            if !again {
                out.views.push(*drawn);
            }
        }
    }
}
