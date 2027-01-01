//! What is looked at: the app, its window and tree, and how the conversation with it stands.

use flui::painting::typography::{FontWeight, TextOverflow, TextStyle};
use flui::prelude::*;

use super::skin::Toggle;
use crate::desk::{Desk, Status, Tab};
use crate::tree::{ListedNodes, Stage, TreeKind};

/// The bar over the panes.
#[derive(Clone, PartialEq, StatelessView)]
pub(super) struct Bar {
    pub(super) desk: Desk,
}

impl StatelessView for Bar {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let desk = || self.desk.clone();
        Padding::symmetric(12.0, 6.0).child(
            Row::new((
                Expanded::new(Standing { desk: desk() }),
                TabChoice { desk: desk() },
                WindowChoice { desk: desk() },
                Following { desk: desk() },
            ))
            .spacing(16.0)
            .cross_axis_alignment(CrossAxisAlignment::Center),
        )
    }
}

/// The app's name, and what stands in the way of reading it.
#[derive(Clone, PartialEq, StatelessView)]
struct Standing {
    desk: Desk,
}

impl StatelessView for Standing {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let theme = Theme::of(ctx);
        let colors = &theme.color_scheme;
        let app = self.desk.app.get(ctx);
        let status = self.desk.status.get(ctx);
        let (state, color) = match status {
            Status::Connecting => ("connecting…".into(), colors.on_surface_variant),
            Status::Reading => ("".into(), colors.on_surface_variant),
            Status::Troubled(why) | Status::Away(why) => (why, colors.error),
        };
        let small = |color| TextStyle::new().with_font_size(13.0).with_color(color);
        Row::new((
            Text::new(&*app)
                .max_lines(1)
                .style(small(colors.on_surface).with_font_weight(FontWeight::BOLD)),
            Flexible::new(
                Text::new(&*state)
                    .max_lines(1)
                    .overflow(TextOverflow::Ellipsis)
                    .style(small(color)),
            ),
        ))
        .spacing(8.0)
        .cross_axis_alignment(CrossAxisAlignment::Center)
    }
}

/// The app's windows, where it has several.
#[derive(Clone, PartialEq, StatelessView)]
struct WindowChoice {
    desk: Desk,
}

impl StatelessView for WindowChoice {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let now = self.desk.look.scene.get(ctx);
        let scene = now.scene().ok();
        let windows = scene.map_or(&[][..], |scene| &scene.windows);
        let choices: Vec<Toggle> = scene
            .iter()
            .filter(|_| windows.len() > 1)
            .flat_map(|scene| {
                windows.iter().map(|&window| {
                    let stage = Stage {
                        window,
                        ..scene.forest.stage()
                    };
                    (stage, window == scene.window())
                })
            })
            .map(|(stage, is_read)| {
                let desk = self.desk.clone();
                Toggle::new(Text::new(format!("Window {}", stage.window)))
                    .identifier(format!("window-{}", stage.window))
                    .selected(is_read)
                    .on_selected(move |ctx, _| desk.look_into(ctx, stage))
            })
            .collect();
        Row::new(choices)
            .spacing(2.0)
            .main_axis_size(MainAxisSize::Min)
    }
}

/// The four trees, and which of the widgets are listed.
#[derive(Clone, PartialEq, StatelessView)]
pub(super) struct TreeChoice {
    pub(super) desk: Desk,
}

impl StatelessView for TreeChoice {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let looked_at = self.desk.look.tree.get(ctx);
        let mut choices: Vec<Toggle> = TreeKind::ALL
            .iter()
            .copied()
            .map(|kind| {
                let desk = self.desk.clone();
                Toggle::new(Text::new(kind.name()))
                    .identifier(format!("tree-{}", kind.name()))
                    .selected(kind == looked_at)
                    .on_selected(move |ctx, _| desk.look.list(ctx, kind))
            })
            .collect();
        if looked_at == TreeKind::Widgets {
            let widgets = self.desk.look.widgets;
            choices.push(
                Toggle::new(Text::new("Library widgets"))
                    .identifier("library-widgets")
                    .selected(widgets.get(ctx) == ListedNodes::All)
                    .on_selected(move |ctx, all| {
                        widgets.set(
                            ctx,
                            if all {
                                ListedNodes::All
                            } else {
                                ListedNodes::Own
                            },
                        )
                    }),
            );
        }
        // They stand over the narrowest pane, which may not hold them all in a line.
        Padding::symmetric(8.0, 5.0).child(Wrap::new(choices).spacing(2.0).run_spacing(2.0))
    }
}

/// Whether the panes follow the app.
#[derive(Clone, PartialEq, StatelessView)]
struct Following {
    desk: Desk,
}

impl StatelessView for Following {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let desk = self.desk.clone();
        Toggle::new(Text::new("Live"))
            .mark(Color::from_argb(0xFF56_C596))
            .identifier("live")
            .selected(self.desk.live.get(ctx))
            .on_selected(move |ctx, live| desk.follow_frames(ctx, live))
    }
}

/// Which panes are shown: those that look at the window, or the time line of its work.
#[derive(Clone, PartialEq, StatelessView)]
struct TabChoice {
    desk: Desk,
}

impl StatelessView for TabChoice {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let shown = self.desk.tab.get(ctx);
        let choices: Vec<Toggle> = [(Tab::Inspect, "Inspect"), (Tab::Work, "Time line")]
            .into_iter()
            .map(|(tab, name)| {
                let chosen = self.desk.tab;
                Toggle::new(Text::new(name))
                    .identifier(format!("tab-{name}"))
                    .selected(tab == shown)
                    .on_selected(move |ctx, _| chosen.set(ctx, tab))
            })
            .collect();
        Row::new(choices)
            .spacing(2.0)
            .main_axis_size(MainAxisSize::Min)
    }
}
