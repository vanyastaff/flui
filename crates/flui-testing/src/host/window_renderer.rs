//! The renderer behind a [`HeadlessSink`](super::HeadlessSink) of a window that is drawn
//! (ADR-0406 §5): it is handed the damage a runner's raster host hands its executor, so a
//! recording replayed after its content changed, or a damage that misses a changed pixel, shows
//! in the image it keeps.

use std::fmt;
use std::rc::Rc;

use flui_foundation::{RasterCounters, SurfaceGeneration};
use flui_layer::testing::{Present, RasterImage, RasterizeError, WindowFrame};
use flui_layer::{
    DamageRegion, FullReason, RasterBase, RedrawScratch, ScenePublication, SceneVersion,
    SurfaceKey, TextureUpdates,
};

/// Opens a renderer of a window of so many device pixels, one that has kept nothing.
#[derive(Clone)]
pub(crate) struct OpenRenderer(Rc<dyn Fn((u32, u32)) -> Result<Box<dyn Present>, RasterizeError>>);

impl OpenRenderer {
    pub(crate) fn new(
        open: impl Fn((u32, u32)) -> Result<Box<dyn Present>, RasterizeError> + 'static,
    ) -> Self {
        Self(Rc::new(open))
    }
}

impl fmt::Debug for OpenRenderer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("OpenRenderer").finish_non_exhaustive()
    }
}

/// A window's renderer and the rule of what it is asked to draw.
pub(super) struct WindowRenderer {
    open: OpenRenderer,
    /// The renderer of the surface it was opened for; `None` before the first frame, after a
    /// change of size and after a frame that did not draw.
    kept: Option<Box<dyn Present>>,
    /// The size the frames are drawn at and how often it changed.
    surface: SurfaceKey,
    base: RasterBase,
    scratch: RedrawScratch,
    /// The newest image of every external texture, which a renderer that kept nothing is given.
    textures: TextureUpdates,
    /// The frame presented last, drawn again when its textures come after it.
    last: Option<ScenePublication>,
    /// Why the frame presented last did not draw.
    refused: Option<String>,
}

impl fmt::Debug for WindowRenderer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WindowRenderer")
            .field("surface", &self.surface)
            .field("base", &self.base)
            .field("refused", &self.refused)
            .finish_non_exhaustive()
    }
}

impl WindowRenderer {
    pub(super) fn new(open: OpenRenderer) -> Self {
        Self {
            open,
            kept: None,
            surface: SurfaceKey::new((0, 0), SurfaceGeneration::ZERO),
            base: RasterBase::default(),
            scratch: RedrawScratch::default(),
            textures: TextureUpdates::default(),
            last: None,
            refused: None,
        }
    }

    /// Draws `publication` on a surface of `size` with the images of `updates`: what changed
    /// since the image kept, by the rule every host asks. Answers what the renderer did, `None`
    /// for a frame that did not draw.
    pub(super) fn present(
        &mut self,
        publication: &ScenePublication,
        size: (u32, u32),
        updates: &TextureUpdates,
    ) -> Option<RasterCounters> {
        if size != self.surface.size {
            self.surface = SurfaceKey::new(size, self.surface.generation.next());
            self.kept = None;
        }
        self.textures.merge(copy_of(updates));
        // A renderer that kept nothing holds no texture to release.
        self.textures.retired.clear();
        let drawn = if let Some(kept) = &mut self.kept {
            let damage = self.base.damage_for(
                publication,
                self.surface,
                updates.changed(),
                &mut self.scratch,
            );
            // Until the frame is drawn the image kept is of no version: a renderer that
            // refuses or unwinds leaves it so.
            self.base.forget();
            kept.present(WindowFrame::new(&publication.scene, damage, updates))
        } else {
            self.base.forget();
            whole(&self.open, size, &publication.scene, &self.textures).map(|(opened, counters)| {
                self.kept = Some(opened);
                counters
            })
        };
        self.last = Some(publication.clone());
        match drawn {
            Ok(counters) => {
                self.base.shown(publication.scene.id(), self.surface);
                self.refused = None;
                Some(counters)
            }
            Err(error) => {
                self.kept = None;
                self.refused = Some(error.to_string());
                None
            }
        }
    }

    /// Draws the frame presented last again with `updates`, which came after it: nothing but the
    /// textures changed.
    pub(super) fn present_textures(&mut self, updates: &TextureUpdates) {
        if let Some(mut last) = self.last.take() {
            last.base = Some(last.scene.id());
            last.damage = DamageRegion::Unchanged;
            let size = self.surface.size;
            let _ = self.present(&last, size, updates);
        }
    }

    /// The image the window's renderer keeps.
    pub(super) fn image(&self) -> Result<RasterImage, String> {
        match (&self.kept, &self.refused) {
            (Some(kept), _) => kept.kept().map_err(|error| error.to_string()),
            (None, Some(refused)) => Err(refused.clone()),
            (None, None) => Err("the window has presented no frame".to_owned()),
        }
    }

    /// `version` drawn whole by a renderer opened for it, at the size of the window's.
    pub(super) fn image_from_nothing(&self, version: &SceneVersion) -> Result<RasterImage, String> {
        whole(&self.open, self.surface.size, version, &self.textures)
            .and_then(|(opened, _)| opened.kept())
            .map_err(|error| error.to_string())
    }
}

/// A renderer opened now, with `version` drawn whole.
fn whole(
    open: &OpenRenderer,
    size: (u32, u32),
    version: &SceneVersion,
    textures: &TextureUpdates,
) -> Result<(Box<dyn Present>, RasterCounters), RasterizeError> {
    let mut opened = (open.0)(size)?;
    let full = DamageRegion::Full(FullReason::FirstFrame);
    let counters = opened.present(WindowFrame::new(version, full, textures))?;
    Ok((opened, counters))
}

/// The same images and retirements as `updates`, whose pixels both share.
fn copy_of(updates: &TextureUpdates) -> TextureUpdates {
    let mut copy = TextureUpdates::from_frames(updates.frames.clone());
    copy.surfaces.clone_from(&updates.surfaces);
    copy.retired.clone_from(&updates.retired);
    copy
}
