use std::rc::Rc;

use flui::foundation::CreationSite;
use flui::prelude::*;
use flui::view::{InheritedView, impl_inherited_view};
use flui::widgets::CapturedThemes;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(InheritedThemeCapture);

/// A small inherited theme holding one accent color.
#[derive(Clone)]
struct AccentTheme {
    color: Rc<Color>,
    child: BoxedView,
    site: CreationSite,
}

impl AccentTheme {
    #[track_caller]
    fn new(color: Color, child: impl IntoView) -> Self {
        Self {
            color: Rc::new(color),
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
    }

    fn of(ctx: &dyn BuildContext) -> Color {
        ctx.depend_on::<Self, _>(|theme| *theme.color)
            .unwrap_or(swatch::LINE)
    }
}

impl InheritedView for AccentTheme {
    type Data = Color;

    fn data(&self) -> &Self::Data {
        &self.color
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        self.color != old.color
    }
}

impl_inherited_view!(AccentTheme, site = site);

impl InheritedTheme for AccentTheme {
    fn wrap(&self, _ctx: &dyn BuildContext, child: BoxedView) -> BoxedView {
        Self {
            color: Rc::clone(&self.color),
            child,
            site: self.site,
        }
        .boxed()
    }
}

/// Reads the ambient `AccentTheme` color and draws a swatch for it.
#[derive(Clone, StatelessView)]
struct AccentBadge {
    label: &'static str,
}

impl StatelessView for AccentBadge {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let color = AccentTheme::of(ctx);
        Row::new((stage::tile(color, 20.0, 20.0), Text::new(self.label)))
            .spacing(8.0)
            .cross_axis_alignment(CrossAxisAlignment::Center)
    }
}

/// Captures the local `AccentTheme` and replays it inside a detached subtree.
#[derive(Clone, StatelessView)]
struct ReplayPreview;

impl StatelessView for ReplayPreview {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let captured = CapturedThemes::capture(ctx);
        captured.wrap(
            ctx,
            AccentBadge {
                label: "Replayed in popup",
            }
            .boxed(),
        )
    }
}

fn captured_accent() -> BoxedView {
    let color = Rc::new(swatch::SUBJECT);
    let inner = AccentTheme::new(*color, ReplayPreview);
    let captured = InheritedThemeCapture::new::<AccentTheme, Color>(
        color,
        |data, _ctx, child| AccentTheme::new(**data, child).boxed(),
        inner,
    );
    stage::left(captured)
}

pub(super) const PAGE: Page = Page {
    slug: "inherited-theme-capture",
    title: "InheritedThemeCapture",
    summary: "Records a local inherited theme override so popups on an overlay keep it.",
    shows: SHOWS,
    stories: &[Story {
        name: "Captures a local theme override and replays it into a detached subtree",
        build: captured_accent,
    }],
};
