//! How far a laid-out text reaches where it is drawn, told without collecting its glyphs.

use flui_foundation::geometry::{Offset, Rect, Size};

use crate::canvas::Outline;
use crate::display_list::{BlurSigma, paragraph_box, paragraph_extent, paragraph_shadow_extent};
use crate::parley_text::ParagraphLayout;

/// The box a text is laid out in and the one its glyphs ink within, from its top-left.
#[derive(Clone, Copy, Debug)]
pub(super) struct Footprint {
    size: Size<f64>,
    /// `None` where a face gave no bounds to take it from.
    ink: Option<Rect<f64>>,
}

impl Footprint {
    /// What the painting of `layout` says of itself, read off its lines.
    pub(super) fn of(layout: &ParagraphLayout) -> Self {
        Self {
            size: layout.painted_size(),
            ink: layout.ink(),
        }
    }

    /// The footprint of a text whose painting has its lines `by` further down its box
    /// ([`ShapedParagraph::lowered`](crate::ShapedParagraph::lowered)).
    pub(super) fn lowered(self, by: f32) -> Self {
        let far = f64::from(by);
        Self {
            size: Size::new(self.size.width, self.size.height + far),
            ink: self
                .ink
                .map(|ink| ink.translate_offset(Offset::new(0.0, far))),
        }
    }

    /// What the glyphs take, drawn at `offset`; `None` where a canvas refuses them.
    pub(super) fn glyphs_at(self, offset: Offset<f64>) -> Option<Outline> {
        offset.is_finite().then(|| Outline {
            bounds: paragraph_box(self.size, offset),
            extent: paragraph_extent(self.size, self.ink, offset),
        })
    }

    /// What the shadow every glyph casts takes, drawn at `offset` and blurred by `sigma`; `None`
    /// where a canvas refuses it.
    pub(super) fn shadow_at(self, offset: Offset<f64>, sigma: BlurSigma) -> Option<Outline> {
        offset.is_finite().then(|| Outline {
            bounds: paragraph_box(self.size, offset),
            extent: paragraph_shadow_extent(self.size, self.ink, offset, sigma),
        })
    }
}
