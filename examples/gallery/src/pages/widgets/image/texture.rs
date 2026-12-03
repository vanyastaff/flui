use flui::painting::paint::{FilterQuality, TextureId};

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(Texture);

pub(super) const PAGE: Page = Page {
    slug: "texture",
    title: "Texture",
    summary: "Shows the frames a platform source writes to a texture, such as a camera or a video.",
    shows: SHOWS,
    stories: &[Story {
        name: "A texture no source writes, read at each filter quality: the box stays empty",
        build: || {
            stage::cases(
                176.0,
                &[
                    ("FilterQuality::None", FilterQuality::None),
                    ("FilterQuality::Low", FilterQuality::Low),
                    ("FilterQuality::Medium", FilterQuality::Medium),
                    ("FilterQuality::High", FilterQuality::High),
                ],
                |quality| stage::window(Texture::new(TextureId::new(1)).filter_quality(quality)),
            )
        },
    }],
};
