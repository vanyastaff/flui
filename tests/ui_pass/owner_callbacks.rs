use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use flui::animation::{Animation, AnimationController, AnimationStatus, Vsync};
use flui::foundation::ChangeNotifier;
use flui::prelude::{BuildContext, IntoView, StatefulView, ViewState};
use flui::scheduler::{FrameWaker, PostFrameHandle, UpdateScheduler};
use flui::view::{LifecycleContext, environment::VsyncScope};
use flui::widgets::SizedBox;
use flui_testing::host::{HeadlessHost, HeadlessWindow};

fn require_thread_spawnable<T: Send + Sync + 'static>(_: T) {}

#[derive(Clone, StatefulView)]
struct CaptureVsync(Rc<RefCell<Option<Vsync>>>);

struct CaptureVsyncState;

impl StatefulView for CaptureVsync {
    type State = CaptureVsyncState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        *self.0.borrow_mut() = VsyncScope::maybe_of(ctx);
        CaptureVsyncState
    }
}

impl ViewState<CaptureVsync> for CaptureVsyncState {
    fn build(&self, _view: &CaptureVsync, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(10.0, 10.0)
    }
}

fn main() {
    let mut host = HeadlessHost::new(HeadlessWindow::new(10, 10));
    let captured = Rc::new(RefCell::new(None));
    host.attach(&CaptureVsync(Rc::clone(&captured)))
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

    let vsync = captured
        .borrow()
        .clone()
        .expect("the window provides a Vsync in LifecycleContext");
    let mut owner = AnimationController::builder(Duration::from_millis(100)).build_on(Some(&vsync));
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
    assert!(vsync.is_empty());
    assert!(matches!(
        controller.forward(),
        Err(flui::animation::AnimationError::Disposed)
    ));

    let scheduler = UpdateScheduler::new();
    let _post_frame = PostFrameHandle::new(&scheduler);
    let wake: FrameWaker = scheduler.frame_waker();
    require_thread_spawnable(wake);
}
