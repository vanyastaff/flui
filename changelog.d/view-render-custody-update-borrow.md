### Fixed

- `PipelineCell::update_render_object` checks out the target render object before invoking `RenderView::update_render_object` and `did_unmount_render_object`, so application code, sliver delegates, and replaced values' `Drop` implementations can read the pipeline without hitting a borrow conflict.
