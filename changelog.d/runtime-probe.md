### Changed

- **`flui-runtime`**: under the feature `testing`, what a test reads of a UI runtime that no host does is in `testing::RuntimeProbe`, from `UiRuntime::probe`, in place of the `*_for_test` methods: `presentation_widgets_for_test(id)` is `probe().widgets(id)`. `attach_root_widget_to_for_test` is `attach_root_widget_to`, and `active_presentation_for_test` is gone. `testing::ScriptedSink` also scripts GPU times, raster steps, raster counters and a GPU fault, and keeps what it was handed.
