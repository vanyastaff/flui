use flui::prelude::*;
use flui::widgets::{
    CallbackAction, GestureCommand, Intent, MenuEntry, SingleActivator, TextEditingController,
};

use crate::page::{Page, Story};
use crate::pages::swatch;

shows!(MenuBar, MenuBarStyle);

/// What the menus of [`Editor`] do to its counter.
#[derive(Clone, Copy, Debug)]
enum Sheet {
    New,
    Undo,
    Grid,
}

impl Intent for Sheet {}

/// A page with a field below a menu bar. The line under the field says what the bar did last.
#[derive(Clone, StatefulView)]
struct Editor {
    styled: bool,
}

struct EditorState {
    grid: Signal<bool>,
    last: Signal<&'static str>,
    text: TextEditingController,
}

impl StatefulView for Editor {
    type State = EditorState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        EditorState {
            grid: ctx.signal(true),
            last: ctx.signal("nothing yet"),
            text: TextEditingController::with_text("Undo here is the field's"),
        }
    }
}

impl ViewState<Editor> for EditorState {
    fn build(&self, view: &Editor, ctx: &dyn BuildContext) -> impl IntoView {
        let (grid, last) = (self.grid, self.last);
        let shows_grid = grid.get(ctx);
        let key = SingleActivator::character;
        let page = Padding::all(16.0).child(
            Column::new((
                SizedBox::width(240.0).child(
                    Semantics::new()
                        .label("Note")
                        .child(RawTextField::new(self.text.clone())),
                ),
                Text::new(format!("The bar did {}", last.get(ctx))),
            ))
            .cross_axis_alignment(CrossAxisAlignment::Start)
            .spacing(8.0),
        );
        let mut bar = MenuBar::new(page)
            .file([GestureCommand::new("New", Sheet::New)
                .command_key(key("n"))
                .into()])
            .edit([GestureCommand::new("Undo", Sheet::Undo)
                .command_key(key("z"))
                .into()])
            .view([GestureCommand::new("Grid", Sheet::Grid)
                .checked(shows_grid)
                .into()])
            .menu(
                "Sheet",
                [
                    GestureCommand::new("Add", Sheet::New).into(),
                    MenuEntry::submenu(
                        "Add from",
                        [
                            GestureCommand::new("A template", Sheet::New).into(),
                            GestureCommand::new("A file", Sheet::New).into(),
                        ],
                    ),
                    MenuEntry::separator(),
                    GestureCommand::new("Show grid", Sheet::Grid)
                        .checked(shows_grid)
                        .into(),
                ],
            );
        if view.styled {
            bar = bar.style(
                MenuBarStyle::new()
                    .surface(swatch::SUBJECT)
                    .highlight(swatch::GROUND)
                    .title_padding(EdgeInsets::symmetric(10.0, 16.0)),
            );
        }
        Actions::new(bar).action(CallbackAction::new(move |ctx, sheet: &Sheet| {
            // The page is gone once its signals are: nothing is left to show the choice.
            let _gone = match sheet {
                Sheet::New => last.set(ctx, "a new sheet"),
                Sheet::Undo => last.set(ctx, "an undo"),
                Sheet::Grid => {
                    let _gone = grid.set(ctx, !shows_grid);
                    last.set(ctx, "the grid")
                }
            };
        }))
    }
}

/// The editor in the height its window would give it: the page under a bar fills what is left.
fn window(styled: bool) -> BoxedView {
    SizedBox::height(260.0).child(Editor { styled }).boxed()
}

pub(super) const PAGE: Page = Page {
    slug: "menu-bar",
    title: "MenuBar",
    summary: "The menus of an application above the content of its window.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Opens by a press, F10 or a key, and leaves Ctrl+Z to a focused field",
            build: || window(false),
        },
        Story {
            name: "A styled strip",
            build: || window(true),
        },
    ],
};
