//! Clip widgets — clip a child to a shape derived from its bounds, over
//! `flui-objects`' `RenderClip` family. Layout is a pass-through; only painting
//! is affected. `ClipPath` clips to an arbitrary user-supplied `Path`.

mod clip_oval;
mod clip_path;
mod clip_rect;
mod clip_rrect;
mod clip_rsuperellipse;

pub use clip_oval::ClipOval;
pub use clip_path::ClipPath;
pub(crate) use clip_path::{PathClipper, install_path_clipper, release_path_clipper};
pub use clip_rect::ClipRect;
pub use clip_rrect::ClipRRect;
pub use clip_rsuperellipse::ClipRSuperellipse;
