//! The colour behind an application that is starting, which each package
//! states in its system's words.

use std::fmt;

use serde::{Deserialize, Serialize};

/// An opaque colour, written `#rrggbb`: the one form each of the three
/// systems takes as it is.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct OpaqueColor([u8; 3]);

/// Why a launch colour was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("`{0}` is not an opaque colour written `#rrggbb` (`#1a73e8`)")]
pub(crate) struct NotAnOpaqueColor(String);

impl OpaqueColor {
    /// Its red, green and blue.
    pub(crate) const fn channels(self) -> [u8; 3] {
        self.0
    }

    /// Whether white text reads better on it than black: the contrast of WCAG
    /// with the one is the higher where its luminance is under 0.179.
    pub(crate) fn is_dark(self) -> bool {
        let [red, green, blue] = self.0.map(|channel| {
            let channel = f64::from(channel) / 255.0;
            if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * red + 0.7152 * green + 0.0722 * blue < 0.179
    }
}

impl TryFrom<String> for OpaqueColor {
    type Error = NotAnOpaqueColor;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let digits = text.strip_prefix('#').filter(|digits| {
            digits.len() == 6 && digits.bytes().all(|digit| digit.is_ascii_hexdigit())
        });
        match digits.and_then(|digits| u32::from_str_radix(digits, 16).ok()) {
            Some(packed) => {
                let [_, channels @ ..] = packed.to_be_bytes();
                Ok(Self(channels))
            }
            None => Err(NotAnOpaqueColor(text)),
        }
    }
}

impl From<OpaqueColor> for String {
    fn from(color: OpaqueColor) -> Self {
        color.to_string()
    }
}

impl fmt::Display for OpaqueColor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [red, green, blue] = self.0;
        write!(formatter, "#{red:02x}{green:02x}{blue:02x}")
    }
}

impl fmt::Debug for OpaqueColor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, formatter)
    }
}

/// `flui.toml`'s `[app] launch_color`: one colour for an application that
/// looks the same in light and in dark mode, or one for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "Written", into = "Written")]
pub(crate) struct LaunchColor {
    /// The colour while the device is in light mode.
    pub(crate) light: OpaqueColor,
    /// The colour while it is in dark mode.
    pub(crate) dark: OpaqueColor,
}

/// The two ways `flui.toml` writes it.
#[derive(Serialize, Deserialize)]
#[serde(
    untagged,
    expecting = "a launch colour is `\"#rrggbb\"`, or `{ light = \"#rrggbb\", dark = \"#rrggbb\" }`"
)]
enum Written {
    One(OpaqueColor),
    Each(Each),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Each {
    light: OpaqueColor,
    dark: OpaqueColor,
}

impl From<Written> for LaunchColor {
    fn from(written: Written) -> Self {
        match written {
            Written::One(color) => Self {
                light: color,
                dark: color,
            },
            Written::Each(Each { light, dark }) => Self { light, dark },
        }
    }
}

impl From<LaunchColor> for Written {
    fn from(LaunchColor { light, dark }: LaunchColor) -> Self {
        if light == dark {
            Self::One(light)
        } else {
            Self::Each(Each { light, dark })
        }
    }
}

#[cfg(test)]
pub(crate) fn sample() -> LaunchColor {
    LaunchColor {
        light: OpaqueColor([0xfa, 0xf7, 0xf2]),
        dark: OpaqueColor([0x0b, 0x12, 0x20]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launch_colour_is_one_opaque_colour_or_one_for_each_mode() {
        #[derive(Debug, Serialize, Deserialize)]
        struct App {
            launch_color: LaunchColor,
        }
        let read = |value: &str| toml::from_str::<App>(&format!("launch_color = {value}"));

        let one = read("\"#0B1220\"").expect("one colour").launch_color;
        assert_eq!(one.light.channels(), [0x0b, 0x12, 0x20]);
        assert_eq!(one.light, one.dark);
        let each = read("{ light = \"#faf7f2\", dark = \"#0b1220\" }").expect("two colours");
        assert_eq!(each.launch_color, sample());
        for app in [App { launch_color: one }, each] {
            let written = toml::to_string(&app).expect("written");
            let again: App = toml::from_str(&written).expect("read again");
            assert_eq!(again.launch_color, app.launch_color, "{written}");
        }

        for refused in [
            "\"#fff\"",
            "\"#0b122080\"",
            "\"teal\"",
            "\"#+b1220\"",
            "\"0b1220\"",
            "{ light = \"#ffffff\" }",
            "{ light = \"#ffffff\", dark = \"#000000\", sepia = \"#704214\" }",
        ] {
            let error = read(refused).expect_err(refused).to_string();
            assert!(error.contains("#rrggbb"), "{refused}: {error}");
        }
    }

    #[test]
    fn text_over_a_dark_colour_is_white() {
        let dark = |text: &str| {
            OpaqueColor::try_from(text.to_owned())
                .expect("a colour")
                .is_dark()
        };
        assert!(dark("#000000") && dark("#0b1220") && dark("#0000ff") && dark("#757575"));
        assert!(!dark("#ffffff") && !dark("#00ff00") && !dark("#777777"));
    }
}
