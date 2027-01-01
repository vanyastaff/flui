//! How a native view's own draw is recorded (ADR-0577 §2): as a hole in the frame, through which the
//! system shows the view that lies under the surface.
//!
//! In a layer drawn aside a hole alone would not do: the pixels under the layer are in another
//! target, and one texture cannot say both how much of the page the layer hides and how much of the
//! view shows in it. Such a layer is recorded twice ([`GroupHalf`]), and its composite is what it
//! would be if the view were a picture in it.

use flui_foundation::NativeViewId;
use flui_foundation::geometry::{Matrix4, Rect, cover};
use flui_layer::{
    ClipEdges, DrawnView, EntryAddress, GridStep, Scene, ShownViews, TransformMotion,
};
use flui_painting::paint::{BlendMode, Paint};
use flui_painting::styling::{Color, OpaqueColor};
use flui_platform::native_view::NativeViewPlacement;

use super::FramePainter;
use crate::device::clear::ClearColor;
use crate::record::compositor::GroupHalf;
use crate::record::ctm::Ctm;
use crate::record::state_stack::device_edges;

/// The native views of the frame being recorded.
#[derive(Debug, Default)]
pub(crate) struct NativeViews {
    /// Those the surface shows. A view that is not among them leaves no hole.
    shown: ShownViews,
    /// Where each of them stands, back to front, on the pixels its hole takes.
    placed: Vec<NativeViewPlacement>,
    /// The entry of the scene being recorded, where that draws a view.
    drawing: Option<EntryAddress>,
    /// Whether a view is recorded as the opaque box it hides the page with
    /// ([`GroupHalf::Covered`]) and not as a hole.
    are_opaque: bool,
    /// What the next layer that is drawn aside is a half of.
    entering: Option<GroupHalf>,
    /// What a window that shows its backdrop has under the views; `None` for one with a page.
    backing: Option<OpaqueColor>,
}

impl NativeViews {
    /// Whether the layer at `at`, where it is drawn aside, is recorded in two halves: it has a view
    /// under it, and that is a hole.
    pub(crate) fn halve(&self, at: EntryAddress) -> bool {
        self.entering.is_none() && !self.are_opaque && self.shown.is_over_a_view(at)
    }

    /// Where each of them stands, back to front, as the window is told.
    pub(crate) fn placed(&self) -> &[NativeViewPlacement] {
        &self.placed
    }

    /// Whether the entry being recorded is the one that shows `view`, drawn over `dst` under
    /// `transform` of its own. A second drawing of the view elsewhere shows nothing of it.
    fn shows(&self, view: NativeViewId, dst: Rect<f64>, transform: &Matrix4) -> bool {
        self.shown.views().iter().any(|shown| {
            Some(shown.at) == self.drawing
                && (shown.view, shown.dst, shown.in_entry) == (view, dst, *transform)
        })
    }

    /// Takes the half the layer about to open is of the one the walk is at.
    pub(super) fn take_half(&mut self) -> Option<GroupHalf> {
        self.entering.take()
    }
}

/// Where `drawn` stands, the way to it being `steps`: on the pixels its hole takes, so that no
/// edge of the page shows between the two. `None` where the hole has no pixel.
///
/// On the device grid the hole's edges are whole pixels, and the view's box is brought onto them:
/// the same box, moved by less than a pixel, and stretched by less than one where its size is no
/// whole number of them. Off it, under a turn or a scale that is moving, the hole is where the
/// scene says, its edge antialiased. A clip is fitted as the painter fits it, and one that is not
/// leaves the outer pixels: the hole says how much of each.
fn stand(drawn: &DrawnView, steps: &[GridStep]) -> Option<NativeViewPlacement> {
    let mut ctm = Ctm::IDENTITY;
    let mut clip: Option<Rect<f64>> = None;
    for step in steps {
        match *step {
            GridStep::Map(map, motion) => {
                ctm.concat(&glam::DMat4::from_cols_array(&map.m), motion);
            }
            GridStep::Clip(rect, edges) => {
                let fitted = (edges == ClipEdges::Fitted)
                    .then(|| device_edges(&ctm, rect).ok())
                    .flatten();
                let pixels = fitted.map_or_else(
                    || cover(drawn_by(&ctm).transform_rect(&rect)),
                    |(_, edges)| edges,
                );
                clip = Some(match clip {
                    Some(outer) => outer.intersect(&pixels)?,
                    None => pixels,
                });
            }
            // A step this engine does not know puts what is under it on no grid it knows.
            _ => return None,
        }
    }
    // As a chunk is recorded (`FramePainter::record_settled`).
    let mut ctm = ctm.settled();
    ctm.concat(
        &glam::DMat4::from_cols_array(&drawn.in_entry.flattened().m),
        TransformMotion::AtRest,
    );
    let (box_on_screen, from_view) = if let Ok((_, edges)) = device_edges(&ctm, drawn.dst) {
        let stretched = Matrix4::scaling(
            edges.width() / drawn.dst.width(),
            edges.height() / drawn.dst.height(),
            1.0,
        );
        let corner = Matrix4::translation(edges.left(), edges.top(), 0.0);
        (edges, corner * stretched)
    } else {
        let from_drawing = drawn_by(&ctm);
        let corner = Matrix4::translation(drawn.dst.left(), drawn.dst.top(), 0.0);
        let covered = cover(from_drawing.transform_rect(&drawn.dst));
        (covered, from_drawing * corner)
    };
    let visible = match clip {
        Some(clip) => box_on_screen.intersect(&clip)?,
        None => box_on_screen,
    };
    (visible.width() > 0.0 && visible.height() > 0.0)
        .then(|| NativeViewPlacement::new(drawn.view, drawn.dst.size(), from_view, visible))
}

/// The matrix a draw under `ctm` is mapped by.
fn drawn_by(ctm: &Ctm) -> Matrix4 {
    Matrix4 {
        m: ctm.draw().to_cols_array(),
    }
}

impl FramePainter {
    /// Shows no native view from here on: how each frame that takes the painter starts.
    pub(crate) fn show_no_native_views(&mut self) {
        self.end_half();
        let views = &mut self.native_views;
        views.shown.clear();
        views.placed.clear();
        (views.drawing, views.backing) = (None, None);
    }

    /// Has the frame recorded next leave a hole for each native view `scene` shows at the frame's
    /// time that `is_shown` answers `true` for. The page of a popup shows none (ADR-0536).
    /// `clear` is what the frame begins with.
    pub(crate) fn show_native_views_of(
        &mut self,
        scene: &Scene,
        clear: ClearColor,
        mut is_shown: impl FnMut(&DrawnView) -> bool,
    ) {
        self.show_no_native_views();
        if scene.popup().is_some() || !scene.version().holds_native_views() {
            return;
        }
        let views = &mut self.native_views;
        scene
            .version()
            .native_views(self.track_time, &mut views.shown);
        views.shown.retain(|drawn, steps| {
            let placed = is_shown(drawn).then(|| stand(drawn, steps)).flatten();
            views.placed.extend(placed);
            placed.is_some()
        });
        views.backing = clear
            .shows_what_is_behind()
            .then(|| scene.background().opaque_color());
    }

    /// The native views of the frame.
    pub(crate) const fn native_views(&self) -> &NativeViews {
        &self.native_views
    }

    /// Has the views drawn from here on be those of the entry at `at`; `None` for one that draws
    /// none.
    pub(crate) fn draw_native_views_of(&mut self, at: Option<EntryAddress>) {
        self.native_views.drawing = at;
    }

    /// Has the next layer that is drawn aside open as `half` of the one the walk is at, and the
    /// views in it recorded so, until [`Self::end_half`].
    pub(crate) fn begin_half(&mut self, half: GroupHalf) {
        self.native_views.are_opaque = half == GroupHalf::Covered;
        self.native_views.entering = Some(half);
    }

    /// Records the views as holes again: only a layer with holes in it is halved.
    pub(crate) fn end_half(&mut self) {
        self.native_views.are_opaque = false;
        self.native_views.entering = None;
    }

    /// Fills the box of each native view with the background's opaque colour, under all the page
    /// draws, in a window that shows its backdrop. There is nothing there under a view's corner but
    /// the desktop, and the view would be whole behind it: this is what the hole's edge leaves of
    /// the page.
    pub(crate) fn back_native_views(&mut self) {
        let Some(color) = self.native_views.backing else {
            return;
        };
        for nth in 0..self.native_views.placed.len() {
            let visible = self.native_views.placed[nth].visible;
            self.draw_rect(visible, &Paint::fill(color.color()));
        }
    }

    /// Records the draw of `view` over `dst`, which `transform`, applied already, takes to the
    /// space of its entry: a hole, or the box it hides the page with; nothing for a view the frame
    /// does not show here.
    pub(crate) fn draw_native_view(
        &mut self,
        view: NativeViewId,
        dst: Rect<f64>,
        transform: &Matrix4,
    ) {
        let views = &self.native_views;
        if !views.shows(view, dst, transform) {
            return;
        }
        let mut paint = Paint::fill(Color::BLACK);
        if !views.are_opaque {
            paint.blend_mode = BlendMode::DstOut;
        }
        self.draw_rect(dst, &paint);
    }
}
