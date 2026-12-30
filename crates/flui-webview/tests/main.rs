//! What the crate answers on every system. An engine's own tests are beside it, in its system.
#![cfg(not(target_arch = "wasm32"))]

use flui_platform::capability::{CapabilityRegistrar, Plugin};
use flui_webview::WebPagePlugin;

/// `flui add` writes the path the manifest declares, and `Default` is how it makes the plugin.
#[test]
fn the_declared_plugin_is_the_crates_default_plugin() {
    let manifest: toml::Table = include_str!("../Cargo.toml").parse().expect("a manifest");
    let declared = &manifest["package"]["metadata"]["flui"]["capability"]["plugin"];
    assert_eq!(declared.as_str(), Some("WebPagePlugin"));
    WebPagePlugin::default().register(&mut CapabilityRegistrar::new());
}
