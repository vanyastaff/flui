//! A strip of what stands in a row, to go along with a pointer, with the arrow keys and as a slider of
//! assistive technology.

use std::rc::Rc;

use flui::geometry::{Offset, Size};
use flui::interaction::{
    FocusNode, Key, KeyEvent, KeyEventResult, KeyState, NamedKey, PointerDispatch, PointerEventExt,
    TapUpDetails,
};
use flui::painting::CustomPainter;
use flui::painting::typography::TextStyle;
use flui::prelude::*;
use flui::semantics::NumericRange;
use flui::view::SignalError;
use flui::widgets::{DragSlot, Focus, FocusRing};

use crate::look::Way;

/// What a strip is of. An event may come before the view of the one before it is built, so what goes
/// on from where a person is reads that as the event comes.
pub(super) trait Along: Clone + 'static {
    /// What assistive technology calls the strip.
    const LABEL: &'static str;
    const IDENTIFIER: &'static str;
    const HEIGHT: f64;

    /// Where a person is, in words.
    fn told(&self) -> String;

    /// The number of where they are, among those they can go to.
    fn numbers(&self) -> Option<NumericRange>;

    /// Whether there is one more `way` of where they are.
    fn has_next(&self, way: Way) -> bool;

    /// Goes to the next one `way`, if there is one.
    fn step(&self, ctx: &mut EventContext<'_>, way: Way) -> Result<(), SignalError>;

    /// Goes to the last one `way`.
    fn go_to_end(&self, ctx: &mut EventContext<'_>, way: Way) -> Result<(), SignalError>;

    /// Goes to the one that has `number`, or else to the last one before it.
    fn go_to_number(&self, ctx: &mut EventContext<'_>, number: f64) -> Result<(), SignalError>;

    /// Goes to the one that is drawn the nearest to `x` on a strip of `width`.
    fn go_to_point(
        &self,
        ctx: &mut EventContext<'_>,
        x: f64,
        width: f64,
    ) -> Result<(), SignalError>;

    /// Marks the one that is drawn at `x` on a strip of `width` as pointed at; none does as the
    /// pointer leaves.
    fn point_at(
        &self,
        ctx: &mut EventContext<'_>,
        x: Option<f64>,
        width: f64,
    ) -> Result<(), SignalError>;
}

/// The strip of `along`, drawn by what `painter` makes for its width, with the keys while `focus` has
/// them.
pub(super) fn strip<A: Along, P: CustomPainter + 'static, F: Fn(f64) -> P + 'static>(
    along: &A,
    focus: &Rc<FocusNode>,
    painter: F,
) -> impl IntoView + use<A, P, F> {
    let mut semantics = Semantics::new()
        .label(A::LABEL)
        .identifier(A::IDENTIFIER)
        .value(along.told());
    let step = |way: Way| {
        let along = along.clone();
        move |ctx: &mut EventContext<'_>| along.step(ctx, way)
    };
    if along.has_next(Way::Back) {
        semantics = semantics.on_decrement(step(Way::Back));
    }
    if along.has_next(Way::On) {
        semantics = semantics.on_increment(step(Way::On));
    }
    if let Some(range) = along.numbers() {
        let along = along.clone();
        semantics = semantics
            .numeric_range(range)
            .on_set_numeric_value(move |ctx, number| along.go_to_number(ctx, number));
    }
    let drawn = {
        let (along, focus) = (along.clone(), Rc::clone(focus));
        LayoutBuilder::new(move |_ctx, room| {
            let width = room.max_width;
            let drawn = CustomPaint::new()
                .painter(painter(width))
                .size(Size::new(width, A::HEIGHT));
            under_a_pointer(&along, &focus, width, drawn)
        })
    };
    let keys = along.clone();
    semantics.child(
        Focus::new(FocusRing::new(drawn))
            .focus_node(Rc::clone(focus))
            .on_key_event(move |ctx, event| press(&keys, ctx, event)),
    )
}

/// `drawn`, which is `width` wide, and what a pointer does to it.
fn under_a_pointer<A: Along, D: IntoView>(
    along: &A,
    focus: &Rc<FocusNode>,
    width: f64,
    drawn: D,
) -> impl IntoView + use<A, D> {
    let hover = {
        let along = along.clone();
        move |ctx: &mut EventContext<'_>, dispatch: PointerDispatch<'_>| {
            let at = dispatch.local.position();
            along.point_at(ctx, at.map(|at| at.dx), width)
        }
    };
    let leave = {
        let along = along.clone();
        move |ctx: &mut EventContext<'_>, _, _| along.point_at(ctx, None, width)
    };
    let go = {
        let (along, focus) = (along.clone(), Rc::clone(focus));
        move |ctx: &mut EventContext<'_>, at: Offset| {
            let _ = focus.request_focus();
            along.go_to_point(ctx, at.dx, width)
        }
    };
    let (tap, start, update) = (go.clone(), go.clone(), go);
    MouseRegion::new().on_exit(leave).child(
        Listener::new().on_pointer_hover(hover).child(
            GestureDetector::new()
                .gestures_offered_by("the arrow keys, and the buttons over the strip")
                .on_tap_up(move |ctx, details: TapUpDetails| tap(ctx, details.local_position))
                .drag(
                    DragSlot::horizontal()
                        .on_start(move |ctx, details| start(ctx, details.local_position))
                        .on_update(move |ctx, details| update(ctx, details.local_position)),
                )
                .child(RepaintBoundary::new().child(drawn)),
        ),
    )
}

/// Goes where `event` means, if it means a place.
fn press(along: &impl Along, ctx: &mut EventContext<'_>, event: &KeyEvent) -> KeyEventResult {
    if !matches!(event.state, KeyState::Down(_)) || !event.modifiers.without_locks().is_empty() {
        return KeyEventResult::Ignored;
    }
    // Refused only once the pane has gone, and what it is of with it.
    let _ = match event.key {
        Key::Named(NamedKey::ArrowLeft) => along.step(ctx, Way::Back),
        Key::Named(NamedKey::ArrowRight) => along.step(ctx, Way::On),
        Key::Named(NamedKey::Home) => along.go_to_end(ctx, Way::Back),
        Key::Named(NamedKey::End) => along.go_to_end(ctx, Way::On),
        _ => return KeyEventResult::Ignored,
    };
    KeyEventResult::Handled
}

/// The button `name` over a strip, which goes further along it than to the next one; dimmed where
/// it leads nowhere.
pub(super) fn leap<G>(name: &'static str, colors: &ColorScheme, go: Option<G>) -> BoxedView
where
    G: Fn(&mut EventContext<'_>) -> Result<(), SignalError> + 'static,
{
    let ink = match go {
        Some(_) => colors.primary,
        None => colors.on_surface_variant,
    };
    let style = TextStyle::new().with_font_size(12.0).with_color(ink);
    let button = RawButton::new(Text::new(name).style(style)).identifier(name);
    match go {
        Some(go) => button.on_pressed(go).boxed(),
        None => button.boxed(),
    }
}
