//! The app that a screen reader reads in `tests/orca.rs` and `tests/nvda.rs`, and whose fields
//! `tests/policy.rs` types into headless.

use flui_view::prelude::*;
use flui_view::{Signal, StatefulView, ViewState};
use flui_widgets::prelude::{HeadingLevel, LiveSetting, NumericRange, Toggled};
use flui_widgets::{
    Column, FieldLines, RawButton, RawTextField, Semantics, Slider, Text, TextEditingController,
};

/// A sign-up form, for a screen reader to speak: a heading, a field of one line that the form
/// opens in, an obscured one and one of many lines, a toggle, a slider and a button whose press
/// a status announces.
#[derive(Clone, StatefulView)]
pub struct Form;

pub struct FormState {
    name: TextEditingController,
    pin: TextEditingController,
    message: TextEditingController,
    updates: Signal<bool>,
    volume: Signal<f64>,
    status: Signal<&'static str>,
}

impl StatefulView for Form {
    type State = FormState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        FormState {
            name: TextEditingController::new(),
            pin: TextEditingController::new(),
            message: TextEditingController::new(),
            updates: ctx.signal(false),
            volume: ctx.signal(30.0),
            status: ctx.signal("Not sent"),
        }
    }
}

impl ViewState<Form> for FormState {
    fn build(&self, _view: &Form, ctx: &dyn BuildContext) -> impl IntoView {
        let updates = self.updates;
        let volume = self.volume;
        let status = self.status;
        let range = NumericRange::try_new(volume.get(ctx), 0.0, 100.0, 10.0)
            .expect("BUG: the slider proposes values of its own range");
        Column::new((
            Semantics::new()
                .heading_level(HeadingLevel::H1)
                .child(Text::new("Sign up")),
            Semantics::new()
                .label("Name")
                .hint("As it is on your card")
                .child(
                    RawTextField::new(self.name.clone())
                        .identifier("name")
                        .autofocus(true),
                ),
            Semantics::new().label("PIN").child(
                RawTextField::new(self.pin.clone())
                    .obscure_text(true)
                    .identifier("pin"),
            ),
            Semantics::new().label("Message").child(
                RawTextField::new(self.message.clone())
                    .lines(FieldLines::many(3..=4))
                    .identifier("message"),
            ),
            Semantics::new()
                .toggled(Toggled::from_bool(updates.get(ctx)))
                .child(
                    RawButton::new(Text::new("Updates"))
                        .identifier("updates")
                        .on_pressed(move |ctx| updates.update(ctx, |on| *on = !*on)),
                ),
            Semantics::new().label("Volume").child(
                Slider::new(range)
                    .identifier("volume")
                    .on_changed(move |ctx, to| volume.set(ctx, to)),
            ),
            RawButton::new(Text::new("Send"))
                .identifier("send")
                .on_pressed(move |ctx| status.set(ctx, "Message sent")),
            Semantics::new()
                .identifier("status")
                .live_region(LiveSetting::Polite)
                .label(status.get(ctx)),
        ))
    }
}
