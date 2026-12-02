//! The gallery as an application: every page opens and settles, and the home reaches a page
//! and comes back.

use flui::testing::scenario::find::{Find, One};
use flui::testing::scenario::matcher::{exists, gone};
use flui::testing::scenario::{TestWindow, Tester, WindowSpec, find};
use flui_gallery::{Gallery, GalleryRoute};

/// Every page, opened at its own route: its title, its summary and each story's heading are
/// there, and the end of the test finds the application settled and its frame clean.
#[test]
fn every_page_opens_at_its_route_and_settles() {
    for page in flui_gallery::pages() {
        let mut t = Tester::mount(Gallery::at(GalleryRoute::Page {
            slug: page.slug.to_owned(),
        }));
        t.expect(&find::text(page.title), exists());
        t.expect(&find::text(page.summary), exists());
        for story in page.stories {
            t.expect(&find::text(story.name), exists());
        }
        t.finish();
    }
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
fn row(page: &flui_gallery::Page) -> Find<One> {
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

/// The home names every catalog and every family above its pages, in the order of `SECTIONS`.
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
