//! The inspector's window: a bar, under it the tree, the picture and the properties, or the time line
//! of the window's work in their place, and the app's last frames under them.

mod along;
mod bar;
mod facts_pane;
mod film_pane;
mod ledger_pane;
mod picture_pane;
mod player;
mod saved;
mod saving;
mod scrolling;
mod skin;
mod step_pane;
mod steps_pane;
mod timeline_pane;
mod track_rows;
mod tree_pane;
mod work_pane;

use std::sync::Arc;

use flui::painting::typography::{TextAlign, TextStyle};
use flui::prelude::*;
use flui::scheduler::TaskToken;

use self::bar::{Bar, TreeChoice};
use self::facts_pane::FactsPane;
use self::picture_pane::PicturePane;
pub use self::player::{Player, PlayerState};
pub use self::saved::{SavedTimeLine, SavedTimeLineState};
use self::timeline_pane::TimelinePane;
use self::tree_pane::TreePane;
use self::work_pane::WorkPane;
use crate::desk::{Desk, Tab};
use crate::reader::{Connect, WhyNot};
use crate::subject::Subject;

/// The inspector as an application's root view.
#[derive(Clone, StatefulView)]
#[view(always_rebuild)]
pub struct Inspector {
    connect: Connect,
}

impl Inspector {
    /// The inspector of the app that `connect` reaches. It is called on a background thread, and
    /// every second while there is no app: one that a person starts again is looked into again.
    pub fn new<E: Into<WhyNot>>(
        connect: impl Fn() -> Result<Subject, E> + Send + Sync + 'static,
    ) -> Self {
        Self {
            connect: Arc::new(move || connect().map_err(Into::into)),
        }
    }
}

impl std::fmt::Debug for Inspector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Inspector").finish_non_exhaustive()
    }
}

/// The desk of a mounted [`Inspector`].
#[derive(Debug)]
pub struct InspectorState {
    desk: Desk,
    /// Reads the app for as long as the window is there.
    _reading: Option<TaskToken>,
}

impl StatefulView for Inspector {
    type State = InspectorState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> InspectorState {
        let (desk, reading) = Desk::open(ctx, Arc::clone(&self.connect));
        InspectorState {
            desk,
            _reading: reading,
        }
    }
}

impl ViewState<Inspector> for InspectorState {
    fn build(&self, _view: &Inspector, _ctx: &dyn BuildContext) -> impl IntoView {
        themed(Panes {
            desk: self.desk.clone(),
        })
    }
}

/// `panes` as an application that is as light or as dark as the display.
fn themed(panes: impl IntoView) -> impl IntoView {
    MaterialApp::new(panes)
        .theme(skin::theme(Brightness::Light))
        .dark_theme(skin::theme(Brightness::Dark))
        .theme_mode(ThemeMode::System)
}

/// How wide the properties are.
const FACTS_WIDTH: f64 = 380.0;

/// How opaque the tint of the node under the pointer is, on the picture and in the tree.
const POINTED: f64 = 0.2;

/// The bar over the panes.
#[derive(Clone, PartialEq, StatelessView)]
struct Panes {
    desk: Desk,
}

impl StatelessView for Panes {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let desk = || self.desk.clone();
        let look = || self.desk.look.clone();
        let panel = Theme::of(ctx).color_scheme.surface_container;
        let rule = || Divider::new().height(1.0);
        let frames = ColoredBox::new(panel).child(TimelinePane { desk: desk() });
        // The frames stand over the time line of their work, and under the window they are of.
        let panes = match self.desk.tab.get(ctx) {
            Tab::Inspect => {
                let trees = Column::new((
                    TreeChoice { desk: desk() },
                    rule(),
                    Expanded::new(TreePane { look: look() }),
                ))
                .cross_axis_alignment(CrossAxisAlignment::Stretch);
                let facts = FactsPane { desk: desk() };
                let row = Row::new((
                    Expanded::new(ColoredBox::new(panel).child(trees)).flex(2),
                    VerticalDivider::new().width(1.0),
                    Expanded::new(PicturePane { look: look() }).flex(3),
                    VerticalDivider::new().width(1.0),
                    SizedBox::width(FACTS_WIDTH).child(ColoredBox::new(panel).child(facts)),
                ))
                .cross_axis_alignment(CrossAxisAlignment::Stretch);
                [Expanded::new(row).boxed(), rule().boxed(), frames.boxed()]
            }
            Tab::Work => {
                let work = WorkPane { desk: desk() };
                [frames.boxed(), rule().boxed(), Expanded::new(work).boxed()]
            }
        };
        let bar = ColoredBox::new(panel).child(Bar { desk: desk() });
        let parts = [bar.boxed(), rule().boxed()].into_iter().chain(panes);
        Scaffold::new().body(
            Column::new(parts.collect::<Vec<_>>())
                .cross_axis_alignment(CrossAxisAlignment::Stretch),
        )
    }
}

/// What a pane says in place of what it has nothing to show of.
#[derive(Clone, PartialEq, StatelessView)]
struct Notice {
    text: Arc<str>,
}

impl Notice {
    fn new(text: impl Into<Arc<str>>) -> Self {
        Self { text: text.into() }
    }
}

impl StatelessView for Notice {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let color = Theme::of(ctx).color_scheme.on_surface_variant;
        Center::new().child(
            Padding::all(24.0).child(
                Text::new(&*self.text)
                    .align(TextAlign::Center)
                    .style(TextStyle::new().with_font_size(13.0).with_color(color)),
            ),
        )
    }
}
