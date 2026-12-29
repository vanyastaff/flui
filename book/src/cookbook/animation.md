# Animation

Flutter counterpart: `AnimatedContainer`, `AnimatedOpacity`, `AnimationController`,
`FadeTransition`.

Most animation in an application is *implicit*: a widget such as `AnimatedContainer`,
`AnimatedOpacity`, `AnimatedAlign`, `AnimatedPadding`, `AnimatedScale` or `AnimatedSize` takes the
target value, and when a rebuild gives it a new one, it animates from where it is to the new
target. There is no controller to create or dispose.

The panel below widens when its button is pressed and narrows when it is pressed again:

```rust
use std::time::Duration;

use flui::animation::curves;
use flui::prelude::*;
use flui::widgets::{AnimatedContainer, MotionBuilder};

#[derive(Clone, StatefulView)]
struct Panel;

struct PanelState {
    open: Signal<bool>,
}

impl StatefulView for Panel {
    type State = PanelState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> PanelState {
        PanelState { open: ctx.signal(false) }
    }
}

impl ViewState<Panel> for PanelState {
    fn build(&self, _view: &Panel, ctx: &dyn BuildContext) -> impl IntoView {
        let open = self.open;
        let width = if open.get(ctx) { 300.0 } else { 100.0 };
        Column::new((
            RawButton::new(Text::new("Toggle"))
                .on_pressed(move |ctx| open.update(ctx, |o| *o = !*o)),
            AnimatedContainer::new()
                .width(width)
                .height(40.0)
                .color(Color::rgb(0x00, 0x6A, 0x6A))
                .duration(Duration::from_millis(300))
                .curve(curves::EASE_IN_OUT),
        ))
    }
}
# use flui::rendering::layout::Mounted;
# use flui::rendering::objects::RenderContainer;
# use flui::testing::scenario::{Tester, find};
# let mut t = Tester::mount(Panel);
# let width = |t: &mut Tester<_>| {
#     t.frame().only::<Mounted<RenderContainer>>().expect("one panel").size.expect("laid out").width
# };
# assert_eq!(width(&mut t), 100.0);
# t.tap(&find::button("Toggle"));
# t.pump_for(Duration::from_millis(150));
# let halfway = width(&mut t);
# // 150 ms into a 300 ms ease-in-out run is the middle of the curve.
# assert!((170.0..230.0).contains(&halfway), "mid-animation width {halfway}");
# let _settled = t.settle();
# assert_eq!(width(&mut t), 300.0);
# // Pressed again mid-run, the panel turns around from where it is: no frame jumps, and it
# // never falls back to its closed width.
# t.tap(&find::button("Toggle"));
# t.pump_for(Duration::from_millis(150));
# let closing = width(&mut t);
# t.tap(&find::button("Toggle"));
# let mut previous = width(&mut t);
# assert!(previous > closing - 80.0 && previous < closing, "{closing} became {previous}");
# let mut lowest = previous;
# for _ in 0..30 {
#     t.pump();
#     let now = width(&mut t);
#     assert!((now - previous).abs() < 30.0, "the width jumped from {previous} to {now}");
#     lowest = lowest.min(now);
#     previous = now;
# }
# assert!(lowest > 120.0, "the panel closed before it turned around: {lowest}");
# let _settled = t.settle();
# assert_eq!(width(&mut t), 300.0);
```

- The widget keeps the value it shows between rebuilds. A new target in the middle of a run
  starts from the current value and keeps its velocity, so pressing Toggle twice quickly turns
  the panel around smoothly instead of jumping.
- `duration` and `curve` shape a timed run; `spring` (a `SpringDescription`) replaces both with a
  physical spring that settles by itself. Both come from `MotionBuilder`, which every implicit
  widget implements; the default is 200 ms ease-in-out.
- Frames are driven by the presentation's clock. Under `flui::testing` that clock is manual, so
  a test steps it with `pump_for` and reads the value at a known time, as the hidden lines of the
  sample do.

When the animation is not a reaction to a changed value (a loop, a sequence, a value a gesture
drives), an `AnimationController` drives it explicitly and a *transition* widget
(`FadeTransition`, `ScaleTransition`, `SlideTransition`, `RotationTransition`, `SizeTransition`)
or an `AnimatedBuilder` paints from it. The controller and its curves live in `flui::animation`;
the transitions are in
[`crates/flui-widgets/src/transitions/`](https://github.com/vanyastaff/flui/tree/main/crates/flui-widgets/src/transitions).
