use flui::material::OutlinedButton;
use flui::platform::EngineValue;
use flui::platform::web_page::{Loading, PageEngine, WebPageRules};
use flui::prelude::*;

use super::native_view::among_buttons;
use crate::page::{Page, Story};
use crate::pages::stage;

shows!(WebView, WebPage);

const HTML: &str = "<!doctype html><title>A form</title>\
    <meta name=viewport content='width=device-width'>\
    <body style='margin:12px;font:16px sans-serif;background:#e7f5ff'>\
    <p>Type here, hide the page and show it again.</p>\
    <label>Name <input></label><div style='height:600px'></div><p>The end</p>";

/// A page that is hidden and shown again, with what it says of itself above it.
#[derive(Clone, StatefulView)]
struct HiddenPage;

struct HiddenPageState {
    page: WebPage,
    is_shown: Signal<bool>,
}

impl StatefulView for HiddenPage {
    type State = HiddenPageState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        // The text leads nowhere. In a browser a page is shown under this rule alone.
        let rules = WebPageRules::new().anywhere();
        HiddenPageState {
            page: WebPage::of_text(ctx, HTML, rules).expect("a short text"),
            is_shown: ctx.signal(true),
        }
    }
}

impl ViewState<HiddenPage> for HiddenPageState {
    fn build(&self, _view: &HiddenPage, ctx: &dyn BuildContext) -> impl IntoView {
        let (page, is_shown) = (self.page.clone(), self.is_shown);
        let title = match page.title().get(ctx) {
            EngineValue::Is(title) => title.to_string(),
            EngineValue::NotYet => "No title yet".to_owned(),
            EngineValue::Never => "A browser tells no title".to_owned(),
        };
        let life = match (page.engine().get(ctx), page.loading().get(ctx)) {
            (PageEngine::Refused(why), _) => why.to_string(),
            (_, Loading::Finished) => "it is there".to_owned(),
            (_, Loading::Started) => "on its way".to_owned(),
            (_, other) => format!("{other:?}"),
        };
        let shown = is_shown.get(ctx);
        let place = if shown {
            let page = WebView::new(&page)
                .semantic_label("A form")
                .placeholder(Text::new("No web page here"));
            page.boxed()
        } else {
            Text::new("Hidden, and kept").boxed()
        };
        let label = if shown {
            "Hide the page"
        } else {
            "Show the page"
        };
        Column::new((
            Text::new(format!("{title}: {life}")),
            OutlinedButton::new(Text::new(label))
                .on_pressed(move |ctx| is_shown.update(ctx, |shown| *shown = !*shown)),
            SizedBox::new(320.0, 180.0).child(place),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Start)
        .spacing(8.0)
    }
}

/// A page among three buttons.
#[derive(Clone, StatefulView)]
struct Between;

struct BetweenState {
    page: WebPage,
    times: Signal<u32>,
}

impl StatefulView for Between {
    type State = BetweenState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let rules = WebPageRules::new().anywhere();
        BetweenState {
            page: WebPage::of_text(ctx, HTML, rules).expect("a short text"),
            times: ctx.signal(0),
        }
    }
}

impl ViewState<Between> for BetweenState {
    fn build(&self, _view: &Between, ctx: &dyn BuildContext) -> impl IntoView {
        let page = WebView::new(&self.page)
            .semantic_label("A form")
            .placeholder(Text::new("No web page here"));
        among_buttons(page, self.times, ctx)
    }
}

pub(super) const PAGE: Page = Page {
    slug: "web-view",
    title: "WebView",
    summary: "Shows a web page the application holds: hidden for a tab, it keeps its text and its place.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Hide the page and show it as it was",
            build: || stage::left(HiddenPage),
        },
        Story {
            name: "A page under a button, and Tab through the four",
            build: || stage::left(Between),
        },
    ],
};
