//! The space under an effect, for what a filter in it reads and writes: the map to the pixels it is
//! drawn in, and the way from those to the surface.

use flui_foundation::geometry::{Matrix4, Rect};
use flui_painting::DamageExtent;
use flui_painting::paint::ImageFilter;
use smallvec::SmallVec;

use super::Geometry;
use super::camera::Camera;
use super::chain::swept;
use super::links::{Link, Links};
use super::reach::{Reach, clipped, filtered, mapped, pixels_of};
use crate::damage::sweep::Sweep;
use crate::scene::version::Address;

/// The space under an effect, as the surface sees it.
#[derive(Debug, Clone)]
pub(crate) struct EffectSpace<'v> {
    /// The map to the pixels it is drawn in: the surface's, or those of the innermost picture a
    /// camera shows. The tracks above the effect are at the reader's time, or at the place their
    /// sweeps are told from for one that reads them at any.
    pub(crate) ctm: Matrix4,
    /// How far what the space draws can stand in that picture from where `ctm` puts it, in its
    /// pixels: its grid ([`FLAT_GRID`](super::camera::FLAT_GRID)) and what the moving translations
    /// in it carry; 0 on the surface.
    grid: f64,
    /// The steps from there to the surface, outermost first.
    outward: SmallVec<[Outward<'v>; 1]>,
}

/// A step between the pixels an effect is drawn in and the surface. The last four stand only
/// around a camera.
#[derive(Debug, Clone, Copy)]
enum Outward<'v> {
    /// A track above takes it this way, for a reader at any time; `None` for a motion with no
    /// bound there.
    Swept(Option<Sweep>),
    /// Drawn flat, and shown through this camera.
    Camera(Camera),
    /// Cut by this rect, which stands up to this far from its place.
    Clip(Reach, f64),
    /// Drawn in parts that stand over this rect, each of which asks for a picture of its own.
    Parts(Reach),
    /// Composited over this rect alone.
    Extent(Reach),
    /// Sent elsewhere by this filter, under the map of its space.
    Filter(&'v ImageFilter, Matrix4),
}

impl EffectSpace<'_> {
    /// Where a frame of `surface` device pixels has to be drawn again to draw `drawn`, a rect of the
    /// pixels the space is drawn in, as a full frame does; `None` where the surface shows none of it.
    ///
    /// The picture a camera shows is drawn as far as the box over what is asked of the pixels
    /// around it: more of it than those show, where the camera turns the card. So a filter near the
    /// edge of what shows reads ink that is seen nowhere, and how far that ink goes follows from
    /// the whole of what the clips and the surface leave of the card. Where `drawn` reaches past
    /// one of them, all of it is asked for.
    pub(crate) fn shows(&self, drawn: Rect<f64>, surface: (u32, u32)) -> Option<DamageExtent> {
        let mut out = Reach::Rect(drawn).spread(self.grid);
        let mut through_a_camera = false;
        for step in self.outward.iter().rev() {
            out = match *step {
                Outward::Swept(sweep) => swept(out, sweep),
                Outward::Camera(camera) => {
                    through_a_camera = true;
                    camera.shows(out)
                }
                Outward::Clip(clip, loose) => all_or_inside(out, clip, loose),
                Outward::Parts(over) => out.union(over),
                Outward::Extent(extent) if !lies_inside(out, extent) => out.union(extent),
                Outward::Extent(_) => out,
                Outward::Filter(filter, ref ctm) => filtered(filter, out, ctm),
            };
        }
        if through_a_camera {
            let (width, height) = surface;
            let surface = Rect::from_ltrb(0.0, 0.0, f64::from(width), f64::from(height));
            out = all_or_inside(out, Reach::rect(surface), 0.0);
        }
        match out {
            Reach::Nothing => None,
            Reach::Rect(rect) => Some(DamageExtent::Bounded(rect)),
            Reach::Unbounded | Reach::NonFinite => Some(DamageExtent::Unbounded),
        }
    }
}

/// `out` where it lies inside `clip` wherever that stands up to `loose` from its place, all that
/// `clip` leaves where it reaches past it, and nothing where the two do not meet.
fn all_or_inside(out: Reach, clip: Reach, loose: f64) -> Reach {
    let widest = clip.spread(loose);
    if lies_inside(out, clip.spread(-loose)) {
        out
    } else {
        match clipped(out, widest) {
            Reach::Rect(_) => widest,
            other => other,
        }
    }
}

fn lies_inside(inner: Reach, outer: Reach) -> bool {
    match (inner, outer) {
        (Reach::Nothing, _) | (Reach::Rect(_), Reach::Unbounded) => true,
        (Reach::Rect(inner), Reach::Rect(outer)) => outer.contains_rect(&inner),
        _ => false,
    }
}

impl<'v> Geometry<'v> {
    /// The space under the effect at `at`, its own map applied; `None` when nothing there is drawn.
    pub(crate) fn effect_space(self, at: Address) -> Option<EffectSpace<'v>> {
        let mut links = Links::new();
        self.node_links(at.node, &mut links, 0).ok()?;
        self.content_links(at.node, at.entry, &mut links, 0);
        if let Some(layer) = self.record(at.node).content().effect_layer(at.entry) {
            self.effect_links(layer, at, &mut links, 0);
        }
        // The steps inside the innermost camera cut and send what is drawn in one picture, which a
        // closure reads there as it reads the surface where there is none.
        let mut cameras = (links.steps().iter())
            .filter(|link| links.is_camera(link))
            .count();
        let mut ctm = Matrix4::IDENTITY;
        let mut carried = 0.0;
        let mut in_a_picture = false;
        let mut outward = SmallVec::new();
        for (at, link) in links.steps().iter().enumerate() {
            let around_a_camera = cameras > 0;
            if around_a_camera {
                let parts = links.parts_inside(at);
                outward
                    .extend(parts.map(|over| Outward::Parts(mapped(&ctm, over).spread(carried))));
            }
            match *link {
                Link::Popup(_) | Link::Hidden => return None,
                Link::Swept(motion) => outward.push(Outward::Swept(motion.under(&ctm))),
                Link::Clip(clip, _) if around_a_camera => {
                    outward.push(Outward::Clip(pixels_of(mapped(&ctm, clip)), carried));
                }
                Link::Extent(rect) if around_a_camera => {
                    outward.push(Outward::Extent(mapped(&ctm, rect).spread(carried)));
                }
                Link::Filter(filter, _) if around_a_camera => {
                    outward.push(Outward::Filter(filter, ctm));
                }
                _ => {
                    if let Some(camera) = links.enter(link, &mut ctm, &mut carried) {
                        cameras -= 1;
                        in_a_picture = true;
                        outward.push(Outward::Camera(camera));
                    }
                }
            }
        }
        let grid = if in_a_picture { carried } else { 0.0 };
        (ctm.m.iter().all(|cell| cell.is_finite())).then_some(EffectSpace { ctm, grid, outward })
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::Point;

    use super::*;

    const SURFACE: (u32, u32) = (300, 300);

    fn space<'v>(outward: &[Outward<'v>]) -> EffectSpace<'v> {
        EffectSpace {
            ctm: Matrix4::IDENTITY,
            grid: 0.0,
            outward: outward.iter().copied().collect(),
        }
    }

    /// Two motions over one effect compose inside out: what the inner one sweeps is what the outer
    /// one moves. A motion with no bound leaves the effect none.
    #[test]
    fn what_two_motions_show_is_what_the_outer_one_makes_of_the_inner() {
        let drawn = Rect::from_ltrb(198.0, 198.0, 222.0, 222.0);
        let outer = Outward::Swept(Some(Sweep::Toward(Point::new(150.0, 150.0))));
        let inner = Outward::Swept(Some(Sweep::Offsets(Rect::from_ltrb(0.0, 0.0, 60.0, 0.0))));
        // The ink slides to x = 282, is mirrored about the centre by the scale, and takes the
        // three pixels a scale's box is loose by.
        let swept = Rect::from_ltrb(15.0, 75.0, 285.0, 225.0);
        assert_eq!(
            space(&[outer, inner]).shows(drawn, SURFACE),
            Some(DamageExtent::Bounded(swept))
        );
        assert_eq!(
            space(&[Outward::Swept(None)]).shows(drawn, SURFACE),
            Some(DamageExtent::Unbounded)
        );
    }

    /// What a camera shows is taken by the motion of the card, and what lies behind the camera is
    /// shown nowhere.
    #[test]
    fn a_motion_takes_what_a_camera_shows() {
        let drawn = Rect::from_ltrb(10.0, 10.0, 20.0, 30.0);
        // Its `w` divides the plane: the card shows twice as large.
        let dividing_by = |w: f64| {
            let mut layer = Matrix4::IDENTITY;
            layer.m[15] = w;
            Outward::Camera(Camera::of(&Matrix4::IDENTITY, &layer, 0.0))
        };
        let slides = Outward::Swept(Some(Sweep::Offsets(Rect::from_ltrb(0.0, 0.0, 60.0, 0.0))));
        let mut on_a_card = space(&[slides, dividing_by(0.5)]);
        assert_eq!(
            on_a_card.shows(drawn, SURFACE),
            Some(DamageExtent::Bounded(Rect::from_ltrb(
                17.0, 17.0, 103.0, 63.0
            )))
        );
        // The pixel its picture's grid may stand off is one twice as large too.
        on_a_card.grid = 1.0;
        assert_eq!(
            on_a_card.shows(drawn, SURFACE),
            Some(DamageExtent::Bounded(Rect::from_ltrb(
                15.0, 15.0, 105.0, 65.0
            )))
        );
        assert_eq!(space(&[dividing_by(-1.0)]).shows(drawn, SURFACE), None);
    }

    /// The picture of a card is drawn as far as its box over what is asked of it, so what reaches
    /// past a clip around the camera, or past the surface, asks for all that is left inside.
    #[test]
    fn what_reaches_past_what_shows_of_a_card_takes_all_that_shows() {
        let card = Outward::Camera(Camera::of(
            &Matrix4::IDENTITY,
            &{
                let mut layer = Matrix4::IDENTITY;
                layer.m[15] = 0.5;
                layer
            },
            0.0,
        ));
        let rect = Rect::from_ltrb;
        let bounded = |rect| Some(DamageExtent::Bounded(rect));
        let clip = |loose| Outward::Clip(Reach::Rect(rect(9.0, 10.0, 100.0, 90.0)), loose);
        let parts = Outward::Parts(Reach::Rect(rect(30.0, 5.0, 80.0, 25.0)));
        let mask = Outward::Extent(Reach::Rect(rect(40.0, 40.0, 60.0, 60.0)));
        let (inside, past) = (rect(10.0, 10.0, 20.0, 30.0), rect(10.0, -4.0, 20.0, 30.0));
        let shown = rect(17.0, 17.0, 43.0, 63.0);
        let surface = rect(0.0, 0.0, 300.0, 300.0);
        for (name, outward, drawn, expected) in [
            ("on the surface", &[card][..], inside, bounded(shown)),
            ("past the surface", &[card], past, bounded(surface)),
            ("outside it", &[card], rect(200.0, 0.0, 210.0, 9.0), None),
            ("in a clip", &[clip(0.0), card], inside, bounded(shown)),
            (
                "past a clip",
                &[clip(0.0), card],
                past,
                bounded(rect(9.0, 10.0, 100.0, 90.0)),
            ),
            (
                "in a clip that may stand elsewhere",
                &[clip(8.0), card],
                inside,
                bounded(rect(1.0, 2.0, 108.0, 98.0)),
            ),
            (
                "past a mask",
                &[mask, card],
                inside,
                bounded(rect(17.0, 17.0, 60.0, 63.0)),
            ),
            (
                "drawn in parts",
                &[parts, card],
                inside,
                bounded(rect(17.0, 5.0, 80.0, 63.0)),
            ),
            ("in a mask", &[mask], rect(45.0, 45.0, 50.0, 50.0), {
                bounded(rect(45.0, 45.0, 50.0, 50.0))
            }),
        ] {
            assert_eq!(space(outward).shows(drawn, SURFACE), expected, "{name}");
        }
    }
}
