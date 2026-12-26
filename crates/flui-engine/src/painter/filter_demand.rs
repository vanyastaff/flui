//! How much of its input a filter is drawn from (ADR-0447 §5).

use flui_foundation::geometry::Rect;

use crate::{error::GeometryError, record::command_ir::ImageFilterPass};

/// What a frame shows of a filter's output, or asks of the input of one of its passes.
///
/// Read from the last pass back to the first, a kernel asks for its reach more than the pass after
/// it does, and a transform for the place its output comes from. A kernel's lengths scale with its
/// content, so under a zoom a chain of them asks for more than any texture holds.
/// [`Self::held_to_a_texture`] then cuts what a pass reads, and never what the viewport shows of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct FilterDemand {
    /// What is asked for, in root pixels.
    pub(super) shown: Rect<f64>,
    /// Where the transforms alone put the whole viewport, whatever clips and damage leave of it and
    /// however far the kernels reach.
    core: Rect<f64>,
}

impl FilterDemand {
    /// All of `viewport`.
    pub(super) fn of_viewport(viewport: Rect<f64>) -> Self {
        Self {
            shown: viewport,
            core: viewport,
        }
    }

    /// Where the transforms alone put the whole viewport.
    pub(super) fn whole(self) -> Rect<f64> {
        self.core
    }

    /// The part of it inside `rect`, or `None` where nothing is left.
    pub(super) fn within(self, rect: Rect<f64>) -> Option<Self> {
        let shown = self
            .shown
            .intersect(&rect)
            .filter(|rect| !rect.is_empty())?;
        Some(Self { shown, ..self })
    }

    /// Whether the transforms alone put any of the viewport inside `rect`.
    pub(super) fn asks_for(&self, rect: Rect<f64>) -> bool {
        self.core
            .intersect(&rect)
            .is_some_and(|both| !both.is_empty())
    }

    /// It and `rect`, which its input tiles whatever is asked for.
    pub(super) fn with(self, rect: Rect<f64>) -> Self {
        Self {
            shown: self.shown.union(&rect),
            ..self
        }
    }

    /// What `pass` asks of its input to draw it.
    pub(super) fn before(self, pass: &ImageFilterPass) -> Result<Self, GeometryError> {
        let shown = pass.required_input(self.shown)?;
        let core = match pass {
            ImageFilterPass::Resample { .. } | ImageFilterPass::Projective(_) => {
                pass.required_input(self.core)?
            }
            ImageFilterPass::Blur { .. }
            | ImageFilterPass::Morph { .. }
            | ImageFilterPass::Program(_)
            | ImageFilterPass::ColorMatrix(_)
            | ImageFilterPass::Lut(_) => self.core,
        };
        Ok(Self { shown, core })
    }

    /// `read`, the part of its input a pass is drawn from, cut along each axis where it is longer
    /// than the `limit` texels a side of a texture has.
    ///
    /// The cut leaves the texels around the middle of what the transforms alone ask for, which
    /// neither a clip nor the damage nor the content moves, so all the passes that share a frame are
    /// cut in one place. Past it a kernel reads what it reads past its content, and a tiled blur
    /// tiles what is left. Along an axis where
    /// the transforms alone ask for more than a texture holds nothing is cut: the cut would end the
    /// content inside the viewport, and a frame past the limit is refused.
    pub(super) fn held_to_a_texture(self, read: Rect<f64>, limit: u32) -> Rect<f64> {
        let limit = f64::from(limit);
        // A filter's frame has its corner on even pixels.
        let texels = |(start, end): (f64, f64)| ((start / 2.0).floor() * 2.0, end.ceil());
        let along = |read: (f64, f64), core: (f64, f64)| {
            let (start, end) = texels(read);
            let (core_start, core_end) = texels(core);
            if end - start <= limit || core_end - core_start > limit {
                return read;
            }
            let middle = f64::midpoint(core_start, core_end);
            let window = (((middle - limit / 2.0) / 2.0).ceil() * 2.0).min(core_start);
            (read.0.max(window), read.1.min(window + limit))
        };
        let (left, right) = along(
            (read.left(), read.right()),
            (self.core.left(), self.core.right()),
        );
        let (top, bottom) = along(
            (read.top(), read.bottom()),
            (self.core.top(), self.core.bottom()),
        );
        if left < right && top < bottom {
            Rect::from_ltrb(left, top, right, bottom)
        } else {
            Rect::ZERO
        }
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::Rect;
    use flui_painting::paint::TileMode;

    use super::FilterDemand;
    use crate::record::{command_ir::ImageFilterPass, resample::ResampleFilter};

    const VIEWPORT: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 2400.0, 1000.0);

    fn blur(sigma: f32) -> ImageFilterPass {
        ImageFilterPass::Blur {
            sigma_x: sigma,
            sigma_y: sigma,
            correlation: 0.0,
            tile_mode: TileMode::Decal,
        }
    }

    /// Draws `scale` pixels of its input in one, along x.
    fn shrink(scale: f64) -> ImageFilterPass {
        ImageFilterPass::Resample {
            map: glam::DAffine2::from_scale(glam::DVec2::new(scale, 1.0)),
            filter: ResampleFilter::Nearest,
        }
    }

    /// What `passes` ask of their input for `shown` of `viewport`.
    fn demand(viewport: Rect<f64>, shown: Rect<f64>, passes: &[ImageFilterPass]) -> FilterDemand {
        let demand = FilterDemand::of_viewport(viewport)
            .within(shown)
            .expect("shown lies in the viewport");
        passes
            .iter()
            .rev()
            .try_fold(demand, FilterDemand::before)
            .expect("a finite chain")
    }

    /// The part of `demand` that is read of content without an end.
    fn read(demand: FilterDemand, limit: u32) -> Rect<f64> {
        demand.held_to_a_texture(demand.shown, limit)
    }

    /// What fits a texture is read whole. Past it the reach of the kernels is cut and the viewport
    /// is not, one as long as a texture and one of odd sides included.
    #[test]
    fn a_chain_of_kernels_reads_no_more_than_a_texture_holds() {
        let reach = f64::from(blur(400.0).support_radius().expect("a finite kernel").0);
        let three = [blur(400.0), blur(400.0), blur(400.0)];
        let three = demand(VIEWPORT, VIEWPORT, &three);
        assert_eq!(read(three, 16_384), VIEWPORT.expand(3.0 * reach));
        assert_eq!(read(three, 4096), VIEWPORT.inflate(848.0, 1548.0));
        assert_eq!(read(three, 2400), VIEWPORT.inflate(0.0, 700.0));
        for (limit, side) in [(4096_u32, 2401.0), (2402, 2401.0), (2401, 2401.0)] {
            let viewport = Rect::from_ltrb(0.0, 0.0, side, side);
            let read = read(demand(viewport, viewport, &[blur(540.0)]), limit);
            assert!(read.contains_rect(&viewport), "{limit}: {read:?}");
            assert!(read.width() <= f64::from(limit), "{limit}: {read:?}");
            assert_eq!(read.left() % 2.0, 0.0, "{limit}: {read:?}");
        }
    }

    /// Kernels before and after a shrink are cut around what the shrink shows, and where a shrink
    /// shows more than a texture holds nothing is cut.
    #[test]
    fn a_cut_leaves_what_a_transform_shows() {
        let shown = Rect::from_ltrb(0.0, 0.0, 7200.0, 1000.0);
        for passes in [
            &[blur(400.0), shrink(3.0)][..],
            &[shrink(3.0), blur(400.0)],
            &[blur(100.0), shrink(3.0), blur(300.0)],
        ] {
            let demand = demand(VIEWPORT, VIEWPORT, passes);
            assert!(demand.shown.width() > 8192.0, "{passes:?}");
            let held = read(demand, 8192);
            assert!(held.contains_rect(&shown), "{passes:?}: {held:?}");
            assert!(held.width() <= 8192.0, "{passes:?}: {held:?}");
            assert_eq!(
                read(demand, 7000).width(),
                demand.shown.width(),
                "{passes:?}"
            );
        }
    }

    /// Content that a texture holds is read whole, wherever it lies and however far the kernels
    /// reach.
    #[test]
    fn content_that_fits_a_texture_is_not_cut() {
        let far = Rect::from_ltrb(3000.0, 0.0, 4000.0, 1000.0);
        let demand = demand(VIEWPORT, VIEWPORT, &[blur(540.0), blur(540.0)]);
        assert_eq!(demand.held_to_a_texture(far, 2600), far);
    }

    /// The cut of a partial frame is where a full frame's is.
    #[test]
    fn a_part_of_the_viewport_is_cut_where_all_of_it_is() {
        let three = [blur(540.0), blur(540.0), blur(540.0)];
        let full = read(demand(VIEWPORT, VIEWPORT, &three), 4096);
        for (left, right) in [(0.0, 10.0), (1200.0, 1201.0), (2390.0, 2400.0)] {
            let part = Rect::from_ltrb(left, 0.0, right, 1000.0);
            let part = read(demand(VIEWPORT, part, &three), 4096);
            assert_eq!(part, full, "{left}..{right}");
        }
    }
}
