//! What an application adds to the menu of its Dock tile (ADR-0563 §3).
//!
//! The Dock asks the application for that menu each time the user opens it, and the
//! question reaches the host, not the service that has the list. So the service puts
//! the list here and the host reads it as it is asked.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

/// One entry of a [`DockMenu`]: what it says, and the link of the application that
/// choosing it opens.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DockEntry {
    /// What the entry says.
    pub title: String,
    /// The link it opens, as any link the system opens the application with.
    pub link: String,
}

impl DockEntry {
    /// An entry that says `title` and opens `link`.
    #[must_use]
    pub fn new(title: impl Into<String>, link: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            link: link.into(),
        }
    }
}

/// The entries of one application, shared by the service that sets them and the host
/// the Dock asks.
///
/// Owner-local, cheap to clone.
#[derive(Clone, Default)]
pub struct DockMenu(Rc<RefCell<Rc<[DockEntry]>>>);

impl DockMenu {
    /// Show `entries`, in order, in place of the ones there are.
    pub fn set(&self, entries: impl IntoIterator<Item = DockEntry>) {
        let entries = entries.into_iter().collect::<Rc<[DockEntry]>>();
        drop(self.0.replace(entries));
    }

    /// For the host: the entries there are.
    #[must_use]
    pub fn entries(&self) -> Rc<[DockEntry]> {
        Rc::clone(&self.0.borrow())
    }
}

impl fmt::Debug for DockMenu {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("DockMenu").field(&self.entries()).finish()
    }
}
