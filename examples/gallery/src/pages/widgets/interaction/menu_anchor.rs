use flui::geometry::Offset;
use flui::painting::styling::{
    Border, BorderRadius, BorderRadiusExt, BorderSide, BorderStyle, BoxDecoration,
};
use flui::prelude::*;
use flui::widgets::{
    Action, ActionOutcome, CallbackAction, GestureCommand, Intent, MenuEntry, RawButton,
    SingleActivator,
};

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(MenuAnchor, MenuStyle);

/// Export the page in one of two formats.
#[derive(Clone, Copy, Debug)]
enum Export {
    Csv,
    Pdf,
}

impl Intent for Export {}

/// An export button whose menu writes the format chosen under it; with `styled`, the menu
/// has a rounded, bordered surface, a fixed width and a hover colour.
#[derive(Clone, StatefulView)]
struct Exporter {
    styled: bool,
}

struct ExporterState {
    chosen: Signal<&'static str>,
}

impl StatefulView for Exporter {
    type State = ExporterState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        ExporterState {
            chosen: ctx.signal("nothing yet"),
        }
    }
}

impl ViewState<Exporter> for ExporterState {
    fn build(&self, view: &Exporter, ctx: &dyn BuildContext) -> impl IntoView {
        let chosen = self.chosen;
        let mut anchor = MenuAnchor::new(|menu, _ctx| {
            let label = if menu.is_open() { "Close" } else { "Export" };
            RawButton::new(SizedBox::new(104.0, 44.0).child(
                ColoredBox::new(swatch::SUBJECT).child(Center::new().child(Text::new(label))),
            ))
            .on_pressed(move |ctx| menu.toggle(ctx))
        })
        .item(GestureCommand::new("Export CSV", Export::Csv))
        .item(GestureCommand::new("Export PDF", Export::Pdf));
        if view.styled {
            anchor = anchor.offset(Offset::new(0.0, 4.0)).style(
                MenuStyle::new()
                    .surface(
                        BoxDecoration::with_color(Color::WHITE)
                            .set_border_radius(Some(BorderRadius::circular(8.0)))
                            .set_border(Some(Border::all(BorderSide::new(
                                swatch::LINE,
                                1.0,
                                BorderStyle::Solid,
                            )))),
                    )
                    .padding(EdgeInsets::all(4.0))
                    .width(160.0)
                    .item_height(36.0)
                    .hover(swatch::GROUND)
                    .item_radius(BorderRadius::circular(6.0)),
            );
        }
        Actions::new(
            Column::new((anchor, Text::new(format!("Chose {}", chosen.get(ctx)))))
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(8.0),
        )
        .action(CallbackAction::new(move |ctx, export: &Export| {
            let format = match export {
                Export::Csv => "CSV",
                Export::Pdf => "PDF",
            };
            // The page is gone once its signal is: nothing is left to show the choice.
            let _gone = chosen.set(ctx, format);
        }))
    }
}

/// Turn the ruler of [`Notes`] on or off.
#[derive(Clone, Copy, Debug)]
struct ToggleRuler;

impl Intent for ToggleRuler {}

/// Empty [`Notes`], which nothing here allows.
#[derive(Clone, Copy, Debug)]
struct Clear;

impl Intent for Clear {}

/// A menu in groups: a choice that is on or off, with a key that turns it while the button has the
/// focus, and a command that cannot run.
#[derive(Clone, StatefulView)]
struct Notes;

struct NotesState {
    ruler: Signal<bool>,
}

impl StatefulView for Notes {
    type State = NotesState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        NotesState {
            ruler: ctx.signal(true),
        }
    }
}

/// Clears nothing: there is nothing to clear.
struct NothingToClear;

impl Action<Clear> for NothingToClear {
    fn is_enabled(&self, _intent: &Clear) -> bool {
        false
    }

    fn invoke(&self, _ctx: &mut EventContext<'_>, _intent: &Clear) -> ActionOutcome {
        ActionOutcome::NotPerformed
    }
}

impl ViewState<Notes> for NotesState {
    fn build(&self, _view: &Notes, ctx: &dyn BuildContext) -> impl IntoView {
        let ruler = self.ruler;
        let on = ruler.get(ctx);
        let anchor = MenuAnchor::new(|menu, _ctx| {
            RawButton::new(SizedBox::new(104.0, 44.0).child(
                ColoredBox::new(swatch::SUBJECT).child(Center::new().child(Text::new("Notes"))),
            ))
            .on_pressed(move |ctx| menu.toggle(ctx))
        })
        .item(
            GestureCommand::new("Ruler", ToggleRuler)
                .checked(on)
                .command_key(SingleActivator::character("r")),
        )
        .item(MenuEntry::separator())
        .item(GestureCommand::new("Clear notes", Clear));
        let shown = if on { "Ruler shown" } else { "Ruler hidden" };
        Actions::new(
            Column::new((anchor, Text::new(shown)))
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .spacing(8.0),
        )
        .action(CallbackAction::new(move |ctx, _: &ToggleRuler| {
            // The page is gone once its signal is: nothing is left to show the ruler.
            let _gone = ruler.set(ctx, !on);
        }))
        .action(NothingToClear)
    }
}

pub(super) const PAGE: Page = Page {
    slug: "menu-anchor",
    title: "MenuAnchor",
    summary: "A menu of commands that hangs from the button that opens it.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Opens below its button and performs the chosen command",
            build: || stage::left(Exporter { styled: false }),
        },
        Story {
            name: "A styled menu: surface, width, item height and hover",
            build: || stage::left(Exporter { styled: true }),
        },
        Story {
            name: "Groups, a mark, a key and a command that cannot run",
            build: || stage::left(Notes),
        },
    ],
};
