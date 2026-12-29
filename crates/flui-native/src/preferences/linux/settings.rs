//! What the Settings portal's answer says: which of its settings the snapshot
//! observes, how the answer of several backends is one answer, and which
//! preference each value is.
//!
//! No call leaves this file: `linux` reads the portal and publishes what
//! [`PortalSettings::preferences`] makes of it.

use std::fmt;
use std::time::Duration;

use flui_platform::{
    Brightness, HourCycle, MotionPreference, ScrollBarVisibility, SrgbColor, SubpixelOrder,
    SystemPreferences, TextSmoothing,
};
use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use zbus::OwnedVariant;

use crate::preferences::regional;

const APPEARANCE: &str = "org.freedesktop.appearance";
const GNOME: &str = "org.gnome.desktop.interface";
const GNOME_A11Y: &str = "org.gnome.desktop.a11y.interface";

/// GNOME's mouse settings.
const GNOME_MOUSE: &str = "org.gnome.desktop.peripherals.mouse";
/// The group `KDE` of Plasma's `kdeglobals`, whose values the portal gives as the
/// text of the file, and only those the user changed.
const KDE: &str = "org.kde.kdeglobals.KDE";

/// The longest double-click interval taken, in milliseconds: the longest Windows keeps
/// (`SetDoubleClickTime`), past the 2000 the settings of Plasma go up to.
const LONGEST_DOUBLE_CLICK: u64 = 5_000;

/// The namespaces a read asks the portal for.
pub(super) const NAMESPACES: [&str; 5] = [APPEARANCE, GNOME, GNOME_A11Y, GNOME_MOUSE, KDE];

/// A setting of the portal the snapshot observes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Setting {
    /// `reduced-motion`: 1 asks for reduced motion, anything else has no
    /// preference.
    ReducedMotion,
    /// GNOME's `enable-animations`, which answers where the portal has no
    /// [`Self::ReducedMotion`].
    EnableAnimations,
    /// `color-scheme`: 1 prefers dark; 0 (no preference) and 2 (prefers light)
    /// are light.
    ColorScheme,
    /// `contrast`: 1 asks for higher contrast, 0 has no preference.
    Contrast,
    /// GNOME's `high-contrast`, which answers where the portal has no
    /// [`Self::Contrast`].
    HighContrast,
    /// `accent-color` (GNOME 47, KDE Plasma 6).
    AccentColor,
    /// GNOME's `text-scaling-factor`, which GTK applies to every font size
    /// alike.
    TextScale,
    /// GNOME's `clock-format`.
    ClockFormat,
    /// GNOME's `overlay-scrolling`: scroll bars that show while the content
    /// scrolls, or always. GNOME has no track-click setting the portal carries
    /// (GTK's `gtk-primary-button-warps-slider` is an XSETTING), so that stays
    /// unobserved.
    OverlayScrolling,
    /// GNOME's `font-antialiasing`: `rgba`, `grayscale` or `none`.
    FontAntialiasing,
    /// GNOME's `font-rgba-order`, the stripes of [`Self::FontAntialiasing`]'s
    /// `rgba` on an output the compositor does not know.
    FontRgbaOrder,
    /// GNOME's `double-click`, in milliseconds.
    DoubleClick,
    /// Plasma's `DoubleClickInterval`, which answers before
    /// [`Self::DoubleClick`]: only a Plasma session has it.
    KdeDoubleClick,
}

impl Setting {
    /// The setting the portal names `key` in `namespace`; `None` for one the
    /// snapshot does not observe.
    pub(super) fn of(namespace: &str, key: &str) -> Option<Self> {
        Some(match (namespace, key) {
            (APPEARANCE, "reduced-motion") => Self::ReducedMotion,
            (APPEARANCE, "color-scheme") => Self::ColorScheme,
            (APPEARANCE, "contrast") => Self::Contrast,
            (APPEARANCE, "accent-color") => Self::AccentColor,
            (GNOME, "enable-animations") => Self::EnableAnimations,
            (GNOME, "text-scaling-factor") => Self::TextScale,
            (GNOME, "clock-format") => Self::ClockFormat,
            (GNOME, "overlay-scrolling") => Self::OverlayScrolling,
            (GNOME, "font-antialiasing") => Self::FontAntialiasing,
            (GNOME, "font-rgba-order") => Self::FontRgbaOrder,
            (GNOME_A11Y, "high-contrast") => Self::HighContrast,
            (GNOME_MOUSE, "double-click") => Self::DoubleClick,
            (KDE, "DoubleClickInterval") => Self::KdeDoubleClick,
            _ => return None,
        })
    }
}

/// The observed settings of a `ReadAll` reply, in the order the portal lists
/// them.
///
/// The portal asks each of its backends and lists their answers one after
/// another, so two backends that have a namespace make it appear twice, the
/// preferred backend's first. A map would keep the last; the entries are kept
/// as they come instead, and [`PortalSettings::take`] lets the first of a
/// setting win, as the portal's own `ReadOne` does.
#[derive(Debug, Default)]
pub(super) struct SettingsReply {
    entries: Vec<(Setting, OwnedVariant)>,
    /// Plasma answered for its group [`KDE`], with whatever the user changed of it.
    kde: bool,
}

impl zbus::Type for SettingsReply {
    const SIGNATURE: &'static zbus::Signature = &zbus::signature!("a{sa{sv}}");
}

impl<'de> Deserialize<'de> for SettingsReply {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        /// Collects the entries of the reply's namespaces.
        struct Namespaces;

        impl<'de> Visitor<'de> for Namespaces {
            type Value = SettingsReply;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("the settings of each namespace")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<SettingsReply, A::Error> {
                let mut reply = SettingsReply::default();
                while let Some(namespace) = map.next_key::<&str>()? {
                    reply.kde |= namespace == KDE;
                    map.next_value_seed(Keys {
                        namespace,
                        reply: &mut reply,
                    })?;
                }
                Ok(reply)
            }
        }

        /// Adds the observed settings of one namespace to the reply.
        struct Keys<'a> {
            namespace: &'a str,
            reply: &'a mut SettingsReply,
        }

        impl<'de> serde::de::DeserializeSeed<'de> for Keys<'_> {
            type Value = ();

            fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
                deserializer.deserialize_map(self)
            }
        }

        impl<'de> Visitor<'de> for Keys<'_> {
            type Value = ();

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("the settings of a namespace")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
                while let Some((key, value)) = map.next_entry::<&str, OwnedVariant>()? {
                    if let Some(setting) = Setting::of(self.namespace, key) {
                        self.reply.entries.push((setting, value));
                    }
                }
                Ok(())
            }
        }

        deserializer.deserialize_map(Namespaces)
    }
}

/// Whether a setting the portal's answer lacks keeps or loses the value it
/// had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Missing {
    /// The portal that answered before answers now: a setting it lacks for a
    /// moment, while a backend restarts, keeps its value.
    Keeps,
    /// This portal has not answered yet, on a new connection or after the
    /// portal changed hands: it is the one to believe, and what it lacks has
    /// no observation.
    Withdraws,
}

/// What the portal's `accent-color` says.
#[derive(Debug, Clone, Copy, PartialEq)]
enum PortalAccent {
    /// The user chose this colour.
    Color(SrgbColor),
    /// The user chose none.
    Unset,
}

impl PortalAccent {
    /// The accent of an `accent-color` value: red, green and blue in sRGB,
    /// opaque. The portal's specification makes any component outside `0..=1`
    /// mean "unset", so that, a NaN included, is no accent rather than an
    /// unreadable value.
    fn of((red, green, blue): (f64, f64, f64)) -> Self {
        SrgbColor::try_new(red, green, blue, 1.0).map_or(Self::Unset, Self::Color)
    }

    /// The colour the snapshot records: none for "unset".
    const fn color(self) -> Option<SrgbColor> {
        match self {
            Self::Color(color) => Some(color),
            Self::Unset => None,
        }
    }
}

/// Each observed setting as the portal last gave it; `None` is no
/// observation.
#[derive(Debug, Clone, Default)]
pub(super) struct PortalSettings {
    reduced_motion: Option<MotionPreference>,
    enable_animations: Option<MotionPreference>,
    color_scheme: Option<Brightness>,
    contrast: Option<bool>,
    high_contrast: Option<bool>,
    accent: Option<PortalAccent>,
    /// A factor the snapshot admits.
    text_scale: Option<f64>,
    clock_format: Option<HourCycle>,
    overlay_scrolling: Option<ScrollBarVisibility>,
    /// Whether the edges of text take the stripes of a pixel.
    striped_text: Option<bool>,
    /// The order named for them; `None` for stripes one above another.
    stripes: Option<SubpixelOrder>,
    double_click: Option<Duration>,
    kde_double_click: Option<Duration>,
}

impl PortalSettings {
    /// Take the portal's answer: `true` when it holds an observed setting. One
    /// that holds none changes nothing, whatever `missing` says: the portal
    /// folds a backend that has not started, or has gone, into no settings.
    pub(super) fn take(&mut self, reply: SettingsReply, missing: Missing) -> bool {
        if reply.entries.is_empty() {
            return false;
        }
        if missing == Missing::Withdraws {
            *self = Self::default();
        }
        // Plasma lists what the user changed alone: a key a group it lists lacks is back at
        // its default, where another setting's absence may be a backend that restarts.
        let told = |of| reply.entries.iter().any(|(setting, _)| *setting == of);
        if reply.kde && !told(Setting::KdeDoubleClick) {
            self.kde_double_click = None;
        }
        // From the last to the first, which so has the last word.
        for (setting, value) in reply.entries.into_iter().rev() {
            if let Err(error) = self.set(setting, value) {
                tracing::warn!(?setting, %error, "the portal's value of a setting is refused");
            }
        }
        true
    }

    /// Take one setting's value.
    ///
    /// # Errors
    ///
    /// The value is of another type than the setting's, or outside what a
    /// snapshot admits: the setting keeps what it had.
    fn set(&mut self, setting: Setting, value: OwnedVariant) -> zbus::Result<()> {
        match setting {
            Setting::ReducedMotion => {
                self.reduced_motion = Some(match u32::try_from(value)? {
                    1 => MotionPreference::Reduce,
                    _ => MotionPreference::NoPreference,
                });
            }
            Setting::EnableAnimations => {
                self.enable_animations = Some(if bool::try_from(value)? {
                    MotionPreference::NoPreference
                } else {
                    MotionPreference::Reduce
                });
            }
            Setting::ColorScheme => {
                self.color_scheme = Some(match u32::try_from(value)? {
                    1 => Brightness::Dark,
                    _ => Brightness::Light,
                });
            }
            Setting::Contrast => self.contrast = Some(u32::try_from(value)? == 1),
            Setting::HighContrast => self.high_contrast = Some(bool::try_from(value)?),
            Setting::AccentColor => {
                self.accent = Some(PortalAccent::of(<(f64, f64, f64)>::try_from(value)?));
            }
            Setting::TextScale => {
                let scale = f64::try_from(value)?;
                SystemPreferences::default()
                    .with_text_scale(scale)
                    .map_err(|error| zbus::Error::Failure(error.to_string()))?;
                self.text_scale = Some(scale);
            }
            Setting::ClockFormat => {
                if let Some(cycle) = regional::gnome_clock_format(&String::try_from(value)?) {
                    self.clock_format = Some(cycle);
                }
            }
            Setting::OverlayScrolling => {
                self.overlay_scrolling = Some(if bool::try_from(value)? {
                    ScrollBarVisibility::WhenScrolling
                } else {
                    ScrollBarVisibility::Always
                });
            }
            Setting::FontAntialiasing => {
                self.striped_text = Some(String::try_from(value)? == "rgba");
            }
            Setting::FontRgbaOrder => {
                self.stripes = match String::try_from(value)?.as_str() {
                    "rgb" => Some(SubpixelOrder::Rgb),
                    "bgr" => Some(SubpixelOrder::Bgr),
                    _ => None,
                };
            }
            Setting::DoubleClick => {
                self.double_click = Some(interval(i32::try_from(value)?)?);
            }
            Setting::KdeDoubleClick => {
                let written = String::try_from(value)?;
                let millis = written
                    .trim()
                    .parse::<i32>()
                    .map_err(|error| zbus::Error::Failure(error.to_string()))?;
                self.kde_double_click = Some(interval(millis)?);
            }
        }
        Ok(())
    }

    /// The snapshot these settings make over `environment`, which holds what
    /// the process environment gives: the languages, and the regional formats
    /// the portal's clock format takes the hour cycle of.
    pub(super) fn preferences(&self, environment: &SystemPreferences) -> SystemPreferences {
        let mut parts = environment.clone().into_parts();
        parts.motion = self.reduced_motion.or(self.enable_animations);
        parts.high_contrast = self.contrast.or(self.high_contrast);
        parts.text_scale = self.text_scale;
        parts.accent_color = self.accent.and_then(PortalAccent::color);
        parts.scroll_bars.visibility = self.overlay_scrolling;
        parts.text_smoothing = self.striped_text.map(|striped| {
            if striped {
                TextSmoothing::Subpixel {
                    order: self.stripes,
                }
            } else {
                TextSmoothing::Grayscale
            }
        });
        parts.regional.hour_cycle = self.clock_format.or(parts.regional.hour_cycle);
        parts.gestures.double_click_interval = self.kde_double_click.or(self.double_click);
        parts
            .try_into_preferences()
            .expect("BUG: a text scale is checked as it is taken")
    }

    /// The colour scheme, kept beside the host-wide snapshot because
    /// brightness is presentation-specific (ADR-0172). A portal without the
    /// setting prefers neither: light.
    pub(super) fn appearance(&self) -> Brightness {
        self.color_scheme.unwrap_or(Brightness::Light)
    }
}

/// The double-click interval of `millis`.
///
/// # Errors
///
/// None is zero or less, as no second press could come in time, nor over
/// [`LONGEST_DOUBLE_CLICK`]: a single tap waits that long where a double one is
/// listened for too.
fn interval(millis: i32) -> zbus::Result<Duration> {
    u64::try_from(millis)
        .ok()
        .filter(|millis| (1..=LONGEST_DOUBLE_CLICK).contains(millis))
        .map(Duration::from_millis)
        .ok_or_else(|| zbus::Error::Failure(format!("no interval lasts {millis} ms")))
}

#[cfg(test)]
mod tests;
