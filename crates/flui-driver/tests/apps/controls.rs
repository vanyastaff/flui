//! The gallery the input scenarios drive: a button and its count, a switch, a text field and a
//! pad that takes any pointer. A file of its own, since a web page shows it too
//! (`examples/scenario_page.rs` of the workspace's root), where `flui-driver` is not built.

use flui_view::prelude::*;
use flui_view::{Signal, StatefulView, ViewState};
use flui_widgets::prelude::HitTestBehavior;
use flui_widgets::{
    Actions, ActivateIntent, ButtonActivateIntent, CallbackAction, Column, Focus, Listener,
    RawButton, RawTextField, Semantics, SizedBox, Text, TextEditingController,
};

/// A widget of each kind the input scenarios act on.
#[derive(Clone, StatefulView)]
pub struct Controls;

pub struct ControlsState {
    likes: Signal<u32>,
    subscribed: Signal<bool>,
    presses: Signal<u32>,
    comment: TextEditingController,
}

impl StatefulView for Controls {
    type State = ControlsState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        ControlsState {
            likes: ctx.signal(0),
            subscribed: ctx.signal(false),
            presses: ctx.signal(0),
            comment: TextEditingController::new(),
        }
    }
}

impl ViewState<Controls> for ControlsState {
    fn build(&self, _view: &Controls, ctx: &dyn BuildContext) -> impl IntoView {
        let likes = self.likes;
        let subscribed = self.subscribed;
        let presses = self.presses;
        let on = subscribed.get(ctx);
        Column::new((
            Text::new("Gallery"),
            RawButton::new(Text::new("Like"))
                .identifier("like")
                .on_pressed(move |ctx| likes.update(ctx, |n| *n += 1)),
            Semantics::new()
                .identifier("likes")
                .label(format!("Likes: {}", likes.get(ctx))),
            Semantics::new()
                .identifier("subscribe")
                .label("Subscribe")
                .switch(on)
                .on_click(move |ctx| subscribed.update(ctx, |on| *on = !*on))
                .child(
                    Actions::new(Focus::new(
                        Listener::new()
                            .behavior(HitTestBehavior::Opaque)
                            .on_pointer_up(move |ctx, _| subscribed.update(ctx, |on| *on = !*on))
                            .child(SizedBox::new(160.0, 40.0)),
                    ))
                    .action(CallbackAction::new(move |ctx, _: &ActivateIntent| {
                        let _gone = subscribed.update(ctx, |on| *on = !*on);
                    }))
                    .action(CallbackAction::new(
                        move |ctx, _: &ButtonActivateIntent| {
                            let _gone = subscribed.update(ctx, |on| *on = !*on);
                        },
                    )),
                ),
            Semantics::new()
                .label("Comment")
                .child(RawTextField::new(self.comment.clone()).identifier("comment")),
            Semantics::new()
                .identifier("pad")
                .label(format!("Pad: {}", presses.get(ctx)))
                .child(
                    Listener::new()
                        .behavior(HitTestBehavior::Opaque)
                        .on_pointer_down(move |ctx, _| presses.update(ctx, |n| *n += 1))
                        .child(SizedBox::new(240.0, 120.0)),
                ),
        ))
    }
}
