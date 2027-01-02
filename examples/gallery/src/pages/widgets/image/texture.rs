use std::any::Any;

use flui::painting::paint::{FilterQuality, TextureId};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(Texture);

/// The texture's id and its registration, kept for as long as the story is mounted: dropping
/// the registration retires the id. The facade does not name the registration's type, so it
/// is kept as `dyn Any`. `None` where the window has no presentation to register with.
type Registered = Option<(TextureId, Box<dyn Any>)>;

/// A texture of the window's registry, fed the checkerboard once.
fn registered(ctx: &dyn LifecycleContext) -> Registered {
    let registration = ctx.texture_registry()?.register().ok()?;
    registration.submit_frame(stage::checker());
    let id = registration.id();
    Some((id, Box::new(registration)))
}

/// A texture registered with the window's registry and fed the checkerboard once, drawn at
/// `quality`.
#[component]
fn Fed(
    ctx: &dyn BuildContext,
    quality: FilterQuality,
    #[state(registered(ctx))] texture: &Registered,
) -> impl IntoView {
    match texture {
        Some((id, _registration)) => stage::window(Texture::new(*id).filter_quality(quality)),
        None => stage::left(Text::new("No texture registry in this window")),
    }
}

pub(super) const PAGE: Page = Page {
    slug: "texture",
    title: "Texture",
    summary: "Shows the frames a platform source writes to a texture, such as a camera or a video.",
    shows: SHOWS,
    stories: &[Story {
        name: "A texture fed the 4 by 4 checkerboard, read at each filter quality",
        build: || {
            stage::cases(
                176.0,
                &[
                    ("FilterQuality::None", FilterQuality::None),
                    ("FilterQuality::Low", FilterQuality::Low),
                    ("FilterQuality::Medium", FilterQuality::Medium),
                    ("FilterQuality::High", FilterQuality::High),
                ],
                |quality| Fed { quality }.boxed(),
            )
        },
    }],
};
