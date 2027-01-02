//! The view's hardware keyboard: which presses the window hears, which UIKit
//! is left, and the repeat of a held key. The rules are
//! [`ios_keys`](crate::input::apple::ios_keys)'s.

use flui_foundation::panic::FirstPanic;
use flui_platform::{EventTime, PlatformInput};
use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message};
use objc2_foundation::NSSet;
use objc2_ui_kit::UIPress;

use super::FluiView;
use crate::input::apple::ios_keys::KeyboardField;
use crate::input::apple::ios_keys::{PressPhase, RepeatTick};
use crate::owner::apple::ios::NativeOwner;
use crate::owner::panic_boundary::{AfterPanic, os_entry};

impl FluiView {
    /// Deliver each hardware keyboard press of `presses` the window hears,
    /// and give `forward` the ones UIKit is to have: those the system's
    /// keyboard types from, and those no keyboard sent. UIKit has them
    /// whichever delivery panics, or a key it saw go down would never come
    /// up; the first panic resumes after.
    pub(super) fn take_presses(
        &self,
        presses: &NSSet<UIPress>,
        phase: PressPhase,
        forward: impl FnOnce(&NSSet<UIPress>),
    ) {
        self.pin_for_native_callback();
        let mut failure = FirstPanic::new();
        let mut left = Vec::new();
        failure.contain(|| {
            self.with_input_frame(|| {
                let mut failure = FirstPanic::new();
                for press in presses.to_vec() {
                    failure.contain(|| self.take_press(press, phase, &mut left));
                }
                failure.resume();
            });
        });
        if !left.is_empty() {
            failure.contain(|| forward(&NSSet::from_retained_slice(&left)));
        }
        failure.resume();
    }

    /// Deliver `press` to the window or put it in `left`, or both.
    fn take_press(
        &self,
        press: Retained<UIPress>,
        phase: PressPhase,
        left: &mut Vec<Retained<UIPress>>,
    ) {
        let mtm = self.mtm();
        let read = self.ivars().input.borrow_mut().press(&press, phase, mtm);
        let Some((usage, event)) = read else {
            left.push(press);
            return;
        };
        // Asked again for each press: the one before may have moved the focus
        // or ended a composition.
        let text = self.ivars().text.get();
        let field = text.map_or(KeyboardField::None, |text| text.keyboard_field());
        let now = web_time::Instant::now();
        let route = (self.ivars().hardware_keys.borrow_mut()).press(usage, &event, field, now);
        if route.reaches_keyboard() {
            if let Some(text) = text {
                text.keyboard_given(usage, &event, field);
            }
            left.push(press);
        }
        self.arm_key_repeat();
        if route.reaches_window() {
            self.delivery()
                .dispatch_input(PlatformInput::Keyboard(event));
        }
    }

    /// The keyboard left the view: the held key repeats no more, and the
    /// release of one the system's keyboard was given may go elsewhere.
    pub(super) fn stop_key_repeat(&self) {
        self.ivars().hardware_keys.borrow_mut().held.stop();
        if let Some(text) = self.ivars().text.get() {
            text.keyboard_left();
        }
    }

    /// Whether the window has the keyboard: this view or its text input is
    /// the first responder of the key window. A native view, a dialog of the
    /// system or another scene has it otherwise, and may be told the release
    /// of a key pressed here.
    fn has_keyboard(&self) -> bool {
        let is_key = self.window().is_some_and(|window| window.isKeyWindow());
        let types = || {
            (self.ivars().text.get())
                .is_some_and(|text| text.keyboard_field() != KeyboardField::None)
        };
        is_key && (self.isFirstResponder() || types())
    }

    /// Set a timer for the held key's next repeat, where none is out for it.
    /// The timer holds the view weakly, and one whose key was released finds
    /// nothing to repeat.
    fn arm_key_repeat(&self) {
        let Some(at) = self.ivars().hardware_keys.borrow_mut().held.arm() else {
            return;
        };
        let delay = at.saturating_duration_since(web_time::Instant::now());
        let Ok(when) = dispatch2::DispatchTime::try_from(delay) else {
            return;
        };
        let view = NativeOwner::new(objc2::rc::Weak::from_retained(&self.retain()), self.mtm());
        let _ = dispatch2::DispatchQueue::main().after(when, move || {
            os_entry(
                "a held key's repeat",
                (),
                AfterPanic::Answer(|()| ()),
                move || {
                    let marker = MainThreadMarker::new()
                        .expect("BUG: the main queue runs on the main thread");
                    if let Some(view) = view.get(marker).load() {
                        view.key_repeat_due(at);
                    }
                },
            );
        });
    }

    /// The repeat timer set for `at` fired.
    fn key_repeat_due(&self, at: web_time::Instant) {
        if !self.has_keyboard() {
            self.stop_key_repeat();
        }
        let time = EventTime::from_nanos(crate::input::event_timestamp_ns());
        let now = web_time::Instant::now();
        let repeat_tick = (self.ivars().hardware_keys.borrow_mut().held).fired(at, now, time);
        if repeat_tick != RepeatTick::Stale {
            self.arm_key_repeat();
        }
        if let RepeatTick::Repeat(event) = repeat_tick {
            self.pin_for_native_callback();
            self.with_input_frame(|| {
                self.delivery()
                    .dispatch_input(PlatformInput::Keyboard(event));
            });
        }
    }
}
