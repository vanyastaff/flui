//! The display contract: an immutable snapshot of every display, the
//! framework-issued identity of each, and the refresh period of its current
//! mode (ADR-0236).
//!
//! A platform samples the OS into a [`DisplaySnapshot`]; the host commits it and
//! derives what each window needs from it ([`WindowDisplay`]). Nothing here
//! queries the OS, so a snapshot can be read from any thread and compared for
//! equality.
//!
//! # Identity
//!
//! A [`DisplayId`] is opaque and non-zero. It is issued by a [`DisplayRegistry`]
//! from the operating system's own identity for the output ([`DisplayKey`]),
//! never reused for another display and never wrapped. An id is meaningful only
//! within the platform instance (the one registry) that issued it: an id carries
//! its registry, so ids from different instances never compare equal and never
//! resolve against another instance's snapshot, and ids from different runs mean
//! nothing to each other. The same physical connector
//! keeps its id when it is unplugged and plugged back in during the session; two
//! identical monitors differ by connector; swapping the cables swaps the
//! identities; an output with no stable native key gets a fresh id each time it
//! appears. An identity that survives a restart is [`DisplayDescription::persistent_key`]
//! (ADR-0237): a string the platform derives from the monitor itself, compared
//! only for equality and absent where the platform has none.
//!
//! # Refresh period
//!
//! [`DisplayDescription::refresh_period`] is the period of the mode the display is
//! running, never its maximum, and a variable-rate range is not modelled. A
//! value that does not describe a cadence (zero, a zero denominator, a
//! non-positive rate, or a period outside 1 ms to 1 s) is recorded as unknown
//! (`None`): [`RefreshPeriod`] cannot hold it. The snapshot never substitutes
//! 60 Hz; that fallback is a consumer's policy. Where a platform has no native
//! source and estimates the period, it says so in its own documentation.
//!
//! # Colour
//!
//! [`DisplayDescription::color`] is the display's colour profile: the
//! [`SurfaceColorSpace`] the operating system shows surfaces on it in (gamut
//! and dynamic range) and its [`Headroom`] over SDR white. A display that
//! enters or leaves HDR, or whose headroom or gamut moves, is a new snapshot
//! revision in which that display's colour differs: the profile change is a
//! display change like a mode switch, ordered by the same revision, so a later
//! sample never loses to an earlier one. Where the operating system does not
//! say, the colour is the [`CapabilityAbsence`] that says why, and
//! [`DisplayDescription::color_space`] and [`DisplayDescription::headroom`] answer it as
//! [`Unsupported`]. A headroom is finite and at least `1.0` by construction.

use flui_foundation::sync::CrossThreadMutex;
use std::num::NonZeroU64;
use std::sync::Arc;
use std::time::Duration;

use flui_foundation::geometry::{Bounds, DevicePixelRatio, Rect};
use flui_foundation::{IdExhausted, IdMint, UniqueKey};

use crate::preferences::TextSmoothing;
use crate::unsupported::{CapabilityAbsence, Unsupported};

/// A display's identity within one platform instance.
///
/// Opaque and non-zero: it cannot be built from a number, only issued by a
/// [`DisplayRegistry`]. It carries its issuing registry, so an id from another
/// registry never equals, hashes with or resolves against this one's: two
/// registries both issue number 1 first, and those two ids differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DisplayId {
    number: NonZeroU64,
    registry: UniqueKey,
}

impl DisplayId {
    /// The issued number, for diagnostics and logging. It is unique within the
    /// issuing registry and means nothing outside it; equal numbers from two
    /// registries are two different ids.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.number.get()
    }
}

/// The operating system's own identity for one output, from which a
/// [`DisplayRegistry`] issues a [`DisplayId`].
///
/// A key is an identity, not a label: two outputs with the same name are two
/// keys. Each variant names the source it comes from, and a variant exists only
/// once a backend produces it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DisplayKey {
    /// `Display.getDisplayId` on Android. The OS does not guarantee it across
    /// the reconnection of an external screen, which then gets a new id.
    AndroidId(i32),
    /// A number the iOS source assigns to a `UIScreen` it retains. The screen
    /// is matched to its number by object identity only while the source holds
    /// it, never by address: a released screen's address can be reused by
    /// another screen.
    IosScreen(u64),
    /// The UUID macOS gives a display (`CGDisplayCreateUUIDFromDisplayID`), 16
    /// bytes in RFC 4122 order. It names the display itself, so it survives a
    /// reconnection that hands the display a new `CGDirectDisplayID`.
    MacosUuid([u8; 16]),
    /// A Web display; the retained JS screen object stands behind the string.
    Web(String),
    /// A Windows display target from `QueryDisplayConfig`: the adapter's LUID
    /// (`HighPart` in the upper 32 bits, `LowPart` in the lower) and the target
    /// id on it. A LUID changes across reboots and GPU resets, which a key that
    /// only lives for the session tolerates.
    WindowsTarget {
        /// The adapter LUID, packed as `(HighPart << 32) | LowPart`.
        adapter_luid: u64,
        /// The target id on that adapter.
        target_id: u32,
    },
    /// The monitor interface path Windows reports for a monitor that has no
    /// `QueryDisplayConfig` path (a remote session, a driver without paths).
    WindowsInterface(String),
    /// A value injected by a test platform.
    Injected(u64),
    /// The connector name a Wayland compositor gives an output (`wl_output`
    /// version 4 `name`, such as `DP-1`). An output of an older `wl_output`
    /// has no name and is [`DisplayKey::Unkeyed`].
    WaylandOutput(String),
    /// The RandR output behind an X11 monitor: the XID of the first output of
    /// the monitor `RRGetMonitors` lists. Outputs are identified by XID, never
    /// by the name they carry.
    X11Output(u32),
    /// An output with no stable native key: every appearance is a new display.
    Unkeyed,
}

/// The id space of a [`DisplayRegistry`] is used up. Permanent: a registry
/// never wraps and never reissues an id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("display ids exhausted")]
pub struct DisplayIdsExhausted;

/// Issues [`DisplayId`]s for one platform instance, keyed by native identity.
///
/// Send and Sync: a native source may mint from a worker thread, so the
/// registry is state two threads share (ADR-0418). The lock
/// covers a map lookup and a counter step only; it guards infrastructure, not
/// frame state.
#[derive(Debug)]
pub struct DisplayRegistry {
    /// Distinguishes this registry's ids from every other registry's. Minted
    /// from `flui-foundation`'s process-wide unique-key counter, which is
    /// already a reviewed global (ADR-0097), so no state is added here.
    tag: UniqueKey,
    inner: CrossThreadMutex<RegistryState>,
}

#[derive(Debug)]
struct RegistryState {
    #[expect(
        clippy::disallowed_types,
        reason = "keyed by the identities the operating system gives its outputs (connector and interface names, UUIDs, LUIDs)"
    )]
    known: std::collections::HashMap<DisplayKey, DisplayId>,
    ids: IdMint<NonZeroU64>,
}

impl DisplayRegistry {
    /// An empty registry; its first id is 1.
    #[must_use]
    pub fn new() -> Self {
        Self::starting_after(0)
    }

    fn starting_after(last: u64) -> Self {
        Self {
            tag: UniqueKey::new(),
            inner: CrossThreadMutex::new(RegistryState {
                #[expect(
                    clippy::disallowed_types,
                    reason = "keyed by the identities the operating system gives its outputs"
                )]
                known: std::collections::HashMap::new(),
                ids: IdMint::starting_after(last),
            }),
        }
    }

    /// The id for `key`: the one issued earlier for a known key, a fresh one
    /// for a new key, and a fresh one every time for [`DisplayKey::Unkeyed`].
    ///
    /// # Errors
    /// [`DisplayIdsExhausted`] when a fresh id is needed and the id space is
    /// used up, now and for every later call. A key that was already issued an
    /// id keeps resolving to it.
    pub fn mint(&self, key: &DisplayKey) -> Result<DisplayId, DisplayIdsExhausted> {
        let mut state = self.inner.lock();
        if !matches!(key, DisplayKey::Unkeyed)
            && let Some(id) = state.known.get(key)
        {
            return Ok(*id);
        }
        let issued = state
            .ids
            .next()
            .map_err(|IdExhausted| DisplayIdsExhausted)?;
        let id = DisplayId {
            number: issued,
            registry: self.tag,
        };
        if !matches!(key, DisplayKey::Unkeyed) {
            state.known.insert(key.clone(), id);
        }
        Ok(id)
    }
}

impl Default for DisplayRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// A raw refresh value that does not describe a cadence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("refresh period must be between 1 ms and 1 s")]
pub struct InvalidRefreshPeriod;

/// The period of a display's current mode, validated: between 1 ms and 1 s
/// inclusive (1 to 1000 Hz). Every constructor refuses what does not describe a
/// cadence, so a consumer holding one never re-checks it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RefreshPeriod(Duration);

impl RefreshPeriod {
    /// The shortest accepted period (1000 Hz).
    pub const MIN: Duration = Duration::from_millis(1);
    /// The longest accepted period (1 Hz).
    pub const MAX: Duration = Duration::from_secs(1);

    /// The period as a duration.
    #[must_use]
    pub const fn get(self) -> Duration {
        self.0
    }

    /// The period of a rate in hertz.
    ///
    /// # Errors
    /// [`InvalidRefreshPeriod`] for a rate that is not finite, not positive, or
    /// whose period is outside 1 ms to 1 s.
    pub fn from_hz(hz: f64) -> Result<Self, InvalidRefreshPeriod> {
        if !hz.is_finite() || hz <= 0.0 {
            return Err(InvalidRefreshPeriod);
        }
        Duration::try_from_secs_f64(1.0 / hz)
            .map_err(|_| InvalidRefreshPeriod)
            .and_then(Self::try_from)
    }

    /// The period of a rational rate, `numerator / denominator` hertz, as the
    /// operating system reports it (Windows) so that 60000/1001 stays exact.
    /// The division runs in 128-bit integers, rounded to the nearest nanosecond.
    ///
    /// # Errors
    /// [`InvalidRefreshPeriod`] for a zero numerator or denominator, or a
    /// period outside 1 ms to 1 s.
    pub fn from_ratio(numerator: u32, denominator: u32) -> Result<Self, InvalidRefreshPeriod> {
        if numerator == 0 || denominator == 0 {
            return Err(InvalidRefreshPeriod);
        }
        Self::from_nanos_ratio(
            u128::from(denominator) * 1_000_000_000,
            u128::from(numerator),
        )
    }

    /// The period of a rate in millihertz, as Wayland reports it.
    ///
    /// # Errors
    /// [`InvalidRefreshPeriod`] for a non-positive rate or a period outside
    /// 1 ms to 1 s.
    pub fn from_millihertz(millihertz: i64) -> Result<Self, InvalidRefreshPeriod> {
        let millihertz = u128::try_from(millihertz).map_err(|_| InvalidRefreshPeriod)?;
        if millihertz == 0 {
            return Err(InvalidRefreshPeriod);
        }
        Self::from_nanos_ratio(1_000_000_000_000, millihertz)
    }

    /// The period of a cadence measured as the time between two frames, in
    /// seconds: a display link's tick, a browser's frame interval.
    ///
    /// # Errors
    /// [`InvalidRefreshPeriod`] for an interval that is not finite, not
    /// positive, or outside 1 ms to 1 s.
    pub fn from_secs_f64(seconds: f64) -> Result<Self, InvalidRefreshPeriod> {
        if !seconds.is_finite() || seconds <= 0.0 {
            return Err(InvalidRefreshPeriod);
        }
        Duration::try_from_secs_f64(seconds)
            .map_err(|_| InvalidRefreshPeriod)
            .and_then(Self::try_from)
    }

    /// `dividend / divisor` nanoseconds, rounded to nearest. Both operands are
    /// products of `u32` and `u64`-range values, so they fit `u128` exactly.
    fn from_nanos_ratio(dividend: u128, divisor: u128) -> Result<Self, InvalidRefreshPeriod> {
        let nanos = dividend
            .checked_add(divisor / 2)
            .ok_or(InvalidRefreshPeriod)?
            / divisor;
        let nanos = u64::try_from(nanos).map_err(|_| InvalidRefreshPeriod)?;
        Self::try_from(Duration::from_nanos(nanos))
    }
}

impl TryFrom<Duration> for RefreshPeriod {
    type Error = InvalidRefreshPeriod;

    fn try_from(period: Duration) -> Result<Self, Self::Error> {
        if (Self::MIN..=Self::MAX).contains(&period) {
            Ok(Self(period))
        } else {
            Err(InvalidRefreshPeriod)
        }
    }
}

/// Where a display's top-left corner sits in the window system's desktop, in
/// the unit that window system lays its desktop out in: device pixels on
/// Windows, X11 and Android, points on macOS and iOS, the compositor's logical
/// units on Wayland, CSS pixels on the web.
///
/// It says how the displays of one snapshot are arranged (which one is left of
/// or above another) and nothing more: the unit differs from host to host, so
/// an origin is never a logical position and no arithmetic mixes it with one.
/// Where a window is, and the bounds a consumer fits a window into, are
/// measured on the display itself ([`WindowPosition`](crate::WindowPosition),
/// [`DisplayBounds`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct DesktopOrigin {
    x: i32,
    y: i32,
}

impl DesktopOrigin {
    /// The origin `(x, y)` in the window system's desktop units.
    #[must_use]
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }

    /// The origin, in the window system's desktop units.
    #[must_use]
    pub const fn get(self) -> flui_foundation::geometry::Point<i32> {
        flui_foundation::geometry::Point::new(self.x, self.y)
    }
}

/// Why numbers describe no display's bounds.
///
/// Two errors are equal when they carry the same numbers bit for bit, so an
/// error read from a NaN equals itself.
#[derive(Debug, Clone, Copy, thiserror::Error)]
#[error(
    "display bounds {}x{} with usable area ({}, {})-({}, {}) describe no display",
    extent.width,
    extent.height,
    usable.min.x,
    usable.min.y,
    usable.max.x,
    usable.max.y
)]
pub struct InvalidDisplayBounds {
    /// The extent asked for.
    pub extent: flui_foundation::geometry::Size<f64>,
    /// The usable area asked for.
    pub usable: Rect<f64>,
}

impl PartialEq for InvalidDisplayBounds {
    fn eq(&self, other: &Self) -> bool {
        let bits = |bounds: &Self| {
            [
                bounds.extent.width,
                bounds.extent.height,
                bounds.usable.min.x,
                bounds.usable.min.y,
                bounds.usable.max.x,
                bounds.usable.max.y,
            ]
            .map(f64::to_bits)
        };
        bits(self) == bits(other)
    }
}

impl Eq for InvalidDisplayBounds {}

/// How large a display is and which part of it windows may use, in that
/// display's own logical pixels, measured from its top-left corner: the space a
/// [`WindowPosition`](crate::WindowPosition) on it is measured in.
///
/// The extent is finite and encloses an area; the usable area is finite and
/// lies inside it. A display of a mixed-scale desktop is measured in its own
/// logical pixels, so fitting a window to it needs no other display's scale.
///
/// ```
/// use flui_foundation::geometry::{Bounds, DevicePixelRatio, Point, Rect, Size};
/// use flui_platform::{DesktopOrigin, DisplayBounds};
///
/// // A 2560x1440 monitor at 1.25, right of the primary one, with a 60-pixel
/// // taskbar along its bottom.
/// let ratio = DevicePixelRatio::try_new(1.25).expect("a ratio");
/// let (origin, bounds) = DisplayBounds::from_device(
///     Bounds::new(Point::new(1920, 0), Size::new(2560, 1440)),
///     Bounds::new(Point::new(1920, 0), Size::new(2560, 1380)),
///     ratio,
/// )?;
/// assert_eq!(origin, DesktopOrigin::new(1920, 0));
/// assert_eq!(bounds.extent(), Size::new(2048.0, 1152.0));
/// assert_eq!(bounds.usable(), Rect::from_ltrb(0.0, 0.0, 2048.0, 1104.0));
/// # Ok::<(), flui_platform::InvalidDisplayBounds>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayBounds {
    extent: flui_foundation::geometry::Size<f64>,
    usable: Rect<f64>,
}

// Every number is finite, never NaN, so equality is total.
impl Eq for DisplayBounds {}

impl DisplayBounds {
    /// A display `extent` large whose windows may use `usable`.
    ///
    /// # Errors
    /// [`InvalidDisplayBounds`] when a number is not finite, a side of the
    /// extent is not positive, or the usable area is inverted or reaches past
    /// the extent.
    pub fn try_new(
        extent: flui_foundation::geometry::Size<f64>,
        usable: Rect<f64>,
    ) -> Result<Self, InvalidDisplayBounds> {
        let positive = |side: f64| side.is_finite() && side > 0.0;
        let inside = |low: f64, high: f64, side: f64| {
            low.is_finite() && high.is_finite() && 0.0 <= low && low <= high && high <= side
        };
        if positive(extent.width)
            && positive(extent.height)
            && inside(usable.min.x, usable.max.x, extent.width)
            && inside(usable.min.y, usable.max.y, extent.height)
        {
            Ok(Self { extent, usable })
        } else {
            Err(InvalidDisplayBounds { extent, usable })
        }
    }

    /// A display `extent` large whose windows may use all of it.
    ///
    /// # Errors
    /// [`InvalidDisplayBounds`] when a side is not finite and positive.
    pub fn whole(
        extent: flui_foundation::geometry::Size<f64>,
    ) -> Result<Self, InvalidDisplayBounds> {
        Self::try_new(
            extent,
            Rect::from_ltrb(0.0, 0.0, extent.width, extent.height),
        )
    }

    /// The bounds of a display a window system lays out in device pixels
    /// (Windows, X11, Android): its rectangle `display` and its usable area
    /// `usable` in the desktop's device pixels, over its `scale`. Answers the
    /// display's [`DesktopOrigin`] beside them.
    ///
    /// # Errors
    /// [`InvalidDisplayBounds`] when the display has no area or the usable
    /// area reaches past it: a host intersects a work area that spans
    /// displays with each display first.
    pub fn from_device(
        display: Bounds<i32>,
        usable: Bounds<i32>,
        scale: DevicePixelRatio,
    ) -> Result<(DesktopOrigin, Self), InvalidDisplayBounds> {
        // Every difference of two `i32`s is exact in `f64`, and a ratio of at
        // least 1/32 keeps the quotient finite.
        let logical = |device: i64| scale.to_logical(device as f64);
        let from = |edge: i32, origin: i32| logical(i64::from(edge) - i64::from(origin));
        let end = |origin: i32, side: i32| i64::from(origin) + i64::from(side);
        let (x, y) = (display.origin.x, display.origin.y);
        let extent = flui_foundation::geometry::Size::new(
            logical(i64::from(display.size.width)),
            logical(i64::from(display.size.height)),
        );
        let area = Rect::from_ltrb(
            from(usable.origin.x, x),
            from(usable.origin.y, y),
            logical(end(usable.origin.x, usable.size.width) - i64::from(x)),
            logical(end(usable.origin.y, usable.size.height) - i64::from(y)),
        );
        Ok((DesktopOrigin::new(x, y), Self::try_new(extent, area)?))
    }

    /// The display's extent, in its logical pixels.
    #[must_use]
    pub const fn extent(self) -> flui_foundation::geometry::Size<f64> {
        self.extent
    }

    /// The part windows may use without being covered by the system's own
    /// bars (a taskbar, a dock, a panel), from the display's top-left corner,
    /// in its logical pixels.
    #[must_use]
    pub const fn usable(self) -> Rect<f64> {
        self.usable
    }
}

/// One display as the operating system describes it right now.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct DisplayDescription {
    /// The framework-issued identity.
    pub id: DisplayId,
    /// The display's name, such as "Built-in Display". A label, never an
    /// identity.
    pub name: String,
    /// Where the display sits among the others, in the window system's own
    /// desktop units: an arrangement, never a logical position.
    pub origin: DesktopOrigin,
    /// The display's extent and its usable area, in its logical pixels from
    /// its top-left corner.
    pub bounds: DisplayBounds,
    /// Device pixels per logical pixel: finite and positive by its type, so
    /// a host checks the number its operating system reports once, where it
    /// builds the display.
    pub scale_factor: DevicePixelRatio,
    /// The period of the mode the display is running; `None` when unknown.
    pub refresh_period: Option<RefreshPeriod>,
    /// Whether this is the primary display. A platform with no notion of
    /// primary (Wayland) marks none.
    pub is_primary: bool,
    /// A string that names this display again after a restart, for saved
    /// window placement; `None` where the platform has no such name. It is an
    /// identity compared only for equality, never a label, and unlike
    /// [`DisplayId`] it means the same thing in another run.
    pub persistent_key: Option<String>,
    /// The colour space surfaces on this display are shown in and its headroom
    /// over SDR white, or why the platform does not say. A change to it is a
    /// change of the display's colour profile, published as a new revision
    /// like any other display change. Read it through
    /// [`color_space`](Self::color_space) and [`headroom`](Self::headroom).
    pub color: Result<DisplayColor, CapabilityAbsence>,
    /// How the stripes of the display's pixels stand as the user sees them, with the display's
    /// rotation taken in: `None` where no stripes stand side by side (other shapes, stripes one
    /// above another, a display turned by a quarter), and the reason where the platform does not
    /// say. Read it for a window through [`WindowDisplay::text_stripes`].
    pub subpixels: Result<Option<SubpixelOrder>, CapabilityAbsence>,
}

impl DisplayDescription {
    /// A display at `origin` with these bounds, an unknown refresh period, not
    /// primary, and a colour and stripes the host has not read
    /// ([`CapabilityAbsence::NOT_YET_ON_THIS_HOST`]). Refine it with the `with_*`
    /// methods.
    #[must_use]
    pub fn new(
        id: DisplayId,
        name: impl Into<String>,
        origin: DesktopOrigin,
        bounds: DisplayBounds,
        scale_factor: DevicePixelRatio,
    ) -> Self {
        Self {
            id,
            name: name.into(),
            origin,
            bounds,
            scale_factor,
            refresh_period: None,
            is_primary: false,
            persistent_key: None,
            color: Err(CapabilityAbsence::NOT_YET_ON_THIS_HOST),
            subpixels: Err(CapabilityAbsence::NOT_YET_ON_THIS_HOST),
        }
    }

    /// A display a window system lays out in device pixels (Windows, X11,
    /// Android): its rectangle `display` and its usable area `usable` in the
    /// desktop's device pixels, over its `scale`
    /// ([`DisplayBounds::from_device`]), with the rest as [`new`](Self::new)
    /// leaves it.
    ///
    /// # Errors
    /// [`InvalidDisplayBounds`] when the display has no area or the usable
    /// area reaches past it.
    pub fn from_device(
        id: DisplayId,
        name: impl Into<String>,
        display: Bounds<i32>,
        usable: Bounds<i32>,
        scale_factor: DevicePixelRatio,
    ) -> Result<Self, InvalidDisplayBounds> {
        let (origin, bounds) = DisplayBounds::from_device(display, usable, scale_factor)?;
        Ok(Self::new(id, name, origin, bounds, scale_factor))
    }

    /// Record the display's colour as the operating system reports it, or why
    /// it reports none.
    #[must_use]
    pub fn with_color(mut self, color: Result<DisplayColor, CapabilityAbsence>) -> Self {
        self.color = color;
        self
    }

    /// Record how the stripes of the display's pixels stand, or why the platform does not say.
    #[must_use]
    pub fn with_subpixels(
        mut self,
        subpixels: Result<Option<SubpixelOrder>, CapabilityAbsence>,
    ) -> Self {
        self.subpixels = subpixels;
        self
    }

    /// The colour space surfaces on this display are shown in.
    ///
    /// # Errors
    /// [`Unsupported`] with the reason the platform gives no colour for this
    /// display: [`NotOnThisPlatform`](crate::UnsupportedReason::NotOnThisPlatform),
    /// [`NotOnThisDevice`](crate::UnsupportedReason::NotOnThisDevice) or
    /// [`NotYetOnThisHost`](crate::UnsupportedReason::NotYetOnThisHost).
    pub fn color_space(&self) -> Result<SurfaceColorSpace, Unsupported> {
        self.color
            .map(DisplayColor::color_space)
            .map_err(Unsupported::from)
    }

    /// How far above SDR white the display can drive a surface now.
    ///
    /// # Errors
    /// [`Unsupported`] with the reason when the platform gives no colour for
    /// this display, or gives one in a high-range mode without its headroom.
    pub fn headroom(&self) -> Result<Headroom, Unsupported> {
        self.color
            .and_then(DisplayColor::headroom)
            .map_err(Unsupported::from)
    }

    /// Record the key that names this display across restarts.
    #[must_use]
    pub fn with_persistent_key(mut self, key: impl Into<String>) -> Self {
        self.persistent_key = Some(key.into());
        self
    }

    /// Mark the display primary or not.
    #[must_use]
    pub fn with_primary(mut self, is_primary: bool) -> Self {
        self.is_primary = is_primary;
        self
    }

    /// Record a refresh period the OS reports; one outside 1 ms to 1 s leaves
    /// the period unknown.
    #[must_use]
    pub fn with_refresh_period(mut self, period: Duration) -> Self {
        self.refresh_period = RefreshPeriod::try_from(period).ok();
        self
    }
}

/// The primaries a display shows surfaces in: the gamut its operating system
/// composes the display's windows in, not the panel's measured primaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ColorGamut {
    /// The sRGB and BT.709 primaries.
    Srgb,
    /// The Display P3 primaries.
    DisplayP3,
    /// The BT.2020 primaries, the gamut of an HDR10 signal.
    Rec2020,
}

/// Whether a display shows values above SDR white brighter than white.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DynamicRange {
    /// SDR white is the brightest value a surface can show.
    Standard,
    /// The display is in a mode that shows values above SDR white brighter:
    /// Windows with HDR on, an Apple screen with extended dynamic range, an
    /// Android display that reports HDR, a Wayland output with an HDR transfer
    /// function, a browser that matches `(dynamic-range: high)`.
    High,
}

/// The colour space a display shows window surfaces in: its gamut and its
/// dynamic range, as the operating system reports them for that display now.
///
/// A renderer chooses its surface configuration with it (ADR-0256): an
/// extended-range surface only on a display with [`DynamicRange::High`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct SurfaceColorSpace {
    /// The primaries.
    pub gamut: ColorGamut,
    /// The dynamic range.
    pub dynamic_range: DynamicRange,
}

impl SurfaceColorSpace {
    /// The colour space of `gamut` and `dynamic_range`.
    #[must_use]
    pub const fn new(gamut: ColorGamut, dynamic_range: DynamicRange) -> Self {
        Self {
            gamut,
            dynamic_range,
        }
    }
}

/// A headroom that is not a finite multiple of at least `1.0`, or luminances
/// that do not give one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("display headroom must be a finite multiple of SDR white, at least 1")]
pub struct InvalidHeadroom;

/// How far above SDR white a display can drive a surface, as a multiple of SDR
/// white: `1.0` is no headroom, `4.0` a peak four times as bright as white.
///
/// Every constructor refuses what is not finite and at least `1.0`, so a
/// consumer that tone-maps with it never meets a NaN, an infinity or a peak
/// below white.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct Headroom(f32);

impl Headroom {
    /// No headroom: the peak is SDR white.
    pub const SDR: Self = Self(1.0);

    /// A headroom of `multiple` times SDR white, as Apple's extended dynamic
    /// range and Android's HDR/SDR ratio report it.
    ///
    /// # Errors
    /// [`InvalidHeadroom`] for a value that is not finite or is below `1.0`.
    pub fn try_new(multiple: f32) -> Result<Self, InvalidHeadroom> {
        if multiple.is_finite() && multiple >= 1.0 {
            Ok(Self(multiple))
        } else {
            Err(InvalidHeadroom)
        }
    }

    /// The headroom of a display whose peak luminance is `peak_nits` while SDR
    /// white is shown at `sdr_white_nits`, as Windows reports both. A peak at
    /// or below white is no headroom ([`Self::SDR`]): the SDR brightness
    /// setting can put white above the peak the panel reports.
    ///
    /// # Errors
    /// [`InvalidHeadroom`] when either luminance is not finite or not positive,
    /// or their ratio is not finite.
    pub fn from_luminance(peak_nits: f32, sdr_white_nits: f32) -> Result<Self, InvalidHeadroom> {
        let positive = |nits: f32| nits.is_finite() && nits > 0.0;
        if !positive(peak_nits) || !positive(sdr_white_nits) {
            return Err(InvalidHeadroom);
        }
        Self::try_new((peak_nits / sdr_white_nits).max(1.0))
    }

    /// The multiple of SDR white.
    #[must_use]
    pub const fn get(self) -> f32 {
        self.0
    }
}

/// A [`Headroom`] holds no NaN, so its equality is total.
impl Eq for Headroom {}

/// How the red, green and blue stripes of a display's pixel stand, from left to right as the user
/// sees the screen (ADR-0528 §4). Text of a window that has an order is drawn with a coverage of
/// its own for each stripe.
#[expect(
    clippy::exhaustive_enums,
    reason = "stripes across a pixel stand in two orders, and a renderer matches both"
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SubpixelOrder {
    /// Red on the left.
    Rgb,
    /// Blue on the left.
    Bgr,
}

/// A display's colour profile in the contract's terms: the gamut it shows
/// surfaces in, its dynamic range, and how far above SDR white it can go.
///
/// The headroom belongs to the high range alone, so a standard-range display
/// has none to carry: its headroom is [`Headroom::SDR`] by its variant, and a
/// colour that says otherwise cannot be written.
///
/// `tests/compile_fail/standard_range_display_takes_no_headroom.rs` pins the diagnostic (`tests/compile_fail.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DisplayColor {
    /// A standard-range display in this gamut: SDR white is its peak.
    Standard(ColorGamut),
    /// A high-range display in this gamut, with the headroom its operating
    /// system reports now, or why it reports none.
    High(ColorGamut, Result<Headroom, CapabilityAbsence>),
}

impl DisplayColor {
    /// The colour space surfaces are shown in.
    #[must_use]
    pub const fn color_space(self) -> SurfaceColorSpace {
        match self {
            Self::Standard(gamut) => SurfaceColorSpace::new(gamut, DynamicRange::Standard),
            Self::High(gamut, _) => SurfaceColorSpace::new(gamut, DynamicRange::High),
        }
    }

    /// The headroom now: [`Headroom::SDR`] for a standard-range display, and
    /// what a high-range one reports.
    ///
    /// # Errors
    /// The [`CapabilityAbsence`] of a high-range display whose operating
    /// system does not report its peak.
    pub const fn headroom(self) -> Result<Headroom, CapabilityAbsence> {
        match self {
            Self::Standard(_) => Ok(Headroom::SDR),
            Self::High(_, headroom) => headroom,
        }
    }
}

/// The monotone version of a [`DisplaySnapshot`]. Never wraps: a source that
/// reaches the last revision refuses further changes instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DisplayRevision(u64);

impl DisplayRevision {
    /// The revision number.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    fn next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
}

/// A revision cannot advance: the last one was reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("display revisions exhausted")]
pub struct DisplayRevisionExhausted;

/// Every display at one moment, immutable and cheap to clone.
#[derive(Debug, Clone, PartialEq)]
pub struct DisplaySnapshot {
    revision: DisplayRevision,
    displays: Arc<[DisplayDescription]>,
}

impl DisplaySnapshot {
    /// A snapshot with no displays, at revision 0: what a platform that has not
    /// sampled anything yet, or has no source, reports.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            revision: DisplayRevision(0),
            displays: Arc::from([]),
        }
    }

    /// The snapshot that follows this one with `displays`: this very value when
    /// nothing differs, otherwise the next revision.
    ///
    /// # Errors
    /// [`DisplayRevisionExhausted`] when `displays` differ and the revision is
    /// the last one. The revision never wraps.
    pub fn successor(
        &self,
        displays: Vec<DisplayDescription>,
    ) -> Result<Self, DisplayRevisionExhausted> {
        if *self.displays == *displays {
            return Ok(self.clone());
        }
        Ok(Self {
            revision: self.revision.next().ok_or(DisplayRevisionExhausted)?,
            displays: displays.into(),
        })
    }

    /// This snapshot's version.
    #[must_use]
    pub fn revision(&self) -> DisplayRevision {
        self.revision
    }

    /// Every display, in the order the source listed them.
    #[must_use]
    pub fn displays(&self) -> &[DisplayDescription] {
        &self.displays
    }

    /// The display with this id, if the snapshot holds it.
    #[must_use]
    pub fn get(&self, id: DisplayId) -> Option<&DisplayDescription> {
        self.displays.iter().find(|display| display.id == id)
    }

    /// The primary display, if the platform has one.
    #[must_use]
    pub fn primary(&self) -> Option<&DisplayDescription> {
        self.displays.iter().find(|display| display.is_primary)
    }

    /// What a window on display `id` needs from this snapshot: `None` when the
    /// window names no display or one the snapshot does not hold.
    #[must_use]
    pub fn window_display(&self, id: Option<DisplayId>) -> Option<WindowDisplay> {
        let display = self.get(id?)?;
        Some(WindowDisplay {
            id: display.id,
            refresh_period: display.refresh_period,
            color: display.color.ok(),
            pixels: (display.subpixels != Ok(None)).then_some(DisplayPixels {
                scale_factor: display.scale_factor,
                subpixels: display.subpixels,
            }),
        })
    }
}

/// The refresh rate a window asks its display for (see
/// `PlatformWindow::set_frame_rate_hint`). A request the system may decline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum FrameRateHint {
    /// No preference: the system picks the rate.
    #[default]
    Default,
    /// The display's highest rate, for as long as the window animates or is
    /// touched.
    High,
}

/// The part of a display a window paces and presents by: which display it is
/// on, that display's refresh period, its colour profile and its pixels. The
/// scale the window is drawn at is not here; it reaches the window through its
/// own metrics observation.
///
/// A window whose display changes colour (HDR switched on, the window moved to
/// an SDR monitor) receives a different value, which is how its surface learns
/// to be set up again (ADR-0256 §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct WindowDisplay {
    /// The display the window is on.
    pub id: DisplayId,
    /// That display's refresh period; `None` when unknown.
    pub refresh_period: Option<RefreshPeriod>,
    /// That display's colour profile; `None` where the platform reports none
    /// ([`DisplayDescription::color`] says why).
    pub color: Option<DisplayColor>,
    /// That display's pixels; `None` for a display without stripes, whose scale is then nothing
    /// to the window, and where nothing was told of them.
    pub pixels: Option<DisplayPixels>,
}

/// The pixels of the display a window is on, as its text is drawn for them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayPixels {
    /// [`DisplayDescription::scale_factor`].
    pub scale_factor: DevicePixelRatio,
    /// [`DisplayDescription::subpixels`].
    pub subpixels: Result<Option<SubpixelOrder>, CapabilityAbsence>,
}

impl WindowDisplay {
    /// A window display of unreported colour.
    #[must_use]
    pub const fn new(id: DisplayId, refresh_period: Option<RefreshPeriod>) -> Self {
        Self {
            id,
            refresh_period,
            color: None,
            pixels: None,
        }
    }

    /// The same display with the colour profile `color`.
    #[must_use]
    pub const fn with_color(mut self, color: Option<DisplayColor>) -> Self {
        self.color = color;
        self
    }

    /// The same display with the pixels `pixels`.
    #[must_use]
    pub const fn with_pixels(mut self, pixels: Option<DisplayPixels>) -> Self {
        self.pixels = pixels;
        self
    }

    /// The stripes the text of a window drawn at `scale` on this display takes, for a user who
    /// wants `smoothing`: `None` where it is drawn with one coverage a pixel.
    ///
    /// The user's word comes first and the display's order next; the order named beside the
    /// user's word stands in for that of a display that does not tell. There are none for a
    /// window whose pixels are not the display's (it is drawn at another scale than its display
    /// has, so the window system stretches it), and none from two device pixels a logical pixel
    /// on, where the stripes are too fine to be missed (ADR-0528 §4).
    #[must_use]
    pub fn text_stripes(
        &self,
        scale: DevicePixelRatio,
        smoothing: Option<TextSmoothing>,
    ) -> Option<SubpixelOrder> {
        const DENSE: f64 = 2.0;
        // A display's scale may be told as the quotient of two whole sizes.
        const SAME_SCALE: f64 = 1.0 / 256.0;
        let named = match smoothing {
            Some(TextSmoothing::Grayscale) => return None,
            Some(TextSmoothing::Subpixel { order }) => order,
            None => None,
        };
        let pixels = self.pixels?;
        let scale = scale.get();
        if scale >= DENSE || (scale - pixels.scale_factor.get()).abs() > SAME_SCALE {
            return None;
        }
        pixels.subpixels.unwrap_or(named)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The id space is used up at its terminal boundary, so no id wraps or
    /// repeats; this needs the private counter.
    #[test]
    fn exhausted_counter_refuses_without_wrapping() {
        let registry = DisplayRegistry::starting_after(u64::MAX - 1);
        let last = registry
            .mint(&DisplayKey::Injected(1))
            .expect("the last id is still issued");
        assert_eq!(last.get(), u64::MAX);
        for attempt in 0..3 {
            assert_eq!(
                registry.mint(&DisplayKey::Injected(2)),
                Err(DisplayIdsExhausted),
                "a new key after exhaustion (attempt {attempt}) must be refused for good"
            );
            assert_eq!(
                registry.mint(&DisplayKey::Unkeyed),
                Err(DisplayIdsExhausted),
                "an unkeyed output after exhaustion (attempt {attempt}) must be refused"
            );
        }
        assert_eq!(
            registry.mint(&DisplayKey::Injected(1)),
            Ok(last),
            "a key issued before exhaustion keeps resolving to its id"
        );
    }

    #[test]
    fn exhausted_revision_refuses_without_wrapping() {
        let at_last = DisplaySnapshot {
            revision: DisplayRevision(u64::MAX),
            displays: Arc::from([]),
        };
        let registry = DisplayRegistry::new();
        let id = registry.mint(&DisplayKey::Injected(1)).expect("id");
        let bounds =
            DisplayBounds::whole(flui_foundation::geometry::Size::new(1.0, 1.0)).expect("an area");
        let display = DisplayDescription::new(
            id,
            "d",
            DesktopOrigin::default(),
            bounds,
            DevicePixelRatio::ONE,
        );
        assert_eq!(
            at_last.successor(vec![display]),
            Err(DisplayRevisionExhausted),
            "the revision after the last must be refused, not wrapped"
        );
        let unchanged = at_last
            .successor(Vec::new())
            .expect("an unchanged sample needs no new revision");
        assert_eq!(unchanged.revision(), at_last.revision());
    }
}

/// The fields of a [`DisplayDescription`] other than its id, public: the boundary
/// every serialization and mirror of a display goes through (a recording's
/// schema).
///
/// Deliberately not `#[non_exhaustive]`, unlike [`DisplayDescription`]: a mirror
/// builds and destructures this struct exhaustively, so a field added to a
/// display breaks every mirror at compile time until it carries the field,
/// instead of dropping it from a recording. The id stays apart because it is
/// issued by a [`DisplayRegistry`] and means nothing outside it: a mirror
/// writes a label for it and the reader mints its own
/// ([`DisplayDescription::into_parts`], [`Self::into_description`]).
#[derive(Debug, Clone, PartialEq)]
pub struct DisplayParts {
    /// [`DisplayDescription::name`].
    pub name: String,
    /// [`DisplayDescription::origin`].
    pub origin: DesktopOrigin,
    /// [`DisplayDescription::bounds`].
    pub bounds: DisplayBounds,
    /// [`DisplayDescription::scale_factor`].
    pub scale_factor: DevicePixelRatio,
    /// [`DisplayDescription::refresh_period`].
    pub refresh_period: Option<RefreshPeriod>,
    /// [`DisplayDescription::is_primary`].
    pub is_primary: bool,
    /// [`DisplayDescription::persistent_key`].
    pub persistent_key: Option<String>,
    /// [`DisplayDescription::color`]. A mirror matches the colour's variants, each
    /// of which holds all it says.
    pub color: Result<DisplayColor, CapabilityAbsence>,
    /// [`DisplayDescription::subpixels`].
    pub subpixels: Result<Option<SubpixelOrder>, CapabilityAbsence>,
}

impl DisplayDescription {
    /// Take the display apart into its id and the rest of its fields.
    #[must_use]
    pub fn into_parts(self) -> (DisplayId, DisplayParts) {
        let Self {
            id,
            name,
            origin,
            bounds,
            scale_factor,
            refresh_period,
            is_primary,
            persistent_key,
            color,
            subpixels,
        } = self;
        (
            id,
            DisplayParts {
                name,
                origin,
                bounds,
                scale_factor,
                refresh_period,
                is_primary,
                persistent_key,
                color,
                subpixels,
            },
        )
    }
}

impl DisplayParts {
    /// The display these fields describe, under `id`; every field is valid by
    /// its type.
    #[must_use]
    pub fn into_description(self, id: DisplayId) -> DisplayDescription {
        let Self {
            name,
            origin,
            bounds,
            scale_factor,
            refresh_period,
            is_primary,
            persistent_key,
            color,
            subpixels,
        } = self;
        DisplayDescription {
            id,
            name,
            origin,
            bounds,
            scale_factor,
            refresh_period,
            is_primary,
            persistent_key,
            color,
            subpixels,
        }
    }
}
