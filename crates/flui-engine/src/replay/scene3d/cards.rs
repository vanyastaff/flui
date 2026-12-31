//! `2D-in-3D` perspective `Mat4` card projection with `Depth32Float` Z-testing
//! and McGuire-Bavoil Weighted Blended Order-Independent Transparency,
//! in the passes of [`SceneTargets`].

use flui_foundation::geometry::Matrix4;
use flui_painting::scene3d::{Card3d, CardScene3d, SurfaceContent};

use crate::{
    device::{domain::PreparedCost, encoder::FrameEncoder, samples::Samples},
    error::Result,
    record::{card_window::CardView, spatial::CardDraw},
    replay::{GpuReplay, ReplayContext},
    resources::{GpuResources, texture_cache::TextureKey, texture_pool::PooledTexture},
};

use super::{
    IsolatedSurface, SpatialViewport,
    bindings::{CardBinding, GroupLayouts},
    card_batches::{SceneCards, most_cards},
    cleared_image, load_color_texture,
    passes::{SceneShape, SceneTargets, draw_composite},
    pipelines::Scene3dPipelines,
    resources::Scene3dResources,
    uniforms::CardInstance,
};

/// The opacity from which a card is drawn as an opaque one, with its depth.
const OPAQUE_FROM: f32 = 0.999;

impl GpuReplay {
    /// Draws the cards of `group` into an image of `viewport`: the pictures they show, then the
    /// cards.
    // Kept a function: CI's `size` job looks for its name in the counter (ADR-0594).
    #[inline(never)]
    pub(super) fn render_card_scene3d(
        &mut self,
        group: &CardScene3d,
        card_surfaces: &[IsolatedSurface],
        cards: &[CardDraw],
        viewport: SpatialViewport,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<PooledTexture> {
        // At most a group of four for each; those of the frames before are bound again.
        ctx.resources
            .reserve_prepared(PreparedCost::objects(cards.len()))?;

        let mut pictures = std::mem::take(&mut ctx.replay_resources.scene3d_mut().rendered_cards);
        let image = self
            .rasterize_live_surfaces(card_surfaces, |_, _| Some(1), &mut pictures, ctx)
            .map(|()| self.draw_cards(group, cards, &pictures, viewport, ctx));
        pictures.clear();
        ctx.replay_resources.scene3d_mut().rendered_cards = pictures;
        image
    }

    fn draw_cards(
        &self,
        group: &CardScene3d,
        cards: &[CardDraw],
        pictures: &[Option<PooledTexture>],
        viewport: SpatialViewport,
        ctx: &mut ReplayContext<'_>,
    ) -> PooledTexture {
        let ReplayContext {
            surface_format,
            device,
            queue,
            pipelines,
            resources,
            replay_resources,
            encoder,
            ..
        } = ctx.reborrow();
        let Some(pipelines) = pipelines.ensure_scene3d(device) else {
            return cleared_image(
                "FLUI CardScene3d Downlevel Clear",
                viewport.px,
                surface_format,
                wgpu::Color::TRANSPARENT,
                resources,
                encoder,
            );
        };
        let scenes = replay_resources.scene3d_mut();
        let white = scenes.ensure_fallbacks(device, queue).white.clone();

        let mut batches = std::mem::take(&mut scenes.cards);
        let clip_from_world = CardView::of(group, viewport.logical, viewport.px).clip_from_world;
        for draw in &cards[..cards.len().min(most_cards(device))] {
            let card = &group.cards()[draw.card as usize];
            let picture = picture_of(card, draw, pictures, &white, resources);
            let layouts = GroupLayouts {
                pipelines,
                samplers: &scenes.samplers,
            };
            let bind_group = scenes.bind_groups.card(
                device,
                &layouts,
                &picture.binding,
                &self.linear_sampler,
                scenes.current_frame,
            );
            let pass = if group.uses_wboit() && card.opacity < OPAQUE_FROM {
                &mut batches.translucent
            } else {
                &mut batches.opaque
            };
            let instance = card_instance(
                card,
                draw,
                &clip_from_world,
                picture.is_premultiplied,
                self.output_headroom,
            );
            pass.push(instance, bind_group, card.double_sided);
        }
        // An image loaded for a card may have levels to make.
        resources
            .texture_cache_mut()
            .encode_pending_mipmaps(encoder);

        let (width, height) = viewport.px;
        let image = resources
            .layer_texture_pool_mut()
            .acquire(width, height, surface_format);
        let targets = SceneTargets::take(
            SceneShape {
                px: viewport.px,
                format: surface_format,
                samples: Samples::One,
                translucent: !batches.translucent.is_empty(),
            },
            device,
            resources,
            scenes,
            encoder,
        );
        encode_passes(
            &batches,
            &targets,
            image.view(),
            &CardGpu {
                device,
                queue,
                pipelines,
            },
            scenes,
            encoder,
        );
        batches.clear();
        scenes.cards = batches;
        image
    }
}

/// What a card shows.
struct CardPicture {
    binding: CardBinding,
    is_premultiplied: bool,
}

/// The picture of `card`: the one of `pictures` drawn for it, or its image, or `white` where it has
/// neither or the image is not loaded.
fn picture_of(
    card: &Card3d,
    draw: &CardDraw,
    pictures: &[Option<PooledTexture>],
    white: &wgpu::TextureView,
    resources: &mut GpuResources,
) -> CardPicture {
    let drawn = (draw.surface).and_then(|index| pictures.get(usize::from(index))?.as_ref());
    let image = match &card.content {
        SurfaceContent::Image(image) if drawn.is_none() => {
            load_color_texture(resources, TextureKey::standalone(image, true))
        }
        _ => None,
    };
    let sdr_range = || resources.texture_cache().sdr_range().clone();
    match image {
        Some(texture) => CardPicture {
            binding: CardBinding {
                texture: texture.view,
                range: texture.range.unwrap_or_else(sdr_range),
            },
            is_premultiplied: texture.is_premultiplied,
        },
        None => CardPicture {
            binding: CardBinding {
                texture: drawn.map_or(white, PooledTexture::view).clone(),
                range: sdr_range(),
            },
            is_premultiplied: true,
        },
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "card extents narrowed to f32 for GPU"
)]
fn card_instance(
    card: &Card3d,
    draw: &CardDraw,
    clip_from_world: &Matrix4,
    is_premultiplied: bool,
    headroom: f32,
) -> CardInstance {
    CardInstance {
        mvp: (*clip_from_world * card.transform).to_cols_array_f32(),
        params: [
            (card.width * 0.5) as f32,
            (card.height * 0.5) as f32,
            card.opacity,
            f32::from(u8::from(is_premultiplied)),
        ],
        texture_uv: draw.uv,
        headroom,
    }
}

struct CardGpu<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    pipelines: &'a Scene3dPipelines,
}

/// Encodes the opaque pass of `cards` into `image`, then the accumulation and the composite of the
/// translucent ones.
fn encode_passes(
    cards: &SceneCards,
    targets: &SceneTargets,
    image: &wgpu::TextureView,
    gpu: &CardGpu<'_>,
    scenes: &mut Scene3dResources,
    encoder: &mut FrameEncoder,
) {
    let opaque = (cards.opaque).upload(&mut scenes.frame_data, gpu.device, gpu.queue);
    cards.opaque.draw(
        &mut targets
            .opaque(
                "CardScene3d Opaque Depth Pass",
                image,
                wgpu::Color::TRANSPARENT,
            )
            .begin(encoder),
        opaque.as_ref(),
        &gpu.pipelines.cards.opaque,
    );
    let Some(translucent) = targets.translucent() else {
        return;
    };
    let region = (cards.translucent).upload(&mut scenes.frame_data, gpu.device, gpu.queue);
    cards.translucent.draw(
        &mut translucent
            .accumulation("CardScene3d WBOIT Accum Pass")
            .begin(encoder),
        region.as_ref(),
        &gpu.pipelines.cards.translucent,
    );
    let (composite, sampled) = translucent.composite("CardScene3d WBOIT Resolve Pass", image);
    let layouts = GroupLayouts {
        pipelines: gpu.pipelines,
        samplers: &scenes.samplers,
    };
    let group = (scenes.bind_groups).wboit_resolve(gpu.device, &layouts, sampled);
    draw_composite(
        &mut composite.begin(encoder),
        &gpu.pipelines.composite.pipeline,
        &group,
    );
}
