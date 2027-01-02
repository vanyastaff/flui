//! The browser's player: a `<video>` element.
//!
//! The element tells what it did by events, some time after it did it, so a report reads the
//! element as it is then and not what the event says. It lives in the document as long as the video
//! does: a browser pauses one that leaves it.

use std::cell::Cell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_platform::EngineValue;
use flui_platform::Unsupported;
use flui_platform::UnsupportedReason::NotYetOnThisHost;
use flui_platform::video::{
    EngineClock, EngineVideo, Length, PicturePlace, SeekId, SeekTo, Stop, VideoCapability,
    VideoEnd, VideoEngine, VideoFacts, VideoFailure, VideoFailureKind, VideoOrder, VideoSource,
};
use js_sys::Reflect;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast as _, JsValue};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{Document, Event, HtmlElement, HtmlVideoElement, MediaError};

#[cfg(test)]
mod tests;

/// The picture fills the view, whose proportion is the film's, and hears no pointer: that is the
/// interface's.
const SHOWN: &str = "display:block;width:100%;height:100%;object-fit:fill;pointer-events:none";
/// It is in no view.
const HIDDEN: &str = "position:fixed;left:0;top:0;width:1px;height:1px;opacity:0;\
                      pointer-events:none;z-index:-1";

/// What of the element is heard.
const EVENTS: [&str; 12] = [
    "loadedmetadata",
    "durationchange",
    "resize",
    "progress",
    "loadeddata",
    "playing",
    "pause",
    "waiting",
    "ended",
    "seeked",
    "ratechange",
    "error",
];

/// `HTMLMediaElement.HAVE_NOTHING`: nothing of the film is known.
const HAVE_NOTHING: u16 = 0;
/// `HTMLMediaElement.HAVE_FUTURE_DATA`: there is a picture after this one.
const HAVE_FUTURE_DATA: u16 = 3;

/// Videos in `<video>` elements.
#[derive(Debug)]
pub(crate) struct Elements;

impl VideoEngine for Elements {
    fn open(
        &self,
        end: VideoEnd,
        source: &VideoSource,
        order: &VideoOrder,
        from: Duration,
    ) -> Result<Box<dyn EngineVideo>, Unsupported> {
        let document = web_sys::window().and_then(|window| window.document());
        let made = document.and_then(|document| Player::put(&document, end, *order).ok());
        let player = made.ok_or_else(|| Unsupported::of::<VideoCapability>(NotYetOnThisHost))?;
        match source {
            VideoSource::Address(address) => player.0.begin(address.as_str(), from),
            _ => player.0.end.failed(VideoFailure::new(
                VideoFailureKind::NotFound,
                "a browser plays no file of the device",
            )),
        }
        Ok(Box::new(player))
    }
}

struct Player(Rc<Film>);

type Hearing = Closure<dyn FnMut(Event)>;

struct Film {
    element: HtmlVideoElement,
    end: VideoEnd,
    order: Cell<VideoOrder>,
    /// The seek the element has not answered.
    seek: Cell<Option<SeekId>>,
    has_volume: bool,
    /// What the element calls, which holds no film.
    hearing: Cell<Option<Hearing>>,
}

impl Player {
    fn put(document: &Document, end: VideoEnd, order: VideoOrder) -> Result<Self, JsValue> {
        let element: HtmlVideoElement = document.create_element("video")?.unchecked_into();
        // A phone would show the film on a screen of its own.
        element.set_attribute("playsinline", "")?;
        element.set_attribute("aria-hidden", "true")?;
        element.set_attribute("tabindex", "-1")?;
        // Either would take the picture out of the interface by a button of the browser's.
        element.set_attribute("disablepictureinpicture", "")?;
        element.set_attribute("disableremoteplayback", "")?;
        element.set_attribute("style", HIDDEN)?;
        element.set_preload("auto");
        // An iPhone leaves the volume to its keys, and says 1 whatever is written.
        element.set_volume(0.5);
        let has_volume = (element.volume() - 0.5).abs() < 0.01;
        let body = document.body().ok_or("the document has no body")?;
        body.append_child(&element)?;
        let player = Self(Rc::new(Film {
            element,
            end,
            order: Cell::new(order),
            seek: Cell::new(None),
            has_volume,
            hearing: Cell::new(None),
        }));
        player.0.hear()?;
        Ok(player)
    }
}

impl Film {
    fn hear(self: &Rc<Self>) -> Result<(), JsValue> {
        let film = Rc::downgrade(self);
        let heard = Hearing::new(move |event: Event| {
            if let Some(film) = Weak::upgrade(&film) {
                film.did(&event.type_());
            }
        });
        let listens = heard.as_ref().unchecked_ref();
        for event in EVENTS {
            (self.element).add_event_listener_with_callback(event, listens)?;
        }
        self.hearing.set(Some(heard));
        Ok(())
    }

    fn begin(self: &Rc<Self>, address: &str, from: Duration) {
        self.element.set_src(address);
        // Kept by the element until it knows the film.
        if !from.is_zero() {
            self.element.set_current_time(seconds(from));
        }
        self.obey();
    }

    /// Has the element do as the order says.
    fn obey(self: &Rc<Self>) {
        let (order, element) = (self.order.get(), &self.element);
        element.set_loop(order.goes_round);
        element.set_muted(order.is_muted);
        element.set_volume(order.volume.get());
        // A new source takes the default speed.
        element.set_default_playback_rate(order.speed.get());
        element.set_playback_rate(order.speed.get());
        if !order.plays {
            let _ = element.pause();
            return;
        }
        if self.is_at_its_end() {
            // A start there is one from the beginning, which the contract asks for as a seek.
            self.report_end();
            return;
        }
        let Ok(begun) = element.play() else { return };
        // The answer may come after the player is gone: that alone rejects a start on its way.
        let film = Rc::downgrade(self);
        spawn_local(async move {
            if let Err(error) = JsFuture::from(begun).await
                && let Some(film) = film.upgrade()
            {
                film.on_play_refused(&error);
            }
        });
    }

    /// The element's own `ended` is still false at times as it says that a seek brought it there,
    /// and no event follows.
    fn is_at_its_end(&self) -> bool {
        let element = &self.element;
        !element.loop_() && element.current_time() >= element.duration()
    }

    /// Tells that the film is at its end, where the element is there.
    fn report_end(&self) {
        if self.is_at_its_end() && !self.element.seeking() {
            let order = self.order.get().id;
            self.end.stopped(order, Stop::Ended, self.clock());
        }
    }

    fn on_play_refused(&self, error: &JsValue) {
        let name = Reflect::get(error, &JsValue::from_str("name"));
        let name = name.ok().and_then(|name| name.as_string());
        // A pause that came before the start is told by the name of an abort, and a film that cannot
        // be played by its own event.
        if name.as_deref() == Some("NotAllowedError") && self.element.paused() {
            let order = self.order.get().id;
            self.end.stopped(order, Stop::NotAllowed, self.clock());
        }
    }

    fn clock(&self) -> EngineClock {
        let element = &self.element;
        let at = Duration::try_from_secs_f64(element.current_time()).unwrap_or_default();
        let runs = !element.paused()
            && !self.is_at_its_end()
            && !element.seeking()
            && element.ready_state() >= HAVE_FUTURE_DATA;
        if runs {
            EngineClock::runs(at, element.playback_rate())
        } else {
            EngineClock::stands(at)
        }
    }

    fn did(&self, event: &str) {
        let (element, order) = (&self.element, self.order.get());
        match event {
            "loadedmetadata" | "durationchange" | "resize" | "progress" => self.tell_facts(),
            "loadeddata" => {
                self.tell_facts();
                self.end.ready();
            }
            "playing" if !element.paused() => self.end.running(order.id, self.clock()),
            "waiting" if !element.paused() => {
                self.end.stopped(order.id, Stop::Waiting, self.clock());
            }
            "ended" => self.report_end(),
            // One that comes to its end pauses first.
            "pause" if element.paused() && !self.is_at_its_end() => {
                self.end.stopped(order.id, self.why_paused(), self.clock());
            }
            "seeked" if !element.seeking() => {
                match self.seek.take() {
                    Some(seek) => self.end.sought(seek, self.clock()),
                    // It went round.
                    None => self.end.course(self.clock()),
                }
                self.report_end();
            }
            "ratechange" => self.end.course(self.clock()),
            "error" => self.end.failed(failure(element.error().as_ref())),
            _ => {}
        }
    }

    fn why_paused(&self) -> Stop {
        if !self.order.get().plays {
            return Stop::Asked;
        }
        let document = self.element.owner_document();
        if document.is_some_and(|document| document.hidden()) {
            Stop::Hidden
        } else {
            Stop::BySystem
        }
    }

    fn tell_facts(&self) {
        let element = &self.element;
        if element.ready_state() == HAVE_NOTHING {
            return;
        }
        let mut facts = VideoFacts::new();
        let length = element.duration();
        facts.length = if length == f64::INFINITY {
            EngineValue::Is(Length::Live)
        } else {
            let whole = Duration::try_from_secs_f64(length);
            whole.map_or(EngineValue::NotYet, |whole| {
                EngineValue::Is(Length::Whole(whole))
            })
        };
        let (width, height) = (element.video_width(), element.video_height());
        facts.size = EngineValue::Is((f64::from(width), f64::from(height)).into());
        facts.buffered = self.buffered().map_or(EngineValue::NotYet, EngineValue::Is);
        facts.has_volume = EngineValue::Is(self.has_volume);
        self.end.facts(facts);
    }

    /// The end of what there is without a gap from where the film is.
    fn buffered(&self) -> Option<Duration> {
        let (ranges, at) = (self.element.buffered(), self.element.current_time());
        let around = (0..ranges.length()).find_map(|index| {
            let (start, end) = (ranges.start(index).ok()?, ranges.end(index).ok()?);
            (start <= at + 0.1 && at <= end).then_some(end)
        });
        Duration::try_from_secs_f64(around?).ok()
    }
}

/// A place as the element takes it. The end of a film is a number of its own, of which ours is the
/// nearest nanosecond: a hair more is the end itself, which the element stays at.
fn seconds(place: Duration) -> f64 {
    place.as_secs_f64() + 1e-6
}

/// The browser says of an address it cannot use neither whether something is there nor what.
fn failure(error: Option<&MediaError>) -> VideoFailure {
    let (code, words) = error.map_or((0, String::new()), |it| (it.code(), it.message()));
    let (kind, own) = match code {
        MediaError::MEDIA_ERR_NETWORK => (VideoFailureKind::NoNetwork, "the network went"),
        MediaError::MEDIA_ERR_DECODE => (VideoFailureKind::NotPlayable, "the film is broken"),
        MediaError::MEDIA_ERR_SRC_NOT_SUPPORTED => (
            VideoFailureKind::Other,
            "there is no film at the address, or none this browser plays",
        ),
        _ => (VideoFailureKind::Other, "the browser gives no reason"),
    };
    VideoFailure::new(
        kind,
        if words.is_empty() {
            own
        } else {
            words.as_str()
        },
    )
}

impl EngineVideo for Player {
    fn order(&self, order: &VideoOrder) {
        let (film, before) = (&self.0, self.0.order.replace(*order));
        film.obey();
        // Where the element does already what is asked, no event says so.
        let is_paused = film.element.paused();
        if order.plays && before.plays && !is_paused && !film.is_at_its_end() {
            let clock = film.clock();
            if clock.speed > 0.0 {
                film.end.running(order.id, clock);
            } else {
                film.end.stopped(order.id, Stop::Waiting, clock);
            }
        } else if !order.plays && !before.plays && is_paused {
            film.end.stopped(order.id, Stop::Asked, film.clock());
        }
    }

    fn seek(&self, seek: SeekId, to: Duration, how: SeekTo) {
        let (film, place) = (&self.0, seconds(to));
        let element = &film.element;
        if element.ready_state() == HAVE_NOTHING {
            // The element begins there, and tells nobody.
            element.set_current_time(place);
            film.end.sought(seek, EngineClock::stands(to));
            return;
        }

        // It stands there by itself, and its own word on that is still to come.
        let had_ended = film.is_at_its_end();
        film.seek.set(Some(seek));
        // Chrome has none.
        let is_near = how == SeekTo::Near
            && Reflect::has(element, &JsValue::from_str("fastSeek")).unwrap_or(false)
            && element.fast_seek(place).is_ok();
        if !is_near {
            element.set_current_time(place);
        }
        if had_ended && film.order.get().plays {
            film.obey();
        }
        // A stream that is live goes nowhere, and no event says so.
        let goes = element.seeking() && element.seekable().length() > 0;
        if !goes && film.seek.take().is_some() {
            film.end.sought(seek, film.clock());
        }
    }

    fn look(&self) {
        self.0.end.course(self.0.clock());
    }

    fn place(&self, place: Option<&PicturePlace>) {
        let element = &self.0.element;
        let view = place.and_then(|place| place.container.get::<HtmlElement>());
        let (parent, style) = match view {
            Some(view) => (Some(view.clone()), SHOWN),
            None => (element.owner_document().and_then(|it| it.body()), HIDDEN),
        };
        let _ = element.set_attribute("style", style);
        // It is in the document again before the browser looks whether to pause it.
        let is_put = parent.is_some_and(|parent| parent.append_child(element).is_ok());
        if !is_put {
            self.0.end.lost("the document has no place for the picture");
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let element = &self.0.element;
        if let Some(heard) = self.0.hearing.take() {
            let listens = heard.as_ref().unchecked_ref();
            for event in EVENTS {
                let _ = element.remove_event_listener_with_callback(event, listens);
            }
        }
        let _ = element.pause();
        // A browser keeps what it loaded, and the decoder, until the element has another source.
        let _ = element.remove_attribute("src");
        element.load();
        element.remove();
    }
}

impl std::fmt::Debug for Player {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Player").finish_non_exhaustive()
    }
}
