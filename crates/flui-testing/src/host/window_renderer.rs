//! The renderer behind a [`HeadlessSink`](super::HeadlessSink) of a window that is drawn
//! (ADR-0406 §5): it is handed the damage a runner's raster host hands its executor, so a
//! recording replayed after its content changed, or a damage that misses a changed pixel, shows
//! in the image it keeps.

use std::fmt;
use std::rc::Rc;

use flui_foundation::{RasterCounters, SurfaceGeneration};
use flui_layer::testing::{Present, RasterAdapter, RasterImage, RasterizeError, WindowFrame};
use flui_layer::{
    DamageBaseline, DamageRegion, FullReason, RedrawScratch, ScenePublication, SceneVersion,
    SurfaceKey, TextureUpdates,
};

/// Answers a renderer of a window of so many device pixels.
type Open = dyn Fn((u32, u32)) -> Result<Box<dyn Present>, RasterizeError>;

/// Opens a renderer of a window of so many device pixels, one that has kept nothing.
#[derive(Clone)]
pub(crate) struct OpenRenderer(Rc<Open>);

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

/// What a renderer that kept nothing has to draw.
const WHOLE: DamageRegion = DamageRegion::Full(FullReason::FirstFrame);

/// A window's renderer and the rule of what it is asked to draw.
pub(super) struct WindowRenderer {
    open: OpenRenderer,
    /// The renderer of the surface it was opened for; `None` before the first frame, after a
    /// change of size and after a frame that did not draw.
    kept: Option<Box<dyn Present>>,
    /// The size the frames are drawn at and how often it changed.
    surface: SurfaceKey,
    base: DamageBaseline,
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
            base: DamageBaseline::default(),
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
        // Taken for the call and put back once the frame is drawn, so one that is refused or
        // unwinds is never drawn over; the refusal stands until then too.
        let kept = self.kept.take();
        let is_resized = size != self.surface.size;
        if is_resized {
            self.surface = SurfaceKey::new(size, self.surface.generation.next());
        }
        self.textures.merge(updates.clone());
        // A renderer that kept nothing holds no texture to release.
        self.textures.retired.clear();
        self.last = Some(publication.clone());
        self.refused = Some("the renderer panicked in the frame".to_owned());
        // The renderer of another size goes here, once the state is whole: its drop may panic.
        let kept = kept.filter(|_| !is_resized);
        let drawn = if let Some(mut kept) = kept {
            let damage = self.base.damage_for(
                publication,
                self.surface,
                updates.changed(),
                &mut self.scratch,
            );
            kept.present(WindowFrame::new(&publication.scene, damage, updates))
                .map(|counters| (kept, counters))
        } else {
            whole(&self.open, size, &publication.scene, &self.textures)
        };
        match drawn {
            Ok((kept, counters)) => {
                self.kept = Some(kept);
                self.base.set_shown(publication.scene.id(), self.surface);
                self.refused = None;
                Some(counters)
            }
            Err(error) => {
                self.refused = Some(error.to_string());
                None
            }
        }
    }

    /// Draws the frame presented last again with `updates`, which came after it: nothing but the
    /// textures changed. What it cost joins no report: the frame it belongs to has settled.
    pub(super) fn present_textures(&mut self, updates: &TextureUpdates) {
        if let Some(mut last) = self.last.take() {
            last.base = Some(last.scene.id());
            last.damage = DamageRegion::Unchanged;
            let size = self.surface.size;
            let _ = self.present(&last, size, updates);
        }
    }

    /// The image the window's renderer keeps, and the adapter it is drawn on.
    pub(super) fn image(&self) -> Result<DrawnImage, String> {
        match (&self.kept, &self.refused) {
            (Some(kept), _) => DrawnImage::of(kept.as_ref()),
            (None, Some(refused)) => Err(refused.clone()),
            (None, None) => Err("the window has presented no frame".to_owned()),
        }
    }

    /// `version` drawn whole by a renderer opened for it, at the size of the window's.
    /// It has a size once it presented a frame.
    pub(super) fn image_from_nothing(&self, version: &SceneVersion) -> Result<DrawnImage, String> {
        if self.last.is_none() {
            return Err("the window has presented no frame".to_owned());
        }
        let (opened, _) = whole(&self.open, self.surface.size, version, &self.textures)
            .map_err(|error| error.to_string())?;
        DrawnImage::of(opened.as_ref())
    }

    /// What a renderer opened for it records to draw `version` whole, at the size of the
    /// window's.
    pub(super) fn record_from_nothing(&self, version: &SceneVersion) -> Result<String, String> {
        if self.last.is_none() {
            return Err("the window has presented no frame".to_owned());
        }
        (self.open.0)(self.surface.size)
            .and_then(|mut opened| {
                opened.present_recorded(WindowFrame::new(version, WHOLE, &self.textures))
            })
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

    let counters = opened.present(WindowFrame::new(version, WHOLE, textures))?;
    Ok((opened, counters))
}

/// An image read back from a renderer.
pub(crate) struct DrawnImage {
    pub(crate) image: RasterImage,
    /// The adapter it was drawn on, as a capture's header names it.
    pub(crate) adapter: String,
}

impl DrawnImage {
    fn of(renderer: &dyn Present) -> Result<Self, String> {
        let image = renderer.kept().map_err(|error| error.to_string())?;
        let RasterAdapter {
            name,
            driver_info,
            backend,
            ..
        } = renderer.adapter();
        Ok(Self {
            image,
            adapter: format!("{name}, {driver_info}, {backend}"),
        })
    }
}
