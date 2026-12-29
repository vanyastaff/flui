//! `OverflowBar` mounted as an application mounts it: its children take no flex parent data,
//! and its row follows the ambient direction, a change of it included. Its layout is pinned by
//! the `harness_overflow_bar_*` rows of `flui-objects`.

use std::panic::{AssertUnwindSafe, catch_unwind};

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Size};
use flui_foundation::panic::{discard_payload, payload_text};
use flui_objects::{
    MainAxisAlignment, OverflowBarAlignment, RenderConstrainedBox, VerticalDirection,
};
use flui_rendering::layout::Mounted;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{Tester, find};
use flui_view::prelude::*;
use flui_view::{Signal, StatefulView};
use flui_widgets::{
    Column, Directionality, Expanded, Flexible, OverflowBar, RawButton, SizedBox, Spacer, Text,
};

/// The message a mount of `view` fails with.
fn refusal(view: impl IntoView) -> String {
    let payload = catch_unwind(AssertUnwindSafe(|| {
        let _tester = Tester::mount(Constrain::loose(Size::new(200.0, 100.0)).child(view));
    }))
    .expect_err("a flex child under an overflow bar was mounted");
    // The payload is discarded before anything here can panic, so a payload that is not text
    // is still dropped under containment.
    let message = payload_text(payload.as_ref()).map(str::to_owned);
    discard_payload(payload);
    message.expect("the refusal is a text panic")
}

/// A child that brings flex parent data meets the composition diagnostic when it is mounted,
/// naming the flex provider and the bar, not a layout that reads the wrong parent data. A
/// `Spacer` is an `Expanded` around an empty box, so the diagnostic names the `Expanded`. The
/// check is an `assert!`, so a release build refuses it too.
#[test]
fn an_expanded_child_of_an_overflow_bar_is_refused() {
    for (child, provider, view) in [
        (
            "Expanded",
            "Expanded",
            OverflowBar::new(vec![
                SizedBox::new(30.0, 20.0).boxed(),
                Expanded::new(SizedBox::new(20.0, 20.0)).boxed(),
            ]),
        ),
        (
            "Flexible",
            "Flexible",
            OverflowBar::new(vec![
                SizedBox::new(30.0, 20.0).boxed(),
                Flexible::new(SizedBox::new(20.0, 20.0)).boxed(),
            ]),
        ),
        (
            "Spacer",
            "Expanded",
            OverflowBar::new(vec![
                SizedBox::new(30.0, 20.0).boxed(),
                Spacer::new().boxed(),
            ]),
        ),
    ] {
        let message = refusal(view);
        assert!(
            message.contains(&format!("Incorrect use of ParentDataView `{provider}`")),
            "{child}: the diagnostic does not name `{provider}`: {message}"
        );
        assert!(
            message.contains("RenderOverflowBar"),
            "{child}: the diagnostic does not name the bar: {message}"
        );
    }
}

/// A bar under a direction a button flips.
#[derive(Clone, StatefulView)]
struct FlippingBar;

struct FlippingBarState {
    direction: Signal<TextDirection>,
}

impl StatefulView for FlippingBar {
    type State = FlippingBarState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        FlippingBarState {
            direction: ctx.signal(TextDirection::Rtl),
        }
    }
}

impl ViewState<FlippingBar> for FlippingBarState {
    fn build(&self, _view: &FlippingBar, ctx: &dyn BuildContext) -> impl IntoView {
        let direction = self.direction;
        Column::new((
            RawButton::new(Text::new("Flip")).on_pressed(move |ctx| {
                direction.update(ctx, |direction| {
                    *direction = match direction {
                        TextDirection::Ltr => TextDirection::Rtl,
                        TextDirection::Rtl => TextDirection::Ltr,
                    };
                })
            }),
            Directionality::new(
                direction.get(ctx),
                OverflowBar::new((SizedBox::new(30.0, 20.0), SizedBox::new(40.0, 10.0)))
                    .spacing(10.0),
            ),
        ))
    }
}

/// The offsets of the bar's two children in the bar, told apart by their sizes.
fn child_offsets(tester: &mut Tester) -> [Offset; 2] {
    let boxes = tester.frame().render_all::<Mounted<RenderConstrainedBox>>();
    [Size::new(30.0, 20.0), Size::new(40.0, 10.0)].map(|size| {
        let [child] = boxes
            .iter()
            .filter(|geometry| geometry.size == Some(size))
            .collect::<Vec<_>>()[..]
        else {
            panic!("no single child of {size:?} among {boxes:?}");
        };
        child.offset
    })
}

#[test]
fn an_overflow_bar_lays_its_row_out_in_the_ambient_direction() {
    let mut tester = Tester::mount(FlippingBar);
    // The row is 80 wide: right to left, the first child takes its right end.
    assert_eq!(
        child_offsets(&mut tester),
        [Offset::new(50.0, 0.0), Offset::new(0.0, 5.0)]
    );
    tester.tap(&find::button("Flip"));
    assert_eq!(
        child_offsets(&mut tester),
        [Offset::new(0.0, 0.0), Offset::new(40.0, 5.0)],
        "a change of direction lays the bar out again"
    );
    tester.finish();
}

/// Each setting of the widget reaches the layout: the row's alignment, and the column's
/// spacing, alignment and direction.
#[test]
fn an_overflow_bar_hands_its_settings_to_its_layout() {
    let bar = || {
        OverflowBar::new((SizedBox::new(30.0, 20.0), SizedBox::new(40.0, 10.0)))
            .spacing(10.0)
            .alignment(MainAxisAlignment::Center)
            .overflow_spacing(5.0)
            .overflow_alignment(OverflowBarAlignment::End)
            .overflow_direction(VerticalDirection::Up)
    };

    // Room for the row of 80: centred in the 200 an alignment takes.
    let mut tester = Tester::mount(Constrain::loose(Size::new(200.0, 100.0)).child(bar()));
    assert_eq!(
        child_offsets(&mut tester),
        [Offset::new(60.0, 0.0), Offset::new(100.0, 5.0)]
    );
    tester.finish();

    // No room: a column from the bottom, each child at the right, 5 apart.
    let mut tester = Tester::mount(Constrain::loose(Size::new(60.0, 100.0)).child(bar()));
    assert_eq!(
        child_offsets(&mut tester),
        [Offset::new(30.0, 15.0), Offset::new(20.0, 0.0)]
    );
    tester.finish();
}
