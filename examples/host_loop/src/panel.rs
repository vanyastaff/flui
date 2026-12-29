//! The interface: a card with a title and the button that stops the cube.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::geometry::EdgeInsets;
use flui_objects::MainAxisSize;
use flui_painting::typography::TextStyle;
use flui_painting::{Alignment, styling::Color};
use flui_view::LifecycleContext;
use flui_view::prelude::*;
use flui_widgets::{Align, Column, Container, DefaultTextStyle, RawButton, SizedBox, Text};

/// What the interface and the viewer share: the interface writes it as the user acts, inside a
/// turn, and the viewer reads it after.
#[derive(Clone, Debug)]
pub(crate) struct Controls {
    turning: Rc<Cell<bool>>,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            turning: Rc::new(Cell::new(true)),
        }
    }
}

impl Controls {
    pub(crate) fn is_turning(&self) -> bool {
        self.turning.get()
    }
}

#[derive(Clone, StatefulView)]
#[view(always_rebuild)]
pub(crate) struct Panel {
    controls: Controls,
}

impl Panel {
    pub(crate) fn new(controls: Controls) -> Self {
        Self { controls }
    }
}

pub(crate) struct PanelState {
    turning: Signal<bool>,
}

impl StatefulView for Panel {
    type State = PanelState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> PanelState {
        PanelState {
            turning: ctx.signal(self.controls.is_turning()),
        }
    }
}

impl ViewState<Panel> for PanelState {
    fn build(&self, view: &Panel, ctx: &dyn BuildContext) -> impl IntoView {
        let (turning, controls) = (self.turning, view.controls.clone());
        let label = if turning.get(ctx) { "Stop" } else { "Turn" };
        let button = Container::new()
            .color(Color::rgb(46, 92, 184))
            .padding(EdgeInsets::all(12.0))
            .child(Text::new(label));
        let card = Container::new()
            .color(Color::rgba(18, 22, 32, 208))
            .padding(EdgeInsets::all(16.0))
            .child(
                Column::new((
                    Text::new("A cube of the application's"),
                    SizedBox::height(12.0),
                    RawButton::new(button).on_pressed(move |ctx| {
                        controls.turning.set(!controls.turning.get());
                        turning.update(ctx, |turning| *turning = !*turning)
                    }),
                ))
                .main_axis_size(MainAxisSize::Min),
            );
        let light = TextStyle::new().with_color(Color::rgb(236, 240, 248));
        Align::new(Alignment::TOP_LEFT).child(DefaultTextStyle::new(light, card))
    }
}
