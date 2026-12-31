//! The `cfg` conditions the core host names in many places, each spelled once, and the
//! application's floor the CLI hands to the build.

fn main() {
    app_floor();
    cfg_aliases::cfg_aliases! {
        // The native Wayland host.
        wayland_host: { all(target_os = "linux", feature = "wayland") },
        // The native X11 host.
        x11_host: { all(target_os = "linux", feature = "x11") },
        // A Linux host, X11's or Wayland's: they share the session's own
        // sources (the Settings portal, logind, memory pressure), the launch
        // and the desktop's conventions.
        linux_host: { any(wayland_host, x11_host) },
        // A host whose window starts its frames as late before their refresh as they allow
        // (ADR-0514).
        lead_host: { any(windows, linux_host, target_os = "macos") },
        // One whose frame waits for a swap chain by a count of its presents.
        room_host: { any(windows, x11_host, target_os = "macos") },
        // The AppKit host or the UIKit one, which share Foundation, Core
        // Text and the CFRunLoop.
        apple_host: { any(target_os = "macos", target_os = "ios") },
        // A host whose HTTP client drives the system's stack, under the `http` feature.
        system_http_host: {
            all(
                feature = "http",
                any(target_os = "android", target_os = "windows", target_os = "macos", target_os = "ios")
            )
        },
        // The `ureq` HTTP client: the native hosts without a system stack
        // (Linux and the BSDs), under the `http` feature.
        ureq_host: {
            all(
                feature = "http",
                not(any(
                    target_arch = "wasm32",
                    target_os = "android",
                    target_os = "windows",
                    target_os = "macos",
                    target_os = "ios"
                ))
            )
        },
        // A host whose event loop is the system's, so it wakes for the
        // application's turn deadline by a timer of the system's.
        turn_timer: { any(apple_host, target_arch = "wasm32") },
        // A native host with an event loop of its own, which turns at the
        // application's turn deadline: every host but the headless one.
        native_loop: {
            any(
                windows,
                apple_host,
                target_os = "android",
                target_arch = "wasm32",
                linux_host
            )
        },
        // A native host whose windows can stand on a display the last sample
        // lacks and which reads the displays again for it: X11 hears of each
        // display from the server, and a page has one.
        misses_displays: {
            any(
                windows,
                apple_host,
                target_os = "android",
                wayland_host
            )
        },
        // A host that reads each display's scale itself, in one sample, and
        // may be refused it: the Linux servers send theirs.
        sampled_scales: {
            any(
                windows,
                apple_host,
                target_os = "android",
                target_arch = "wasm32"
            )
        },
        // A host that is told that a setting changed and reads the settings
        // then (`NoticedPreferences`); the Settings portal sends the values,
        // and UIKit's traits carry them.
        noticed_preferences: {
            any(
                windows,
                target_os = "macos",
                target_os = "android",
                target_arch = "wasm32"
            )
        },
        // One of them whose source registers its own observers with the
        // system; Android's activity tells its source.
        observed_preferences: {
            any(windows, target_os = "macos", target_arch = "wasm32")
        },
        // A loop that asks for its wake deadline and takes the due one in one
        // look (`WakeDeadline::turn`); the UIKit, X11 and Wayland loops arm it
        // before they wait and take it as their next turn starts.
        one_look_deadline: {
            any(
                windows,
                target_os = "macos",
                target_os = "android",
                target_arch = "wasm32"
            )
        },
        // A host that mirrors the focused field to the platform's text input
        // and queues what arrives meanwhile (`MirrorHostOp`); TSF reads the
        // store itself.
        mirrored_text: {
            any(
                apple_host,
                target_os = "android",
                target_arch = "wasm32",
                linux_host
            )
        },
        // A host whose drags name the types they carry, as many and as long as
        // their source likes; UIKit answers for the types asked.
        named_types: {
            any(
                windows,
                apple_host,
                target_os = "android",
                target_arch = "wasm32",
                linux_host
            )
        },
        // One of them whose type names are media types; Windows' are clipboard
        // formats.
        media_types: {
            any(target_os = "android", target_arch = "wasm32", linux_host)
        },
    }
}

/// The application's floor (ADR-0244 §10): `flui build` and `flui run` hand
/// each `[platforms.<environment>] min` of `flui.toml` to the build as
/// `FLUI_APP_MIN_<ENVIRONMENT>`, and the platform refuses to start below the
/// higher of it and FLUI's floor. A plain `cargo build` sets none, so only
/// FLUI's floor applies there.
fn app_floor() {
    use std::fmt::Write as _;

    let out_dir = std::env::var_os("OUT_DIR").expect("BUG: cargo sets OUT_DIR for a build script");
    let mut source = String::from(
        "// Generated by build.rs from the `FLUI_APP_MIN_<ENVIRONMENT>` variables `flui build`\n\
         // sets from flui.toml; `None` where the application states no floor.\n",
    );
    for (variable, cfg, name, kind) in [
        (
            "FLUI_APP_MIN_WINDOWS",
            "any(windows, test)",
            "WINDOWS",
            Kind::Number,
        ),
        (
            "FLUI_APP_MIN_MACOS",
            "any(target_os = \"macos\", test)",
            "MACOS",
            Kind::Release,
        ),
        (
            "FLUI_APP_MIN_IOS",
            "any(target_os = \"ios\", test)",
            "IOS",
            Kind::Release,
        ),
        (
            "FLUI_APP_MIN_ANDROID",
            "any(target_os = \"android\", test)",
            "ANDROID",
            Kind::Number,
        ),
    ] {
        println!("cargo::rerun-if-env-changed={variable}");
        let value = std::env::var(variable)
            .ok()
            .filter(|value| !value.trim().is_empty());
        let (ty, literal) = match (kind, value) {
            (Kind::Number, None) => ("u32", "None".to_owned()),
            (Kind::Release, None) => ("(u32, u32, u32)", "None".to_owned()),
            (Kind::Number, Some(value)) => (
                "u32",
                format!(
                    "Some({})",
                    value.trim().parse::<u32>().unwrap_or_else(|_| panic!(
                        "{variable} = {value:?} is not a number; `flui build` sets it from \
                         flui.toml's [platforms] min"
                    ))
                ),
            ),
            (Kind::Release, Some(value)) => {
                let (major, minor, patch) = release(&value).unwrap_or_else(|| {
                    panic!(
                        "{variable} = {value:?} is not a release like \"15.0\"; `flui build` \
                         sets it from flui.toml's [platforms] min"
                    )
                });
                (
                    "(u32, u32, u32)",
                    format!("Some(({major}, {minor}, {patch}))"),
                )
            }
        };
        write!(
            source,
            "\n#[cfg({cfg})]\npub(crate) const {name}: Option<{ty}> = {literal};\n"
        )
        .expect("BUG: writing to a String");
    }
    std::fs::write(std::path::Path::new(&out_dir).join("app_floor.rs"), source)
        .expect("BUG: OUT_DIR is writable");
}

#[derive(Clone, Copy)]
enum Kind {
    /// A Windows build or an Android API level.
    Number,
    /// A dotted Apple release.
    Release,
}

/// `"15"`, `"15.4"` or `"15.4.1"` as (major, minor, patch).
fn release(text: &str) -> Option<(u32, u32, u32)> {
    let mut parts = text.trim().split('.');
    let mut next = |required: bool| match parts.next() {
        Some(part) => part.parse::<u32>().ok(),
        None => (!required).then_some(0),
    };
    let release = (next(true)?, next(false)?, next(false)?);
    parts.next().is_none().then_some(release)
}
