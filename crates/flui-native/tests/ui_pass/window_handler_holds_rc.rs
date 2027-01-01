//! A window's handler lives on its owner thread only, so it may hold
//! owner-local state such as an `Rc` (ADR-0254 §4).

use std::cell::Cell;
use std::rc::Rc;

use flui_native::{OwnerPlatform, WindowOpen};
use flui_platform::{
    CloseDecision, DispatchEventResult, FrameRequest, FrameRequestOutcome, PlatformInput,
    SurfaceChange, WindowHandler, WindowOptions,
};

struct Counting {
    seen: Rc<Cell<u32>>,
}

impl WindowHandler for Counting {
    fn input(&self, _event: PlatformInput) -> DispatchEventResult {
        self.seen.set(self.seen.get() + 1);
        DispatchEventResult::default()
    }

    fn state_changed(&self) {}

    fn frame_requested(&self, _request: FrameRequest) -> FrameRequestOutcome {
        FrameRequestOutcome::Declined
    }

    fn close_requested(&self) -> CloseDecision {
        CloseDecision::Close
    }

    fn closed(&self) {}

    fn surface_changed(&self, _change: SurfaceChange) {}

    fn back_requested(&self) {}
    fn location_requested(&self, _: String) {}
    fn back_gesture(&self, _: flui_platform::BackGestureEvent) {}

    fn native_view(
        &self,
        _: flui_foundation::NativeViewId,
        _: flui_platform::native_view::NativeViewEvent,
    ) {
    }
    fn menu_bar(&self, _: flui_platform::menu::MenuBarEvent) {}
    fn is_menu_entry_enabled(&self, _: flui_platform::menu::MenuEntryId) -> bool {
        false
    }
    fn lift(
        &self,
        _: flui_foundation::PressId,
    ) -> Option<flui_platform::transfer::drag::OsDragRequest> {
        None
    }

    fn popup_input(
        &self,
        _: flui_foundation::PopupId,
        _: flui_platform::PlatformInput,
    ) -> flui_platform::DispatchEventResult {
        flui_platform::DispatchEventResult::default()
    }
    fn popup(&self, _: flui_foundation::PopupId, _: flui_platform::popup::PopupEvent) {}
    fn popup_surface_changed(
        &self,
        _: flui_foundation::PopupId,
        _: flui_platform::popup::PopupSurfaceChange,
    ) {
    }
}

fn open(owner: &OwnerPlatform) -> Option<WindowOpen> {
    let seen = Rc::new(Cell::new(0_u32));
    owner
        .open_window(WindowOptions::default(), Rc::new(Counting { seen }))
        .ok()
}

fn main() {
    let _ = open;
}
