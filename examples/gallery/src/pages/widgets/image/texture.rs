use std::any::Any;

use flui::painting::paint::{FilterQuality, TextureId};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(Texture);

/// A texture registered with the window's registry and fed the checkerboard once, drawn at
/// `quality`.
#[derive(Clone, StatefulView)]
struct Fed {
    quality: FilterQuality,
}

/// The texture's id and its registration, kept for as long as the story is mounted: dropping
/// the registration retires the id. The facade does not name the registration's type, so it
/// is kept as `dyn Any`. `None` where the window has no presentation to register with.
struct Registered(Option<(TextureId, Box<dyn Any>)>);

impl StatefulView for Fed {
    type State = Registered;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let registration = ctx
            .texture_registry()
            .and_then(|registry| registry.register().ok());
        Registered(registration.map(|registration| {
            registration.submit_frame(stage::checker());
            let id = registration.id();
            let kept: Box<dyn Any> = Box::new(registration);
            (id, kept)
        }))
    }
}

impl ViewState<Fed> for Registered {
    fn build(&self, view: &Fed, _ctx: &dyn BuildContext) -> impl IntoView {
        match &self.0 {
            Some((id, _registration)) => {
                stage::window(Texture::new(*id).filter_quality(view.quality))
            }
            None => stage::left(Text::new("No texture registry in this window")),
        }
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
