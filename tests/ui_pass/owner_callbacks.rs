use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use flui::animation::{Animation, AnimationController, AnimationStatus, AnimationRegistry};
use flui::foundation::ChangeNotifier;
use flui::prelude::{BuildContext, IntoView, StatefulView, ViewState};
use flui::scheduler::{FrameWaker, PostFrameHandle, UpdateScheduler};
use flui::view::{LifecycleContext, environment::AnimationRegistryScope};
use flui::widgets::SizedBox;
use flui_testing::host::{HeadlessHost, HeadlessWindow};

fn require_thread_spawnable<T: Send + Sync + 'static>(_: T) {}

#[derive(Clone, StatefulView)]
struct CaptureRegistry(Rc<RefCell<Option<AnimationRegistry>>>);

struct CaptureRegistryState;

impl StatefulView for CaptureRegistry {
    type State = CaptureRegistryState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        *self.0.borrow_mut() = AnimationRegistryScope::maybe_of(ctx);
        CaptureRegistryState
    }
}

impl ViewState<CaptureRegistry> for CaptureRegistryState {
    fn build(&self, _view: &CaptureRegistry, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(10.0, 10.0)
    }
}

fn main() {
    let mut host = HeadlessHost::new(HeadlessWindow::new(10, 10));
    let captured = Rc::new(RefCell::new(None));
    host.attach(&CaptureRegistry(Rc::clone(&captured)))
        .expect("attach");
    let _ = host.pump(Duration::ZERO);
    let calls = Rc::new(Cell::new(0));
    let observed = calls.clone();
    host.post_frame_handle()
        .schedule(move |_| observed.set(observed.get() + 1))
        .expect("live owner");
    host.request_frame();
    let _ = host.pump(Duration::from_millis(16));
    assert_eq!(calls.get(), 1, "the UI runtime's next frame runs the post-frame callback");

    let notifier = ChangeNotifier::new();
    let observed = calls.clone();
    let _listening = notifier.listen(Rc::new(move || observed.set(observed.get() + 1)));
    notifier.notify_listeners();

    let animation_registry = captured
        .borrow()
        .clone()
        .expect("the window provides an AnimationRegistry in LifecycleContext");
    let mut owner = AnimationController::builder(Duration::from_millis(100)).build_on(Some(&animation_registry));
    let controller = owner.controller().clone();
    let observed = calls.clone();
    controller
        .listen_status(Rc::new(move |status| {
            if status == AnimationStatus::ForwardSettled {
                observed.set(observed.get() + 1);
            }
        }))
        .forget();
    let outcome = controller.forward().expect("live controller");
    let observed = calls.clone();
    outcome.when_complete_or_cancel(move |result| {
        assert!(result.is_ok());
        observed.set(observed.get() + 1);
    });
    let _ = host.pump(Duration::ZERO);
    let _ = host.pump(Duration::from_millis(100));
    assert_eq!(calls.get(), 4);
    owner.dispose();
    assert!(animation_registry.is_empty());
    assert!(matches!(
        controller.forward(),
        Err(flui::animation::AnimationError::Disposed)
    ));

    let scheduler = UpdateScheduler::new();
    let _post_frame = PostFrameHandle::new(&scheduler);
    let wake: FrameWaker = scheduler.frame_waker();
    require_thread_spawnable(wake);
}
