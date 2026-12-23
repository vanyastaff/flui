//! The Apple accessibility adapters: NSAccessibility on macOS, UIAccessibility
//! on iOS, the adapter cell and text input link the iOS bridge shares with its
//! views, and the renewal that ends a macOS window's tree.

#[cfg(any(target_os = "ios", test))]
mod adapter_cell;
#[cfg(target_os = "ios")]
mod ios;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(target_os = "macos", all(test, not(target_arch = "wasm32"))))]
pub(crate) mod renewal;
#[cfg(any(target_os = "ios", test))]
mod text_input_link;

#[cfg(target_os = "ios")]
pub(crate) use ios::IosAccessibility;
#[cfg(target_os = "macos")]
pub(crate) use macos::MacosAccessibility;
