//! Validated observations of system preferences (ADR-0172).
//!
//! Unknown values remain absent. A consumer chooses its fallback and application
//! policy; constructing this value does not install either one.
//!
//! The user's locale and regional formats, which a snapshot carries, are in
//! the [`locale`] and [`regional`] modules.

use std::sync::Arc;
use std::time::Duration;

use crate::{Locale, RegionalFormats, RegionalParts, SubpixelOrder};

/// An observed text-weight request, before framework or application policy.
///
/// A categorical bold request has no universal native numeric mapping. Numeric
/// adjustments retain their signed value; consumers bound the resulting weight.
/// An unavailable observation is `None` in [`SystemPreferences`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TextWeightPreference {
    /// The system requests the authored weight without an adjustment.
    NoPreference,
    /// The system requests heavier, more legible text.
    Bold,
    /// A signed adjustment to each resolved authored weight.
    Adjustment(std::num::NonZeroI32),
}

/// How the user wants the edges of text drawn on the desktop.
///
/// A system that draws text with hard edges says [`Grayscale`](Self::Grayscale): text here has no
/// such edges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TextSmoothing {
    /// With one coverage for each pixel.
    Grayscale,
    /// With a coverage for each stripe of a pixel, as ClearType draws it.
    Subpixel {
        /// The order of the stripes the user or the system named beside it, for a display that
        /// does not tell its own; `None` where none was named.
        order: Option<SubpixelOrder>,
    },
}

impl TextWeightPreference {
    /// Preserve a numeric adjustment; zero means no adjustment.
    /// Native adapters must handle their unavailable-value sentinel first.
    #[must_use]
    pub const fn from_adjustment(value: i32) -> Self {
        match std::num::NonZeroI32::new(value) {
            Some(value) => Self::Adjustment(value),
            None => Self::NoPreference,
        }
    }
}

mod geometry;
pub(crate) mod language_list;
pub(crate) mod locale;
pub(crate) mod regional;
mod writing_direction;
pub use geometry::{
    Distance, FlingSpeeds, GestureGeometry, NativeMouseGeometry, NativeTouchGeometry,
};

/// An invalid numeric observation refused before snapshot publication.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum InvalidPreference {
    /// Text sizing factors must be in the supported accessibility range.
    #[error("text scale must be between 1/64 and 64 inclusive")]
    TextScale,
    /// Motion duration factors must be finite and nonnegative.
    #[error("motion duration scale must be finite and nonnegative")]
    DurationScale,
    /// Native sampling scale must be finite and strictly positive.
    #[error("preference sampling pixel ratio must be finite and strictly positive")]
    PixelRatio,
    /// Rectangle dimensions and drag half-extents must be finite and nonnegative.
    #[error("gesture area must have finite nonnegative dimensions")]
    GestureArea,
    /// Logical distances must be finite and nonnegative.
    #[error("gesture distance must be finite and nonnegative")]
    Distance,
    /// Fling speeds must be finite and strictly positive.
    #[error("fling speed must be finite and strictly positive")]
    Speed,
    /// Minimum fling speed cannot exceed maximum fling speed.
    #[error("minimum fling speed exceeds maximum fling speed")]
    FlingRange,
    /// Colour components and alpha must be finite and within `0..=1`.
    #[error("colour components and alpha must be finite and within 0..=1")]
    Color,
}

/// A colour the system reports, in sRGB with straight (unpremultiplied)
/// alpha: each component and the alpha finite and within `0..=1`.
///
/// The components are sRGB-encoded, as a colour picker and a stylesheet name
/// them, not linear light. A host converts the system's colour into sRGB
/// before it builds this value (AppKit's catalog colours through
/// `colorUsingColorSpace:`), so a colour in a wider gamut arrives clipped to
/// sRGB rather than misread. Negative zero reads as zero, so equal colours
/// compare equal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SrgbColor {
    red: f32,
    green: f32,
    blue: f32,
    alpha: f32,
}

impl SrgbColor {
    /// The colour of these components, as the system reports them in double
    /// precision; each is narrowed to `f32` once it is checked.
    ///
    /// # Errors
    /// [`InvalidPreference::Color`] for a component or an alpha that is NaN,
    /// infinite, below zero or above one. A host whose system spells "no
    /// colour" as an out-of-range value (the desktop portal's accent) reads
    /// that spelling as no observation before it calls this.
    pub fn try_new(red: f64, green: f64, blue: f64, alpha: f64) -> Result<Self, InvalidPreference> {
        let component = |value: f64| {
            if (0.0..=1.0).contains(&value) {
                // `0.0..=1.0` holds `-0.0`; `+ 0.0` turns it into `0.0`.
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "a value in 0..=1 narrows to the nearest f32 in 0..=1"
                )]
                Ok((value + 0.0) as f32)
            } else {
                Err(InvalidPreference::Color)
            }
        };
        Ok(Self {
            red: component(red)?,
            green: component(green)?,
            blue: component(blue)?,
            alpha: component(alpha)?,
        })
    }

    /// The colour of these 8-bit components, as Windows and a stylesheet's
    /// `rgb()` report them: each divided by 255.
    #[must_use]
    pub fn from_rgba8(red: u8, green: u8, blue: u8, alpha: u8) -> Self {
        let component = |value: u8| f32::from(value) / 255.0;
        Self {
            red: component(red),
            green: component(green),
            blue: component(blue),
            alpha: component(alpha),
        }
    }

    /// The red component, in `0..=1`.
    #[must_use]
    pub const fn red(self) -> f32 {
        self.red
    }

    /// The green component, in `0..=1`.
    #[must_use]
    pub const fn green(self) -> f32 {
        self.green
    }

    /// The blue component, in `0..=1`.
    #[must_use]
    pub const fn blue(self) -> f32 {
        self.blue
    }

    /// The alpha, in `0..=1`; one is opaque.
    #[must_use]
    pub const fn alpha(self) -> f32 {
        self.alpha
    }

    /// Red, green, blue and alpha, in that order.
    #[must_use]
    pub const fn to_array(self) -> [f32; 4] {
        [self.red, self.green, self.blue, self.alpha]
    }
}

/// When the system shows a scroll bar.
///
/// Each host resolves its own setting into one of these: macOS's "Show scroll
/// bars" through `NSScroller.preferredScrollerStyle` (which already follows
/// the pointing device when the user chose "automatically"), Windows'
/// "Always show scrollbars", GNOME's `overlay-scrolling`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ScrollBarVisibility {
    /// The bar shows while the content scrolls and fades once it stops: an
    /// overlay scroller.
    WhenScrolling,
    /// The bar shows whenever the content is longer than its viewport.
    Always,
}

/// What a click in a scroll bar's track, off the thumb, does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ScrollTrackClick {
    /// Scroll by a page toward the click.
    Page,
    /// Move the thumb to the spot clicked.
    JumpToSpot,
}

/// Observed scroll-bar preferences, before a scroll bar applies its own
/// policy; absent values leave that policy in charge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollBarPreferences {
    visibility: Option<ScrollBarVisibility>,
    track_click: Option<ScrollTrackClick>,
}

impl ScrollBarPreferences {
    /// When the system shows a scroll bar.
    #[must_use]
    pub const fn visibility(&self) -> Option<ScrollBarVisibility> {
        self.visibility
    }

    /// Record when the system shows a scroll bar.
    #[must_use]
    pub const fn with_visibility(mut self, value: ScrollBarVisibility) -> Self {
        self.visibility = Some(value);
        self
    }

    /// What a click in the track does.
    #[must_use]
    pub const fn track_click(&self) -> Option<ScrollTrackClick> {
        self.track_click
    }

    /// Record what a click in the track does.
    #[must_use]
    pub const fn with_track_click(mut self, value: ScrollTrackClick) -> Self {
        self.track_click = Some(value);
        self
    }
}

/// A finite, strictly positive multiplier of an animation's duration.
///
/// This is a duration observation, not a playback rate. Consumers must handle
/// intermediate overflow when resolving it against their own durations.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub struct DurationScale(f64);

impl DurationScale {
    /// The observed duration multiplier.
    #[must_use]
    pub const fn get(self) -> f64 {
        self.0
    }
}

/// The operating system's motion preference, before application policy.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum MotionPreference {
    /// The system places no motion restriction on the application.
    NoPreference,
    /// The user requested reduced motion.
    Reduce,
    /// The system requested an animation-duration multiplier.
    Scaled(DurationScale),
}

impl MotionPreference {
    /// Interpret an OS duration-scale observation.
    ///
    /// Both signs of zero mean reduced motion; exactly one means no preference.
    /// Every other finite positive value, including subnormals, remains a scale.
    ///
    /// # Errors
    /// Rejects negative, NaN and infinite values.
    pub fn from_duration_scale(value: f64) -> Result<Self, InvalidPreference> {
        if !value.is_finite() || value < 0.0 {
            return Err(InvalidPreference::DurationScale);
        }
        Ok(if value == 0.0 {
            Self::Reduce
        } else if value == 1.0 {
            Self::NoPreference
        } else {
            Self::Scaled(DurationScale(value))
        })
    }
}

/// How a vertical discrete wheel notch is interpreted by the system.
///
/// Pixel-based scrolling already carries its distance and does not use this
/// preference. A zero line count explicitly disables discrete wheel scrolling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WheelStep {
    /// This many text lines per notch.
    Lines(u32),
    /// One viewport page per notch.
    Page,
}

/// Observed gesture timing; absent values leave the consumer's policy in charge.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GesturePreferences {
    double_click_interval: Option<Duration>,
    double_tap_interval: Option<Duration>,
    long_press_timeout: Option<Duration>,
    native_mouse_geometry: Option<NativeMouseGeometry>,
    native_touch_geometry: Option<NativeTouchGeometry>,
}

impl GesturePreferences {
    /// Observed mouse double-click interval; this is not a touch double-tap policy.
    #[must_use]
    pub const fn double_click_interval(&self) -> Option<Duration> {
        self.double_click_interval
    }

    /// Record an observed double-click interval.
    #[must_use]
    pub const fn with_double_click_interval(mut self, value: Duration) -> Self {
        self.double_click_interval = Some(value);
        self
    }

    /// Observed touch double-tap interval, independently of mouse click timing.
    #[must_use]
    pub const fn double_tap_interval(&self) -> Option<Duration> {
        self.double_tap_interval
    }

    /// Record an observed touch double-tap interval.
    #[must_use]
    pub const fn with_double_tap_interval(mut self, value: Duration) -> Self {
        self.double_tap_interval = Some(value);
        self
    }

    /// Window-independent mouse geometry used for comparison and invalidation.
    ///
    /// Exact presentation geometry is queried separately from `PlatformWindow`.
    #[must_use]
    pub const fn native_mouse_geometry(&self) -> Option<NativeMouseGeometry> {
        self.native_mouse_geometry
    }

    /// Record a native observation without projecting it through another window.
    #[must_use]
    pub const fn with_native_mouse_geometry(mut self, value: NativeMouseGeometry) -> Self {
        self.native_mouse_geometry = Some(value);
        self
    }

    /// Native touch-context observation used only for comparison and invalidation.
    #[must_use]
    pub const fn native_touch_geometry(&self) -> Option<NativeTouchGeometry> {
        self.native_touch_geometry
    }

    /// Record physical touch measurements without projecting another presentation.
    #[must_use]
    pub const fn with_native_touch_geometry(mut self, value: NativeTouchGeometry) -> Self {
        self.native_touch_geometry = Some(value);
        self
    }

    /// Observed minimum duration for a long press.
    #[must_use]
    pub const fn long_press_timeout(&self) -> Option<Duration> {
        self.long_press_timeout
    }

    /// Record an observed long-press timeout.
    #[must_use]
    pub const fn with_long_press_timeout(mut self, value: Duration) -> Self {
        self.long_press_timeout = Some(value);
        self
    }
}

/// Observed discrete-wheel distances, before a scrollable resolves its metrics.
///
/// Horizontal distances are character counts, not vertical line counts. Zero
/// disables that axis. Pixel-based scrolling does not use these preferences.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WheelPreferences {
    vertical: Option<WheelStep>,
    horizontal_characters: Option<u32>,
}

impl WheelPreferences {
    /// Observed vertical line count or page behavior.
    #[must_use]
    pub const fn vertical(&self) -> Option<WheelStep> {
        self.vertical
    }

    /// Record observed vertical discrete-wheel behavior.
    #[must_use]
    pub const fn with_vertical(mut self, value: WheelStep) -> Self {
        self.vertical = Some(value);
        self
    }

    /// Observed horizontal character count per notch.
    #[must_use]
    pub const fn horizontal_characters(&self) -> Option<u32> {
        self.horizontal_characters
    }

    /// Record observed horizontal discrete-wheel behavior.
    #[must_use]
    pub const fn with_horizontal_characters(mut self, value: u32) -> Self {
        self.horizontal_characters = Some(value);
        self
    }
}

/// Host-wide system observations, independent of a user window's lifetime.
///
/// Start with [`Default`] (unknown observations) and add values with the owned
/// `with_*` methods. This value is immutable once shared; updating a producer
/// creates another snapshot. Fields with no observation stay `None`, including
/// a preference that the backend cannot obtain on this operating system.
///
/// Text scale is the observed user preference, not a claim that native font
/// metrics can be reproduced by multiplying every authored font size. The
/// consuming text policy resolves it separately from authored styles.
/// Native pointer geometry is presentation-context dependent and is not guessed
/// from a representative window by this host-wide value. The accent colour
/// and the scroll-bar behaviour are host-wide too (ADR-0359).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SystemPreferences {
    text_scale: Option<f64>,
    motion: Option<MotionPreference>,
    high_contrast: Option<bool>,
    haptics: Option<bool>,
    energy_saver: Option<bool>,
    text_weight: Option<TextWeightPreference>,
    text_smoothing: Option<TextSmoothing>,
    locales: Option<Arc<[Locale]>>,
    regional: RegionalFormats,
    gestures: GesturePreferences,
    wheel: WheelPreferences,
    accent_color: Option<SrgbColor>,
    scroll_bars: ScrollBarPreferences,
}

impl SystemPreferences {
    /// An observed text-size preference in `1/64..=64`; no observation is `None`.
    #[must_use]
    pub const fn text_scale(&self) -> Option<f64> {
        self.text_scale
    }

    /// Record an observed text-size preference.
    ///
    /// The supported range is `1/64..=64`, inclusive. This is an accessibility
    /// multiplier, not an arbitrary geometric zoom. Bounding both ends keeps
    /// extreme native observations from overflowing or underflowing text
    /// sizing when consumers narrow to their shaping representation. Authored
    /// font sizes and other text metrics still require their own validation.
    ///
    /// # Errors
    /// Rejects values outside `1/64..=64`, including NaN and infinities.
    pub fn with_text_scale(mut self, value: f64) -> Result<Self, InvalidPreference> {
        if !(1.0 / 64.0..=64.0).contains(&value) {
            return Err(InvalidPreference::TextScale);
        }
        self.text_scale = Some(value);
        Ok(self)
    }

    /// The observed motion preference, before application policy.
    #[must_use]
    pub const fn motion(&self) -> Option<MotionPreference> {
        self.motion
    }

    /// Record an observed motion preference.
    #[must_use]
    pub const fn with_motion(mut self, value: MotionPreference) -> Self {
        self.motion = Some(value);
        self
    }

    /// Whether high contrast was observed as enabled or disabled.
    #[must_use]
    pub const fn high_contrast(&self) -> Option<bool> {
        self.high_contrast
    }

    /// Record an observed high-contrast setting.
    #[must_use]
    pub const fn with_high_contrast(mut self, value: bool) -> Self {
        self.high_contrast = Some(value);
        self
    }

    /// Whether system haptic feedback was observed as enabled or disabled.
    ///
    /// Host-wide: the setting belongs to the user, not a window. `None` means
    /// unobserved, and consumers then treat haptics as enabled; `Some(false)`
    /// suppresses framework haptic feedback (ADR-0212 §1).
    #[must_use]
    pub const fn haptics(&self) -> Option<bool> {
        self.haptics
    }

    /// Record an observed system haptics setting.
    #[must_use]
    pub const fn with_haptics(mut self, enabled: bool) -> Self {
        self.haptics = Some(enabled);
        self
    }

    /// Whether the machine was observed to save energy: the energy saver of
    /// Windows, the power-saver profile of Linux, the Low Power Mode of macOS
    /// and iOS, the Battery Saver of Android.
    ///
    /// Host-wide, and `None` where the host does not tell: a browser, and
    /// macOS before 12. The desktop hosts ask for fewer frames a second then
    /// (ADR-0518), and iOS and Android slow them down themselves; an
    /// application may put off work that nobody waits for.
    #[must_use]
    pub const fn energy_saver(&self) -> Option<bool> {
        self.energy_saver
    }

    /// Record whether the machine saves energy; `None` records that the host
    /// cannot tell, so a source withdraws what it accepted before.
    #[must_use]
    pub const fn with_energy_saver(mut self, saves: Option<bool>) -> Self {
        self.energy_saver = saves;
        self
    }

    /// The observed categorical or numeric text-weight request.
    #[must_use]
    pub const fn text_weight(&self) -> Option<TextWeightPreference> {
        self.text_weight
    }

    /// Record an observed text-weight request without choosing consumer policy.
    #[must_use]
    pub const fn with_text_weight(mut self, value: TextWeightPreference) -> Self {
        self.text_weight = Some(value);
        self
    }

    /// How the user wants the edges of text drawn; `None` where the system does not say, and the
    /// stripes the display names decide ([`WindowDisplay::text_stripes`]).
    ///
    /// [`WindowDisplay::text_stripes`]: crate::WindowDisplay::text_stripes
    #[must_use]
    pub const fn text_smoothing(&self) -> Option<TextSmoothing> {
        self.text_smoothing
    }

    /// Record how the user wants the edges of text drawn.
    #[must_use]
    pub const fn with_text_smoothing(mut self, value: TextSmoothing) -> Self {
        self.text_smoothing = Some(value);
        self
    }

    /// Preferred UI locales, in system priority order; unknown is `None`.
    #[must_use]
    pub fn locales(&self) -> Option<&[Locale]> {
        self.locales.as_deref()
    }

    /// Record the complete ordered locale observation.
    #[must_use]
    pub fn with_locales(mut self, value: impl Into<Arc<[Locale]>>) -> Self {
        self.locales = Some(value.into());
        self
    }

    /// The user's regional formats: first weekday, hour cycle, measurement
    /// system, numbering system and region override (ADR-0278). Empty when
    /// the host reported none.
    #[must_use]
    pub const fn regional(&self) -> &RegionalFormats {
        &self.regional
    }

    /// Record the regional formats in this snapshot.
    #[must_use]
    pub fn with_regional(mut self, value: RegionalFormats) -> Self {
        self.regional = value;
        self
    }

    /// Observed gesture timing, before recognizer policy and authored overrides.
    #[must_use]
    pub const fn gestures(&self) -> &GesturePreferences {
        &self.gestures
    }

    /// Record the gesture observations in this snapshot.
    #[must_use]
    pub fn with_gestures(mut self, value: GesturePreferences) -> Self {
        self.gestures = value;
        self
    }

    /// Observed discrete-wheel behavior, before scrollable metrics are applied.
    #[must_use]
    pub const fn wheel(&self) -> &WheelPreferences {
        &self.wheel
    }

    /// Record the wheel observations in this snapshot.
    #[must_use]
    pub fn with_wheel(mut self, value: WheelPreferences) -> Self {
        self.wheel = value;
        self
    }

    /// The colour the user chose to tint controls and selections with.
    ///
    /// Host-wide, like every field here. `None` when the host has no such
    /// setting (iOS, where the tint belongs to each application), reads none
    /// (Android, whose dynamic colour is a palette rather than one colour),
    /// or the user set none.
    #[must_use]
    pub const fn accent_color(&self) -> Option<SrgbColor> {
        self.accent_color
    }

    /// Record the observed accent colour; `None` records that there is none
    /// to observe (the user set none, or the host cannot read one), so a
    /// source withdraws an accent it accepted before.
    #[must_use]
    pub const fn with_accent_color(mut self, value: Option<SrgbColor>) -> Self {
        self.accent_color = value;
        self
    }

    /// Observed scroll-bar behaviour, before a scroll bar's own policy.
    #[must_use]
    pub const fn scroll_bars(&self) -> &ScrollBarPreferences {
        &self.scroll_bars
    }

    /// Record the scroll-bar observations in this snapshot.
    #[must_use]
    pub const fn with_scroll_bars(mut self, value: ScrollBarPreferences) -> Self {
        self.scroll_bars = value;
        self
    }
}

/// The fields of a [`SystemPreferences`], public: the boundary every
/// serialization and mirror of the snapshot goes through (a recording's schema,
/// a test kit's DTO).
///
/// Deliberately not `#[non_exhaustive]`: a mirror builds and destructures this
/// struct exhaustively, so a field added here breaks every mirror at compile
/// time until it carries the field, instead of dropping it from a recording.
/// [`SystemPreferences::into_parts`] takes a snapshot apart and
/// [`Self::try_into_preferences`] puts one together through the same
/// validation as the `with_*` methods.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PreferenceParts {
    /// [`SystemPreferences::text_scale`].
    pub text_scale: Option<f64>,
    /// [`SystemPreferences::motion`].
    pub motion: Option<MotionPreference>,
    /// [`SystemPreferences::high_contrast`].
    pub high_contrast: Option<bool>,
    /// [`SystemPreferences::haptics`].
    pub haptics: Option<bool>,
    /// [`SystemPreferences::energy_saver`].
    pub energy_saver: Option<bool>,
    /// [`SystemPreferences::text_weight`].
    pub text_weight: Option<TextWeightPreference>,
    /// [`SystemPreferences::text_smoothing`].
    pub text_smoothing: Option<TextSmoothing>,
    /// [`SystemPreferences::locales`].
    pub locales: Option<Arc<[Locale]>>,
    /// [`SystemPreferences::regional`], taken apart.
    pub regional: RegionalParts,
    /// [`SystemPreferences::gestures`], taken apart.
    pub gestures: GestureParts,
    /// [`SystemPreferences::wheel`], taken apart.
    pub wheel: WheelParts,
    /// [`SystemPreferences::accent_color`].
    pub accent_color: Option<SrgbColor>,
    /// [`SystemPreferences::scroll_bars`], taken apart.
    pub scroll_bars: ScrollBarParts,
}

/// The fields of a [`ScrollBarPreferences`], public, for the same mirrors and
/// for the same reason as [`PreferenceParts`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollBarParts {
    /// [`ScrollBarPreferences::visibility`].
    pub visibility: Option<ScrollBarVisibility>,
    /// [`ScrollBarPreferences::track_click`].
    pub track_click: Option<ScrollTrackClick>,
}

/// The fields of a [`GesturePreferences`], public, for the same mirrors and
/// for the same reason as [`PreferenceParts`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GestureParts {
    /// [`GesturePreferences::double_click_interval`].
    pub double_click_interval: Option<Duration>,
    /// [`GesturePreferences::double_tap_interval`].
    pub double_tap_interval: Option<Duration>,
    /// [`GesturePreferences::long_press_timeout`].
    pub long_press_timeout: Option<Duration>,
    /// [`GesturePreferences::native_mouse_geometry`].
    pub native_mouse_geometry: Option<NativeMouseGeometry>,
    /// [`GesturePreferences::native_touch_geometry`].
    pub native_touch_geometry: Option<NativeTouchGeometry>,
}

/// The fields of a [`WheelPreferences`], public, for the same mirrors and for
/// the same reason as [`PreferenceParts`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WheelParts {
    /// [`WheelPreferences::vertical`].
    pub vertical: Option<WheelStep>,
    /// [`WheelPreferences::horizontal_characters`].
    pub horizontal_characters: Option<u32>,
}

impl SystemPreferences {
    /// Take the snapshot apart into its fields.
    #[must_use]
    pub fn into_parts(self) -> PreferenceParts {
        let Self {
            text_scale,
            motion,
            high_contrast,
            haptics,
            energy_saver,
            text_weight,
            text_smoothing,
            locales,
            regional,
            gestures,
            wheel,
            accent_color,
            scroll_bars,
        } = self;
        PreferenceParts {
            text_scale,
            motion,
            high_contrast,
            haptics,
            energy_saver,
            text_weight,
            text_smoothing,
            locales,
            regional: regional.into_parts(),
            gestures: gestures.into_parts(),
            wheel: wheel.into_parts(),
            accent_color,
            scroll_bars: scroll_bars.into_parts(),
        }
    }
}

impl PreferenceParts {
    /// The snapshot these fields describe.
    ///
    /// # Errors
    /// What the `with_*` method of an invalid field refuses: a text scale
    /// outside `1/64..=64` is [`InvalidPreference::TextScale`].
    pub fn try_into_preferences(self) -> Result<SystemPreferences, InvalidPreference> {
        let Self {
            text_scale,
            motion,
            high_contrast,
            haptics,
            energy_saver,
            text_weight,
            text_smoothing,
            locales,
            regional,
            gestures,
            wheel,
            accent_color,
            scroll_bars,
        } = self;
        let mut preferences = SystemPreferences {
            text_scale: None,
            motion,
            high_contrast,
            haptics,
            energy_saver,
            text_weight,
            text_smoothing,
            locales,
            regional: regional.into_formats(),
            gestures: gestures.into_preferences(),
            wheel: wheel.into_preferences(),
            // Valid by its type: `SrgbColor` is checked where it is built.
            accent_color,
            scroll_bars: scroll_bars.into_preferences(),
        };
        if let Some(scale) = text_scale {
            preferences = preferences.with_text_scale(scale)?;
        }
        Ok(preferences)
    }
}

impl GesturePreferences {
    /// Take the observations apart into their fields.
    #[must_use]
    pub const fn into_parts(self) -> GestureParts {
        let Self {
            double_click_interval,
            double_tap_interval,
            long_press_timeout,
            native_mouse_geometry,
            native_touch_geometry,
        } = self;
        GestureParts {
            double_click_interval,
            double_tap_interval,
            long_press_timeout,
            native_mouse_geometry,
            native_touch_geometry,
        }
    }
}

impl GestureParts {
    /// The observations these fields describe; every field is valid by its type.
    #[must_use]
    pub const fn into_preferences(self) -> GesturePreferences {
        let Self {
            double_click_interval,
            double_tap_interval,
            long_press_timeout,
            native_mouse_geometry,
            native_touch_geometry,
        } = self;
        GesturePreferences {
            double_click_interval,
            double_tap_interval,
            long_press_timeout,
            native_mouse_geometry,
            native_touch_geometry,
        }
    }
}

impl WheelPreferences {
    /// Take the observations apart into their fields.
    #[must_use]
    pub const fn into_parts(self) -> WheelParts {
        let Self {
            vertical,
            horizontal_characters,
        } = self;
        WheelParts {
            vertical,
            horizontal_characters,
        }
    }
}

impl WheelParts {
    /// The observations these fields describe; every field is valid by its type.
    #[must_use]
    pub const fn into_preferences(self) -> WheelPreferences {
        let Self {
            vertical,
            horizontal_characters,
        } = self;
        WheelPreferences {
            vertical,
            horizontal_characters,
        }
    }
}

impl ScrollBarPreferences {
    /// Take the observations apart into their fields.
    #[must_use]
    pub const fn into_parts(self) -> ScrollBarParts {
        let Self {
            visibility,
            track_click,
        } = self;
        ScrollBarParts {
            visibility,
            track_click,
        }
    }
}

impl ScrollBarParts {
    /// The observations these fields describe; every field is valid by its type.
    #[must_use]
    pub const fn into_preferences(self) -> ScrollBarPreferences {
        let Self {
            visibility,
            track_click,
        } = self;
        ScrollBarPreferences {
            visibility,
            track_click,
        }
    }
}
