use flui::material::OutlinedButton;
use flui::platform::http::HttpUrl;
use flui::platform::video::{Hold, Playing, VideoRules, VideoSource};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(Video, VideoProgress, VideoView);

/// The trailer of Sintel, a film of the Blender Foundation under CC BY 3.0, as the W3C keeps it
/// for tests of players.
const TRAILER: &str = "https://media.w3.org/2010/05/sintel/trailer.mp4";

fn trailer(ctx: &dyn LifecycleContext, rules: VideoRules) -> Video {
    let address = HttpUrl::try_new(TRAILER).expect("an address");
    Video::open(ctx, VideoSource::address(address), rules)
}

fn picture(video: &Video) -> VideoView {
    VideoView::new(video)
        .semantic_label("The trailer of Sintel")
        .placeholder(ColoredBox::new(Color::rgb(33, 37, 41)))
}

/// A film with the few controls it cannot do without.
#[derive(Clone, StatefulView)]
struct Film;

struct FilmState {
    video: Video,
}

impl StatefulView for Film {
    type State = FilmState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        FilmState {
            video: trailer(ctx, VideoRules::new()),
        }
    }
}

impl ViewState<Film> for FilmState {
    fn build(&self, _view: &Film, ctx: &dyn BuildContext) -> impl IntoView {
        let playing = self.video.playing().get(ctx);
        let is_muted = self.video.is_muted().get(ctx);
        let says = match (self.video.failure().get(ctx), &playing) {
            (Some(why), _) => why.to_string(),
            (None, Playing::Held(Hold::NeedsPress)) => "The browser waits for a press".to_owned(),
            (None, playing) => format!("{playing:?}"),
        };
        let waits = playing.waits_for_play();
        let (video, sound) = (self.video.clone(), self.video.clone());
        Column::new((
            SizedBox::new(320.0, 180.0).child(picture(&self.video)),
            SizedBox::new(320.0, 4.0).child(VideoProgress::new(&self.video)),
            Row::new((
                OutlinedButton::new(Text::new(if waits { "Play" } else { "Pause" })).on_pressed(
                    move |_| {
                        if waits {
                            video.play();
                        } else {
                            video.pause();
                        }
                    },
                ),
                OutlinedButton::new(Text::new(if is_muted { "With sound" } else { "Mute" }))
                    .on_pressed(move |_| sound.set_muted(!is_muted)),
            ))
            .spacing(8.0),
            Text::new(says),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Start)
        .spacing(8.0)
    }
}

/// One film in a small place and in a large one, between which it goes without a stop.
#[derive(Clone, StatefulView)]
struct Moving;

struct MovingState {
    video: Video,
    is_large: Signal<bool>,
}

impl StatefulView for Moving {
    type State = MovingState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        MovingState {
            video: trailer(ctx, VideoRules::new().plays_at_once().goes_round().muted()),
            is_large: ctx.signal(false),
        }
    }
}

impl ViewState<Moving> for MovingState {
    fn build(&self, _view: &Moving, ctx: &dyn BuildContext) -> impl IntoView {
        let is_large = self.is_large;
        let larger = is_large.get(ctx);
        let place = if larger {
            Center::new()
                .child(SizedBox::new(320.0, 180.0).child(picture(&self.video)))
                .boxed()
        } else {
            Row::new((
                SizedBox::new(128.0, 72.0).child(picture(&self.video)),
                Flexible::new(Text::new("The same film in a line")),
            ))
            .spacing(8.0)
            .boxed()
        };
        Column::new((
            OutlinedButton::new(Text::new(if larger { "Smaller" } else { "Larger" }))
                .on_pressed(move |ctx| is_large.update(ctx, |is_large| *is_large = !*is_large)),
            place,
        ))
        .cross_axis_alignment(CrossAxisAlignment::Start)
        .spacing(8.0)
    }
}

pub(super) const PAGE: Page = Page {
    slug: "video-view",
    title: "VideoView",
    summary: "Shows a video the application holds, played by the system: no frame is built while it plays.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A film the user starts",
            build: || stage::left(Film),
        },
        Story {
            name: "One film goes from a line to a large place",
            build: || stage::left(Moving),
        },
    ],
};
