//! The pictures of a `CardScene3d`'s cards, each recorded for the part its
//! view shows at the density it shows it (ADR-0543).

use std::sync::Arc;

use flui_foundation::geometry::Rect;
use flui_painting::{
    DisplayList,
    paint::FragmentShader,
    scene3d::{Card3d, CardScene3d, SurfaceContent},
    styling::Color,
};
use glam::DVec2;
use smallvec::SmallVec;

use super::{SurfaceMap, max_surface_side};
use crate::{
    painter::FramePainter,
    record::{
        card_window::{CardView, CardWindow, ShownPart},
        spatial::{CardDraw, IsolatedSurface, SharedSurfaceKey, SpatialPayload},
    },
};

/// A picture to record, and the part of it the cards that hold it show.
struct Picture<'a> {
    content: PictureContent<'a>,
    background: Color,
    shader: Option<&'a FragmentShader>,
    size: DVec2,
    shown: ShownPart,
    /// The picture recorded before it of the same list, in another window.
    before: Option<u16>,
}

enum PictureContent<'a> {
    List(&'a DisplayList),
    /// The image a card's fragment program shades.
    Image(&'a Card3d),
}

/// Records what the cards of `group` show in a box of `logical` units drawn at
/// `px` device pixels, and counts in `clamped` the pictures a bound left with
/// fewer texels than pixels. `None` where the view shows no card.
///
/// Cards that hold one list share a recording over the part any of them shows,
/// where it serves them as well as one each ([`CardWindow::serves_both`]). A list
/// that holds a live picture in a scene is always shared: nested in itself
/// through several cards, it is then recorded once at each depth.
pub(super) fn record_cards(
    painter: &mut FramePainter,
    group: &Arc<CardScene3d>,
    logical: (f64, f64),
    px: (u32, u32),
    clamped: &mut u32,
    mut record_list: impl FnMut(&mut FramePainter, &DisplayList),
) -> Option<SpatialPayload> {
    let view = CardView::of(group, logical, px);
    let max_side = f64::from(max_surface_side(painter));
    let mut shared = std::mem::take(&mut painter.batcher.spatial_dedup);
    shared.clear();
    let mut pictures: SmallVec<[Picture<'_>; 2]> = SmallVec::new();
    let mut cards: SmallVec<[CardDraw; 8]> = SmallVec::with_capacity(group.cards().len());
    for (card, value) in (0_u32..).zip(group.cards()) {
        let size = DVec2::new(value.width, value.height);
        let Some(shown) = ShownPart::of(size, &value.transform, &view) else {
            continue;
        };
        let shader = value.custom_shader.as_ref();
        let (content, background) = match (&value.content, shader) {
            (SurfaceContent::Picture { list, background }, _) => {
                (Some(PictureContent::List(list)), *background)
            }
            (SurfaceContent::Image(_), Some(_)) => {
                (Some(PictureContent::Image(value)), Color::TRANSPARENT)
            }
            _ => (None, Color::TRANSPARENT),
        };
        let key = match (&value.content, shader) {
            (SurfaceContent::Picture { list, background }, None) => Some(SharedSurfaceKey {
                list: Arc::as_ptr(list.as_arc()) as usize,
                size: [value.width.to_bits(), value.height.to_bits()],
                background: *background,
            }),
            _ => None,
        };
        let last = key.as_ref().and_then(|key| shared.get(key)).copied();
        let nested = matches!(&value.content, SurfaceContent::Picture { list, .. }
            if list.surface_depth() > 0);
        let joined = std::iter::successors(last, |&index| pictures[usize::from(index)].before)
            .find(|&index| {
                let held = pictures[usize::from(index)].shown;
                nested || CardWindow::serves_both(held, shown, size, &view, max_side)
            });
        let surface = if let Some(index) = joined {
            let picture = &mut pictures[usize::from(index)];
            picture.shown = picture.shown.union(shown);
            Some(index)
        } else {
            let index = u16::try_from(pictures.len()).ok();
            content.zip(index).map(|(content, index)| {
                pictures.push(Picture {
                    content,
                    background,
                    shader,
                    size,
                    shown,
                    before: last,
                });
                if let Some(key) = key {
                    shared.insert(key, index);
                }
                index
            })
        };
        cards.push(CardDraw {
            card,
            surface,
            uv: [1.0, 1.0, 0.0, 0.0],
        });
    }
    shared.clear();
    painter.batcher.spatial_dedup = shared;
    if cards.is_empty() {
        return None;
    }

    let mut card_surfaces: SmallVec<[IsolatedSurface; 2]> = SmallVec::new();
    let mut windows: SmallVec<[[f32; 4]; 2]> = SmallVec::new();
    for picture in &pictures {
        let window = CardWindow::over(picture.shown, picture.size, &view, max_side);
        *clamped = clamped.saturating_add(u32::from(window.clamped));
        let map = SurfaceMap {
            texels: window.texels(),
            content: Rect::from_xywh(0.0, 0.0, picture.size.x, picture.size.y),
            to_texels: window.to_texels(picture.size),
            is_resampled: window.is_resampled(),
        };
        card_surfaces.push(painter.record_isolated_2d_surface(
            &map,
            picture.background,
            picture.shader,
            |painter| match picture.content {
                PictureContent::List(list) => record_list(painter, list),
                PictureContent::Image(card) => {
                    if let SurfaceContent::Image(image) = &card.content {
                        let mut canvas = flui_painting::Canvas::new();
                        canvas.draw_image(image.clone(), map.content, None);
                        record_list(painter, &canvas.finish());
                    }
                }
            },
        ));
        windows.push(window.uv());
    }
    for draw in &mut cards {
        if let Some(index) = draw.surface {
            draw.uv = windows[usize::from(index)];
        }
    }
    Some(SpatialPayload::CardScene3d {
        group: Arc::clone(group),
        card_surfaces,
        cards,
    })
}
