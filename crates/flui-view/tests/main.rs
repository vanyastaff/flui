//! Single-binary consolidation of flui-view's root integration tests.
//!
//! Each former standalone test target linked the full dependency stack
//! separately; compiling them as modules of one `view_it` binary cuts
//! link time and `target/` disk. Source files stay in place (see
//! `autotests = false` + `[[test]]` in `Cargo.toml`), so file-relative
//! paths (`include_str!`, `#[path]`) and manifest-relative paths
//! (trybuild's `tests/ui/`) keep working unchanged.
//!
//! Convention: tests that WRITE process-global state (e.g. the
//! error-view builder) live in their own [[test]] target instead —
//! process isolation beats opt-in locking. See error_view_recovery.

#[path = "agent_wake.rs"]
mod agent_wake;
#[path = "ancestor_finders.rs"]
mod ancestor_finders;
#[path = "support/async_snapshot_recovery.rs"]
mod async_snapshot_recovery;
#[path = "build_owner_tests.rs"]
mod build_owner_tests;
#[cfg(feature = "testing")]
mod build_profile;
#[path = "build_totals.rs"]
mod build_totals;
#[path = "support/child_payload_recovery.rs"]
mod child_payload_recovery;
#[path = "child_views.rs"]
mod child_views;
#[path = "computed_values.rs"]
mod computed_values;
#[path = "creation_site.rs"]
mod creation_site;
#[path = "dense_reconcile_containment.rs"]
mod dense_reconcile_containment;
#[path = "dense_update_containment.rs"]
mod dense_update_containment;
#[path = "derive_hygiene.rs"]
mod derive_hygiene;
#[path = "derived_equality.rs"]
mod derived_equality;
#[path = "derived_key.rs"]
mod derived_key;
mod drop_state;
mod failed_creations;
mod failed_inserts;
mod failed_removals;
mod failing_global_keys;
#[path = "finalize_rebuild.rs"]
mod finalize_rebuild;
mod first_build;
#[path = "flush_registry.rs"]
mod flush_registry;
#[path = "global_key.rs"]
mod global_key;
#[path = "global_key_duplication.rs"]
mod global_key_duplication;
#[path = "global_key_moves.rs"]
mod global_key_moves;
#[path = "global_key_reparent.rs"]
mod global_key_reparent;
#[path = "inherited_dependency.rs"]
mod inherited_dependency;
#[path = "inspect_reentry.rs"]
mod inspect_reentry;
mod interrupted_lazy_service;
mod interrupted_reconcile;
mod lazy_items_in_walks;
#[path = "lazy_keyed_residents.rs"]
mod lazy_keyed_residents;
mod lazy_places;
mod lazy_residency;
mod lazy_rows;
mod lazy_service;
#[path = "lazy_update_containment.rs"]
mod lazy_update_containment;
#[path = "support/lifecycle_hook_payload_retirement.rs"]
mod lifecycle_hook_payload_retirement;
#[path = "lifecycle_panic_containment.rs"]
mod lifecycle_panic_containment;
#[path = "support/lifecycle_recovery.rs"]
mod lifecycle_recovery;
#[path = "lifecycle_tests.rs"]
mod lifecycle_tests;
#[path = "notifications.rs"]
mod notifications;
mod panicking_subscriber;
#[path = "presentation_capabilities.rs"]
mod presentation_capabilities;
#[path = "provided_values.rs"]
mod provided_values;
// Its one test is the debug-only refusal; release builds compile it out.
#[cfg(debug_assertions)]
#[path = "orphaned_render_mount.rs"]
mod orphaned_render_mount;
#[path = "support/owner_key_lookup_reentry.rs"]
mod owner_key_lookup_reentry;
#[path = "support/owner_key_retirement.rs"]
mod owner_key_retirement;
mod pending_layout_marks;
#[path = "persist.rs"]
mod persist;
#[path = "production_reconcile_emits.rs"]
mod production_reconcile_emits;
#[path = "reconcile_capture.rs"]
mod reconcile_capture;
#[path = "recorder.rs"]
mod recorder;
#[path = "recovered_panic_context.rs"]
mod recovered_panic_context;
#[path = "recovered_panics.rs"]
mod recovered_panics;
#[path = "reload.rs"]
mod reload;
#[path = "render_mount.rs"]
mod render_mount;
#[path = "render_update_borrow.rs"]
mod render_update_borrow;
mod retired_elements;
#[path = "route_path.rs"]
mod route_path;
#[path = "runtime_seam.rs"]
mod runtime_seam;
#[path = "seam_record.rs"]
mod seam_record;
#[path = "signal_reads.rs"]
mod signal_reads;
#[path = "sliver_layout_builder.rs"]
mod sliver_layout_builder;
#[path = "stateful_render_view.rs"]
mod stateful_render_view;
#[path = "stateless_stateful_tests.rs"]
mod stateless_stateful_tests;
#[path = "support/static_children_retirement.rs"]
mod static_children_retirement;
#[path = "trybuild_ui.rs"]
mod trybuild_ui;
#[path = "unmount_hook.rs"]
mod unmount_hook;
#[path = "window_handle.rs"]
mod window_handle;
#[path = "windows.rs"]
mod windows;
#[path = "writer_source.rs"]
mod writer_source;

// Keys and stream builders carry no thread bound (ADR-0323 §4).
#[path = "owner_local.rs"]
mod owner_local;
