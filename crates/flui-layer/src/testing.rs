//! Test support: structural and diagnostic inspection of a [`LayerTree`].
//!
//! Compiled for this crate's own tests and for consumers that enable the
//! `testing` feature. Fixtures are built with the tree's own
//! [`LayerTree::new`] / [`LayerTree::push_child`], or read back from a scene
//! with [`SceneVersion::flatten`]; this module only reads. [`Rasterize`] is the
//! seam a golden draws a tree through (ADR-0400 §6), and [`Present`] the one a test's window is
//! drawn through (ADR-0406 §5).
//!
//! [`LayerTree`]: crate::LayerTree
//! [`LayerTree::new`]: crate::LayerTree::new
//! [`LayerTree::push_child`]: crate::LayerTree::push_child
//! [`SceneVersion::flatten`]: crate::SceneVersion::flatten

pub mod inspect;
mod present;
mod rasterize;

pub use present::{Present, RasterImage, WindowFrame};
pub use rasterize::{RasterAdapter, Rasterize, RasterizeError};
