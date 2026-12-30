//! The view's hardware keyboard: which presses the window hears, which UIKit
//! is left, and the repeat of a held key. The rules are
//! [`ios_keys`](crate::input::apple::ios_keys)'s.

use flui_platform::{EventTime, PlatformInput};
use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message};
use objc2_foundation::NSSet;
use objc2_ui_kit::UIPress;

use super::FluiView;
use crate::input::apple::ios_keys::{Fired, PressPhase};
use crate::owner::apple::ios::NativeOwner;
use crate::owner::panic_boundary::{AfterPanic, os_entry};
use crate::text::KeyboardField;

impl FluiView {
    /// Deliver each hardware keyboard press of `presses` the window hears,
    /// and answer the ones UIKit is to have: those the system's keyboard
    /// types from, and those no keyboard sent.
    pub(super) fn dispatch_presses(
        &self,
        presses: &NSSet<UIPress>,
        phase: PressPhase,
    ) -> Retained<NSSet<UIPress>> {
        let mtm = self.mtm();
        let mut left = Vec::new();
        for press in presses.to_vec() {
            let read = self.ivars().input.borrow_mut().press(&press, phase, mtm);
            let Some((usage, event)) = read else {
                left.push(press);
                continue;
            };
            // Asked again for each press: the one before may have moved the
            // focus or ended a composition.
            let field =
                (self.ivars().text.get()).map_or(KeyboardField::None, |text| text.keyboard_field());
            let route = self
                .ivars()
                .press_routes
                .borrow_mut()
                .route(usage, &event, field);
            if route.reaches_keyboard() {
                left.push(press);
            }
            if route.reaches_window() {
                let now = web_time::Instant::now();
                self.ivars().held_key.borrow_mut().heard(usage, &event, now);
                self.arm_key_repeat();
                self.delivery()
                    .dispatch_input(PlatformInput::Keyboard(event));
            } else if phase == PressPhase::Began {
                self.stop_key_repeat();
            }
        }
        NSSet::from_retained_slice(&left)
    }

    /// The held key repeats no more.
    pub(super) fn stop_key_repeat(&self) {
        self.ivars().held_key.borrow_mut().stop();
    }

    /// Set a timer for the held key's next repeat, where none is out for it.
    /// The timer holds the view weakly, and one whose key was released finds
    /// nothing to repeat.
    fn arm_key_repeat(&self) {
        let Some(at) = self.ivars().held_key.borrow_mut().arm() else {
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
        let time = EventTime::from_nanos(crate::input::event_timestamp_ns());
        let fired = (self.ivars().held_key.borrow_mut()).fired(at, web_time::Instant::now(), time);
        if fired != Fired::Stale {
            self.arm_key_repeat();
        }
        if let Fired::Repeat(event) = fired {
            self.pin_for_native_callback();
            self.with_input_frame(|| {
                self.delivery()
                    .dispatch_input(PlatformInput::Keyboard(event));
            });
        }
    }
}
