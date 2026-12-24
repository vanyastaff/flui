//! What the selected node says about itself, with its counterparts in the other trees.

use flui::painting::typography::{FontWeight, TextSpan, TextStyle};
use flui::prelude::*;
use flui::widgets::{ExcludeSemantics, SelectionArea};

use super::Notice;
use crate::desk::Desk;
use crate::facts::{Facts, Property};

/// The pane of the properties.
#[derive(Clone, PartialEq, StatefulView)]
pub(super) struct FactsPane {
    pub(super) desk: Desk,
}

pub(super) struct FactsPaneState {
    /// Whether a property that has its default is listed too.
    defaults: Signal<bool>,
}

impl StatefulView for FactsPane {
    type State = FactsPaneState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> FactsPaneState {
        FactsPaneState {
            defaults: ctx.signal(false),
        }
    }
}

impl ViewState<FactsPane> for FactsPaneState {
    fn build(&self, view: &FactsPane, ctx: &dyn BuildContext) -> impl IntoView {
        let facts = view.desk.facts.get(ctx);
        if facts.is_empty() {
            return Notice::new("Click a node of the tree, or the picture, to see its properties.")
                .boxed();
        }
        let defaults = self.defaults;
        let lists_defaults = defaults.get(ctx);
        let mut parts: Vec<BoxedView> = vec![
            Align::new(Alignment::CENTER_LEFT)
                .child(
                    FilterChip::new(Text::new("Defaults"))
                        .identifier("defaults")
                        .selected(lists_defaults)
                        .on_selected(move |ctx, listed| defaults.set(ctx, listed)),
                )
                .boxed(),
        ];
        for facts in facts.iter() {
            parts.push(
                Heading {
                    desk: view.desk.clone(),
                    facts: facts.clone(),
                }
                .boxed(),
            );
            parts.extend(
                facts
                    .properties
                    .iter()
                    .filter(|property| lists_defaults || !property.is_default)
                    .map(|property| PropertyRow(property.clone()).boxed()),
            );
        }
        SelectionArea::new(
            SingleChildScrollView::new().child(
                Padding::all(12.0).child(
                    Column::new(parts)
                        .spacing(4.0)
                        .cross_axis_alignment(CrossAxisAlignment::Stretch),
                ),
            ),
        )
        .boxed()
    }
}

/// A node's tree, type and name, which look at it there.
#[derive(Clone, PartialEq, StatelessView)]
struct Heading {
    desk: Desk,
    facts: Facts,
}

impl StatelessView for Heading {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let theme = Theme::of(ctx);
        let colors = &theme.color_scheme;
        let Facts {
            tree, node, kind, ..
        } = self.facts.clone();
        let small = |color| TextStyle::new().with_font_size(12.0).with_color(color);
        let name = TextSpan::styled(
            kind,
            TextStyle::new()
                .with_font_size(14.0)
                .with_font_weight(FontWeight::BOLD)
                .with_color(colors.primary),
        )
        .with_child(TextSpan::styled(
            format!("  {} {}", tree.name(), node.handle()),
            small(colors.on_surface_variant).with_font_weight(FontWeight::NORMAL),
        ));
        let desk = self.desk.clone();
        Padding::only(0.0, 12.0, 0.0, 2.0).child(
            RawButton::new(Text::rich(name))
                .identifier(format!("facts-{}", tree.name()))
                .on_pressed(move |ctx| {
                    desk.look_at(ctx, tree)?;
                    desk.select(ctx, Some(node.clone()))
                }),
        )
    }
}

/// One property.
#[derive(Clone, PartialEq, StatelessView)]
struct PropertyRow(Property);

impl StatelessView for PropertyRow {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let theme = Theme::of(ctx);
        let colors = &theme.color_scheme;
        let Self(property) = self;
        let ink = if property.is_default {
            colors.on_surface_variant
        } else {
            colors.on_surface
        };
        let small = |color| TextStyle::new().with_font_size(12.0).with_color(color);
        let said = format!("{}: {}", property.name, property.value);
        // A reader is told the two as one.
        Semantics::new().container(true).label(said).child(
            ExcludeSemantics::new().child(
                Row::new((
                    SizedBox::width(148.0).child(
                        Text::new(property.name.as_str()).style(small(colors.on_surface_variant)),
                    ),
                    Expanded::new(Text::new(property.value.as_str()).style(small(ink))),
                ))
                .spacing(8.0)
                .cross_axis_alignment(CrossAxisAlignment::Start),
            ),
        )
    }
}
