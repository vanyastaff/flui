//! The display state every native backend keeps: the registry that issues its
//! [`DisplayId`]s, the snapshot it last published, and the rules for when that
//! snapshot is read from the OS again; and the one publisher of a measured
//! refresh period (`MeasuredPeriod`, on the platforms that measure one).
//!
//! A refresh period is made by the contract's constructors alone
//! (`RefreshPeriod::{from_hz, from_ratio, from_millihertz, from_secs_f64}`):
//! each display source hands the value its platform reports straight to the
//! one for its unit, and one check there refuses what describes no cadence.

use flui_foundation::sync::CrossThreadMutex;
use flui_platform::{DisplayDescription, DisplayId, DisplayKey, DisplayRegistry, DisplaySnapshot};

use crate::error::PlatformError;

/// A display a window system lays out in device pixels (Win32, the web's
/// screens), from its rectangle and usable area in the desktop's device
/// pixels: the one rule every such source reads a display's bounds by.
///
/// A usable area that reaches past the display (a work area a window manager
/// sent for the whole desktop) leaves the display usable as a whole, with a
/// warning; a display with no area is left out of the snapshot (`None`),
/// with a warning, and its windows name no display.
#[cfg(any(windows, target_arch = "wasm32"))]
pub(crate) fn device_display(
    id: DisplayId,
    name: String,
    display: flui_foundation::geometry::Bounds<i32>,
    usable: flui_foundation::geometry::Bounds<i32>,
    scale: flui_foundation::geometry::DevicePixelRatio,
) -> Option<DisplayDescription> {
    match DisplayDescription::from_device(id, name.clone(), display, usable, scale) {
        Ok(info) => Some(info),
        Err(refused) => {
            tracing::warn!(
                %refused,
                display = %name,
                "a display's usable area is not inside it; the whole display is usable"
            );
            DisplayDescription::from_device(id, name, display, display, scale)
                .inspect_err(|refused| {
                    tracing::warn!(%refused, "a display with no area is left out of the snapshot");
                })
                .ok()
        }
    }
}

/// The gamut of a display whose platform reports only whether it shows the
/// wide gamut, which on Apple and Android is Display P3.
#[cfg(any(target_os = "android", apple_host, test))]
pub(crate) fn p3_or_srgb(wide: bool) -> flui_platform::ColorGamut {
    if wide {
        flui_platform::ColorGamut::DisplayP3
    } else {
        flui_platform::ColorGamut::Srgb
    }
}

/// Whether `value` lies more than `band` (a fraction of `reference`) away from
/// `reference`: the one band rule of the measured refresh period, which the
/// browser's estimate also judges its frames' agreement and stability by.
#[cfg(any(target_os = "ios", target_arch = "wasm32", test))]
pub(crate) fn outside_band(value: f64, reference: f64, band: f64) -> bool {
    (value - reference).abs() > reference * band
}

/// The refresh period a display publishes from a cadence it measures (a
/// display link's ticks, a browser's frames), and the one rule for
/// publishing a new one: a measurement replaces the published period only
/// when it lies outside its band (a fraction of the published period), so
/// jitter inside the band publishes nothing; the first one is always
/// published.
#[cfg(any(target_os = "ios", target_arch = "wasm32", test))]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MeasuredPeriod {
    published: Option<flui_platform::RefreshPeriod>,
}

#[cfg(any(target_os = "ios", target_arch = "wasm32", test))]
impl MeasuredPeriod {
    /// The period published so far; `None` until a measurement is. The
    /// browser's estimate reads it back; a display link only publishes.
    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn published(self) -> Option<flui_platform::RefreshPeriod> {
        self.published
    }

    /// Whether `measured` lies outside `band` around the published period,
    /// and so would replace it; always, while none is published.
    pub(crate) fn departs(self, measured: flui_platform::RefreshPeriod, band: f64) -> bool {
        self.published.is_none_or(|published| {
            outside_band(
                measured.get().as_secs_f64(),
                published.get().as_secs_f64(),
                band,
            )
        })
    }

    /// Publish `measured` when it [`departs`](Self::departs) from `band`
    /// around the published period: `Some` with it when the published period
    /// changed, `None` when it stays.
    pub(crate) fn offer(
        &mut self,
        measured: flui_platform::RefreshPeriod,
        band: f64,
    ) -> Option<flui_platform::RefreshPeriod> {
        if !self.departs(measured, band) {
            return None;
        }
        self.published = Some(measured);
        Some(measured)
    }

    /// Forget the published period: the cadence is unknown until the next
    /// measurement.
    pub(crate) fn forget(&mut self) {
        self.published = None;
    }
}

/// One platform instance's display identities and last published snapshot.
///
/// A backend mints ids for the outputs it sampled, hands the resulting
/// [`DisplayDescription`] list to `snapshot_with` and returns what that answers from
/// `Platform::display_snapshot`. An unchanged sample answers the previous snapshot
/// with its revision, so a consumer that compares revisions sees no change.
///
/// `display_snapshot` runs on every owner wake, so the OS is read only for a change:
/// the last snapshot is answered until `invalidate` marks it stale.
pub(crate) struct DisplaySource {
    registry: DisplayRegistry,
    last: CrossThreadMutex<PublishedSnapshot>,
    /// How often the displays may have changed, counted from any thread. A
    /// sample answers for the changes counted before it read the OS, and
    /// `last` is stale while it answers for fewer than were counted, so a
    /// change that lands during a read stays owed.
    #[cfg(any(native_loop, test))]
    changes: std::sync::atomic::AtomicU64,
    /// Held from the publishing of a snapshot to the end of its commit. `last`
    /// is not: a reader holds its own data while it notes a miss.
    #[cfg(any(native_loop, test))]
    publishing: CrossThreadMutex<()>,
    #[cfg(any(misses_displays, test))]
    misses: CrossThreadMutex<MissLedger>,
}

/// The last published snapshot, and the changes its sample answers for.
struct PublishedSnapshot {
    snapshot: DisplaySnapshot,
    #[cfg(any(native_loop, test))]
    answers: u64,
}

#[cfg(any(native_loop, test))]
impl crate::owner::notices::StaleOnWake for DisplaySource {
    fn mark_stale(&self) {
        self.invalidate();
    }
}

impl DisplaySource {
    /// Whether the next read samples the operating system again.
    #[cfg(test)]
    pub(crate) fn is_stale(&self) -> bool {
        self.last.lock().answers < self.changes.load(std::sync::atomic::Ordering::Acquire)
    }

    pub(crate) fn new() -> Self {
        Self {
            registry: DisplayRegistry::new(),
            last: CrossThreadMutex::new(PublishedSnapshot {
                snapshot: DisplaySnapshot::empty(),
                #[cfg(any(native_loop, test))]
                answers: 0,
            }),
            // The first sample is owed.
            #[cfg(any(native_loop, test))]
            changes: std::sync::atomic::AtomicU64::new(1),
            #[cfg(any(native_loop, test))]
            publishing: CrossThreadMutex::new(()),
            #[cfg(any(misses_displays, test))]
            misses: CrossThreadMutex::new(MissLedger::default()),
        }
    }

    /// The id for `key`, or `None` once the id space is used up: that output is
    /// then left out of the snapshot and its window reports no display.
    pub(crate) fn mint(&self, key: &DisplayKey) -> Option<DisplayId> {
        match self.registry.mint(key) {
            Ok(id) => Some(id),
            Err(error) => {
                tracing::warn!(%error, "an output is left out of the display snapshot");
                None
            }
        }
    }

    /// Record that the displays may have changed. One atomic addition, so a
    /// window procedure, a notification block or a foreign thread may call it
    /// at any point; the next `snapshot_with` samples
    /// again.
    #[cfg(any(native_loop, test))]
    pub(crate) fn invalidate(&self) {
        self.changes
            .fetch_add(1, std::sync::atomic::Ordering::Release);
    }

    /// The last published snapshot, without reading the OS.
    #[cfg(any(windows, apple_host, target_os = "android", test))]
    pub(crate) fn published(&self) -> DisplaySnapshot {
        self.last.lock().snapshot.clone()
    }

    /// The snapshot: the last published one while nothing has invalidated it,
    /// otherwise the result of `sample` published.
    ///
    /// `sample` runs with no lock held, so it may call the OS and mint ids. A
    /// sample that fails, or whose result cannot be published, leaves the
    /// source stale and the last snapshot published. One that a newer sample
    /// overtook (taken on another thread, or by a message the OS delivered
    /// during the read) is dropped, and the newer one's snapshot answered.
    ///
    /// # Errors
    /// What `sample` fails with, or [`PlatformError::Displays`] when the
    /// revision space is used up.
    #[cfg(any(apple_host, target_arch = "wasm32", test))]
    pub(crate) fn snapshot_with(
        &self,
        sample: impl FnOnce() -> Result<Vec<DisplayDescription>, PlatformError>,
    ) -> Result<DisplaySnapshot, PlatformError> {
        self.snapshot_with_aux(|| sample().map(|displays| (displays, ())), |()| {})
    }

    /// As `snapshot_with`, for a sample that also yields
    /// data a reader resolves against the snapshot (Windows' monitor handles).
    /// `commit` receives that data only after the snapshot it belongs to is
    /// published, so a reader on another thread never sees data for displays
    /// the published snapshot lacks, and before any newer sample is published,
    /// so the data left is the newest snapshot's. A sample that fails, cannot be
    /// published or was overtaken commits nothing.
    ///
    /// # Errors
    /// As `snapshot_with`.
    #[cfg(any(native_loop, test))]
    pub(crate) fn snapshot_with_aux<T>(
        &self,
        sample: impl FnOnce() -> Result<(Vec<DisplayDescription>, T), PlatformError>,
        commit: impl FnOnce(T),
    ) -> Result<DisplaySnapshot, PlatformError> {
        // Read before the OS is: a change counted after this is not answered
        // by the sample.
        let answers = self.changes.load(std::sync::atomic::Ordering::Acquire);
        {
            let last = self.last.lock();
            if last.answers >= answers {
                return Ok(last.snapshot.clone());
            }
        }
        let (displays, aux) = sample()?;
        let _publishing = self.publishing.lock();
        let snapshot = {
            let mut last = self.last.lock();
            if last.answers >= answers {
                return Ok(last.snapshot.clone());
            }
            let snapshot = last.succeed(displays)?;
            last.answers = answers;
            snapshot
        };
        commit(aux);
        Ok(snapshot)
    }

    /// Note that a display the published snapshot lacks was asked for (a window
    /// on a monitor plugged in since the last sample). The first miss of
    /// `handle` in a snapshot revision invalidates the snapshot; the same miss
    /// again, however often it repeats, costs nothing until the revision
    /// changes.
    #[cfg(any(windows, wayland_host, apple_host, test))]
    pub(crate) fn note_miss(&self, handle: u64) {
        self.note_miss_with(handle, || {});
    }

    /// As [`note_miss`](Self::note_miss), and `wake` runs when this miss is the
    /// first of its handle in the revision, after the source was invalidated.
    /// A backend whose owner would otherwise sleep until something else wakes
    /// it passes the call that asks for an owner turn, so the sample the miss
    /// owes is not left waiting; a backend with OS change notifications that
    /// already wake the owner uses `note_miss`.
    #[cfg(any(misses_displays, test))]
    pub(crate) fn note_miss_with(&self, handle: u64, wake: impl FnOnce()) {
        let revision = self.last.lock().snapshot.revision().get();
        let first = self.misses.lock().first_miss(handle, revision);
        if first {
            self.invalidate();
            wake();
        }
    }
}

#[cfg(any(native_loop, test))]
impl PublishedSnapshot {
    /// Publish `displays`: the snapshot held when nothing differs, otherwise
    /// the next revision.
    fn succeed(
        &mut self,
        displays: Vec<DisplayDescription>,
    ) -> Result<DisplaySnapshot, PlatformError> {
        let next = self
            .snapshot
            .successor(displays)
            .map_err(|error| PlatformError::Displays {
                message: error.to_string(),
            })?;
        self.snapshot = next.clone();
        Ok(next)
    }
}

/// Remembers which display handles missed in the current snapshot revision, so
/// windows on displays the snapshot omits ask for one fresh sample per handle
/// and revision rather than one per owner wake, however many such displays
/// there are.
#[cfg(any(misses_displays, test))]
#[derive(Debug, Default)]
struct MissLedger {
    revision: u64,
    missed: Vec<u64>,
}

#[cfg(any(misses_displays, test))]
impl MissLedger {
    /// Whether this miss is the first of `handle` in snapshot `revision`.
    fn first_miss(&mut self, handle: u64, revision: u64) -> bool {
        if revision != self.revision {
            self.revision = revision;
            self.missed.clear();
        }
        if self.missed.contains(&handle) {
            return false;
        }
        self.missed.push(handle);
        true
    }
}

/// The table of the refresh period, which every display source is held to:
/// one display's cadence, as each platform reports it and read by that
/// platform's own source, is the row's period, and a value that describes no
/// cadence is no period anywhere.
#[cfg(test)]
mod mapping {
    use std::time::Duration;

    use flui_foundation::geometry::{Bounds, Point, Size};
    use flui_platform::{DisplayKey, DisplayRegistry, RefreshPeriod};

    use super::{MeasuredPeriod, outside_band};
    use crate::display::android::sample::RawDisplay;
    use crate::display::apple::link_rate::LinkPeriod;
    use crate::display::apple::screen_cadence::{self, Panel, PowerMode};
    use crate::display::linux::wayland_model::{
        OutputEvent, PanelStance, PanelStripes, WaylandOutputs,
    };
    use crate::display::linux::x11_model::{
        RandrCrtc, RandrMode, RandrMonitor, RandrOutput, RandrState,
    };
    use crate::display::web::refresh_estimate::RefreshEstimator;
    use crate::display::windows::sample::display_period;

    /// One display's cadence as each platform reports it.
    struct Cadence {
        case: &'static str,
        /// Hertz: Android's `Display.Mode`, a CoreGraphics display mode.
        hertz: f64,
        /// Windows' `DISPLAYCONFIG_RATIONAL`; `None` where no `u32` pair says it.
        ratio: Option<(u32, u32)>,
        /// Millihertz: Wayland's `wl_output.mode`, a RandR mode's rate.
        millihertz: Option<i32>,
        /// Seconds between frames: a display link's tick, a browser's frames.
        interval: f64,
        /// The period, in nanoseconds; `None` for no cadence.
        period: Option<u64>,
    }

    const CADENCES: [Cadence; 11] = [
        Cadence {
            case: "60 Hz",
            hertz: 60.0,
            ratio: Some((60, 1)),
            millihertz: Some(60_000),
            interval: 1.0 / 60.0,
            period: Some(16_666_667),
        },
        Cadence {
            case: "59.94 Hz",
            hertz: 59.94,
            ratio: Some((60_000, 1001)),
            millihertz: Some(59_940),
            interval: 1001.0 / 60_000.0,
            period: Some(16_683_333),
        },
        Cadence {
            case: "120 Hz",
            hertz: 120.0,
            ratio: Some((120, 1)),
            millihertz: Some(120_000),
            interval: 1.0 / 120.0,
            period: Some(8_333_333),
        },
        Cadence {
            case: "1 kHz, the fastest cadence",
            hertz: 1000.0,
            ratio: Some((1000, 1)),
            millihertz: Some(1_000_000),
            interval: 0.001,
            period: Some(1_000_000),
        },
        Cadence {
            case: "1 Hz, the slowest cadence",
            hertz: 1.0,
            ratio: Some((1, 1)),
            millihertz: Some(1000),
            interval: 1.0,
            period: Some(1_000_000_000),
        },
        Cadence {
            case: "faster than 1 kHz",
            hertz: 5000.0,
            ratio: Some((5000, 1)),
            millihertz: Some(5_000_000),
            interval: 0.0002,
            period: None,
        },
        Cadence {
            case: "slower than 1 Hz",
            hertz: 0.5,
            ratio: Some((1, 2)),
            millihertz: Some(500),
            interval: 2.0,
            period: None,
        },
        Cadence {
            case: "nothing reported",
            hertz: 0.0,
            ratio: Some((0, 0)),
            millihertz: Some(0),
            interval: 0.0,
            period: None,
        },
        Cadence {
            case: "negative",
            hertz: -60.0,
            ratio: None,
            millihertz: Some(-60_000),
            interval: -1.0 / 60.0,
            period: None,
        },
        Cadence {
            case: "not a number",
            hertz: f64::NAN,
            ratio: None,
            millihertz: None,
            interval: f64::NAN,
            period: None,
        },
        Cadence {
            case: "infinite",
            hertz: f64::INFINITY,
            ratio: None,
            millihertz: None,
            interval: f64::INFINITY,
            period: None,
        },
    ];

    /// The period an Android display sample reporting `hertz` publishes.
    fn android(hertz: f64) -> Option<RefreshPeriod> {
        let id = DisplayRegistry::new()
            .mint(&DisplayKey::AndroidId(0))
            .expect("BUG: a fresh registry mints an id");
        let display = RawDisplay {
            display_id: 0,
            name: "Built-in".into(),
            width: 1080,
            height: 2400,
            density_dpi: 420,
            refresh_hz: hertz as f32,
            max_refresh_hz: None,
            color: Err(flui_platform::CapabilityAbsence::NOT_ON_THIS_DEVICE),
        };
        display
            .info(id, flui_foundation::geometry::DevicePixelRatio::ONE)
            .expect("BUG: the sample has a size")
            .refresh_period
    }

    /// The period of a Wayland output whose current mode reports
    /// `millihertz`.
    fn wayland(millihertz: i32) -> Option<RefreshPeriod> {
        const GLOBAL: u32 = 7;
        let mut outputs = WaylandOutputs::default();
        outputs.add(GLOBAL);
        for event in [
            OutputEvent::Geometry {
                x: 0,
                y: 0,
                stance: PanelStance::default(),
                stripes: PanelStripes::Untold,
                make: "Acme".into(),
                model: "Panel".into(),
            },
            OutputEvent::Mode {
                current: true,
                width: 1920,
                height: 1080,
                refresh_millihertz: millihertz,
            },
            OutputEvent::Done,
        ] {
            outputs.apply(GLOBAL, event);
        }
        let views = outputs.views();
        assert_eq!(views.len(), 1, "one output with a usable mode is listed");
        views[0].refresh_period
    }

    /// The period of an X11 monitor whose CRTC runs a mode of `millihertz`:
    /// a dot clock of ten times the rate over 100 x 100 totals.
    fn randr(millihertz: u32) -> Option<RefreshPeriod> {
        let dot_clock = millihertz
            .checked_mul(10)
            .expect("BUG: a row's rate fits a RandR dot clock");
        let state = RandrState {
            monitors: vec![RandrMonitor {
                name: "DP-1".into(),
                is_primary: true,
                bounds: Bounds::new(Point::new(0, 0), Size::new(1920, 1080)),
                outputs: vec![1],
            }],
            outputs: vec![RandrOutput {
                id: 1,
                crtc: 101,
                name: "DP-1".into(),
                edid: None,
            }],
            crtcs: vec![RandrCrtc {
                id: 101,
                mode: 10,
                rotation: 1,
                size: (100, 100),
            }],
            modes: vec![RandrMode {
                id: 10,
                dot_clock,
                htotal: 100,
                vtotal: 100,
                size: (100, 100),
                interlace: false,
                double_scan: false,
            }],
            scale_factor: None,
            stripes: Err(flui_platform::CapabilityAbsence::NOT_ON_THIS_DEVICE),
            work_area: None,
        };
        let views = state.views();
        assert_eq!(views.len(), 1, "the monitor is listed");
        views[0].refresh_period
    }

    /// The period of a macOS screen whose current mode reports `hertz`, on a
    /// display no link names a period for.
    fn macos(hertz: f64) -> Option<RefreshPeriod> {
        screen_cadence::refresh_period(Some(hertz), || None, Panel::External, PowerMode::Normal)
    }

    /// The period a display link measuring ticks `interval` apart publishes.
    fn display_link(interval: f64) -> Option<RefreshPeriod> {
        LinkPeriod::default().observe(interval)
    }

    /// The period a browser estimates from frames `interval` apart, after a
    /// window of them.
    fn browser(interval: f64) -> Option<RefreshPeriod> {
        let mut estimator = RefreshEstimator::new();
        let millis = interval * 1000.0;
        for frame in 0..=30_u32 {
            let _ = estimator.frame(1000.0 + f64::from(frame) * millis);
        }
        estimator.published()
    }

    #[test]
    fn every_display_source_reads_a_cadence_alike() {
        for cadence in CADENCES {
            let case = cadence.case;
            let periods = [
                ("Android", Some(android(cadence.hertz))),
                ("macOS", Some(macos(cadence.hertz))),
                (
                    "Windows",
                    cadence.ratio.map(|ratio| display_period(Some(ratio), || 0)),
                ),
                ("Wayland", cadence.millihertz.map(wayland)),
                (
                    "RandR",
                    cadence
                        .millihertz
                        .and_then(|millihertz| u32::try_from(millihertz).ok())
                        .map(randr),
                ),
                ("display link", Some(display_link(cadence.interval))),
                ("browser", Some(browser(cadence.interval))),
            ];
            for (source, period) in periods {
                // A source that cannot say this value has no row to hold.
                let Some(period) = period else {
                    continue;
                };
                match (period.map(RefreshPeriod::get), cadence.period) {
                    (None, None) => {}
                    (Some(period), Some(nanos)) => assert!(
                        period.abs_diff(Duration::from_nanos(nanos)) <= Duration::from_micros(1),
                        "{source}: {case} is {period:?}"
                    ),
                    (period, nanos) => {
                        panic!("{source}: {case} is {period:?}, the row says {nanos:?} ns")
                    }
                }
            }
        }
    }

    /// The period of every common panel rate CoreGraphics reports, through
    /// the macOS source's rule, stays the one the AppKit backend reported
    /// before the display snapshot (`1 / hz`), to the nanosecond.
    #[test]
    fn macos_shim_keeps_the_period_it_reports_today() {
        for millihertz in [
            24_000, 30_000, 48_000, 50_000, 59_940, 60_000, 75_000, 90_000, 100_000, 119_880,
            120_000, 144_000, 165_000, 240_000, 360_000,
        ] {
            let hz = f64::from(millihertz) / 1000.0;
            let period = macos(hz).map(RefreshPeriod::get);
            let before = Duration::from_secs_f64(1.0 / hz);
            assert!(
                period.is_some_and(|period| period.abs_diff(before) <= Duration::from_nanos(1)),
                "macOS {hz} Hz: {period:?}, before the snapshot {before:?}"
            );
        }
    }

    /// The publisher both measurers share: the first measurement publishes, a
    /// later one only outside the band around what is published, and a
    /// forgotten period is unknown again.
    #[test]
    fn a_measured_period_is_published_outside_its_band() {
        let hz =
            |hertz| RefreshPeriod::from_hz(hertz).expect("BUG: a test rate describes a cadence");
        let mut measured = MeasuredPeriod::default();
        assert_eq!(
            measured.offer(hz(60.0), 0.05),
            Some(hz(60.0)),
            "the first publishes"
        );
        // (measured rate, band, whether it replaces 60 Hz)
        for (hertz, band, replaces) in [
            (60.0, 0.05, false),
            (61.0, 0.05, false),
            (58.0, 0.05, false),
            (61.0, 0.01, true),
            (120.0, 0.03, true),
        ] {
            assert_eq!(
                measured.departs(hz(hertz), band),
                replaces,
                "{hertz} Hz within {band} of 60 Hz"
            );
        }
        assert_eq!(measured.offer(hz(61.0), 0.05), None, "inside the band");
        assert_eq!(measured.published(), Some(hz(60.0)));
        assert_eq!(measured.offer(hz(64.0), 0.05), Some(hz(64.0)), "outside it");
        measured.forget();
        assert_eq!(measured.published(), None);
        assert_eq!(
            measured.offer(hz(64.0), 0.05),
            Some(hz(64.0)),
            "after forgetting"
        );
        assert!(outside_band(1.06, 1.0, 0.05));
        assert!(outside_band(0.94, 1.0, 0.05), "either side");
        assert!(!outside_band(1.04, 1.0, 0.05));
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use flui_foundation::geometry::{Bounds, DevicePixelRatio, Point, Size};
    use flui_platform::{DisplayDescription, DisplayKey};

    use super::{CrossThreadMutex, DisplaySource};
    use crate::error::PlatformError;

    fn one_display(source: &DisplaySource, scale: f64) -> Vec<DisplayDescription> {
        let id = source
            .mint(&DisplayKey::Injected(1))
            .expect("ids are not exhausted");
        let scale = DevicePixelRatio::try_new(scale).expect("a positive ratio");
        let bounds = Bounds::new(Point::new(0, 0), Size::new(1, 1));
        vec![DisplayDescription::from_device(id, "Test", bounds, bounds, scale).expect("a display")]
    }

    /// A source with a counted sample that reads one display.
    fn counted(source: &DisplaySource, samples: &Cell<usize>) {
        source
            .snapshot_with(|| {
                samples.set(samples.get() + 1);
                Ok(one_display(source, 1.0))
            })
            .expect("the sample publishes");
    }

    #[test]
    fn invalidation_during_a_sample_stays_stale() {
        let source = DisplaySource::new();
        let samples = Cell::new(0);
        source
            .snapshot_with(|| {
                samples.set(samples.get() + 1);
                // The OS changes while the screens are being read.
                source.invalidate();
                Ok(one_display(&source, 1.0))
            })
            .expect("the sample publishes");
        counted(&source, &samples);
        assert_eq!(samples.get(), 2, "the next call reads again");
        counted(&source, &samples);
        assert_eq!(samples.get(), 2, "and then the snapshot is kept");
    }

    /// A sample read before a change does not replace the one read after it,
    /// whichever ends first: the older displays would stay published, with
    /// nothing left to ask for another sample.
    #[test]
    fn a_sample_a_newer_one_overtook_is_dropped() {
        let source = DisplaySource::new();
        let committed = CrossThreadMutex::new(Vec::new());
        let sample = |scale: f64, name: &'static str, during: &dyn Fn()| {
            source
                .snapshot_with_aux(
                    || {
                        let displays = one_display(&source, scale);
                        during();
                        Ok((displays, name))
                    },
                    |name| committed.lock().push(name),
                )
                .expect("a snapshot")
        };
        let answered = sample(1.0, "older", &|| {
            // The displays change once the older sample was read, and another
            // caller samples before it is published.
            source.invalidate();
            sample(2.0, "newer", &|| {});
        });
        let scale = |snapshot: flui_platform::DisplaySnapshot| {
            let displays: Vec<f64> = snapshot
                .displays()
                .iter()
                .map(|display| display.scale_factor.get())
                .collect();
            displays
        };
        assert_eq!(scale(answered), [2.0], "the overtaken caller's answer");
        assert_eq!(scale(source.published()), [2.0]);
        assert_eq!(*committed.lock(), ["newer"], "data of a dropped sample");
        assert!(!source.is_stale(), "the newer sample answers the change");
    }

    /// A sample published while an older one still commits its data commits
    /// after it, and its own stays.
    ///
    /// Red-check: publish without waiting for the commit before.
    /// ```diff
    /// src/display/source.rs
    /// -        let _publishing = self.publishing.lock();
    /// ```
    #[test]
    fn the_data_of_the_newest_snapshot_stays() {
        let source = DisplaySource::new();
        let committed = CrossThreadMutex::new(Vec::new());
        let (committing, older_commits) = std::sync::mpsc::channel();
        let (newer, newer_ends) = std::sync::mpsc::channel();
        std::thread::scope(|threads| {
            let (source, committed) = (&source, &committed);
            threads.spawn(move || {
                source.snapshot_with_aux(
                    || Ok((one_display(source, 1.0), ())),
                    |()| {
                        source.invalidate();
                        let _ = committing.send(());
                        let wait = std::time::Duration::from_millis(50);
                        let overtaken = newer_ends.recv_timeout(wait).is_ok();
                        assert!(!overtaken, "published over a commit under way");
                        committed.lock().push("older");
                    },
                )
            });
            older_commits.recv().expect("the older sample commits");
            source
                .snapshot_with_aux(
                    || Ok((one_display(source, 2.0), ())),
                    |()| committed.lock().push("newer"),
                )
                .expect("the newer sample publishes");
            let _ = newer.send(());
        });
        assert_eq!(*committed.lock(), ["older", "newer"]);
    }

    #[test]
    fn a_monitor_resolves_only_once_its_snapshot_is_published() {
        let source = DisplaySource::new();
        let resolvable = CrossThreadMutex::new(Vec::<u32>::new());
        let seen_during_sample = Cell::new(None);
        source
            .snapshot_with_aux(
                || {
                    // A reader on another thread, between the OS read and the
                    // publish, must not find the new monitor.
                    seen_during_sample.set(Some(resolvable.lock().clone()));
                    Ok((one_display(&source, 1.0), vec![42]))
                },
                |monitors| {
                    assert_eq!(
                        source.published().displays().len(),
                        1,
                        "the snapshot is published before its monitors resolve"
                    );
                    *resolvable.lock() = monitors;
                },
            )
            .expect("the sample publishes");
        assert_eq!(seen_during_sample.take(), Some(vec![]));
        assert_eq!(*resolvable.lock(), vec![42]);

        // A sample that cannot be published commits nothing.
        source.invalidate();
        let failed = source.snapshot_with_aux(
            || {
                Err::<(Vec<DisplayDescription>, Vec<u32>), _>(PlatformError::Displays {
                    message: "the OS refused".into(),
                })
            },
            |monitors| *resolvable.lock() = monitors,
        );
        assert!(failed.is_err());
        assert_eq!(*resolvable.lock(), vec![42]);
    }

    #[test]
    fn a_failed_sample_stays_stale() {
        let source = DisplaySource::new();
        let samples = Cell::new(0);
        counted(&source, &samples);
        source.invalidate();
        let failed = source.snapshot_with(|| {
            Err(PlatformError::Displays {
                message: "the OS refused".into(),
            })
        });
        assert!(failed.is_err());
        counted(&source, &samples);
        assert_eq!(samples.get(), 2, "the failure left the source stale");
        counted(&source, &samples);
        assert_eq!(samples.get(), 2);
    }

    #[test]
    fn a_missed_display_resamples_once_per_revision() {
        let source = DisplaySource::new();
        let samples = Cell::new(0);
        counted(&source, &samples);
        source.note_miss(7);
        counted(&source, &samples);
        assert_eq!(samples.get(), 2, "the first miss asks for a sample");
        // The display is still absent from the identical sample: asking again
        // in the same revision must not keep the source stale.
        for _ in 0..5 {
            source.note_miss(7);
            counted(&source, &samples);
        }
        assert_eq!(samples.get(), 2, "a repeated miss costs nothing");
        // A snapshot that changed is a new revision, so the miss may retry.
        source.invalidate();
        source
            .snapshot_with(|| Ok(one_display(&source, 2.0)))
            .expect("the sample publishes");
        source.note_miss(7);
        counted(&source, &samples);
        assert_eq!(samples.get(), 3, "a new revision allows one retry");
    }

    #[test]
    fn a_first_miss_asks_for_an_owner_turn_and_a_repeat_does_not() {
        let source = DisplaySource::new();
        let samples = Cell::new(0);
        counted(&source, &samples);
        let wakes = Cell::new(0);
        let miss = |handle| source.note_miss_with(handle, || wakes.set(wakes.get() + 1));
        miss(7);
        assert_eq!(wakes.get(), 1, "an idle owner must be woken to sample");
        miss(7);
        assert_eq!(wakes.get(), 1, "the same miss in the same revision is free");
        miss(8);
        assert_eq!(wakes.get(), 2, "another handle owes its own sample");
        counted(&source, &samples);
        assert_eq!(samples.get(), 2, "the sample the wake is for");
    }

    #[test]
    fn alternating_misses_resample_once_each() {
        let source = DisplaySource::new();
        let samples = Cell::new(0);
        counted(&source, &samples);
        for handle in [7, 8, 7, 8, 7, 8] {
            source.note_miss(handle);
            counted(&source, &samples);
        }
        assert_eq!(samples.get(), 3, "one initial sample and one per handle");
    }
}
