//! The interface the tests embed, the application around it and the events it sends.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use flui_embed::{EmbedOptions, EmbeddedFrame, EmbeddedUi, Turn, testing};
use flui_foundation::geometry::{DevicePixelRatio, Offset, Size};
use flui_interaction::events::{
    PointerEvent, PointerKind, make_down_event, make_move_event, make_up_event,
};
use flui_painting::styling::Color;
use flui_platform::input::pointer::PointerButtons;
use flui_platform::{EventTime, PlatformInput, TargetPlatform};
use flui_view::prelude::*;
use flui_view::{LifecycleContext, RebuildHandle, RebuildReason};
use flui_widgets::{
    AnimatedContainer, GestureDetector, Listener, MotionBuilder as _, SizedBox, Stack,
};
use web_time::Instant;

/// How long the panel takes to its new width.
pub(crate) const WIDENS: Duration = Duration::from_millis(200);
/// The time between the turns of a loop that draws all the time.
pub(crate) const FRAME: Duration = Duration::from_millis(16);
pub(crate) const SCALE: DevicePixelRatio = DevicePixelRatio::ONE;

/// Code a test has the panel run once.
pub(crate) type Hook = Rc<RefCell<Option<Box<dyn FnOnce()>>>>;

/// A panel that a double tap widens over [`WIDENS`], and that counts the gestures it heard.
#[derive(Clone, Default, StatefulView)]
pub(crate) struct Panel {
    pub(crate) wide: Rc<Cell<bool>>,
    pub(crate) double_taps: Rc<Cell<u32>>,
    pub(crate) long_presses: Rc<Cell<u32>>,
    pub(crate) presses: Rc<Cell<u32>>,
    pub(crate) in_a_build: Hook,
    pub(crate) in_a_press: Hook,
    rebuild: Rc<RefCell<Option<RebuildHandle>>>,
}

pub(crate) struct PanelState;

impl Panel {
    /// Widens the panel, or brings it back, as a double tap does.
    pub(crate) fn toggle(&self) {
        self.wide.set(!self.wide.get());
        self.rebuild();
    }

    /// Has the panel built again.
    pub(crate) fn rebuild(&self) {
        let rebuild = self.rebuild.borrow().clone().expect("the panel is built");
        rebuild.schedule(RebuildReason::StateChange);
    }
}

fn run(hook: &Hook) {
    let code = hook.borrow_mut().take();
    if let Some(code) = code {
        code();
    }
}

impl StatefulView for Panel {
    type State = PanelState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> PanelState {
        self.rebuild.replace(Some(ctx.rebuild_handle()));
        PanelState
    }
}

impl ViewState<Panel> for PanelState {
    fn build(&self, view: &Panel, _: &dyn BuildContext) -> impl IntoView {
        let (tapped, pressed) = (view.clone(), Rc::clone(&view.long_presses));
        let presses = Rc::clone(&view.presses);
        let in_a_press = Rc::clone(&view.in_a_press);
        run(&view.in_a_build);
        let width = if view.wide.get() { 300.0 } else { 100.0 };
        let panel = Listener::new()
            .on_pointer_down(move |_, _| {
                presses.set(presses.get() + 1);
                run(&in_a_press);
            })
            .child(
                AnimatedContainer::new()
                    .duration(WIDENS)
                    .width(width)
                    .height(100.0)
                    .color(Color::RED)
                    .child(SizedBox::shrink()),
            );
        Stack::new((GestureDetector::new()
            .child(panel)
            .on_double_tap(move |_| {
                tapped.double_taps.set(tapped.double_taps.get() + 1);
                tapped.toggle();
            })
            .on_long_press(move |_| pressed.set(pressed.get() + 1)),))
    }
}

/// An application with a loop of its own: the time it is, and how often it was woken.
pub(crate) struct Application {
    pub(crate) ui: EmbeddedUi,
    pub(crate) now: Instant,
    pub(crate) woken: Arc<AtomicUsize>,
}

impl Application {
    /// Embeds `root`, 400 by 300 pixels large, from `now` on.
    pub(crate) fn starting_at(now: Instant, root: impl IntoView) -> Self {
        Self::with(now, root, |options| options)
    }

    /// The same with the options `set` gives.
    pub(crate) fn with(
        now: Instant,
        root: impl IntoView,
        set: impl FnOnce(EmbedOptions) -> EmbedOptions,
    ) -> Self {
        let woken = Arc::new(AtomicUsize::new(0));
        let wakes = Arc::clone(&woken);
        let options = EmbedOptions::new(Size::new(400, 300), SCALE, now)
            .platform(TargetPlatform::Unknown)
            .on_wake(move || {
                wakes.fetch_add(1, Ordering::SeqCst);
            });
        Self {
            ui: EmbeddedUi::try_new(set(options), root).expect("the size has an area"),
            now,
            woken,
        }
    }

    pub(crate) fn new(root: impl IntoView) -> Self {
        Self::starting_at(Instant::now(), root)
    }

    /// Passes `time`, and turns.
    pub(crate) fn turn_after(&mut self, time: Duration) -> Turn {
        self.now += time;
        self.ui.turn(self.now)
    }

    /// Turns with no time passed.
    pub(crate) fn turn(&mut self) -> Turn {
        self.turn_after(Duration::ZERO)
    }

    /// Draws every frame until a turn answers that nothing is due, with no time passed.
    pub(crate) fn settle(&mut self) {
        for _ in 0..10 {
            let turn = self.turn();
            let more = turn.frame.is_some();
            turn.frame.into_iter().for_each(draw);
            if !more && turn.next != flui_embed::NextTurn::Now {
                return;
            }
        }
        panic!("the interface did not come to rest in ten turns");
    }

    /// Lets the panel go to its other width: it is rebuilt, and the next frame of the animation is
    /// its first that shows a new one.
    pub(crate) fn begin_widening(&mut self, panel: &Panel) {
        panel.toggle();
        for time in [Duration::ZERO, FRAME] {
            self.turn_after(time).frame.into_iter().for_each(draw);
        }
    }

    /// The wakes since this was asked last.
    pub(crate) fn take_wakes(&self) -> usize {
        self.woken.swap(0, Ordering::SeqCst)
    }

    /// Moves a mouse over the middle of the panel.
    pub(crate) fn hover(&mut self) {
        let mut event = make_move_event(Offset::new(50.0, 50.0), PointerKind::Mouse)
            .expect("a position on the panel");
        let PointerEvent::Move(over) = &mut event else {
            unreachable!("a move was made");
        };
        over.buttons = PointerButtons::NONE;
        let _ = self.ui.input(PlatformInput::Pointer(event));
    }

    /// Presses the panel, or lets go of it, now.
    pub(crate) fn pointer(&mut self, down: bool) {
        let time = self.ui.event_time(self.now);
        let _ = self.ui.input(pointer(down, time));
    }

    pub(crate) fn tap(&mut self) {
        self.pointer(true);
        self.pointer(false);
    }
}

/// Settles `frame` as a painter that drew it does.
pub(crate) fn draw(frame: EmbeddedFrame) {
    let _ = testing::draw(frame);
}

/// A finger on the panel, or off it, at `time`.
pub(crate) fn pointer(down: bool, time: EventTime) -> PlatformInput {
    let at = Offset::new(50.0, 50.0);
    let make = if down { make_down_event } else { make_up_event };
    let mut event = make(at, PointerKind::Touch).expect("a position on the panel");
    match &mut event {
        PointerEvent::Down(press) => press.sample.time = time,
        PointerEvent::Up(release) => release.sample.time = time,
        _ => unreachable!("a press or a release was made"),
    }
    PlatformInput::Pointer(event)
}
