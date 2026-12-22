//! The apps the scenarios drive, on the headless target here and, on Windows, in a window of
//! their own (`examples/scenario_app.rs`, which includes this file): the same tree on both, so a
//! scenario written once checks both. Every interactive node carries an ADR-0240 identifier,
//! which the scenarios select by.
//!
//! - [`Controls`], the gallery: a button and its count, a switch, a text field and a pad that
//!   takes any pointer;
//! - [`Notes`]: a note field and its length, for keys, chords, text and composition;
//! - [`Roles`]: one node of each role of the Windows lane's role table, for the projection;
//! - [`Form`]: a sign-up form, for a screen reader to speak;
//! - [`Insets`]: a marker inside a `SafeArea` and one outside it, and the safe-area padding the
//!   app reads, for the safe-area scenario.

use flui_foundation::geometry::EdgeInsets;
use flui_view::environment::MediaQuery;
use flui_view::prelude::*;
use flui_view::{Signal, StatefulView, ViewState};
use flui_widgets::prelude::{HeadingLevel, HitTestBehavior, LiveSetting, NumericRange, Toggled};
use flui_widgets::{
    Column, FieldLines, Listener, RawButton, RawTextField, SafeArea, Semantics, SizedBox, Slider,
    Stack, Text, TextEditingController,
};

use flui_driver::lane::windows::roles::ROLES;

/// The gallery: see the [module docs](self).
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
                    Listener::new()
                        .behavior(HitTestBehavior::Opaque)
                        .on_pointer_up(move |ctx, _| subscribed.update(ctx, |on| *on = !*on))
                        .child(SizedBox::new(160.0, 40.0)),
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

/// The note field and its length: see the [module docs](self).
#[derive(Clone, StatefulView)]
pub struct Notes;

pub struct NotesState {
    note: TextEditingController,
    length: Signal<usize>,
}

impl StatefulView for Notes {
    type State = NotesState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        NotesState {
            note: TextEditingController::new(),
            length: ctx.signal(0),
        }
    }
}

impl ViewState<Notes> for NotesState {
    fn build(&self, _view: &Notes, ctx: &dyn BuildContext) -> impl IntoView {
        let length = self.length;
        Column::new((
            Text::new("Notes"),
            RawTextField::new(self.note.clone())
                .identifier("note")
                .on_changed(move |ctx, text: &str| length.set(ctx, text.chars().count())),
            Semantics::new()
                .identifier("length")
                .label(format!("Length: {}", length.get(ctx))),
        ))
    }
}

/// One node of each role the Windows lane's role table lists, named after its role and
/// identified by it.
#[derive(Clone, StatelessView)]
pub struct Roles;

impl StatelessView for Roles {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Column::new(
            ROLES
                .iter()
                .map(|row| {
                    Semantics::new()
                        .role(row.role)
                        .label(role_label(row.role))
                        .identifier(role_identifier(row.role))
                        .child(SizedBox::new(40.0, 4.0))
                        .boxed()
                })
                .collect::<Vec<_>>(),
        )
    }
}

/// A 40 by 40 marker at the window's top left (`outside`), one inside a `SafeArea` there
/// (`inside`), and the safe-area padding the app reads (`insets`, labelled `top right bottom
/// left`), so a scenario reads the padding UIKit's `safeAreaInsets` gave beside where `SafeArea`
/// put its child.
#[derive(Clone, StatelessView)]
pub struct Insets;

impl StatelessView for Insets {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let padding = MediaQuery::padding_of(ctx).unwrap_or(EdgeInsets::ZERO);
        let marker = |identifier: &str| {
            Semantics::new()
                .identifier(identifier)
                .label(identifier)
                .child(SizedBox::new(40.0, 40.0))
        };
        Stack::new((
            marker("outside"),
            SafeArea::new(marker("inside")),
            Semantics::new().identifier("insets").label(format!(
                "{} {} {} {}",
                padding.top, padding.right, padding.bottom, padding.left
            )),
        ))
    }
}

/// The label of the [`Roles`] node of `role`.
pub fn role_label(role: flui_driver::protocol::semantics::SemanticsRole) -> String {
    format!("{} fixture", role.name())
}

/// The identifier of the [`Roles`] node of `role`: what a lane that matches the OS tree to the
/// app's carries over to the node it matched.
pub fn role_identifier(role: flui_driver::protocol::semantics::SemanticsRole) -> String {
    format!("role.{}", role.name())
}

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
