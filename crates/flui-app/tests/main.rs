//! flui-app's root `tests/*.rs` files, compiled as modules of one binary. A test
//! that writes process-global state keeps its own `[[test]]` target instead (see
//! `Cargo.toml`).

// `Application` is the desktop entry point.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "capability_registration.rs"]
mod capability_registration;

#[path = "config_options.rs"]
mod config_options;

#[path = "data_transfer_transport.rs"]
mod data_transfer_transport;

#[path = "execution_public_paths.rs"]
mod execution_public_paths;

#[path = "runner_frame_ordering.rs"]
mod runner_frame_ordering;

// The runner's test kit drives a headless desktop loop, which Android, iOS
// and the web have no counterpart for.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "runner_teardown.rs"]
mod runner_teardown;

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "../src/hold.rs"]
mod hold;

// The development restart runs on the desktop loop.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "runner_restart.rs"]
mod runner_restart;

// The same kit, with a main window that renders with its stand-in renderer.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "runner_close.rs"]
mod runner_close;

// The same kit, with a window that is covered, minimized or suspended.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "runner_unseen.rs"]
mod runner_unseen;

// The same kit, with a reload hook each loop builds.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "dev_reload.rs"]
mod dev_reload;

// The same kit, with a scene hook that draws the window.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "dev_scene.rs"]
mod dev_scene;

// The same kit, with a budget of one value for what left a window's trees.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "runner_freeing.rs"]
mod runner_freeing;

// The same kit, with a main and a secondary window that take keyboard input.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "runner_keyboard_traversal.rs"]
mod runner_keyboard_traversal;

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "headless_storage.rs"]
mod headless_storage;

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "kept_answers.rs"]
mod kept_answers;

// The escape hatch from a widget, through the same headless kit. It exists
// with the `native` feature, which CI's `test` job turns on through the
// facade's `flui/native` (`TEST_FEATURES` in `ci.yml`).
#[cfg(all(
    feature = "native",
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "native_window.rs"]
mod native_window;

// The reports of a window's menus in the system's bar and of its popups, through the same headless kit.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "lifted_drag.rs"]
mod lifted_drag;
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "menu_bar.rs"]
mod menu_bar;
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "popups.rs"]
mod popups;

// The driver agent's threads are read from `/proc`; the property is the runner's, the same on
// every desktop.
#[cfg(target_os = "linux")]
#[path = "agent_unlaunched.rs"]
mod agent_unlaunched;

// An application on Linux runs on the native host of its session.
#[cfg(target_os = "linux")]
#[path = "native_linux.rs"]
mod native_linux;

/// The application `native_linux` runs in a child process of this binary;
/// a no-op unless that case started it.
#[cfg(target_os = "linux")]
#[test]
fn native_linux_child() {
    native_linux::child();
}

// The same kit, with what the operating system opens the application with.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "runner_open.rs"]
mod runner_open;

// The same kit, with windows a widget and `on_ready` open through `Windows`.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "runner_windows.rs"]
mod runner_windows;

#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
mod window_options;

// A whole application through a `Tester`, on the virtual clock of its run.
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[path = "app_run.rs"]
mod app_run;
