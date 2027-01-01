//! The scene: the [`Scene`] the raster side draws, a persistent
//! [`SceneVersion`] its [`SceneOwner`] changes by typed patches (ADR-0304).

mod background;
mod bounds;
mod changes;
mod content;
mod cull;
mod footprint;
mod from_tree;
mod geometry;
mod holders;
mod id;
mod inspect;
mod marks;
mod native_views;
mod owner;
mod pending;
mod popups;
mod siblings;
mod table;
mod unmoved;
mod version;
mod view;
mod watched;

pub use background::SceneBackground;
pub use content::{
    BoundaryContent, Chunk, ContentBuilder, ContentEntries, ContentEntriesIter, ContentExtent,
    ContentMark, Entry, EntryIndex,
};
pub use cull::{SubtreeCull, SubtreeCullScratch};
pub use footprint::RedrawScratch;
// Its one reader outside `geometry` is the reference differ, which is test support.
#[cfg(any(test, feature = "testing"))]
pub(crate) use geometry::ToSurface;
pub use geometry::{ClipEdges, GridStep};
pub use id::{ContentVersion, Lineage, SceneNodeId, SceneNodeMarker, SceneVersionId};
pub use native_views::{DrawnView, ShownViews};
pub use owner::{
    AppliedPatch, MovedFollowers, Placement, ReleasedContents, SceneError, SceneOp, SceneOwner,
    ScenePublication, SceneWriter, SpareStorage, SurfaceKey,
};
#[cfg(feature = "testing")]
pub use version::SubtreeBounds;
pub use version::{AnnotationScratch, EntryAddress, LeaderPlacement, SceneNode, SceneVersion};
pub use view::PopupView;
pub use watched::WatchedLeaders;

use view::SceneView;

use crate::tree::LayerTree;

/// What the raster side draws: a retained [`SceneVersion`], walked in place.
///
/// A frame's paint publishes its version; a scene authored by hand is built
/// as a [`LayerTree`] and converted when the scene is made
/// ([`Scene::new`]), so the raster side walks one form. Nothing is mutable
/// from here: there is no `&mut` path back to the version. It is moved by
/// value across the raster boundary (inside a
/// [`SceneSnapshot`](crate::SceneSnapshot)), and borrowed in place across
/// `flui-hot-reload`'s plugin ABI, whose compatibility token folds in this
/// type's size and alignment.
///
/// ```rust
/// use flui_layer::{Layer, LayerTree, OffsetLayer, Scene};
///
/// let scene = Scene::new(LayerTree::new(Layer::from(OffsetLayer::zero())));
/// let root = scene.version().root();
/// assert!(scene.version().node(root).is_some());
/// ```
#[derive(Debug)]
pub struct Scene {
    version: SceneVersion,
    view: SceneView,
}

impl Default for Scene {
    /// A scene that draws nothing: a fresh owner's empty version.
    fn default() -> Self {
        Self::from_version(SceneOwner::new().current().clone())
    }
}

impl Scene {
    /// The scene `tree` paints, converted into a version
    /// ([`SceneVersion::from_tree`]).
    #[must_use]
    pub fn new(tree: LayerTree) -> Self {
        Self::from_version(SceneVersion::from_tree(&tree))
    }

    /// `version` as its window shows it.
    #[must_use]
    pub fn from_version(version: SceneVersion) -> Self {
        Self {
            version,
            view: SceneView::Window,
        }
    }

    /// `version` as the surface of one of its popups shows it: nothing where the version holds no
    /// page of that popup.
    #[must_use]
    pub fn of_popup(version: SceneVersion, view: PopupView) -> Self {
        Self {
            version,
            view: SceneView::Popup(view),
        }
    }

    /// What its surface clears to before content: the version's background on a window's, and
    /// nothing on a popup's, around whose page the shadow it casts and what is behind it show.
    #[must_use]
    pub fn background(&self) -> SceneBackground {
        let background = self.version.background();
        match self.view {
            SceneView::Window => background,
            SceneView::Popup(_) => SceneBackground::Transparent {
                fallback: background.opaque_color(),
            },
        }
    }

    /// The popup whose surface it is drawn on, `None` for the window's own.
    #[inline]
    #[must_use]
    pub fn popup(&self) -> Option<&PopupView> {
        match &self.view {
            SceneView::Window => None,
            SceneView::Popup(view) => Some(view),
        }
    }

    /// The version it holds.
    #[inline]
    #[must_use]
    pub fn version(&self) -> &SceneVersion {
        &self.version
    }
}
