//! The gallery as an application: every page opens, builds its stories and settles, and the
//! home reaches a page and comes back.

use std::time::Duration;

use flui::prelude::*;
use flui::rendering::objects::RenderErrorBox;
use flui::testing::scenario::find::{Find, One};
use flui::testing::scenario::matcher::{exists, gone};
use flui::testing::scenario::{TestWindow, Tester, WindowSpec, find};
use flui_gallery::{Gallery, GalleryRoute, Page, RUN, STOP};

/// The views of the frame whose build or state panicked. The tree keeps such a panic to the
/// view and draws an error box in its place, and the end of a test does not raise it, so a
/// page is asked for it.
fn failed_views(t: &mut Tester) -> usize {
    t.frame().render_all::<RenderErrorBox>().len()
}

/// Says which page a failure belongs to when one of the tester's verbs raises it.
struct Opening(&'static str);

impl Drop for Opening {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("The failure above is of the page `{}`.", self.0);
        }
    }
}

/// Open `page` at its route and check it as `every_page_opens_at_its_route_and_settles` says.
fn open(page: &'static Page) -> Result<(), String> {
    let _opening = Opening(page.slug);
    let mut t = Tester::mount(Gallery::at(GalleryRoute::Page {
        slug: page.slug.to_owned(),
    }));
    t.expect(&find::text(page.title), exists());
    t.expect(&find::text(page.summary), exists());
    for story in page.stories {
        t.expect(&find::text(story.name), exists());
    }
    let failed = failed_views(&mut t);
    if failed > 0 {
        return Err(format!("{failed} of its views panicked while building"));
    }
    // Each story a button starts is started, seen to animate, and stopped again.
    let on_demand = t.find_all(&find::button(RUN).all()).len();
    for _ in 0..on_demand {
        let run = find::button(RUN).all().first();
        t.scroll_into_view(&run);
        t.tap(&run);
        if !t.freeze_at(Duration::from_millis(500)).ticking() {
            return Err(format!(
                "a story under `{RUN}` does not animate once started"
            ));
        }
        let failed = failed_views(&mut t);
        if failed > 0 {
            return Err(format!("{failed} of its views panicked while animating"));
        }
        t.tap(&find::button(STOP));
    }
    t.try_finish().map_err(|report| report.to_string())
}

/// Every page, opened at its own route: its title, its summary and each story's heading are
/// there, no view of it panicked, each story that animates on demand runs and stops, and the
/// end of the test finds the application settled and its frame clean. Every page is opened,
/// and the failure names each one that did not pass.
#[test]
fn every_page_opens_at_its_route_and_settles() {
    let failures = flui_gallery::pages()
        .filter_map(|page| Some(format!("`{}`: {}", page.slug, open(page).err()?)))
        .collect::<Vec<String>>();
    assert!(failures.is_empty(), "\n{}\n", failures.join("\n"));
}

/// A view that panics when it is built.
#[derive(Clone, StatelessView)]
struct PanicsInBuild;

impl StatelessView for PanicsInBuild {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        assert!(
            std::hint::black_box(false),
            "the view of this test panics in build"
        );
        SizedBox::shrink()
    }
}

/// What the page test asks each page: a view that panicked in build is counted, and a tree
/// with none counts none. The end of the test passes over it, which is why a page is asked.
#[test]
fn a_view_that_panics_in_build_is_counted() {
    let mut t = Tester::mount(MaterialApp::new(Column::new(vec![
        Text::new("Heading").boxed(),
        PanicsInBuild.boxed(),
    ])));
    t.expect(&find::text("Heading"), exists());
    assert_eq!(failed_views(&mut t), 1);
    t.finish();

    let mut t = Tester::mount(MaterialApp::new(Text::new("Heading")));
    assert_eq!(failed_views(&mut t), 0);
    t.finish();
}

#[test]
fn a_route_with_no_page_says_so() {
    let mut t = Tester::mount(Gallery::at(GalleryRoute::Page {
        slug: "no-such-page".to_owned(),
    }));
    t.expect(&find::text("No such page"), exists());
    t.expect(
        &find::text("The gallery has no page \"no-such-page\"."),
        exists(),
    );
    t.finish();
}

/// The home's row of `page`: a button named by the page's title and summary.
fn row(page: &Page) -> Find<One> {
    find::button(format!("{} {}", page.title, page.summary))
}

#[test]
fn the_home_opens_a_page_and_back_returns_to_it() {
    let first = flui_gallery::pages()
        .next()
        .expect("the gallery has a page");
    let mut t = Tester::mount(Gallery::new());
    t.expect(&find::text("FLUI Gallery"), exists());
    t.tap(&row(first));
    t.expect(&find::text(first.summary), exists());
    t.expect(&find::text("FLUI Gallery"), gone());
    t.tap(&find::button("Back"));
    t.expect(&find::text("FLUI Gallery"), exists());
    t.expect(&find::text(first.summary), gone());
    t.finish();
}

/// In a window three rows tall the home has built its first rows and not its last, and
/// scrolling the list builds the last.
#[test]
fn the_home_builds_only_the_rows_it_shows() {
    let last = flui_gallery::pages()
        .last()
        .expect("the gallery has a page");
    let mut t = Tester::mount_in(Gallery::new(), TestWindow::new(WindowSpec::new(400, 240)));
    t.expect(&row(last), gone());
    t.scroll_until_visible(&find::text("Pages"), &row(last));
    t.expect(&row(last), exists());
    t.finish();
}

/// The home has a heading for every catalog and every family of `SECTIONS`.
#[test]
fn the_home_names_each_catalog_and_family() {
    let mut t = Tester::mount(Gallery::new());
    for section in flui_gallery::SECTIONS {
        let catalog = find::text(section.catalog.title());
        t.scroll_until_visible(&find::text("Pages"), &catalog);
        t.expect(&catalog, exists());
        for family in section.families {
            let family = find::text(family.title);
            t.scroll_until_visible(&find::text("Pages"), &family);
            t.expect(&family, exists());
        }
    }
    t.finish();
}

/// A page builds what its stories return, not only their headings: the button of the
/// `ElevatedButton` page's first story is in the tree.
#[test]
fn a_page_builds_what_its_stories_return() {
    let mut t = Tester::mount(Gallery::at(GalleryRoute::Page {
        slug: "elevated-button".to_owned(),
    }));
    t.expect(&find::text("Enabled"), exists());
    t.expect(&find::button("Open"), exists());
    t.finish();
}

/// A story under a button is stopped when its page opens, animates once the button is pressed
/// and stops when it is pressed again: the button the page test looks for is there, under the
/// label of the state it is in.
#[test]
fn an_on_demand_story_starts_and_stops() {
    let mut t = Tester::mount(Gallery::at(GalleryRoute::Page {
        slug: "cupertino-activity-indicator".to_owned(),
    }));
    t.expect(&find::button(RUN), exists());
    t.expect(&find::button(STOP), gone());
    assert!(!t.freeze_at(Duration::from_millis(500)).ticking());
    t.tap(&find::button(RUN));
    t.expect(&find::button(STOP), exists());
    t.expect(&find::button(RUN), gone());
    assert!(t.freeze_at(Duration::from_millis(500)).ticking());
    t.tap(&find::button(STOP));
    t.expect(&find::button(RUN), exists());
    t.finish();
}
