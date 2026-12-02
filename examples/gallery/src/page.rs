//! What a page of the gallery is: the catalog items it shows and its stories.

use flui::view::BoxedView;

/// One of the three widget catalogs the gallery covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the gallery covers exactly the catalogs the facade publishes; a fourth is a change to the coverage test too"
)]
pub enum Catalog {
    /// `flui::widgets`.
    Widgets,
    /// `flui::material`.
    Material,
    /// `flui::cupertino`.
    Cupertino,
}

impl Catalog {
    /// The heading of the catalog's section on the home.
    pub fn title(self) -> &'static str {
        match self {
            Self::Widgets => "Widgets",
            Self::Material => "Material",
            Self::Cupertino => "Cupertino",
        }
    }
}

/// A catalog's families, in the order the home lists them.
#[derive(Debug)]
pub struct Section {
    /// The catalog every page of the section shows items of.
    pub catalog: Catalog,
    /// The families of the catalog that have a page.
    pub families: &'static [Family],
}

/// Pages of widgets that do one kind of work (layout, buttons, scrolling).
#[derive(Debug)]
pub struct Family {
    /// The heading over the family's pages on the home.
    pub title: &'static str,
    /// The pages, in the order the home lists them.
    pub pages: &'static [&'static Page],
}

/// One widget's page.
#[derive(Debug)]
pub struct Page {
    /// The page's name in its route (`/page/<slug>`): lower-case words joined
    /// by `-`, unique in the gallery.
    pub slug: &'static str,
    /// The page's title, the widget's name as an author writes it.
    pub title: &'static str,
    /// What the widget does, in a sentence.
    pub summary: &'static str,
    /// The names of the catalog root this page builds: the `SHOWS` its catalog's
    /// `shows!` declares in the page's file, importing each name there.
    pub shows: &'static [&'static str],
    /// The states and variants the page shows, top to bottom.
    pub stories: &'static [Story],
}

/// One state or variant of a page's widget.
#[derive(Debug)]
pub struct Story {
    /// The heading over the story.
    pub name: &'static str,
    /// Builds the story's tree. A story with state of its own returns a
    /// stateful view that holds it.
    pub build: fn() -> BoxedView,
}
