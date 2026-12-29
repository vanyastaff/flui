//! AppKit drops (ADR-0211, ADR-0312): what `NSDraggingDestination` asks of a window's content view
//! and of the views of its popups.
//!
//! The pasteboard of a drag names its types while the drag hovers, so an offer is minted as the
//! drag enters a view, and AppKit is answered at once from the feedback the target cached. The
//! drop is decided the same way: `performDragOperation:` returns whether it is taken, and AppKit
//! tells the source as it returns, before anything is read. So a drag of another application is
//! never permitted as a move here: its source would delete an original that the target may not get
//! (ADR-0312 §4).
//!
//! The data is read after the drop, one representation per request, from the drag's pasteboard on
//! the process's pasteboard thread ([`DroppedBoard`](crate::clipboard::apple::DroppedBoard)): a
//! source renders it when it is asked, and may hang. [`reads`](super::reads) keeps the deadlines and the order.
//! The pasteboard holds what was dropped until the next drag replaces it, which its change count
//! tells; a read after that answers `SourceGone`.
//!
//! What a drag offers and where it stands is [`drops`], with no AppKit call, so every host checks
//! it.

#[forbid(unsafe_code)]
mod drops;
#[cfg(target_os = "macos")]
mod macos;
#[forbid(unsafe_code)]
mod session;

#[cfg(target_os = "macos")]
pub(crate) use macos::AppKitDrops;
