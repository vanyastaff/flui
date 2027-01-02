//! [`VideoProgress`]: how much of a video was played, as a bar.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_foundation::geometry::{Rect, Size};
use flui_foundation::{ChangeNotifier, CreationSite, Listenable, Subscription};
use flui_painting::paint::Paint;
use flui_painting::styling::Color;
use flui_platform::video::{Length, Position, VideoState};
use flui_rendering::delegates::{CustomPaintContext, CustomPainter};
use flui_scheduler::Instant;
use flui_semantics::{
    NumericRange, SemanticsConfiguration, SemanticsRegion, SemanticsRegionKey, SemanticsRole,
};
use flui_view::prelude::*;
use flui_view::{WindowHandle, WindowSubscription};

use super::Video;
use super::picture::{Clock, Pictures, Wait};
use crate::{CustomPaint, ObservedVisibility, SizedBox, VisibilityObserver};

/// The shortest wait between two pictures of a bar, for a film so short that its edge crosses
/// several pixels in a frame.
const SHORTEST: Duration = Duration::from_millis(8);

/// How much of a [`Video`] was played and how much of it is there, as a bar that fills the width it
/// is given.
///
/// It builds nothing while the video plays. It paints itself again when its edge has come one pixel
/// of the display further, or its value another percent, and at no other moment: two hours over 800
/// pixels are a frame every nine seconds. One that nobody sees waits for nothing.
///
/// The bar runs from the left to the right in every language, as the time of a film does on the
/// controls of every system. It is full for a [`Live`](Length::Live) one. It takes no press: a
/// slider for the finger is made of a gesture and [`Video::seek`].
#[derive(Clone, StatefulView)]
pub struct VideoProgress {
    video: Video,
    height: f64,
    color: Color,
    semantic_label: Option<Rc<str>>,
    #[view(site)]
    site: CreationSite,
}

impl VideoProgress {
    /// The bar of `video`, white and four logical pixels high.
    #[must_use]
    #[track_caller]
    pub fn new(video: &Video) -> Self {
        Self {
            video: video.clone(),
            height: 4.0,
            color: Color::WHITE,
            semantic_label: None,
            site: CreationSite::here(),
        }
    }

    /// How high the bar is, in logical pixels.
    #[must_use]
    pub const fn height(mut self, height: f64) -> Self {
        self.height = height;
        self
    }

    /// The color of what was played. What is there and what is still to come have the same one,
    /// thinner.
    #[must_use]
    pub const fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    /// What a screen reader calls the bar. Its value is the share that was played, in percent.
    #[must_use]
    pub fn semantic_label(mut self, label: impl Into<Rc<str>>) -> Self {
        self.semantic_label = Some(label.into());
        self
    }
}

impl fmt::Debug for VideoProgress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VideoProgress")
            .field("height", &self.height)
            .field("color", &self.color)
            .finish_non_exhaustive()
    }
}

/// The state of a [`VideoProgress`].
pub struct VideoProgressState {
    bar: Rc<Bar>,
    window: Option<WindowHandle>,
}

impl fmt::Debug for VideoProgressState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VideoProgressState").finish_non_exhaustive()
    }
}

/// What the bar shows, and the wait for its next picture.
struct Bar {
    course: Cell<Option<Course>>,
    drawn: Cell<ProgressFractions>,
    /// The width of the bar in pixels of the display, as it was painted.
    width: Cell<f64>,
    is_painted: Cell<bool>,
    is_window_seen: Cell<bool>,
    changed: Rc<ChangeNotifier>,
    clock: Option<Clock>,
    wait: RefCell<Option<Wait>>,
    following: Cell<Option<Subscription>>,
    watching: Cell<Option<WindowSubscription>>,
}

/// Where the video is at each moment, as far as a bar shows it.
#[derive(Clone, Copy, PartialEq)]
struct Course {
    position: Position,
    length: Length,
    buffered: Duration,
}

/// The shares of the whole that a picture shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct ProgressFractions {
    played: f64,
    there: f64,
    /// The share means something: the video is neither unknown nor without an end.
    has_end: bool,
}

/// How many whole pixels of `width` the share fills.
fn pixels(share: f64, width: f64) -> f64 {
    // A moment is a whole number of nanoseconds, so an edge may come a hair before its pixel.
    (share * width + 1e-4).floor().min(width)
}

impl ProgressFractions {
    /// The pixels of a bar of `width`, and the percent a reader says: where they are the same, the
    /// picture is.
    fn look(self, width: f64) -> (f64, f64, Option<f64>) {
        let edges = (pixels(self.played, width), pixels(self.there, width));
        (edges.0, edges.1, self.percent())
    }

    fn percent(self) -> Option<f64> {
        self.has_end.then(|| pixels(self.played, 100.0))
    }
}

impl Course {
    fn of(state: &VideoState) -> Option<Self> {
        Some(Self {
            position: state.position,
            length: state.facts.length.ok()?,
            buffered: state.facts.buffered.ok().unwrap_or_default(),
        })
    }

    fn at(&self, now: Instant) -> ProgressFractions {
        let share = |time: Duration| match self.length {
            Length::Live => 1.0,
            Length::Whole(whole) if whole.is_zero() => 0.0,
            Length::Whole(whole) => (time.as_secs_f64() / whole.as_secs_f64()).min(1.0),
        };
        let played = share(self.position.at(now));
        ProgressFractions {
            played,
            there: share(self.buffered).max(played),
            has_end: matches!(self.length, Length::Whole(_)),
        }
    }

    /// How long a bar of `width` pixels stays as it is: its edge in the pixel it is in, and its
    /// value at the percent.
    fn stays(&self, now: Instant, width: f64) -> Option<Duration> {
        let played = self.at(now).played;
        let Length::Whole(whole) = self.length else {
            return None;
        };
        if whole.is_zero() || played >= 1.0 {
            return None;
        }
        let next = |steps: f64| (pixels(played, steps) + 1.0) / steps;
        let share = next(width).min(next(100.0)).min(1.0);
        let next = Duration::try_from_secs_f64(whole.as_secs_f64() * share).ok()?;
        let at = self.position.reaches(next.min(whole))?;
        Some(at.saturating_duration_since(now).max(SHORTEST))
    }
}

impl Bar {
    fn new(pictures: Option<&Rc<Pictures>>, window: Option<&WindowHandle>) -> Rc<Self> {
        let bar = Rc::new(Self {
            course: Cell::new(None),
            drawn: Cell::default(),
            width: Cell::new(0.0),
            is_painted: Cell::new(false),
            is_window_seen: Cell::new(true),
            changed: Rc::new(ChangeNotifier::new()),
            clock: pictures.and_then(|pictures| pictures.clock().cloned()),
            wait: RefCell::default(),
            following: Cell::new(None),
            watching: Cell::new(None),
        });
        let own = Rc::downgrade(&bar);
        let watched = window.map(|window| {
            window.subscribe(move |state| {
                if let Some(bar) = own.upgrade() {
                    bar.window_seen(state.is_seen());
                }
            })
        });
        if let Some(Ok((state, watching))) = watched {
            bar.is_window_seen.set(state.is_seen());
            bar.watching.set(Some(watching));
        }
        if let Some(pictures) = pictures {
            let own = Rc::downgrade(&bar);
            let following = pictures.video().follow(move |video| {
                if let Some(bar) = own.upgrade() {
                    bar.follow(Course::of(&video.state()));
                }
            });
            bar.following.set(Some(following));
        }
        bar
    }

    fn follow(self: &Rc<Self>, course: Option<Course>) {
        if self.course.replace(course) != course {
            self.goes_on();
        }
    }

    fn painted(self: &Rc<Self>, is_painted: bool) {
        if self.is_painted.replace(is_painted) != is_painted {
            self.goes_on();
        }
    }

    fn window_seen(self: &Rc<Self>, is_seen: bool) {
        if self.is_window_seen.replace(is_seen) != is_seen {
            self.goes_on();
        }
    }

    /// Shows the bar as it is now, and waits for the moment it is another one.
    fn goes_on(self: &Rc<Self>) {
        let width = self.width.get();
        let before = self.drawn.get();
        self.comes_to_now();
        if before.look(width) != self.drawn.get().look(width) {
            self.changed.notify_listeners();
        }
    }

    /// The bar is painted over `width` pixels, and is to be as it is now if that is another width.
    fn set_width(self: &Rc<Self>, width: f64) {
        if self.width.replace(width).to_bits() != width.to_bits() {
            self.comes_to_now();
        }
    }

    fn comes_to_now(self: &Rc<Self>) {
        drop(self.wait.take());
        let Some(clock) = &self.clock else { return };
        let (now, width) = (clock.now(), self.width.get());
        let course = self.course.get();
        let drawn = course.map_or_else(ProgressFractions::default, |course| course.at(now));
        self.drawn.set(drawn);
        if !self.is_painted.get() || !self.is_window_seen.get() || width < 1.0 {
            return;
        }
        let Some(stays) = course.and_then(|course| course.stays(now, width)) else {
            return;
        };
        let own: Weak<Self> = Rc::downgrade(self);
        let wait = clock.after(stays, move || {
            if let Some(bar) = own.upgrade() {
                bar.goes_on();
            }
        });
        drop(self.wait.replace(Some(wait)));
    }
}

impl StatefulView for VideoProgress {
    type State = VideoProgressState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> VideoProgressState {
        let window = ctx.window();
        VideoProgressState {
            bar: Bar::new(self.video.0.pictures.as_ref().ok(), window.as_ref()),
            window,
        }
    }
}

impl ViewState<VideoProgress> for VideoProgressState {
    fn did_update_view(&mut self, old_view: &VideoProgress, new_view: &VideoProgress) {
        let pictures = |view: &VideoProgress| view.video.0.pictures.as_ref().ok().map(Rc::as_ptr);
        if pictures(old_view) != pictures(new_view) {
            let is_painted = self.bar.is_painted.get();
            let pictures = new_view.video.0.pictures.as_ref().ok();
            self.bar = Bar::new(pictures, self.window.as_ref());
            self.bar.is_painted.set(is_painted);
        }
    }

    fn build(&self, view: &VideoProgress, _ctx: &dyn BuildContext) -> impl IntoView {
        let painter = BarPainter {
            bar: Rc::clone(&self.bar),
            color: view.color,
            label: view.semantic_label.clone(),
        };
        let bar = Rc::downgrade(&self.bar);
        VisibilityObserver::new(
            move |_ctx, seen: ObservedVisibility| {
                if let Some(bar) = bar.upgrade() {
                    bar.painted(seen.fraction > 0.0);
                }
            },
            SizedBox::new(f64::INFINITY, view.height).child(CustomPaint::new().painter(painter)),
        )
    }
}

struct BarPainter {
    bar: Rc<Bar>,
    color: Color,
    label: Option<Rc<str>>,
}

impl fmt::Debug for BarPainter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BarPainter")
            .field("drawn", &self.bar.drawn.get())
            .finish_non_exhaustive()
    }
}

impl CustomPainter for BarPainter {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let (size, ratio) = (ctx.size(), ctx.device_pixel_ratio().get());
        self.bar.set_width(size.width * ratio);
        let (played, there, _) = self.bar.drawn.get().look(size.width * ratio);
        let (played, there) = (played / ratio, there / ratio);
        for (from, to, opacity) in [
            (0.0, played, 1.0),
            (played, there, 0.5),
            (there, size.width, 0.25),
        ] {
            if to > from {
                let color = self
                    .color
                    .with_opacity(f64::from(self.color.opacity()) * opacity);
                let paint = Paint::fill(color);
                let part = Rect::from_ltrb(from, 0.0, to, size.height);
                ctx.canvas().draw_rect(part, &paint);
            }
        }
    }

    fn should_repaint(&self, old: &dyn CustomPainter) -> bool {
        (old as &dyn Any).downcast_ref::<Self>().is_none_or(|old| {
            old.color != self.color || old.label != self.label || !Rc::ptr_eq(&old.bar, &self.bar)
        })
    }

    fn repaint(&self) -> Option<Rc<dyn Listenable>> {
        Some(Rc::clone(&self.bar.changed) as Rc<dyn Listenable>)
    }

    fn semantics_regions(&self, size: Size) -> Vec<SemanticsRegion> {
        let mut config = SemanticsConfiguration::new().with_role(SemanticsRole::ProgressBar);
        if let Some(label) = &self.label {
            config.set_label(label);
        }
        if let Some(percent) = self.bar.drawn.get().percent() {
            config.set_value(format!("{percent}%"));
            if let Ok(range) = NumericRange::try_new(percent, 0.0, 100.0, 1.0) {
                config.set_numeric_range(range);
            }
        }
        let whole = Rect::from_ltwh(0.0, 0.0, size.width, size.height);
        vec![SemanticsRegion::new(SemanticsRegionKey(0), whole, config)]
    }
}
