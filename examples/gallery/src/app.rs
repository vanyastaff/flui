//! The gallery's shell: a home that lists every page under its catalog and
//! family, and the page that shows one widget's stories.

use std::rc::Rc;

use flui::painting::typography::{TextOverflow, TextStyle};
use flui::prelude::*;

use crate::page::{Catalog, Page};
use crate::pages::SECTIONS;

/// FLUI's icon, 96 pixels a side (`assets/brand/flui-icon.svg`), shown at 32.
const FLUI_ICON: &[u8] = include_bytes!("../assets/flui-icon.png");

/// Where the gallery is: its home, or one widget's page.
#[derive(Routable, Clone, Debug, PartialEq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the two kinds of screen the gallery has; a third is a change to its router too"
)]
pub enum GalleryRoute {
    /// The list of every page.
    #[route("/")]
    Home,
    /// The page whose [`Page::slug`] is `slug`.
    #[route("/page/:slug")]
    Page {
        /// The page's slug.
        slug: String,
    },
}

/// The gallery application: a Material shell over one typed router.
#[derive(Clone, Debug, StatelessView)]
pub struct Gallery {
    initial: GalleryRoute,
}

impl Gallery {
    /// The gallery opened at its home.
    pub fn new() -> Self {
        Self::at(GalleryRoute::Home)
    }

    /// The gallery opened at `route`, as a link to one page opens it.
    pub fn at(route: GalleryRoute) -> Self {
        Self { initial: route }
    }
}

impl Default for Gallery {
    fn default() -> Self {
        Self::new()
    }
}

impl StatelessView for Gallery {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let router = Router::new(
            self.initial.clone(),
            |route: &GalleryRoute, _ctx| match route {
                GalleryRoute::Home => Home.boxed(),
                GalleryRoute::Page { slug } => match crate::page(slug) {
                    Some(page) => PageScreen { page }.boxed(),
                    None => UnknownPage { slug: slug.clone() }.boxed(),
                },
            },
        );
        MaterialApp::router(router)
            .theme(ThemeData::light())
            .dark_theme(ThemeData::dark())
            .theme_mode(ThemeMode::System)
    }
}

/// The height the home expects of a row before it is measured: the list lays each row out at its
/// own height.
const ROW_EXTENT_ESTIMATE: f64 = 56.0;

/// A row of the home.
#[derive(Clone, Copy)]
enum HomeRow {
    Catalog(Catalog),
    Family(&'static str),
    Page(&'static Page),
}

/// The home's rows: each catalog, its families and their pages, in order.
fn home_rows() -> Vec<HomeRow> {
    let mut rows = Vec::new();
    for section in SECTIONS {
        rows.push(HomeRow::Catalog(section.catalog));
        for family in section.families {
            rows.push(HomeRow::Family(family.title));
            rows.extend(family.pages.iter().copied().map(HomeRow::Page));
        }
    }
    rows
}

/// The list of every page. It builds only the rows its viewport shows.
#[derive(Clone, StatelessView)]
struct Home;

impl StatelessView for Home {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let router =
            Router::<GalleryRoute>::of(ctx).expect("BUG: the home is a page of the Router");
        let text = Theme::of(ctx).text_theme.clone();
        let rows: Rc<[HomeRow]> = home_rows().into();
        let count = rows.len();
        Scaffold::new()
            .app_bar(
                AppBar::new()
                    .leading(Center::new().child(Image::memory(FLUI_ICON).width(32.0).height(32.0)))
                    .title(Text::new("FLUI Gallery")),
            )
            .body(
                ListView::builder(count, ROW_EXTENT_ESTIMATE, move |index| {
                    let row = match *rows.get(index)? {
                        HomeRow::Catalog(catalog) => {
                            heading(catalog.title(), text.title_large.clone())
                        }
                        HomeRow::Family(title) => heading(title, text.title_small.clone()),
                        HomeRow::Page(page) => {
                            let router = router.clone();
                            ListTile::new()
                                .title(Text::new(page.title))
                                .subtitle(summary(page.summary))
                                .on_tap(move |_ctx| {
                                    // Refused only once the home has left its navigator.
                                    let _ = router.push(GalleryRoute::Page {
                                        slug: page.slug.to_owned(),
                                    });
                                })
                                .boxed()
                        }
                    };
                    Some(row)
                })
                .semantics_label("Pages"),
            )
    }
}

/// What a page shows, on the one line its row has: a phone cuts the long ones.
fn summary(text: &str) -> Text {
    Text::new(text)
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis)
}

/// A heading row of the home or of a page, in `style` where the theme has it.
fn heading(title: &str, style: Option<TextStyle>) -> BoxedView {
    let text = Text::new(title);
    let text = match style {
        Some(style) => text.style(style),
        None => text,
    };
    Padding::symmetric(16.0, 12.0)
        .child(Align::new(Alignment::CENTER_LEFT).child(text))
        .boxed()
}

/// One widget's page: its summary, then each story under its name.
#[derive(Clone, StatelessView)]
struct PageScreen {
    page: &'static Page,
}

impl StatelessView for PageScreen {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let text = Theme::of(ctx).text_theme.clone();
        let mut children: Vec<BoxedView> =
            vec![heading(self.page.summary, text.body_large.clone())];
        for story in self.page.stories {
            children.push(Divider::new().boxed());
            children.push(heading(story.name, text.title_medium.clone()));
            children.push(Padding::symmetric(16.0, 8.0).child((story.build)()).boxed());
        }
        Scaffold::new()
            .app_bar(AppBar::new().title(Text::new(self.page.title)))
            .body(
                SingleChildScrollView::new()
                    .child(Column::new(children).cross_axis_alignment(CrossAxisAlignment::Stretch)),
            )
    }
}

/// What a route shows when no page has its slug (a typed or stale link).
#[derive(Clone, StatelessView)]
struct UnknownPage {
    slug: String,
}

impl StatelessView for UnknownPage {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Scaffold::new()
            .app_bar(AppBar::new().title(Text::new("No such page")))
            .body(Center::new().child(Text::new(format!(
                "The gallery has no page \"{}\".",
                self.slug
            ))))
    }
}
