//! What the window frame adds to an app's accessibility tree on macOS, taken out so the tree reads
//! as the app published it (ADR-0095 §4).
//!
//! The `NSWindow` is the window's own accessibility element (`AXWindow`), and its children are
//! the frame's own beside the content view's: its controls (the close, minimize, zoom and
//! full-screen buttons, by their subroles) and the title it draws, a text with the window's name. A
//! FLUI content view publishes the app's root node, the window itself, which the adapter reports as
//! an untitled `AXGroup` with no subrole and no identifier: the content's nodes are that group's
//! children. [`project`] keeps the `AXWindow` as the tree's root, drops what is the frame's, and
//! lifts that one group's children into the root, so the root's children are the app's top-level
//! nodes, as they are in the app's own tree and in UI Automation's.

use flui_protocol::tree::{Node, Place, Preorder};

/// The subroles of the frame's own controls.
pub const FRAME_SUBROLES: &[&str] = &[
    "AXCloseButton",
    "AXMinimizeButton",
    "AXZoomButton",
    "AXFullScreenButton",
];

/// Whether `node`, a child of the window's element, is one of the frame's own controls, by the
/// subrole its native role carries (`roles::native_role`).
#[must_use]
pub fn is_frame_control(node: &Node) -> bool {
    node.native_role
        .split_once('/')
        .is_some_and(|(_, subrole)| FRAME_SUBROLES.contains(&subrole))
}

/// Whether `node`, a child of the element of a window named `title`, is the text of the title bar: AppKit
/// reports it as it does any label, with the window's name and nothing of its own.
fn is_title(node: &Node, title: Option<&str>) -> bool {
    node.native_role == "AXStaticText"
        && node.name.is_some()
        && node.name.as_deref() == title
        && node.automation_id.is_none()
}

/// Whether `node` is the group the adapter reports for the app's root node: an `AXGroup` with no
/// subrole, no name and no identifier.
fn is_content_root(node: &Node) -> bool {
    node.native_role == "AXGroup" && node.name.is_none() && node.automation_id.is_none()
}

/// `read`, the window's element with everything under it, as the app published it: see
/// the [module docs](self). A window whose content is not one such group keeps its children as
/// they are, what is the frame's left out.
#[must_use]
pub fn project(read: &Preorder<Node>) -> Preorder<Node> {
    let Some(window) = read.first() else {
        return Preorder::new();
    };
    let mut root = window.node().clone();
    let mut shown: Vec<Place<'_, Node>> = window
        .children()
        .filter(|child| !is_frame_control(child) && !is_title(child, window.name.as_deref()))
        .collect();
    if let [content] = shown.as_slice()
        && is_content_root(content)
    {
        root.children_unread |= content.children_unread;
        shown = content.children().collect();
    }
    Preorder::under(root, shown.into_iter().map(Place::to_tree))
}
