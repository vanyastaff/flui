//! What a plugin frame takes out of its trees is destroyed before the frame returns, and the
//! plugin is told of a destructor that panicked (ADR-0541).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_hot_reload::PluginPipeline;
use flui_sdk::geometry::Size;
use flui_sdk::hooks::{PluginFrameError, TextContextHandle};
use flui_sdk::painting::{CustomPaintContext, CustomPainter};
use flui_sdk::view::prelude::*;
use flui_sdk::view::{RebuildHandle, RebuildReason};
use flui_sdk::widgets::{CustomPaint, SizedBox};

const SIZE: Size = Size {
    width: 40.0,
    height: 30.0,
};

/// Counts itself destroyed, and then fails when told to.
#[derive(Debug)]
struct Painter {
    destroyed: Rc<Cell<u32>>,
    fails: bool,
}

impl Drop for Painter {
    fn drop(&mut self) {
        self.destroyed.set(self.destroyed.get() + 1);
        assert!(!self.fails, "painter {} fails", self.destroyed.get());
    }
}

impl CustomPainter for Painter {
    fn paint(&self, _ctx: &mut CustomPaintContext<'_>) {}

    fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
        false
    }
}

/// Shows what `shown` holds, taken from it, so the trees alone hold it.
#[derive(Clone, StatelessView)]
struct Root(Toggle);

#[derive(Clone, StatefulView)]
struct Toggle {
    shown: Rc<RefCell<Option<BoxedView>>>,
    handle: Rc<RefCell<Option<RebuildHandle>>>,
}

struct PluginView;

impl StatelessView for Root {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.0.clone()
    }
}

impl StatefulView for Toggle {
    type State = PluginView;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> PluginView {
        *self.handle.borrow_mut() = Some(ctx.rebuild_handle());
        PluginView
    }
}

impl ViewState<Toggle> for PluginView {
    fn build(&self, view: &Toggle, _ctx: &dyn BuildContext) -> impl IntoView {
        view.shown
            .take()
            .unwrap_or_else(|| SizedBox::new(10.0, 10.0).boxed())
    }
}

#[test]
fn a_plugin_frame_destroys_what_it_removes_and_hands_a_failure_over() {
    for failing in 0..=2 {
        let destroyed = Rc::new(Cell::new(0));
        let painter = |fails| Painter {
            destroyed: Rc::clone(&destroyed),
            fails,
        };
        let toggle = Toggle {
            shown: Rc::new(RefCell::new(Some(
                CustomPaint::new()
                    .painter(painter(failing > 0))
                    .child(CustomPaint::new().painter(painter(failing > 1)))
                    .boxed(),
            ))),
            handle: Rc::default(),
        };
        let handle = Rc::clone(&toggle.handle);
        let mut pipeline = PluginPipeline::mount(Root(toggle), TextContextHandle::standalone())
            .expect("a test mounts one plugin pipeline");
        pipeline.draw_frame(SIZE).expect("the painters are shown");
        assert_eq!(destroyed.get(), 0);

        let handle = handle.borrow().clone().expect("the toggle is mounted");
        handle.schedule(RebuildReason::StateChange);
        let refused = pipeline.draw_frame(Size::new(f64::NAN, 1.0));
        assert!(matches!(refused, Err(PluginFrameError::InvalidSize(_))));
        assert_eq!(destroyed.get(), 0, "a refused frame builds nothing");
        pipeline
            .draw_frame(SIZE)
            .expect("a late destructor fails no frame");
        assert_eq!(
            destroyed.get(),
            2,
            "destroyed with the frame, {failing} failing"
        );

        let failure = pipeline.take_destructor_panic();
        let told = failure.map(|panic| (panic.payload_text, panic.unreported));
        let expected = (failing > 0).then(|| (Some("painter 1 fails".to_owned()), failing - 1));
        assert_eq!(told, expected);
        assert_eq!(pipeline.take_destructor_panic(), None, "it is taken once");
    }
}
