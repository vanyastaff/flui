### Changed

- `flui_view::tree::test_utils` is renamed to `tree::reconcile_log`, and the `flui-view` source files `element/behavior_commons.rs`, `seq/tuple_impls.rs`, `seq/vec_impls.rs` and `element/sliver_adaptor.rs` to `build_cycle.rs`, `tuple.rs`, `vec.rs` and `sliver_adapter.rs`.
- `flui_view::element::SliverMultiBoxAdaptor` is renamed to `SliverMultiBoxAdapter` and `flui_rendering::SliverMultiBoxAdaptorParentData` to `SliverMultiBoxAdapterParentData`, one spelling with `SliverToBoxAdapter`.
- `flui_view::StaleClose`, `WindowClosed`, `LifecycleClosed`, `Undeliverable`, `NavigationRefused` and `OpenUrlRefused` are renamed to `StaleCloseError`, `WindowClosedError`, `LifecycleClosedError`, `UndeliverableError`, `NavigationError` and `OpenUrlError`.
- `flui_widgets::InvalidMagnifierScale`, `InvalidViewportFraction`, `InvalidWheelScrollDistance` and `InvalidExtents` are renamed to `MagnifierScaleError`, `ViewportFractionError`, `WheelScrollDistanceError` and `ScrollExtentsError`.
- `flui_widgets::FormFieldHandleAlreadyAttached` and `FormHandleAlreadyAttached` are renamed to `FormFieldAttachError` and `FormAttachError`, and `CompanionGap` to `CompanionGapError`.
- `flui_widgets::FocusChangeHandler` is renamed to `FocusChangeCallback`.
- `TextEditingController::caret_hidden_by_ime` is renamed to `is_caret_hidden_by_ime`.
- `flui_runtime::agent::Refused` is renamed to `AcceptError`, `RecordingIncomplete` to `RecordingIncompleteError` and `capability::CapabilityConflict` to `CapabilityConflictError`.
- `flui_runtime::frame_failure::FrameFailureHandler` and `FrameFailureHandlerFactory`, and `owner_turn::CloseRequestHandler`, are renamed to `FrameFailureCallback`, `FrameFailureCallbackFactory` and `CloseRequestCallback`.
- `flui_app::UnsupportedSystem` is renamed to `UnsupportedSystemError`; the `LaunchError::UnsupportedSystem` variant keeps its name.
- `flui_testing::host::NotSettled` and `ConversationRefused` are renamed to `NotSettledError` and `ConversationRefusedError`, and `Settled::ticking` to `is_ticking`.
- `flui_driver::Driver::launched_app` is renamed to `has_launched_app`, and the `of` constructors of `Projection`, `BaselineKey`, `DumpFiles`, `DeviceRect`, `MouseButton` and `Modifier` to `from_trees`, `from_capture`, `for_session`, `try_from_logical`, `try_from_button` and `from_key`.
