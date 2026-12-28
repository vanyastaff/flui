//! What a window is asked of its popups (ADR-0536 §3).

use flui_foundation::geometry::{Point, Rect};
use flui_foundation::{PopupId, PressId, TextDirection};

use super::{PopupPlacement, area::is_finite};
use crate::{InvalidGeometry, WindowExtent};

/// Which [`PopupShow`] of one popup a value belongs to: counted up from
/// [`FIRST`](Self::FIRST) by whoever shows the popup, so that an answer to an
/// older request is told from an answer to the newest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PopupGeneration(u64);

impl PopupGeneration {
    /// The generation of the request that opens a popup.
    pub const FIRST: Self = Self(1);

    /// The generation after this one.
    #[must_use]
    pub const fn next(self) -> Self {
        // One request a nanosecond reaches the last generation in 584 years.
        Self(
            self.0
                .checked_add(1)
                .expect("BUG: a popup is shown fewer than u64::MAX times"),
        )
    }

    /// The raw value, for diagnostics and for a host's token.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// A change to a window's popups
/// ([`WindowCommand::Popup`](crate::WindowCommand::Popup)).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum PopupCommand {
    /// Show a popup, or move and resize the one shown under the same id.
    /// A window that is hidden or minimized takes away those it shows, shows
    /// none and keeps no request for later: it reports each popup it took away
    /// or was asked for meanwhile dismissed, and whoever shows one opens
    /// another once the window is on the screen.
    Show(Box<PopupShow>),
    /// Take the popup away. Nothing on a window
    /// that shows no such popup: the window system may have taken it away
    /// first.
    Close(PopupId),
}

/// One request to show a popup.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct PopupShow {
    /// The popup.
    pub id: PopupId,
    /// Which request of this popup it is. A window takes requests in the order
    /// they are sent and ignores one no newer than the one the popup shows;
    /// after the popup is taken away, the next request opens it again.
    pub generation: PopupGeneration,
    /// What to show, and where.
    pub page: PopupPage,
    /// The press that opened it. Where the window system grants a grab to a press, the popup takes
    /// the pointer and the keyboard under it, until a press outside the application takes the
    /// popup away. One that no press opened grabs nothing. Read as the popup opens.
    pub opened_by: Option<PressId>,
    /// The popup this one belongs to, as a submenu belongs to its menu; `None` for one of the
    /// window. The parent is shown first and taken away last, so whoever shows both closes this
    /// one before it. Read as the popup opens.
    pub parent: Option<PopupId>,
}

impl PopupShow {
    /// The first request of popup `id`.
    #[must_use]
    pub const fn new(id: PopupId, page: PopupPage) -> Self {
        Self {
            id,
            generation: PopupGeneration::FIRST,
            page,
            opened_by: None,
            parent: None,
        }
    }

    /// As a popup of the popup `parent`: the page's anchor counts from the corner of the parent's
    /// page.
    ///
    /// # Panics
    /// If `parent` was not opened before this popup, as its id tells: a popup stands on an older
    /// one, so that no chain of them comes back to itself.
    #[must_use]
    pub const fn child_of(mut self, parent: PopupId) -> Self {
        assert!(
            parent.get() < self.id.get(),
            "a popup stands on one opened before it"
        );
        self.parent = Some(parent);
        self
    }

    /// As a popup that `press` opened.
    #[must_use]
    pub const fn opened_by(mut self, press: PressId) -> Self {
        self.opened_by = Some(press);
        self
    }

    /// As request `generation` of the popup.
    #[must_use]
    pub const fn generation(mut self, generation: PopupGeneration) -> Self {
        self.generation = generation;
        self
    }
}

/// Where a popup is to be shown and how large, in the logical pixels of its
/// window's content.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct PopupPage {
    /// The page's size, without the shadow around it.
    pub size: WindowExtent,
    /// The page's top-left corner, where the frame placed it
    /// ([`PopupArea::Screen`](super::PopupArea::Screen)); `None` where the
    /// compositor places it.
    pub at: Option<Point<f64>>,
    /// The rectangle the popup belongs to; for a popup of another popup
    /// ([`PopupShow::parent`]) from the corner of that one's page.
    pub anchor: Rect,
    /// How the popup is placed beside the anchor.
    pub placement: PopupPlacement,
    /// The reading direction the placement's sides follow.
    pub direction: TextDirection,
}

impl PopupPage {
    /// A page of `size` beside `anchor` by `placement`, in left-to-right text,
    /// at a place the compositor chooses.
    #[must_use]
    pub const fn new(size: WindowExtent, anchor: Rect, placement: PopupPlacement) -> Self {
        Self {
            size,
            at: None,
            anchor,
            placement,
            direction: TextDirection::Ltr,
        }
    }

    /// With the page's top-left corner at `at`.
    #[must_use]
    pub const fn at(mut self, at: Point<f64>) -> Self {
        self.at = Some(at);
        self
    }

    /// With the placement's sides following `direction`.
    #[must_use]
    pub const fn direction(mut self, direction: TextDirection) -> Self {
        self.direction = direction;
        self
    }

    /// Whether its numbers describe a popup.
    ///
    /// # Errors
    /// [`InvalidGeometry::Empty`] for a page with no area,
    /// [`InvalidGeometry::Position`] for a corner or an anchor that is not
    /// finite, and [`InvalidGeometry::Extent`] for an anchor whose edges are
    /// the wrong way round or further apart than a number says. An anchor may
    /// be a point.
    pub(crate) fn validate(&self) -> Result<(), InvalidGeometry> {
        self.size.area()?;
        let position = |x: f64, y: f64| Err(InvalidGeometry::Position { x, y });
        match self.at {
            Some(at) if !(at.x.is_finite() && at.y.is_finite()) => position(at.x, at.y),
            _ if !is_finite(self.anchor) => {
                let (left, top) = (self.anchor.left(), self.anchor.top());
                if left.is_finite() && top.is_finite() {
                    position(self.anchor.right(), self.anchor.bottom())
                } else {
                    position(left, top)
                }
            }
            _ if ![self.anchor.width(), self.anchor.height()]
                .iter()
                .all(|side| (0.0..=f64::MAX).contains(side)) =>
            {
                Err(InvalidGeometry::Extent {
                    width: self.anchor.width(),
                    height: self.anchor.height(),
                })
            }
            _ => Ok(()),
        }
    }
}
