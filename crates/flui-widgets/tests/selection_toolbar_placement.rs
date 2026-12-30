//! When a selection's handles are built again for a change of where their
//! ends stand: a field's and an area's handles follow a move by themselves,
//! and only the toolbar, placed against the overlay, needs them built again
//! when the ends move under it. A change of the clips alone and a new scale
//! factor build nothing.
//!
//! The selection sits in a page whose clip and offset the test drives by
//! signals, over a child that does not rebuild with the page, so a handle
//! built again was built for the watch of its end.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::{DevicePixelRatio, Rect};
use flui_interaction::focus::FocusNode;
use flui_painting::typography::TextStyle;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::wire::Role as WireRole;
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};
use flui_testing::widgets::SharedSignal;
use flui_view::prelude::*;
use flui_view::{BoxedView, ViewExt};
use flui_widgets::{
    ClipRect, Column, EditableText, HandleInfo, SelectionArea, SelectionHandles,
    SelectionMenuPolicy, Semantics, SizedBox, Text, TextEditingController, Transform, WidgetsApp,
};

use crate::media_query_fields::StaticChild;

const WORDS: &str = "alpha beta gamma";

/// Square handles that count how often they are built.
#[derive(Clone, Default)]
struct Counted(Rc<Cell<usize>>);

impl SelectionHandles for Counted {
    fn build(&self, _info: &HandleInfo, _ctx: &dyn BuildContext) -> BoxedView {
        self.0.set(self.0.get() + 1);
        SizedBox::new(22.0, 22.0).boxed()
    }
}

/// `content` clipped to `clip` and moved down by `shift`, both read from
/// signals; `content` itself is not rebuilt when they change.
#[derive(Clone, StatefulView)]
struct Stage {
    clip: SharedSignal<Rect<f64>>,
    shift: SharedSignal<f64>,
    content: BoxedView,
}

struct StageState {
    clip: Signal<Rect<f64>>,
    shift: Signal<f64>,
}

impl StatefulView for Stage {
    type State = StageState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        StageState {
            clip: self.clip.bind(ctx),
            shift: self.shift.bind(ctx),
        }
    }
}

impl ViewState<Stage> for StageState {
    fn build(&self, view: &Stage, ctx: &dyn BuildContext) -> impl IntoView {
        Transform::translate(0.0, self.shift.get(ctx)).child(
            ClipRect::new()
                .clipper(self.clip.get(ctx))
                .child(StaticChild {
                    inner: view.content.clone(),
                }),
        )
    }
}

/// A mounted selection under a [`Stage`], with the count of its handles'
/// builds.
struct Scene {
    t: Tester,
    clip: SharedSignal<Rect<f64>>,
    shift: SharedSignal<f64>,
    builds: Rc<Cell<usize>>,
}

/// The whole 400 by 300 window.
const WHOLE: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 400.0, 300.0);

impl Scene {
    /// `selection`, given the counted handles, a toolbar's room below the
    /// top of the page, so the toolbar goes over the line.
    fn new(selection: impl FnOnce(Counted) -> BoxedView) -> Self {
        let counted = Counted::default();
        let builds = Rc::clone(&counted.0);
        let content = Column::new((
            SizedBox::new(400.0, 80.0),
            SizedBox::new(400.0, 40.0).child(selection(counted)),
        ))
        .boxed();
        let (clip, shift) = (SharedSignal::new(WHOLE), SharedSignal::new(0.0));
        let stage = Stage {
            clip: clip.clone(),
            shift: shift.clone(),
            content,
        };
        let t = Tester::mount_in(
            WidgetsApp::new(stage),
            TestWindow::new(WindowSpec::new(400, 300)),
        );
        Self {
            t,
            clip,
            shift,
            builds,
        }
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.t.pump_for(Duration::from_millis(16));
        }
    }

    /// A touch long press on the first word.
    fn long_press(&mut self) {
        self.t.perform(
            &Gesture::new()
                .pointer(
                    Pointer::touch(LogicalPoint::new(20.0, 90.0))
                        .down()
                        .hold(Duration::from_millis(800))
                        .up(),
                )
                .build(),
        );
        self.settle();
    }

    fn toolbar_shown(&mut self) -> bool {
        !self
            .t
            .find_all(&find::role(WireRole::Toolbar).all())
            .is_empty()
    }

    /// The handles' builds after `change` and the frames it takes.
    fn builds_after(&mut self, change: impl FnOnce(&mut Self)) -> usize {
        let before = self.builds.get();
        change(self);
        self.settle();
        self.builds.get() - before
    }

    /// The clip, the scale factor and the offset each changed in turn,
    /// with the toolbar shown when `toolbar`; each is undone before the next.
    fn check(mut self, toolbar: bool) {
        self.long_press();
        assert!(self.builds.get() > 0, "the long press shows the handles");
        assert_eq!(self.toolbar_shown(), toolbar);

        // The clip cuts into the line on each side, then is whole again.
        for clip in [
            Rect::from_ltrb(0.0, 0.0, 390.0, 290.0),
            Rect::from_ltrb(5.0, 85.0, 400.0, 300.0),
            WHOLE,
        ] {
            let built = self.builds_after(|scene| scene.clip.set(clip));
            assert_eq!(built, 0, "a clip of {clip:?} builds no handle");
        }

        for ratio in [2.0, 1.0] {
            let built = self.builds_after(|scene| {
                scene
                    .t
                    .platform()
                    .set_scale_factor(DevicePixelRatio::try_new(ratio).expect("a valid ratio"));
            });
            assert_eq!(built, 0, "a scale factor of {ratio} builds no handle");
        }

        let built = self.builds_after(|scene| scene.shift.set(10.0));
        if toolbar {
            assert!(built > 0, "a move under the toolbar builds the handles");
        } else {
            assert_eq!(built, 0, "a move with no toolbar builds no handle");
        }
        assert_eq!(self.toolbar_shown(), toolbar);
        self.t.finish();
    }
}

/// A field over [`WORDS`], heard as "Field".
fn field(counted: Counted, policy: SelectionMenuPolicy) -> BoxedView {
    let field = EditableText::new(
        TextEditingController::with_text(WORDS),
        FocusNode::with_debug_label("field"),
    )
    .text_style(TextStyle::default().with_font_size(16.0))
    .handles(counted)
    .menu_policy(policy);
    Semantics::new().label("Field").child(field).boxed()
}

fn area(counted: Counted, policy: SelectionMenuPolicy) -> BoxedView {
    SelectionArea::new(Column::new((
        Text::new(WORDS).style(TextStyle::default().with_font_size(16.0)),
    )))
    .handles(counted)
    .menu_policy(policy)
    .boxed()
}

/// A field's handles are built again when their ends move under the
/// toolbar, and not for a clip, a scale factor, or a move with no toolbar.
///
/// Red-check: build the handles again for any change their watch hears
/// (the clip builds them), or for a move with no toolbar shown.
/// ```diff
/// src/text/editable_text/handles.rs
/// -                        let placed = rebuilt || (moved && handles.menu.toolbar_shown());
/// +                        let placed = true;
/// ```
/// ```diff
/// src/text/editable_text/handles.rs
/// -                        let placed = rebuilt || (moved && handles.menu.toolbar_shown());
/// +                        let placed = rebuilt || moved;
/// ```
#[test]
fn a_field_s_handles_are_built_again_only_for_a_move_under_its_toolbar() {
    Scene::new(|counted| field(counted, SelectionMenuPolicy::ALWAYS)).check(true);
    Scene::new(|counted| field(counted, SelectionMenuPolicy::NEVER)).check(false);
}

/// An area's handles are built again when their ends move under the
/// toolbar, and not for a clip, a scale factor, or a move with no toolbar.
///
/// Red-check: build the handles again for any change their watch hears
/// (the clip builds them), or for a move with no toolbar shown.
/// ```diff
/// src/text/selection_area/handles.rs
/// -                if changed || (moved && model.handles.menu.toolbar_shown()) {
/// +                if true {
/// ```
/// ```diff
/// src/text/selection_area/handles.rs
/// -                if changed || (moved && model.handles.menu.toolbar_shown()) {
/// +                if changed || moved {
/// ```
#[test]
fn an_area_s_handles_are_built_again_only_for_a_move_under_its_toolbar() {
    Scene::new(|counted| area(counted, SelectionMenuPolicy::ALWAYS)).check(true);
    Scene::new(|counted| area(counted, SelectionMenuPolicy::NEVER)).check(false);
}
