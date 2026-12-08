use flui_native::testing::{HeadlessDisplayControls, HeadlessPreferences};
use flui_native::{HostWindow, OwnerPlatform, PlatformProxy};
use flui_platform::haptics::{
    HapticCapabilities, HapticOutcome, HapticPattern, HapticRequest, PlatformHaptics,
};
use flui_platform::input::pointer::DeviceId;
use flui_platform::HapticFeedback;
use std::cell::Cell;
use std::rc::Rc;

fn assert_shared<T: Send + Sync + Clone>() {}

struct LocalHaptics(Rc<Cell<u32>>);

impl PlatformHaptics for LocalHaptics {
    fn perform(&self, _feedback: HapticFeedback) {
        self.0.set(self.0.get() + 1);
    }

    fn perform_with(&self, _feedback: HapticFeedback, _request: &HapticRequest) -> HapticOutcome {
        self.0.set(self.0.get() + 1);
        HapticOutcome::Submitted
    }

    fn play(
        &self,
        _pattern: &HapticPattern,
        _fallback: HapticFeedback,
        _request: &HapticRequest,
    ) -> HapticOutcome {
        self.0.set(self.0.get() + 1);
        HapticOutcome::Submitted
    }

    fn capabilities(&self, _source: Option<DeviceId>) -> HapticCapabilities {
        HapticCapabilities::FULL
    }
}

fn owner_context(owner: &OwnerPlatform, window: &Rc<dyn HostWindow>) {
    let _proxy: PlatformProxy = owner.proxy();
    let _ = owner.text_store_host(window);
    let turns = Rc::new(Cell::new(0_u32));
    let seen = Rc::clone(&turns);
    let _ = owner.on_wake(Box::new(move || seen.set(seen.get() + 1)));
    let haptics: Rc<dyn PlatformHaptics> = Rc::new(LocalHaptics(turns));
    haptics.perform(HapticFeedback::SelectionClick);
}

fn main() {
    assert_shared::<PlatformProxy>();
    // What the simulated operating system changes from any thread, as a
    // native display or preference source does.
    assert_shared::<HeadlessDisplayControls>();
    assert_shared::<HeadlessPreferences>();
    let _ = owner_context;
}
