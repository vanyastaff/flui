use flui::geometry::Offset;
use flui::painting::styling::{
    Border, BorderRadius, BorderRadiusExt, BorderSide, BorderStyle, BoxDecoration,
};
use flui::prelude::*;
use flui::widgets::{CallbackAction, GestureCommand, Intent, RawButton};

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
            RawButton::new(SizedBox::new(96.0, 36.0).child(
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
    ],
};
