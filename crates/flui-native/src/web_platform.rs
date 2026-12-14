//! Client OS detection for Web builds (`PlatformConvention`, ADR-0028).
//!
//! A `wasm32` binary has `TargetPlatform::Unknown` at compile time, so the
//! runner reads the browser's `navigator` once to choose platform conventions
//! (`Cmd` vs `Control`, gesture presets) while keeping `WindowSystem::Browser`
//! for browser-specific window policies.

#![forbid(unsafe_code)]

use flui_platform::TargetPlatform;

/// Detect the browser's host operating system from `navigator` hints.
///
/// Precedence:
/// 1. `navigator.userAgentData.platform` (structured Client Hints).
/// 2. `navigator.platform` (legacy platform token), using `max_touch_points` to
///    distinguish iPadOS desktop-mode Safari (`"MacIntel"` with multi-touch)
///    from macOS, and checking `user_agent` when `navigator.platform` reports
///    `"Linux ..."` on Android devices.
/// 3. `navigator.userAgent` fallback.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn detect_web_platform(
    ua_data_platform: Option<&str>,
    navigator_platform: Option<&str>,
    user_agent: Option<&str>,
    max_touch_points: u32,
) -> TargetPlatform {
    let ua_lower = user_agent.map(str::to_ascii_lowercase);
    let ua_ref = ua_lower.as_deref().unwrap_or("");

    if let Some(raw) = ua_data_platform.map(str::trim).filter(|s| !s.is_empty()) {
        let p = raw.to_ascii_lowercase();
        if p == "ios" || p == "ipados" {
            return TargetPlatform::iOS;
        }
        if p == "macos" || p == "mac os" {
            return if max_touch_points > 1 {
                TargetPlatform::iOS
            } else {
                TargetPlatform::MacOS
            };
        }
        if p == "windows" {
            return TargetPlatform::Windows;
        }
        if p == "android" {
            return TargetPlatform::Android;
        }
        if p == "linux" || p == "chrome os" || p == "chromeos" || p == "chromium os" {
            return TargetPlatform::Linux;
        }
    }

    if let Some(raw) = navigator_platform.map(str::trim).filter(|s| !s.is_empty()) {
        let p = raw.to_ascii_lowercase();
        if p.contains("iphone") || p.contains("ipad") || p.contains("ipod") {
            return TargetPlatform::iOS;
        }
        if p.starts_with("mac") {
            return if max_touch_points > 1 {
                TargetPlatform::iOS
            } else {
                TargetPlatform::MacOS
            };
        }
        if p.starts_with("win") {
            return TargetPlatform::Windows;
        }
        if p.contains("android") {
            return TargetPlatform::Android;
        }
        if p.contains("linux") {
            return if ua_ref.contains("android") {
                TargetPlatform::Android
            } else {
                TargetPlatform::Linux
            };
        }
    }

    if ua_ref.contains("iphone") || ua_ref.contains("ipad") || ua_ref.contains("ipod") {
        return TargetPlatform::iOS;
    }
    if ua_ref.contains("android") {
        return TargetPlatform::Android;
    }
    if ua_ref.contains("windows") {
        return TargetPlatform::Windows;
    }
    if ua_ref.contains("mac os x") || ua_ref.contains("macintosh") {
        return if max_touch_points > 1 {
            TargetPlatform::iOS
        } else {
            TargetPlatform::MacOS
        };
    }
    if ua_ref.contains("linux")
        || ua_ref.contains("x11")
        || ua_ref.contains("chromeos")
        || user_agent.is_some_and(|ua| ua.contains("CrOS"))
    {
        return TargetPlatform::Linux;
    }

    TargetPlatform::Unknown
}

/// Detect the browser's host operating system from `window.navigator`.
///
/// Used by the Web runner to install the matching `PlatformConvention` and
/// gesture presets (ADR-0028) instead of falling back to
/// `TargetPlatform::Unknown`.
#[cfg(target_arch = "wasm32")]
pub fn web_client_platform() -> TargetPlatform {
    let Some(window) = web_sys::window() else {
        return TargetPlatform::Unknown;
    };
    let navigator = window.navigator();
    let ua_data_platform = js_sys::Reflect::get(&navigator, &"userAgentData".into())
        .ok()
        .filter(|val| !val.is_undefined() && !val.is_null())
        .and_then(|data| js_sys::Reflect::get(&data, &"platform".into()).ok())
        .and_then(|platform| platform.as_string());
    let navigator_platform = navigator.platform().ok();
    let user_agent = navigator.user_agent().ok();
    let max_touch_points = u32::try_from(navigator.max_touch_points()).unwrap_or(0);
    detect_web_platform(
        ua_data_platform.as_deref(),
        navigator_platform.as_deref(),
        user_agent.as_deref(),
        max_touch_points,
    )
}

#[cfg(test)]
mod tests {
    use flui_platform::TargetPlatform;

    use super::detect_web_platform;

    #[test]
    fn client_hints_take_precedence_and_distinguish_ipados() {
        assert_eq!(
            detect_web_platform(Some("macOS"), Some("Win32"), None, 0),
            TargetPlatform::MacOS
        );
        assert_eq!(
            detect_web_platform(Some("macOS"), Some("MacIntel"), None, 5),
            TargetPlatform::iOS
        );
        assert_eq!(
            detect_web_platform(Some("Windows"), None, None, 0),
            TargetPlatform::Windows
        );
        assert_eq!(
            detect_web_platform(Some("Android"), None, None, 5),
            TargetPlatform::Android
        );
        assert_eq!(
            detect_web_platform(Some("Linux"), None, None, 0),
            TargetPlatform::Linux
        );
        assert_eq!(
            detect_web_platform(Some("Chrome OS"), None, None, 0),
            TargetPlatform::Linux
        );
    }

    #[test]
    fn navigator_platform_handles_safari_macos_ipados_and_android_linux() {
        // Safari on macOS has no userAgentData and reports MacIntel + 0 touch points.
        assert_eq!(
            detect_web_platform(
                None,
                Some("MacIntel"),
                Some("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15"),
                0,
            ),
            TargetPlatform::MacOS
        );
        // Safari on iPadOS 13+ desktop mode reports MacIntel + maxTouchPoints > 1.
        assert_eq!(
            detect_web_platform(
                None,
                Some("MacIntel"),
                Some("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15"),
                5,
            ),
            TargetPlatform::iOS
        );
        // Android Chrome often reports "Linux armv8l" for navigator.platform.
        assert_eq!(
            detect_web_platform(
                None,
                Some("Linux armv8l"),
                Some("Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36"),
                5,
            ),
            TargetPlatform::Android
        );
        assert_eq!(
            detect_web_platform(
                None,
                Some("Linux x86_64"),
                Some("Mozilla/5.0 (X11; Linux x86_64) Gecko/20100101 Firefox/130.0"),
                0,
            ),
            TargetPlatform::Linux
        );
        assert_eq!(
            detect_web_platform(None, Some("Win32"), None, 0),
            TargetPlatform::Windows
        );
        assert_eq!(
            detect_web_platform(None, Some("iPhone"), None, 5),
            TargetPlatform::iOS
        );
    }

    #[test]
    fn user_agent_fallback_and_empty_inputs() {
        assert_eq!(
            detect_web_platform(
                None,
                None,
                Some("Mozilla/5.0 (Windows NT 10.0; Win64; x64)"),
                0,
            ),
            TargetPlatform::Windows
        );
        assert_eq!(
            detect_web_platform(None, None, None, 0),
            TargetPlatform::Unknown
        );
    }
}
