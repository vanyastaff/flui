//! A mesh material's surface drawn from a layer subtree (ADR-0436 §3, ADR-0438).

use std::num::NonZeroU64;

use flui_foundation::AtomicIdMint;
use flui_foundation::geometry::Size;

static MESH_SURFACE_ID_MINT: AtomicIdMint<NonZeroU64> = AtomicIdMint::new();

/// Names the layer subtree a material samples: a `MeshSurfaceLayer` of the scene carries the
/// same id, and the engine records the layer's subtree into the offscreen the material's
/// instances sample in the frame that draws both.
///
/// Minted from one process-wide counter, as a scene's own identity is, since a render object on
/// any UI thread mints one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MeshSurfaceId(NonZeroU64);

impl MeshSurfaceId {
    /// A surface identity no other surface of the process holds.
    #[must_use]
    pub fn mint() -> Self {
        #[expect(
            clippy::expect_used,
            reason = "2^64-1 mesh surfaces exceed the process lifetime"
        )]
        Self(
            MESH_SURFACE_ID_MINT
                .next()
                .expect("BUG: 64-bit mesh surface identity space exhausted"),
        )
    }

    /// The raw value, for diagnostics.
    #[must_use]
    pub const fn get(self) -> NonZeroU64 {
        self.0
    }
}

/// A material's surface drawn from the layer subtree named by [`id`](Self::id), laid out at
/// [`size`](Self::size) logical pixels: a hit at `uv` lands at [`PbrMaterial::surface_point`](super::PbrMaterial::surface_point)
/// in that subtree.
///
/// The engine rasterizes the subtree at the size the camera shows it (ADR-0568), so the texels the
/// material samples are not authored here, unlike a [`SurfaceContent::Picture`]'s
/// `surface_size`. The offscreen starts transparent: the subtree paints its own background,
/// which the material's base colour multiplies.
///
/// [`SurfaceContent::Picture`]: super::SurfaceContent::Picture
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct LayerSurface {
    /// The layer subtree drawn.
    pub id: MeshSurfaceId,
    /// The subtree's logical size.
    pub size: Size,
}

impl LayerSurface {
    /// The subtree `id`, laid out at `size`.
    #[must_use]
    pub const fn new(id: MeshSurfaceId, size: Size) -> Self {
        Self { id, size }
    }

    /// Whether the size is finite and covers some area.
    #[must_use]
    pub fn is_finite(&self) -> bool {
        self.size.width.is_finite()
            && self.size.height.is_finite()
            && self.size.width > 0.0
            && self.size.height > 0.0
    }
}
