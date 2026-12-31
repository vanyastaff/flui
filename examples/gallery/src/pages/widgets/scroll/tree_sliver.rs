use std::rc::Rc;

use flui::prelude::*;
use flui::widgets::{TreeNodeSource, TreeRow, TreeRowExtent};

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(TreeSliver);

/// Three folders of three files each, the first folder holding a folder of its own.
struct Folders;

impl TreeNodeSource for Folders {
    type Node = String;

    fn roots(&self) -> Vec<String> {
        (1..=3).map(|folder| format!("Folder {folder}")).collect()
    }

    fn children(&self, node: &String) -> Vec<String> {
        let mut children: Vec<String> = (1..=3)
            .map(|file| format!("{node} / file {file}"))
            .collect();
        if node == "Folder 1" {
            children.insert(0, "Folder 1 / inner".to_owned());
        }
        children
    }

    fn has_children(&self, node: &String) -> bool {
        node.starts_with("Folder") && !node.contains("file")
    }

    fn is_initially_expanded(&self, node: &String) -> bool {
        node == "Folder 1"
    }
}

/// A row that names its node and toggles it when tapped, if it has children.
fn row(row: &TreeRow<String>) -> BoxedView {
    let color = if row.has_children {
        swatch::SUBJECT
    } else {
        swatch::OTHER
    };
    let marker = match (row.has_children, row.is_expanded) {
        (false, _) => "",
        (true, false) => "+ ",
        (true, true) => "- ",
    };
    let label = Text::new(format!("{marker}{}", row.node));
    let label = ColoredBox::new(color).child(
        Padding::symmetric(12.0, 0.0).child(Align::new(Alignment::CENTER_LEFT).child(label)),
    );
    let controller = row.controller.clone();
    let node = row.node.clone();
    RawButton::new(label)
        .on_pressed(move |_ctx| {
            let _ = controller.toggle(&node);
        })
        .boxed()
}

/// The folders in a scroll view 240 tall, each row `extent` long, toggling over `duration`.
fn folders(extent: f64, duration: std::time::Duration) -> BoxedView {
    stage::ground(
        240.0,
        CustomScrollView::new((TreeSliver::new(
            Rc::new(Folders),
            TreeRowExtent::fixed(extent),
            row,
        )
        .duration(duration),)),
    )
}

pub(super) const PAGE: Page = Page {
    slug: "tree-sliver",
    title: "TreeSliver",
    summary: "Lists a tree's visible rows lazily, each set in by its depth; a tap expands or collapses a folder, its rows sliding in and out as one block.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Folders with the first expanded: tap a folder to toggle it",
            build: || folders(44.0, std::time::Duration::from_millis(150)),
        },
        Story {
            name: "The same folders toggling at once",
            build: || folders(44.0, std::time::Duration::ZERO),
        },
    ],
};
