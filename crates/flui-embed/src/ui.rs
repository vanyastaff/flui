//! The interface and its turn.

use std::num::NonZeroUsize;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use flui_foundation::geometry::{DevicePixelRatio, DeviceSize, InvalidMetrics, WindowMetrics};
use flui_foundation::{FrameEpoch, ManualClock, MonotonicClock, PresentationAddress};
use flui_interaction::gesture::GestureProfiles;
use flui_layer::ScenePublication;
use flui_painting::FontCollection;
use flui_platform::{Cursor, EventTime, FrameRequest, PlatformInput, PlatformWindow};
use flui_runtime::owner::WindowObservation;
use flui_runtime::platform_input_time;
use flui_runtime::presentation::PresentationWindow;
use flui_runtime::settledness::Unsettled;
use flui_runtime::sink::{FrameSink, Settled, SubmitVerdict};
use flui_runtime::ui_runtime::{RuntimeHostServices, TurnDue, UiRuntime, UiRuntimeError};
use flui_scheduler::ClockSource;
use flui_view::IntoView;
use web_time::Instant;

use crate::frame::{FRAMES_ALIVE, FrameLink};
use crate::landing::Landings;
#[cfg(feature = "wgpu-31")]
use crate::painter::{PaintLink, PainterLink, PictureOwed};
use crate::wake::LoopWake;
use crate::window::EmbeddedWindow;
use crate::{EmbedOptions, EmbeddedFrame, NextTurn, TextInputTarget, Turn};

/// Why an interface was not made.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum EmbedError {
    /// The size is one no picture has.
    #[error("the interface has no such size: {0}")]
    Size(#[from] InvalidMetrics),
    /// The runtime of the interface was not made.
    #[error("the interface's runtime was not made: {0}")]
    Runtime(#[from] UiRuntimeError),
}

/// Whether an input is the interface's.
///
/// A key is, when the shortcut or the focused widget it reached handled it. A pointer is, when
/// something of the interface takes it where it is, and so is the rest of a contact or a pinch
/// that began there; a wheel is, for as long as what it scrolls goes on taking it. Over a place
/// that shows nothing, or that lets pointers through, a pointer is the application's, and a contact
/// stays that until it is lifted. Of everything else the interface does not say, and the answer is
/// [`No`](Self::No).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "an input was used or it was not, and the application acts on both"
)]
pub enum InputHandled {
    /// The application leaves it to the interface.
    Yes,
    /// The application may use it.
    No,
}

/// An interface inside an application's own loop. See the [crate's documentation](crate).
///
/// It stays on the thread that made it. Its methods take `&mut self`, so a callback of the
/// interface, which runs inside one of them, has no way back into it.
pub struct EmbeddedUi {
    runtime: UiRuntime,
    window: Rc<EmbeddedWindow>,
    clock: ManualClock,
    link: Arc<FrameLink>,
    #[cfg(feature = "wgpu-31")]
    painter: Arc<PainterLink>,
    wake: Arc<LoopWake>,
    fonts: FontCollection,
    /// The generation of `fonts` the interface was last told of.
    fonts_seen: u64,
    /// Kept from turn to turn, so an interface at rest asks nothing of the heap.
    unsettled: Unsettled,
    /// Whose each contact is that has not ended.
    landings: Landings,
    /// Whether a frame of the interface was given: until then there is nothing to point at.
    pictured: bool,
}

impl std::fmt::Debug for EmbeddedUi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EmbeddedUi")
            .field("metrics", &self.window.metrics())
            .field("elapsed", &self.clock.elapsed())
            .finish_non_exhaustive()
    }
}

impl EmbeddedUi {
    /// Makes the interface that shows `root`. It is shown and has the keyboard until the
    /// application says otherwise, and its first [`turn`](Self::turn) builds it.
    ///
    /// # Errors
    ///
    /// [`EmbedError::Size`] for a side below one pixel, and [`EmbedError::Runtime`] when the
    /// runtime could not be made.
    pub fn try_new(options: EmbedOptions, root: impl IntoView) -> Result<Self, EmbedError> {
        let EmbedOptions {
            size,
            scale,
            now,
            wake,
            fonts,
            capabilities,
            platform,
        } = options;
        let metrics = WindowMetrics::try_new(size, scale)?;
        let wake = Arc::new(LoopWake::new(wake));
        let window = Rc::new(EmbeddedWindow::new(metrics, Arc::clone(&wake)));
        let clock = ManualClock::starting_at(now);
        let fonts = fonts.unwrap_or_else(FontCollection::new);
        let needs_redraw = Arc::new(AtomicBool::new(false));
        let frame_wake = {
            let (wake, needs_redraw) = (Arc::clone(&wake), Arc::clone(&needs_redraw));
            Arc::new(move || {
                needs_redraw.store(true, Ordering::Relaxed);
                wake.wake();
            })
        };
        let mut host = RuntimeHostServices::new(
            frame_wake,
            needs_redraw,
            &fonts,
            ClockSource::Manual(clock.clone()),
        )
        .with_owner_turn({
            let wake = Arc::clone(&wake);
            Arc::new(move || wake.wake())
        })
        // The floor guards a settlement whose wake may be lost. A frame here leaves its verdict
        // and wakes in its own `Drop`, so the settlement cannot be.
        .with_floor_owed(|_| false)
        // A frame is drawn when the application likes, and nothing draws beside it.
        .with_tracks_in_frames();
        if let Some(capabilities) = capabilities {
            host = host.with_capabilities(capabilities);
        }
        let runtime = UiRuntime::try_new(
            PresentationWindow::new(Rc::clone(&window) as Rc<dyn PlatformWindow>, None)
                .with_gesture_profiles(GestureProfiles::preset(platform))
                .with_platform(platform),
            scale.get(),
            host,
        )?;
        runtime
            .attach_root_widget(&flui_widgets::app_root(root))
            .expect("BUG: a runtime made here has no root yet");
        let link = Arc::new(FrameLink::new(
            PresentationAddress {
                ui_runtime_id: runtime.id(),
                presentation_id: runtime.presentation_id(),
            },
            Arc::clone(&wake),
        ));
        #[cfg(feature = "wgpu-31")]
        let painter = Arc::new(PainterLink::new(
            Arc::clone(&link),
            runtime
                .texture_registry(runtime.presentation_id())
                .expect("BUG: a runtime made here has its presentation"),
            Arc::clone(&wake),
        ));
        Ok(Self {
            runtime,
            window,
            clock,
            link,
            #[cfg(feature = "wgpu-31")]
            painter,
            wake,
            fonts_seen: fonts.generation(),
            fonts,
            unsettled: Unsettled::new(now),
            landings: Landings::default(),
            pictured: false,
        })
    }

    /// Brings the interface to `now`: serves what came due, runs its animations and builds the
    /// frame it owes, if it owes one.
    ///
    /// `now` is the interface's only time. One before the last is taken as the last.
    ///
    /// A frame the application drops undrawn is offered again by the next turn, and the drop wakes
    /// it. An application that drops every frame and turns at once on that wake has a loop without
    /// a pause: one that has nothing to draw on says so with [`set_visible`](Self::set_visible).
    ///
    /// # Panics
    ///
    /// With the first panic of a callback of the interface that nothing in it contained. The step that
    /// ran it finishes its own work before it unwinds, and the steps after it are left to the next
    /// turn, which the wake asks for.
    pub fn turn(&mut self, now: Instant) -> Turn {
        let turning = self.wake.turning();
        self.catch_up(now);
        let address = self.link.address();
        #[cfg(feature = "wgpu-31")]
        let words = self.painter.words();
        // One at a time: a panic out of one leaves the rest for the next turn.
        while let Some(settlement) = self.link.take_ended() {
            // A frame that ends after a newer one was drawn has no record any more: `Stale`.
            let _: Settled = self.runtime.settle_frame(settlement);
        }
        #[cfg(feature = "wgpu-31")]
        self.hear_painter(words);
        let fonts = self.fonts.generation();
        if self.fonts_seen != fonts {
            self.fonts_seen = fonts;
            self.runtime.fonts_changed();
        }
        let asked = self.runtime.drain_owner_inbox();
        let due = match self.runtime.turn_due(&mut self.unsettled) {
            // A redraw asked for by name, with nothing behind it the list could count.
            TurnDue::Nothing if asked && self.runtime.runs_frames() => TurnDue::Frame,
            due => due,
        };
        let frame = match due {
            TurnDue::Frame => self.frame(address),
            TurnDue::Background => {
                self.runtime.pump_background();
                None
            }
            TurnDue::Nothing => None,
        };
        let _ = self.runtime.turn_due(&mut self.unsettled);
        let next = match self.unsettled.wake() {
            // One that a callback of this turn dropped.
            _ if self.link.has_ended() || self.painter_has_word() => NextTurn::Now,
            Some(at) if at <= self.unsettled.at() => NextTurn::Now,
            Some(at) => NextTurn::At(at),
            None => NextTurn::WhenWoken,
        };
        turning.finish();
        Turn { frame, next }
    }

    /// Makes the link for the painter that draws this interface from now on
    /// ([`EmbeddedPainter::try_new`](crate::EmbeddedPainter::try_new)). It may go to another
    /// thread.
    ///
    /// Each call makes the one before it old: a painter that has an older link draws no more, so
    /// an application that restarts its render thread links again and need not wait for the
    /// painter that was there. The next turn answers with a whole frame, at rest too.
    #[cfg(feature = "wgpu-31")]
    pub fn link(&self) -> PaintLink {
        self.painter.link()
    }

    /// Whether the painter said something no turn has heard.
    #[cfg(feature = "wgpu-31")]
    fn painter_has_word(&self) -> bool {
        self.painter.has_word()
    }

    #[cfg(not(feature = "wgpu-31"))]
    #[expect(
        clippy::unused_self,
        reason = "what it answers with a painter reads one"
    )]
    const fn painter_has_word(&self) -> bool {
        false
    }

    /// Owes the painter the picture it asked for, and reports the panics of the code it drew.
    /// After the settlements, with the count of `words` read before them: a frame lost with a device
    /// waits no more once there is another.
    #[cfg(feature = "wgpu-31")]
    fn hear_painter(&self, words: u64) {
        match self.painter.take_owed(words) {
            Some(PictureOwed::Anew) => self.runtime.redraw_primary_scene_anew(),
            Some(PictureOwed::Again) => self.runtime.redraw_primary_scene(),
            None => {}
        }
        let address = self.link.address();
        for caught in self.painter.take_panics() {
            self.runtime
                .report_contained_panic(address, caught.payload(), caught.location());
        }
    }

    /// Runs the runtime's frame, and gives what it published.
    fn frame(&mut self, address: PresentationAddress) -> Option<EmbeddedFrame> {
        self.runtime.note_frame_request(
            address.presentation_id,
            FrameRequest::new(self.event_time(self.clock.now())),
        );
        let mut sink = TurnSink {
            size: self.window.metrics().physical(),
            link: &self.link,
            frame: None,
        };
        let _ = self.runtime.pump(&mut self.clock.clone(), &mut sink);
        let frame = sink.frame;
        self.pictured |= frame.is_some();
        frame
    }

    /// Gives the interface an input: a pointer, a key, text an input method composed.
    ///
    /// Positions are in logical pixels from the interface's corner. An event's time is what
    /// [`event_time`](Self::event_time) makes of the instant it happened. An event later than the
    /// last turn brings the interface's time to its own, so a long press or a double tap is
    /// counted from when it happened. What the widgets change is in the next [`turn`](Self::turn),
    /// which the application calls without waiting for the time the last one named.
    ///
    /// A key is heard here. A pointer is heard here too when the newest picture of the interface was
    /// drawn and a turn has taken note of it, and otherwise by the turn after that, so that it meets
    /// the picture the user saw. An application that always has a frame on its render thread has it
    /// one frame late.
    ///
    /// Several contacts in one [`PointerFrame`](flui_platform::PointerFrame) have one answer, and it is
    /// the interface's when one of them is. An application whose own scene is touched too gives each
    /// contact's event by itself.
    pub fn input(&mut self, input: PlatformInput) -> InputHandled {
        let happened = platform_input_time(&input).and_then(|time| {
            let since = Duration::from_nanos(time.as_nanos());
            self.clock.epoch().checked_add(since)
        });
        if let Some(happened) = happened {
            self.catch_up(happened);
        }
        let address = self.runtime.presentation_id();
        // Asked before the event is heard: what it reaches may move what lies under it.
        let landed = self.lands(&input);
        if landed.is_some() && !self.pictured {
            // Held for the first frame, it would be the application's and the interface's.
            return InputHandled::No;
        }
        let handled = self
            .runtime
            .enter(|runtime| runtime.handle_input_addressed(address, input));
        if landed.unwrap_or(handled) {
            InputHandled::Yes
        } else {
            InputHandled::No
        }
    }

    /// Whether a pointer input is the interface's; `None` for another input. A frame of several
    /// contacts is when one of them is.
    fn lands(&mut self, input: &PlatformInput) -> Option<bool> {
        let events = match input {
            PlatformInput::Pointer(event) => std::slice::from_ref(event),
            PlatformInput::PointerFrame(frame) => frame.events(),
            _ => return None,
        };
        let (runtime, visible) = (&self.runtime, self.window.is_visible());
        let address = runtime.presentation_id();
        // Each is asked, so that each contact is remembered.
        Some(events.iter().fold(false, |landed, event| {
            landed
                | self.landings.takes(event, || {
                    visible && runtime.enter(|runtime| runtime.takes_pointer_event(address, event))
                })
        }))
    }

    /// Brings the clock to `at`; one behind it moves nothing.
    fn catch_up(&self, at: Instant) {
        // `advance` takes the difference: the clock is this interface's alone, so nothing moves it
        // in between.
        let ahead = at.saturating_duration_since(self.clock.now());
        if !ahead.is_zero() {
            self.clock.advance(ahead);
        }
    }

    /// The time of an event that happened at `at`, as [`input`](Self::input) takes it. An instant
    /// before the one the interface was made at is that one.
    #[must_use]
    pub fn event_time(&self, at: Instant) -> EventTime {
        let since = at.saturating_duration_since(self.clock.epoch());
        EventTime::from_nanos(u64::try_from(since.as_nanos()).unwrap_or(u64::MAX))
    }

    /// Lays the interface out for `size` device pixels at `scale`. The next frame has the new size.
    ///
    /// # Errors
    ///
    /// [`InvalidMetrics`] for a side below one pixel, as of a minimised window. Nothing changes.
    pub fn resize(
        &mut self,
        size: DeviceSize,
        scale: DevicePixelRatio,
    ) -> Result<(), InvalidMetrics> {
        let metrics = WindowMetrics::try_new(size, scale)?;
        if self.window.set_metrics(metrics) {
            self.observe(WindowObservation::State);
            self.observe(WindowObservation::Metrics(metrics));
        }
        Ok(())
    }

    /// Says whether the application shows the interface. While it does not, a turn answers no
    /// frame, animations stand still, and timers and tasks go on; the first turn after it shows
    /// the interface again answers what changed.
    ///
    /// An application with nothing to draw on (a covered window, a loading screen) says `false`
    /// here. One that drops the frames instead is offered each again.
    pub fn set_visible(&mut self, visible: bool) {
        if self.window.set_visible(visible) {
            self.observe(WindowObservation::State);
            self.observe(WindowObservation::Visibility(visible));
        }
    }

    /// Says whether the interface has the keyboard. One that loses it lets go of the keys it holds
    /// and ends the gestures under way, and the widget that had the focus has it again after.
    pub fn set_focused(&mut self, focused: bool) {
        if self.window.set_focused(focused) {
            self.observe(WindowObservation::State);
            self.observe(WindowObservation::Focus(focused));
        }
    }

    fn observe(&self, observation: WindowObservation) {
        let address = self.link.address();
        // The painter takes a frame's size from the frame, so there is no surface to resize here.
        self.runtime
            .apply_window_observation(address, observation, &|_| {});
    }

    /// The cursor the interface asks for where the pointer is, as of the last turn or input.
    #[must_use]
    pub fn cursor(&self) -> Cursor {
        self.window.cursor()
    }

    /// Where the interface takes text, for the application's input method; `None` while no field
    /// has the focus.
    #[must_use]
    pub fn text_input_target(&self) -> Option<TextInputTarget> {
        self.window.text_input_target()
    }
}

impl Drop for EmbeddedUi {
    fn drop(&mut self) {
        self.wake.retire();
    }
}

/// The sink of one turn: it keeps the scene for whoever draws the frame, and the frame's own end
/// settles it.
struct TurnSink<'a> {
    size: DeviceSize,
    link: &'a Arc<FrameLink>,
    frame: Option<EmbeddedFrame>,
}

impl FrameSink for TurnSink<'_> {
    fn surface_size(&mut self) -> (u32, u32) {
        (
            self.size.width.unsigned_abs(),
            self.size.height.unsigned_abs(),
        )
    }

    fn in_flight_limit(&mut self) -> NonZeroUsize {
        const { NonZeroUsize::new(FRAMES_ALIVE).expect("an interface may have a frame alive") }
    }

    fn submit(&mut self, epoch: FrameEpoch, publication: ScenePublication) -> SubmitVerdict {
        self.frame = Some(EmbeddedFrame::new(
            publication,
            epoch,
            self.size,
            Arc::clone(self.link),
        ));
        SubmitVerdict::Queued
    }
}
