//! Where a row of a lazy list is, whether or not it is built.

use flui_foundation::RenderId;
use flui_objects::{
    RenderSliverFixedExtentList, RenderSliverList, RenderSliverVariedExtentList, RenderTreeSliver,
};
use flui_rendering::pipeline::PipelineOwner;

/// The offset, in logical pixels, from the start of the lazy list or tree at or under `sliver`, at
/// which row `index` is revealed at the leading edge: below its section's stuck header, when the
/// rows stick. The list is looked for through slivers of one child, such as a `SliverSemantics`.
///
/// `None` past the last row, and where no such list was laid out.
pub(super) fn row_offset(owner: &PipelineOwner, sliver: RenderId, index: usize) -> Option<f64> {
    let mut current = sliver;
    loop {
        // A box is a row, and a list inside it is not the one asked about.
        owner.sliver_layout(current)?;
        if let Some(list) = owner.render_object::<RenderSliverFixedExtentList>(current) {
            return (index < list.item_count()).then(|| list.index_to_layout_offset(index));
        }
        if let Some(list) = owner.render_object::<RenderSliverList>(current) {
            return list.reveal_offset(index);
        }
        if let Some(list) = owner.render_object::<RenderSliverVariedExtentList>(current) {
            return list.reveal_offset(index);
        }
        if let Some(tree) = owner.render_object::<RenderTreeSliver>(current) {
            return tree.row_offset(index);
        }
        let &[only] = owner.render_tree().children(current) else {
            return None;
        };
        current = only;
    }
}
