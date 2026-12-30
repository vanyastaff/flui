//! The pixels a chunk's glyphs are recorded over when it is captured (ADR-0562).
//!
//! A chunk may hold one text many screens long. Recording all of it costs every frame that
//! splices the recording a test for each glyph, and memory for each, however little of it shows.
//! So a capture leaves out the glyphs outside a window around the target, and the recording is
//! spliced while the pixels it can change lie inside that window. The window moves with the
//! chunk, so a scroll records again once it has gone through the margin.

use crate::pixel_space::RootRect;
use crate::record::batches::ParagraphDrawn;
use crate::record::command_ir::ScissorRect;

/// How much of the target's width and height lies on each side of the target in a window: one
/// over this. A larger margin records less often under a scroll and splices more glyphs on every
/// frame between.
const MARGIN: u32 = 2;

/// The window a chunk is being captured in, and whether it may have left a glyph out.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CaptureWindow {
    /// `None` keeps every glyph.
    pixels: Option<RootRect>,
    /// The pixels the chunk could change where it was entered.
    entry: ScissorRect,
    left_out: bool,
}

impl CaptureWindow {
    /// The window of a chunk that can change the pixels `shown` in a target of `size`: both of them
    /// with a margin around. `None` keeps every glyph: such a chunk
    /// stands in a layer whose filter goes by all its content.
    pub(crate) fn around(size: (u32, u32), shown: ScissorRect) -> Self {
        let pixels = shown.map(|shown| {
            let target = RootRect::new(0, 0, size.0, size.1);
            let around = if shown.is_empty() {
                target
            } else {
                target.enclosing(shown)
            };
            around.grown(size.0 / MARGIN, size.1 / MARGIN)
        });
        Self {
            pixels,
            entry: shown,
            left_out: false,
        }
    }

    /// The pixels a glyph that can change `shown` is left out outside of: a pixel more than the
    /// window on each side, since a glyph off the device grid may round into it as the recording
    /// moves. Under a scissor of the chunk's own, or in a layer it opened, that one: such a chunk is
    /// not kept, and a filter may bring in what lies outside the window.
    pub(crate) fn cull(&self, shown: ScissorRect) -> ScissorRect {
        if shown == self.entry {
            self.pixels.map(|pixels| pixels.grown(1, 1))
        } else {
            shown
        }
    }

    /// Notes a paragraph recorded under [`cull`](Self::cull).
    pub(crate) fn note(&mut self, drawn: ParagraphDrawn) {
        self.left_out |= drawn == ParagraphDrawn::Part;
    }

    /// The pixels past which the recording may lack a glyph, or `None` when it lacks none.
    pub(super) fn limit(&self) -> Option<RootRect> {
        self.pixels.filter(|_| self.left_out)
    }
}

#[cfg(test)]
mod tests {
    use super::CaptureWindow;
    use crate::pixel_space::RootRect;
    use crate::record::batches::ParagraphDrawn;

    /// The window holds the target and the pixels that show, with half the target on each side. In a
    /// layer whose filter goes by all its content (`None`) there is none, and a draw under a scissor of the chunk's own, or in a layer it
    /// opened, is culled by that one.
    #[test]
    fn a_window_stands_around_the_target_and_the_scissor() {
        let part = RootRect::new(10, 20, 30, 40);
        let window = CaptureWindow::around((100, 80), Some(part));
        let around = Some(RootRect::new(-51, -41, 202, 162));
        assert_eq!(window.cull(Some(part)), around);
        assert_eq!(window.cull(None), None, "in a layer the chunk opened");
        let own = Some(RootRect::new(0, 0, 5, 5));
        assert_eq!(window.cull(own), own, "under a clip of the chunk's own");

        let taller = RootRect::new(0, -500, 100, 1000);
        let window = CaptureWindow::around((100, 80), Some(taller));
        let around = Some(RootRect::new(-51, -541, 202, 1082));
        assert_eq!(window.cull(Some(taller)), around);

        let empty = RootRect::new(500, 500, 0, 0);
        let window = CaptureWindow::around((100, 80), Some(empty));
        let around = Some(RootRect::new(-51, -41, 202, 162));
        assert_eq!(window.cull(Some(empty)), around, "nothing shows");

        let mut whole = CaptureWindow::around((100, 80), None);
        assert_eq!(whole.cull(None), None);
        whole.note(ParagraphDrawn::Part);
        assert_eq!(whole.limit(), None);
    }

    /// A recording is held to its window only once a paragraph was cut by it.
    #[test]
    fn a_window_that_cut_nothing_limits_nothing() {
        let part = RootRect::new(0, 0, 100, 80);
        let mut window = CaptureWindow::around((100, 80), Some(part));
        window.note(ParagraphDrawn::Whole);
        assert_eq!(window.limit(), None);
        window.note(ParagraphDrawn::Part);
        window.note(ParagraphDrawn::Whole);
        assert_eq!(window.limit(), Some(RootRect::new(-50, -40, 200, 160)));
    }
}
