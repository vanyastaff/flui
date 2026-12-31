//! flui-platform's integration tests, compiled as modules of one binary.

#![allow(
    clippy::disallowed_methods,
    reason = "tests of this crate that ask for what production may not are not moved yet (ADR-0634 §3)"
)]
#[path = "clipboard.rs"]
mod clipboard;

#[path = "drag_plan.rs"]
mod drag_plan;

#[path = "flag_sets.rs"]
mod flag_sets;

#[path = "haptics.rs"]
mod haptics;

#[path = "display.rs"]
mod display;

#[path = "host_notice.rs"]
mod host_notice;

#[path = "input_vocabulary.rs"]
mod input_vocabulary;

#[path = "key_vocabulary.rs"]
mod key_vocabulary;

#[path = "parts.rs"]
mod parts;

#[path = "placement_resolve.rs"]
mod placement_resolve;

#[path = "preferences.rs"]
mod preferences;

#[path = "window_command_validate.rs"]
mod window_command_validate;

#[path = "window_geometry.rs"]
mod window_geometry;

#[path = "unsupported.rs"]
mod unsupported;

// `NoNativeSurface` is a testing item, compiled only with the feature.
#[cfg(feature = "testing")]
#[path = "surface_target.rs"]
mod surface_target;

#[path = "text_change.rs"]
mod text_change;
#[path = "transfer_limits.rs"]
mod transfer_limits;

#[path = "transfer_request.rs"]
mod transfer_request;

/// Runs every case even after one fails, then panics listing the failing case names.
fn run_table(table: &str, cases: &[(&str, fn())]) {
    let failed: Vec<&str> = cases
        .iter()
        .filter(|(_, case)| std::panic::catch_unwind(*case).is_err())
        .map(|(name, _)| *name)
        .collect();
    assert!(failed.is_empty(), "{table}: failing cases: {failed:?}");
}

#[path = "capability.rs"]
mod capability;

// Its requests go to the scripted client, compiled only with the feature.
#[cfg(feature = "testing")]
#[path = "http_admission.rs"]
mod http_admission;

#[path = "http_authority.rs"]
mod http_authority;

#[path = "http_kept.rs"]
mod http_kept;

#[path = "http_redirect.rs"]
mod http_redirect;

#[path = "http_url.rs"]
mod http_url;

#[path = "app_data_dir.rs"]
mod app_data_dir;

#[path = "window_insets.rs"]
mod window_insets;

#[path = "window_chrome_regions.rs"]
mod window_chrome_regions;

#[path = "window_id.rs"]
mod window_id;

#[path = "launch_key.rs"]
mod launch_key;

#[path = "opened.rs"]
mod opened;

#[path = "text_store_refusal.rs"]
mod text_store_refusal;

#[path = "asset_key.rs"]
mod asset_key;

#[cfg(feature = "testing")]
#[path = "assets.rs"]
mod assets;

// `MemoryStorage` is a testing item, compiled only with the feature.
#[cfg(feature = "testing")]
#[path = "memory_storage.rs"]
mod memory_storage;

#[path = "target_platform.rs"]
mod target_platform;

#[path = "area_imports.rs"]
mod area_imports;

#[path = "window_icon.rs"]
mod window_icon;

#[path = "stored_version.rs"]
mod stored_version;

#[path = "menu.rs"]
mod menu;

#[path = "native_views.rs"]
mod native_views;

#[path = "way_back.rs"]
mod way_back;

#[path = "popup_area.rs"]
mod popup_area;
#[path = "popup_placement.rs"]
mod popup_placement;
#[path = "popup_positioner.rs"]
mod popup_positioner;

#[cfg(feature = "testing")]
#[path = "sound.rs"]
mod sound;
#[cfg(feature = "testing")]
#[path = "spelling.rs"]
mod spelling;
#[cfg(feature = "testing")]
#[path = "video.rs"]
mod video;
#[cfg(feature = "testing")]
#[path = "web_page.rs"]
mod web_page;
