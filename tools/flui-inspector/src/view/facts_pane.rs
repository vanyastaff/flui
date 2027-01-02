//! What the selected node says about itself, with its counterparts in the other trees, or what the
//! chosen frame took and what led to it.

use flui::painting::typography::{FontWeight, TextSpan, TextStyle};
use flui::prelude::*;
use flui::view::EventOutcome;
use flui::widgets::{ExcludeSemantics, SelectionArea};

use super::Notice;
use super::skin::Toggle;
use crate::desk::{AppReply, Desk};
use crate::facts::{Facts, Property, frame};
use crate::look::{ChosenItem, Look};
use crate::timeline::ChosenFrame;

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
        let desk = &view.desk;
        let reply = desk.reply.get(ctx);
        let parts = match desk.look.chosen_item.get(ctx) {
            Some(ChosenItem::Frame(chosen)) => Self::of_frame(desk, &chosen, &reply, ctx),
            Some(ChosenItem::Node(_)) | None => match reply {
                AppReply::OfNode(facts) if !facts.is_empty() => self.of_node(desk, &facts, ctx),
                _ => {
                    return Notice::new(
                        "Click a node of the tree, the picture or a frame to see its properties.",
                    )
                    .boxed();
                }
            },
        };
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

impl FactsPaneState {
    /// What a node and its counterparts say about themselves.
    fn of_node(&self, desk: &Desk, facts: &[Facts], ctx: &dyn BuildContext) -> Vec<BoxedView> {
        let defaults = self.defaults;
        let lists_defaults = defaults.get(ctx);
        let mut parts: Vec<BoxedView> = vec![
            Align::new(Alignment::CENTER_LEFT)
                .child(
                    Toggle::new(Text::new("Defaults"))
                        .identifier("defaults")
                        .selected(lists_defaults)
                        .on_selected(move |ctx, listed| defaults.set(ctx, listed)),
                )
                .boxed(),
        ];
        for facts in facts {
            parts.push(
                Heading {
                    look: desk.look.clone(),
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
        parts
    }

    /// What a frame took and what led to it, from the input to the code.
    fn of_frame(
        desk: &Desk,
        chosen: &ChosenFrame,
        reply: &AppReply,
        ctx: &dyn BuildContext,
    ) -> Vec<BoxedView> {
        let strip = desk.strip.get(ctx);
        let strip = strip.as_ref();
        let frame = strip.and_then(|strip| strip.told_of(chosen));
        let frame = frame.unwrap_or(&chosen.frame);
        let mut parts = vec![Title(frame::summary(frame)).boxed()];
        let mut section = |title: &str, told: Vec<Property>| {
            if !told.is_empty() {
                parts.push(Section(title.to_owned()).boxed());
                parts.extend(told.into_iter().map(|told| PropertyRow(told).boxed()));
            }
        };
        section("Time", frame.work.map_or_default(frame::time));
        section("Raster", frame::raster(frame));
        section("Memory", frame::memory(frame));
        section("Input", frame::inputs(frame));
        section(
            "Gestures",
            match strip.and_then(|strip| strip.no_gestures.as_ref()) {
                Some(why) => vec![Property::new("not told", &**why)],
                None => frame::gestures(frame),
            },
        );
        let code = match reply {
            AppReply::OfFrame(of, code) if of == chosen => Some(code),
            _ => None,
        };
        section(
            "Code",
            match code {
                Some(Ok(code)) => frame::code(code),
                Some(Err(why)) => vec![Property::new("not told", &**why)],
                None => Vec::new(),
            },
        );
        section("Missing", frame::missing(frame));
        let has_no_code = matches!(code, Some(Ok(code)) if code.is_empty());
        if has_no_code && !frame.has_input() && frame.missed == 0 {
            parts.push(Section("No input and no code of the app led to it".to_owned()).boxed());
        }
        parts
    }
}

/// What the pane tells of.
#[derive(Clone, PartialEq, StatelessView)]
pub(super) struct Title(pub(super) String);

impl StatelessView for Title {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let style = TextStyle::new()
            .with_font_size(14.0)
            .with_font_weight(FontWeight::BOLD)
            .with_color(Theme::of(ctx).color_scheme.on_surface);
        Text::new(self.0.as_str()).style(style)
    }
}

/// What the properties under it are of.
#[derive(Clone, PartialEq, StatelessView)]
pub(super) struct Section(pub(super) String);

impl StatelessView for Section {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let style = TextStyle::new()
            .with_font_size(12.0)
            .with_font_weight(FontWeight::BOLD)
            .with_color(Theme::of(ctx).color_scheme.on_surface);
        Padding::only(0.0, 12.0, 0.0, 2.0).child(Text::new(self.0.as_str()).style(style))
    }
}

/// A node's tree, type and name, which look at it there.
#[derive(Clone, PartialEq, StatelessView)]
struct Heading {
    look: Look,
    facts: Facts,
}

impl StatelessView for Heading {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let Self { look, facts } = self.clone();
        heading(&self.facts, ctx, move |ctx| {
            look.list(ctx, facts.tree)?;
            look.choose(ctx, Some(ChosenItem::Node(facts.node.clone())))
        })
    }
}

/// The tree, the type and the name of the node that `facts` are of; a press does `on_pressed`.
pub(super) fn heading<R: EventOutcome + 'static>(
    facts: &Facts,
    ctx: &dyn BuildContext,
    on_pressed: impl Fn(&mut EventContext<'_>) -> R + 'static,
) -> BoxedView {
    let theme = Theme::of(ctx);
    let colors = &theme.color_scheme;
    let Facts {
        tree, node, kind, ..
    } = facts;
    let small = |color| TextStyle::new().with_font_size(12.0).with_color(color);
    let name = TextSpan::styled(
        kind.as_str(),
        TextStyle::new()
            .with_font_size(14.0)
            .with_font_weight(FontWeight::BOLD)
            .with_color(colors.primary),
    )
    .with_child(TextSpan::styled(
        format!("  {} {}", tree.name(), node.handle()),
        small(colors.on_surface_variant).with_font_weight(FontWeight::NORMAL),
    ));
    Padding::only(0.0, 12.0, 0.0, 2.0)
        .child(
            RawButton::new(Text::rich(name))
                .identifier(format!("facts-{}", tree.name()))
                .on_pressed(on_pressed),
        )
        .boxed()
}

/// One property.
#[derive(Clone, PartialEq, StatelessView)]
pub(super) struct PropertyRow(pub(super) Property);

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
