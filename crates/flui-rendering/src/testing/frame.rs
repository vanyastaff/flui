//! A frame read through types: [`RenderReads`], the reads every run of a [`RenderTester`] has,
//! and the owned values they copy out, [`RenderGeometry`] and [`DrawList`].
//!
//! A read selects render objects by `TypeId` (`downcast_ref::<R>`), in the whole tree or at and
//! under a node, requires exactly one where it reads one, and copies a value out: no borrow of a
//! render object leaves the pipeline. `flui_testing`'s `Frame` makes the same reads of a window's
//! frame, by the same names and through the selection of this module, so a test of a render
//! object alone and a scenario of the widget above it are written in one vocabulary.
//!
//! ```
//! use flui_foundation::geometry::{Offset, Size};
//! use flui_objects::{RenderColoredBox, RenderPadding};
//! use flui_rendering::layout::Mounted;
//! use flui_rendering::testing::{RenderReads, RenderTester, box_node};
//!
//! let run = RenderTester::mount(
//!     box_node(Mounted::new(RenderPadding::all(10.0)))
//!         .child(box_node(RenderColoredBox::red(50.0, 40.0))),
//! )
//! .with_size(Size::new(200.0, 200.0))
//! .run_frame();
//!
//! let swatch = run.only::<RenderColoredBox>().expect("one colored box");
//! assert_eq!(swatch.size, Some(Size::new(180.0, 180.0)));
//! assert_eq!(swatch.offset, Offset::new(10.0, 10.0));
//! assert_eq!(run.draw_list().len(), 1);
//! ```
//!
//! [`RenderTester`]: super::RenderTester

mod draw_list;
mod geometry;

use std::any::{Any, type_name};

use flui_foundation::RenderId;

pub use self::draw_list::{DrawList, ShownCommand, scene_commands, shown_commands};
pub use self::geometry::{RenderGeometry, ids_of_type, of_type, subtree};
use super::Probe;
use crate::pipeline::PipelineOwner;

/// A read of one render object of a type found another number of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{found} render object(s) of type {render_type} where the read takes exactly one")]
#[non_exhaustive]
pub struct RenderObjectCount {
    /// The type read, as `std::any::type_name` spells it.
    pub render_type: &'static str,
    /// How many render objects of the type were found.
    pub found: usize,
}

/// The one render object of type `R` at or under `start`, the whole tree when `None`.
///
/// # Errors
///
/// [`RenderObjectCount`] unless there is exactly one.
pub fn one_of_type<R: Any>(
    owner: &PipelineOwner,
    start: Option<RenderId>,
) -> Result<RenderId, RenderObjectCount> {
    let found = ids_of_type::<R>(owner, start);
    match <[RenderId; 1]>::try_from(found) {
        Ok([one]) => Ok(one),
        Err(found) => Err(RenderObjectCount {
            render_type: type_name::<R>(),
            found: found.len(),
        }),
    }
}

/// What `read` copies out of the render object of type `R` at `id`.
///
/// # Panics
///
/// When `id` is no render object of type `R`: callers select it by that type first.
pub fn read_at<R: Any, T>(owner: &PipelineOwner, id: RenderId, read: impl FnOnce(&R) -> T) -> T {
    let render = owner
        .render_tree()
        .get(id)
        .and_then(|node| node.downcast_render_object::<R>())
        .expect("BUG: the selection found a render object of this type at this id");
    read(render)
}

/// The typed reads of a mounted render tree, on every run that is a [`Probe`].
///
/// The reads of the whole tree ([`only`](Self::only), [`render_all`](Self::render_all),
/// [`read_all`](Self::read_all)) and the reads at a node ([`geometry`](Self::geometry),
/// [`read`](Self::read)) are those of `flui_testing`'s `Frame`, where a `Find` names the node a
/// [`RenderId`] names here.
pub trait RenderReads: Probe {
    /// The geometry of the one render object of type `R` in the tree.
    ///
    /// # Errors
    ///
    /// [`RenderObjectCount`] unless the tree holds exactly one.
    fn only<R: Any>(&self) -> Result<RenderGeometry, RenderObjectCount> {
        let owner = self.pipeline();
        one_of_type::<R>(owner, None).map(|id| RenderGeometry::of(owner, id))
    }

    /// The geometry of every render object of type `R` in the tree, in tree order.
    fn render_all<R: Any>(&self) -> Vec<RenderGeometry> {
        of_type::<R>(self.pipeline())
    }

    /// Every render object of type `R` in the tree, in tree order, each with its geometry and
    /// the value `read` copies out of it.
    fn read_all<R: Any, T>(&self, read: fn(&R) -> T) -> Vec<(RenderGeometry, T)> {
        let owner = self.pipeline();
        ids_of_type::<R>(owner, None)
            .into_iter()
            .map(|id| {
                (
                    RenderGeometry::of(owner, id),
                    read_at::<R, T>(owner, id, read),
                )
            })
            .collect()
    }

    /// The geometry of the one render object of type `R` at or under `at`.
    ///
    /// # Errors
    ///
    /// [`RenderObjectCount`] unless exactly one of type `R` is at or under it.
    fn geometry<R: Any>(&self, at: RenderId) -> Result<RenderGeometry, RenderObjectCount> {
        let owner = self.pipeline();
        one_of_type::<R>(owner, Some(at)).map(|id| RenderGeometry::of(owner, id))
    }

    /// `read` of the one render object of type `R` at or under `at`: the value it copies out,
    /// never a borrow.
    ///
    /// # Errors
    ///
    /// As [`Self::geometry`].
    fn read<R: Any, T>(&self, at: RenderId, read: fn(&R) -> T) -> Result<T, RenderObjectCount> {
        let owner = self.pipeline();
        one_of_type::<R>(owner, Some(at)).map(|id| read_at::<R, T>(owner, id, read))
    }
}

impl<P: Probe> RenderReads for P {}
