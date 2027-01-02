//! `Visibility` -- show/hide a child, optionally preserving its state via
//! `Offstage`. Verifies the build branches and animation policy documented in
//! `crates/flui-widgets/src/interaction/visibility.rs`.

use flui_foundation::geometry::Size;
use flui_objects::RenderConstrainedBox;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use flui_animation::{Animation, AnimationController, DrivenController};
use flui_rendering::layout::Mounted;
use flui_view::environment::AnimationRegistryScope;
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView, StatelessView};
use flui_view::{BoxedView, IntoView, ViewExt, ViewState};
use flui_widgets::{SizedBox, Visibility};

const FRAME: Duration = Duration::from_millis(20);

#[derive(Clone, StatefulView)]
struct AnimationProbe {
    observer: Rc<RefCell<Option<AnimationController>>>,
    found_ambient: Rc<RefCell<Option<bool>>>,
    init_count: Arc<AtomicUsize>,
    dispose_count: Arc<AtomicUsize>,
}

struct AnimationProbeState {
    observer: Rc<RefCell<Option<AnimationController>>>,
    found_ambient: Rc<RefCell<Option<bool>>>,
    init_count: Arc<AtomicUsize>,
    dispose_count: Arc<AtomicUsize>,
    owner: Option<DrivenController>,
}

impl StatefulView for AnimationProbe {
    type State = AnimationProbeState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        AnimationProbeState {
            observer: self.observer.clone(),
            found_ambient: Rc::clone(&self.found_ambient),
            init_count: Arc::clone(&self.init_count),
            dispose_count: Arc::clone(&self.dispose_count),
            owner: None,
        }
    }
}

impl std::fmt::Debug for AnimationProbeState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimationProbeState")
            .finish_non_exhaustive()
    }
}

impl ViewState<AnimationProbe> for AnimationProbeState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.init_count.fetch_add(1, Ordering::Relaxed);
        let ambient = AnimationRegistryScope::maybe_of(ctx);
        *self.found_ambient.borrow_mut() = Some(ambient.is_some());
        let owner = AnimationController::builder(Duration::from_secs(1)).build_on(ambient.as_ref());
        *self.observer.borrow_mut() = Some(owner.controller().clone());
        self.owner = Some(owner);
    }

    fn dispose(&mut self) {
        self.dispose_count.fetch_add(1, Ordering::Relaxed);
        drop(self.owner.take());
    }

    fn build(&self, _view: &AnimationProbe, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(10.0, 10.0)
    }
}

type AnimationProbeFixture = (
    AnimationProbe,
    Rc<RefCell<Option<bool>>>,
    Arc<AtomicUsize>,
    Arc<AtomicUsize>,
);

fn animation_probe(observer: &Rc<RefCell<Option<AnimationController>>>) -> AnimationProbeFixture {
    let found_ambient = Rc::new(RefCell::new(None));
    let init_count = Arc::new(AtomicUsize::new(0));
    let dispose_count = Arc::new(AtomicUsize::new(0));
    (
        AnimationProbe {
            observer: observer.clone(),
            found_ambient: Rc::clone(&found_ambient),
            init_count: Arc::clone(&init_count),
            dispose_count: Arc::clone(&dispose_count),
        },
        found_ambient,
        init_count,
        dispose_count,
    )
}

#[derive(Clone, StatelessView)]
struct VisibilityToggleHost {
    visible: Arc<AtomicBool>,
    mounted: Arc<AtomicBool>,
    probe: AnimationProbe,
}

impl StatelessView for VisibilityToggleHost {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let child: BoxedView = if self.mounted.load(Ordering::Relaxed) {
            Visibility::new(self.probe.clone())
                .visible(self.visible.load(Ordering::Relaxed))
                .maintain_state(true)
                .boxed()
        } else {
            SizedBox::shrink().boxed()
        };
        child
    }
}

#[test]
pub(crate) fn maintained_child_mutes_and_resumes_without_remounting_as_visibility_changes() {
    let observer = Rc::new(RefCell::new(None));
    let (probe, found_ambient, init_count, dispose_count) = animation_probe(&observer);
    let visible = Arc::new(AtomicBool::new(true));
    let mounted = Arc::new(AtomicBool::new(true));
    let host = VisibilityToggleHost {
        visible: Arc::clone(&visible),
        mounted: Arc::clone(&mounted),
        probe,
    };
    // A new root view is how the host builds again; the window's own `AnimationRegistryScope` above
    // every root is the ambient one the probe finds.
    let root = || Constrain::loose(Size::new(100.0, 100.0)).child(host.clone());
    let mut t = Tester::mount(root());

    assert_eq!(*found_ambient.borrow(), Some(true));
    assert_eq!(init_count.load(Ordering::Relaxed), 1);
    assert_eq!(dispose_count.load(Ordering::Relaxed), 0);

    let controller = observer
        .borrow()
        .clone()
        .expect("mounted controller observer");
    controller.forward().expect("animation should start");
    t.pump_for(FRAME);
    t.pump_for(FRAME);
    let visible_value = controller.value();
    assert!(visible_value > 0.0, "the visible controller should advance");

    visible.store(false, Ordering::Relaxed);
    t.replace_root(root());
    t.pump_for(FRAME);
    t.pump_for(FRAME);
    let hidden_value = controller.value();
    assert_eq!(
        hidden_value, visible_value,
        "the hidden controller should remain at its visible value"
    );
    assert_eq!(init_count.load(Ordering::Relaxed), 1);
    assert_eq!(dispose_count.load(Ordering::Relaxed), 0);

    visible.store(true, Ordering::Relaxed);
    t.replace_root(root());
    t.pump_for(FRAME);
    t.pump_for(FRAME);
    assert!(
        controller.value() > hidden_value,
        "the controller should resume after becoming visible"
    );
    assert_eq!(init_count.load(Ordering::Relaxed), 1);
    assert_eq!(dispose_count.load(Ordering::Relaxed), 0);

    mounted.store(false, Ordering::Relaxed);
    t.replace_root(root());
    assert_eq!(dispose_count.load(Ordering::Relaxed), 1);
    let unmounted_value = controller.value();
    t.pump_for(FRAME);
    t.pump_for(FRAME);
    assert_eq!(
        controller.value(),
        unmounted_value,
        "disposing the probe should unregister it from ambient AnimationRegistry"
    );
    t.finish();
}

#[test]
pub(crate) fn hidden_without_maintain_state_shows_the_default_replacement() {
    let mut t = Tester::mount(
        Constrain::loose(Size::new(1000.0, 1000.0))
            .child(Visibility::new(SizedBox::new(30.0, 20.0)).visible(false)),
    );

    // Default replacement is SizedBox::shrink() -- the real 30x20 child must
    // be entirely absent, replaced by a zero-size box: the fixture's box and the
    // replacement are the only boxes, both empty.
    let sizes: Vec<Option<Size>> = t
        .frame()
        .render_all::<Mounted<RenderConstrainedBox>>()
        .into_iter()
        .map(|laid| laid.size)
        .collect();
    assert_eq!(sizes, [Some(Size::ZERO), Some(Size::ZERO)]);
    t.finish();
}
