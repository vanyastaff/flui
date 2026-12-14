### Changed

- A batch of child-list edits in `flui-rendering` (`PipelineOwner::edit_render_children`) records the parents it changed in a short list it reuses, so a rebuild that moves or swaps children no longer allocates and zeroes a table as long as the whole render tree: on the 3 000-row dashboard that table was about 229 kB for each batch.
