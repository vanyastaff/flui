//! What a window's trees still hold once its root is unmounted: the nodes the end of a test
//! finds there were kept alive by something the unmount did not reach.

use crate::host::HeadlessHost;

/// How many nodes the window's element, render and semantics trees hold.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TreeCounts {
    /// Elements of the widget tree.
    pub(crate) elements: usize,
    /// Render objects of the pipeline.
    pub(crate) render_objects: usize,
    /// Nodes of the semantics tree, zero while semantics are off or the runtime runs no frames.
    pub(crate) semantics_nodes: usize,
}

impl TreeCounts {
    /// The counts of `host`'s primary window now, the window the end unmounts; all zero once
    /// the window closed or its runtime retired. A runtime that runs no frames (no window is
    /// seen) assembles no semantics until one shows, so its semantics tree is not counted.
    pub(crate) fn of(host: &HeadlessHost) -> Self {
        let Some(runtime) = host.try_ui_runtime() else {
            return Self::default();
        };
        let window = host.primary_window();
        if host.is_closed(window) {
            return Self::default();
        }
        let assembles_semantics = runtime.runs_frames();
        let widgets = runtime.presentation_widgets_for_test(window.presentation_id());
        let elements = widgets.with_element_tree(flui_view::__runtime::ElementTree::len);
        let (render_objects, semantics_nodes) =
            widgets.pipeline_owner().map_or((0, 0), |pipeline| {
                pipeline.with(|owner| {
                    let semantics_nodes = owner
                        .semantics_owner()
                        .filter(|_| assembles_semantics)
                        .map_or(0, |semantics| semantics.tree().len());
                    (owner.render_tree().len(), semantics_nodes)
                })
            });
        Self {
            elements,
            render_objects,
            semantics_nodes,
        }
    }

    /// What the counts say was left, `None` when every tree is empty.
    pub(crate) fn residue(self) -> Option<String> {
        let left: Vec<String> = [
            (self.elements, "elements"),
            (self.render_objects, "render objects"),
            (self.semantics_nodes, "semantics nodes"),
        ]
        .into_iter()
        .filter(|&(count, _)| count > 0)
        .map(|(count, tree)| format!("{tree} {count}"))
        .collect();
        (!left.is_empty()).then(|| {
            format!(
                "the window's trees hold nodes once the root is unmounted: {}",
                left.join(", ")
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::TreeCounts;

    #[test]
    fn the_residue_names_each_tree_that_kept_nodes_in_order() {
        assert_eq!(TreeCounts::default().residue(), None);
        let counts = TreeCounts {
            elements: 2,
            render_objects: 0,
            semantics_nodes: 3,
        };
        assert_eq!(
            counts.residue().as_deref(),
            Some(
                "the window's trees hold nodes once the root is unmounted: elements 2, semantics nodes 3"
            )
        );
    }
}
