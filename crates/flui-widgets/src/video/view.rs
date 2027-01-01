//! [`VideoView`]: the place of a video in the interface.

use std::fmt;
use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_objects::{RenderVideo, SubtreeAnchor};
use flui_painting::{Alignment, BoxFit};
use flui_rendering::protocol::BoxProtocol;
use flui_semantics::SemanticsRole;
use flui_view::prelude::*;
use flui_view::{WindowHandle, WriterSource, impl_render_view};

use super::Video;
use super::picture::{Place, VideoPlaceState};
use crate::{
    ExcludeFocus, KeepScreenOn, ObservedVisibility, Semantics, SizedBox, TickerMode,
    VisibilityObserver,
};

/// Shows a [`Video`]: its picture, with no buttons.
///
/// The widget takes the size of the picture, brought into its constraints with its proportion kept,
/// and 16 by 9 of the room's width while nobody knows it. In a box of another proportion
/// [`fit`](Self::fit) says what to do. Until there is a picture the
/// [placeholder](Self::placeholder) stands in its place, and again whenever a frame cannot show it.
///
/// The picture is the system's, under the interface: anything may lie over it and cut it, its
/// corners may be round, and it takes no press, so a tap goes to the widgets around it. No filter of
/// the interface reaches it, and it can be scaled and moved but not turned (ADR-0577).
///
/// Several of one video in a window show one picture, so a page that opens over another with the
/// same video in it takes the picture over as it moves. Of several places that are on the screen at
/// once the last one has it, and the others show their placeholder. Of several windows that are
/// seen it is the one that showed the video last.
///
/// What is out of sight does not play unless the video's rules say so: a video that was scrolled
/// away, is behind another page, or is in a window nobody sees, stops, and goes on as it is seen
/// again. While one that is heard plays, the screen stays lit.
#[derive(Clone, StatefulView)]
pub struct VideoView {
    video: Video,
    fit: BoxFit,
    alignment: Alignment,
    placeholder: Child,
    semantic_label: Option<Rc<str>>,
    #[view(site)]
    site: CreationSite,
}

impl VideoView {
    /// The picture of `video`, whole and in the middle.
    #[must_use]
    #[track_caller]
    pub fn new(video: &Video) -> Self {
        Self {
            video: video.clone(),
            fit: BoxFit::Contain,
            alignment: Alignment::CENTER,
            placeholder: Child::empty(),
            semantic_label: None,
            site: CreationSite::here(),
        }
    }

    /// How the picture fills a box of another proportion.
    #[must_use]
    pub const fn fit(mut self, fit: BoxFit) -> Self {
        self.fit = fit;
        self
    }

    /// Where the picture lies in a box it does not fill, and which part of it is seen in one it
    /// does not fit.
    #[must_use]
    pub const fn alignment(mut self, alignment: Alignment) -> Self {
        self.alignment = alignment;
        self
    }

    /// What stands in the place of the picture while there is none, over the whole of the box.
    #[must_use]
    pub fn placeholder(mut self, placeholder: impl IntoView) -> Self {
        self.placeholder = Child::some(placeholder.into_view());
        self
    }

    /// What a screen reader calls the picture. Without a name it passes the picture by.
    #[must_use]
    pub fn semantic_label(mut self, label: impl Into<Rc<str>>) -> Self {
        self.semantic_label = Some(label.into());
        self
    }
}

impl fmt::Debug for VideoView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VideoView")
            .field("fit", &self.fit)
            .field("alignment", &self.alignment)
            .finish_non_exhaustive()
    }
}

/// The state of a [`VideoView`].
pub struct VideoViewState {
    stands: SubtreeAnchor,
    window: Option<WindowHandle>,
    /// None where there is no player, or no window.
    place: Option<Rc<Place>>,
    shown: Signal<VideoPlaceState>,
    writer: WriterSource,
}

impl VideoViewState {
    /// Shows `video`, in the place of the one that was shown.
    fn begin(&mut self, video: &Video) {
        let was_painted = self.place.as_ref().is_some_and(|place| place.is_painted());
        let pictures = video.0.pictures.as_ref().ok();
        let place = pictures
            .zip(self.window.as_ref())
            .map(|(pictures, window)| {
                let (stands, writer) = (self.stands.clone(), self.writer.clone());
                Place::new(pictures, window.clone(), stands, self.shown, writer)
            });
        if let Some(place) = &place {
            place.painted(was_painted);
        }
        self.place = place;
    }
}

impl fmt::Debug for VideoViewState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VideoViewState").finish_non_exhaustive()
    }
}

impl StatefulView for VideoView {
    type State = VideoViewState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> VideoViewState {
        let mut state = VideoViewState {
            stands: SubtreeAnchor::new(),
            window: ctx.window(),
            place: None,
            shown: ctx.signal(VideoPlaceState::default()),
            writer: ctx.writer_source(),
        };
        state.begin(&self.video);
        state
    }
}

impl ViewState<VideoView> for VideoViewState {
    fn did_update_view(&mut self, old_view: &VideoView, new_view: &VideoView) {
        let pictures = |view: &VideoView| view.video.0.pictures.as_ref().ok().map(Rc::as_ptr);
        if pictures(old_view) != pictures(new_view) {
            self.begin(&new_view.video);
        }
    }

    fn build(&self, view: &VideoView, ctx: &dyn BuildContext) -> impl IntoView {
        let shown = self.shown.get(ctx);
        let mut filling = SizedBox::expand();
        if let Some(placeholder) = view.placeholder.as_ref() {
            // Under the picture it neither moves nor takes the focus.
            let still = TickerMode::new(placeholder.clone()).enabled(!shown.is_placed);
            filling = filling.child(ExcludeFocus::new(still).excluding(shown.is_placed));
        }
        let picture = PicturePlace {
            stands: self.stands.clone(),
            shown,
            fit: view.fit,
            alignment: view.alignment,
            child: Child::some(filling.into_view()),
        };
        let named = match &view.semantic_label {
            Some(label) => Semantics::new()
                .container(true)
                .explicit_child_nodes(true)
                .role(SemanticsRole::Image)
                .label(label),
            None => Semantics::new(),
        };
        let place = self.place.as_ref().map(Rc::downgrade);
        VisibilityObserver::new(
            move |_ctx, seen: ObservedVisibility| {
                if let Some(place) = place.as_ref().and_then(std::rc::Weak::upgrade) {
                    place.painted(seen.fraction > 0.0);
                }
            },
            KeepScreenOn::new(named.child(picture)).enabled(shown.is_heard),
        )
    }
}

/// The hole the picture shows through, over the placeholder.
#[derive(Clone, Debug)]
struct PicturePlace {
    stands: SubtreeAnchor,
    shown: VideoPlaceState,
    fit: BoxFit,
    alignment: Alignment,
    child: Child,
}

impl ConfiguredView for PicturePlace {
    type Protocol = BoxProtocol;
    type Render = RenderVideo;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderVideo>,
    ) -> RenderVideo {
        RenderVideo::new(self.stands.clone(), self.fit, self.alignment)
            .picture(self.shown.size)
            .showing(self.shown.view)
            .seen(self.shown.is_placed)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(PicturePlace);
