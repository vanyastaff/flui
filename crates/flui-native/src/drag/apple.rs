//! Apple drops (ADR-0211, ADR-0312): what `NSDraggingDestination` asks of an AppKit window's content view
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
//! A drag of the application's own starts from the held press's event (`NSDraggingSource`). Its files
//! and links are read as it starts, since AppKit counts what is dragged by its pasteboard items; every
//! other representation is asked of the source when a target reads it (`NSPasteboardItemDataProvider`).
//! Over a view of the application the drag is known by its source object, so its data comes from the
//! source and not from the pasteboard, a move is permitted, and the source hears of the end once the
//! target has the data.
//!
//! UIKit asks the same of the delegate of a window's `UIDropInteraction`. Its items are loaded, not read: a load
//! begins only while the drop is performed and answers later on a thread of UIKit's, so every representation
//! offered is loaded as the drop is taken, since a target may ask after it heard of the drop, and those
//! still loading are cancelled once the target concludes it. A copy alone is permitted to a drag of another
//! application. A file comes as its contents under its media type: a path names nothing outside the sandbox
//! of its application.
//!
//! A drag of the application's own starts there when UIKit lifts the press it is on: the delegate of the
//! window's `UIDragInteraction` is asked for its items and answers with the request the window has for the
//! press nearest to the place (ADR-0577). A window of the application knows the drag by its session's local
//! context, so there too its data comes from the source, a move is permitted, and the source hears of the
//! end once the target has the data. A target in another application is served as it loads an item, which
//! it may do after the session ended.
//!
//! What a drag offers and where it stands is [`drops`], which lifts became drags is `lifts`, what a drag of
//! the application holds and how it ends is `session`, and what the items of a UIKit drag hold and how they
//! arrive is `items`, with no
//! AppKit or UIKit call, so every host checks them.

#[forbid(unsafe_code)]
mod drops;
#[cfg(target_os = "ios")]
mod ios;
#[cfg(any(target_os = "ios", test))]
#[forbid(unsafe_code)]
mod items;
#[cfg(any(target_os = "ios", test))]
#[forbid(unsafe_code)]
mod lifts;
#[cfg(target_os = "macos")]
mod macos;
#[forbid(unsafe_code)]
mod session;

#[cfg(target_os = "ios")]
pub(crate) use ios::{DragOut, DropTarget, LiftedDragSource, UIKitDrops};
#[cfg(target_os = "macos")]
pub(crate) use macos::AppKitDrops;
