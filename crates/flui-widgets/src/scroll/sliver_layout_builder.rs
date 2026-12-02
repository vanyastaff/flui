//! [`SliverLayoutBuilder`] builds a sliver from the layout information its
//! viewport gives it.
//!
//! `SliverLayoutBuilder` is defined in `flui-view` beside its element, the
//! same arrangement as [`LayoutBuilder`](crate::LayoutBuilder), so the
//! element's `view_type_id` is the widget's own. Re-exported here so it reads
//! as part of the widget catalog. Its builder runs during layout, and the
//! sliver it returns is laid out and painted in the same frame
//! ([`ADR-0017`](../../../../docs/adr/ADR-0017-build-during-layout-callback-seam.md)).

pub use flui_objects::SliverLayoutDimensions;
pub use flui_view::element::SliverLayoutBuilder;
