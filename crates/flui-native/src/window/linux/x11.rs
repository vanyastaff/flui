//! The X11 window: the native X11 host's window.
//!
//! The pure half reads and writes what the X server and the window manager
//! keep of a window, and is checked on every host:
//!
//! - [`mode`]: the window's mode from the two properties a window manager
//!   keeps for it (`WM_STATE`, `_NET_WM_STATE`), and the `_NET_WM_STATE` a
//!   window not mapped yet asks a mode with;
//! - [`support`]: what a window honours, from what the window manager says it
//!   supports (`_NET_SUPPORTING_WM_CHECK`, `_NET_SUPPORTED`): with no window
//!   manager, nothing minimizes, maximizes or enters fullscreen;
//! - [`hints`]: the size limits a window asks in `WM_NORMAL_HINTS`, and the
//!   decorations in `_MOTIF_WM_HINTS`, and the input focus it takes and the
//!   attention it asks for in `WM_HINTS`;
//! - [`client_process`]: the machine and process a window names for a window
//!   manager that ends one that hangs (`WM_CLIENT_MACHINE`, `_NET_WM_PID`);
//! - [`placement`]: the window's outer rectangle from its content and the
//!   frame the window manager put around it, the display it is on, and
//!   logical numbers as the 16-bit coordinates and extents X11 takes;
//! - [`presented`]: which frame each present the server completes showed, and
//!   when;
//! - [`window_presents`]: the frames and presents of a window on their way, by
//!   which its next frame starts and a resize is answered;
//! - [`resize_sync`]: when a window sets the XSync counters a synchronised
//!   resize waits on (`_NET_WM_SYNC_REQUEST`).
//!
//! The live half:
//!
//! - `window` (the native X11 host): [`X11Window`], one window of the
//!   platform's connection, and [`X11Windows`], the platform's windows, which
//!   the loop holds as its `LoopWindows` (`owner::linux::x11`);

pub(crate) mod client_process;
pub(crate) mod presented;
pub(crate) mod resize_sync;
#[cfg(x11_host)]
mod window;
pub(crate) mod window_presents;

#[cfg(x11_host)]
pub(crate) use window::WindowAtoms;
#[cfg(x11_host)]
pub use window::{X11Window, X11Windows};

pub(crate) mod mode {
    //! The mode of an X11 window, from the two properties a window manager keeps
    //! for it.
    //!
    //! The host reads the properties directly, this model reads what they say
    //! (`mode_flags`) and `window::state::mode_of` decides the mode.
    //!
    //! - **`WM_STATE`** (ICCCM) is the window manager's statement of whether the
    //!   window is mapped: normal, iconic (minimized) or withdrawn (not mapped).
    //!   It is the authority for minimized.
    //! - **`_NET_WM_STATE`** (EWMH) is a list of atoms. `_NET_WM_STATE_HIDDEN`
    //!   means the window would not be visible on screen, which a minimized window
    //!   is but so can be one on another desktop; it decides minimized only for a
    //!   window manager that sets no `WM_STATE`. The fullscreen atom and the two
    //!   maximized atoms (one per axis) decide those modes.
    //!
    //! Atoms are numbers the server hands out at run time, so the adapter passes
    //! the numbers it interned in [`NetWmStateAtoms`].

    #![forbid(unsafe_code)]

    use crate::window::state::ModeFlags;

    /// The `_NET_WM_STATE` atoms this model reads, as the server numbered them.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) struct NetWmStateAtoms {
        pub hidden: u32,
        pub maximized_horz: u32,
        pub maximized_vert: u32,
        pub fullscreen: u32,
    }

    /// The `_NET_WM_STATE` entries this model reads, set or not.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub(crate) struct NetWmState {
        pub hidden: bool,
        pub maximized_horz: bool,
        pub maximized_vert: bool,
        pub fullscreen: bool,
    }

    impl NetWmState {
        /// Read the property's atoms; atoms this model does not know are ignored.
        pub(crate) fn from_atoms(atoms: &[u32], known: &NetWmStateAtoms) -> Self {
            Self {
                hidden: atoms.contains(&known.hidden),
                maximized_horz: atoms.contains(&known.maximized_horz),
                maximized_vert: atoms.contains(&known.maximized_vert),
                fullscreen: atoms.contains(&known.fullscreen),
            }
        }
    }

    /// The window manager's statement of whether a window is mapped.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum WmState {
        /// Not mapped.
        Withdrawn,
        /// Mapped.
        Normal,
        /// Mapped as an icon: minimized.
        Iconic,
    }

    impl WmState {
        /// Read the `WM_STATE` property (`state`, `icon window`). Anything but the
        /// three states ICCCM defines (the obsolete zoom state included) is
        /// unknown, not a guess.
        pub(crate) fn from_property(words: &[u32]) -> Option<Self> {
            match words.first()? {
                0 => Some(Self::Withdrawn),
                1 => Some(Self::Normal),
                3 => Some(Self::Iconic),
                _ => None,
            }
        }
    }

    /// What the two properties say of the window, which `window::state::mode_of`
    /// decides the mode from. `wm_state` is `None` when the window manager sets
    /// none.
    ///
    /// `WM_STATE` decides minimized, and `_NET_WM_STATE_HIDDEN` only when it is
    /// missing. A window maximized on one axis only is tiled or snapped, not
    /// maximized.
    pub(crate) fn mode_flags(wm_state: Option<WmState>, net: NetWmState) -> ModeFlags {
        ModeFlags {
            minimized: match wm_state {
                Some(state) => state == WmState::Iconic,
                None => net.hidden,
            },
            fullscreen: net.fullscreen,
            maximized: net.maximized_horz && net.maximized_vert,
        }
    }

    /// The `_NET_WM_STATE` a window not mapped yet holds to be mapped in
    /// `mode`, from the atoms it holds now (`current`): the maximized and
    /// fullscreen atoms replaced, every other kept, as EWMH has a client do for
    /// a window the window manager does not manage yet. `WindowMode::Normal`
    /// clears the mode, and so does `WindowMode::Minimized`, which is no mode
    /// to be mapped in (a window is minimized after it is mapped). `None` when
    /// the property already says so, or for a mode this model does not know:
    /// a write of what is there would still tell every watcher of the window
    /// that something changed.
    pub(crate) fn with_mode(
        current: &[u32],
        mode: flui_platform::WindowMode,
        known: &NetWmStateAtoms,
    ) -> Option<Vec<u32>> {
        use flui_platform::WindowMode;
        let wanted: &[u32] = match mode {
            WindowMode::Normal | WindowMode::Minimized => &[],
            WindowMode::Maximized => &[known.maximized_horz, known.maximized_vert],
            WindowMode::Fullscreen => &[known.fullscreen],
            _ => return None,
        };
        let mode_atoms = [known.maximized_horz, known.maximized_vert, known.fullscreen];
        let mut atoms = current.to_vec();
        atoms.retain(|atom| !mode_atoms.contains(atom));
        atoms.extend_from_slice(wanted);
        (atoms != current).then_some(atoms)
    }

    /// The `_NET_WM_STATE` atoms a window's level is kept by, as the server
    /// numbered them.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) struct LevelAtoms {
        /// `_NET_WM_STATE_ABOVE`.
        pub above: u32,
        /// `_NET_WM_STATE_BELOW`.
        pub below: u32,
    }

    /// The level `_NET_WM_STATE`'s `atoms` keep a window at: above the
    /// others, below them, or neither. A property that names both says
    /// neither, as EWMH leaves that pair to no window manager.
    pub(crate) fn level_of(atoms: &[u32], known: &LevelAtoms) -> flui_platform::WindowLevel {
        use flui_platform::WindowLevel;
        match (atoms.contains(&known.above), atoms.contains(&known.below)) {
            (true, false) => WindowLevel::AlwaysOnTop,
            (false, true) => WindowLevel::AlwaysOnBottom,
            _ => WindowLevel::Normal,
        }
    }

    /// The `_NET_WM_STATE` a window not mapped yet holds to be mapped at
    /// `level`, from the atoms it holds now (`current`): the level atoms
    /// replaced, every other kept, as [`with_mode`] does for the mode.
    /// `None` when the property already says so.
    pub(crate) fn with_level(
        current: &[u32],
        level: flui_platform::WindowLevel,
        known: &LevelAtoms,
    ) -> Option<Vec<u32>> {
        use flui_platform::WindowLevel;
        let wanted: &[u32] = match level {
            WindowLevel::Normal => &[],
            WindowLevel::AlwaysOnTop => &[known.above],
            WindowLevel::AlwaysOnBottom => &[known.below],
        };
        let mut atoms = current.to_vec();
        atoms.retain(|atom| *atom != known.above && *atom != known.below);
        atoms.extend_from_slice(wanted);
        (atoms != current).then_some(atoms)
    }

    #[cfg(test)]
    mod tests {
        use flui_platform::WindowMode;

        use super::*;
        use crate::window::state::mode_of;

        const KNOWN: NetWmStateAtoms = NetWmStateAtoms {
            hidden: 301,
            maximized_horz: 302,
            maximized_vert: 303,
            fullscreen: 304,
        };

        /// An atom of some other state (`_NET_WM_STATE_FOCUSED`, `…_ABOVE`, …).
        const OTHER: u32 = 999;

        #[test]
        fn x11_window_state_parse() {
            use WindowMode::{Fullscreen, Maximized, Minimized, Normal};
            use WmState::{Iconic, Normal as Mapped, Withdrawn};

            // (case, `WM_STATE`, `_NET_WM_STATE` atoms, mode)
            let table: &[(&str, Option<WmState>, &[u32], WindowMode)] = &[
                ("no properties at all", None, &[], Normal),
                ("mapped, no state atoms", Some(Mapped), &[], Normal),
                (
                    "only atoms this model ignores",
                    Some(Mapped),
                    &[OTHER],
                    Normal,
                ),
                (
                    "maximized on both axes",
                    Some(Mapped),
                    &[302, 303],
                    Maximized,
                ),
                (
                    "maximized, atoms in the other order",
                    Some(Mapped),
                    &[303, OTHER, 302],
                    Maximized,
                ),
                ("maximized, no WM_STATE", None, &[302, 303], Maximized),
                ("horizontal only is tiled", Some(Mapped), &[302], Normal),
                ("vertical only is tiled", Some(Mapped), &[303], Normal),
                ("fullscreen", Some(Mapped), &[304], Fullscreen),
                (
                    "fullscreen beats maximized",
                    Some(Mapped),
                    &[302, 303, 304],
                    Fullscreen,
                ),
                ("iconic is minimized", Some(Iconic), &[301], Minimized),
                (
                    "iconic without the hidden atom",
                    Some(Iconic),
                    &[],
                    Minimized,
                ),
                (
                    "minimized beats fullscreen",
                    Some(Iconic),
                    &[304],
                    Minimized,
                ),
                (
                    "minimized beats maximized",
                    Some(Iconic),
                    &[302, 303],
                    Minimized,
                ),
                (
                    "hidden without WM_STATE is minimized",
                    None,
                    &[301],
                    Minimized,
                ),
                (
                    "hidden on another desktop stays mapped",
                    Some(Mapped),
                    &[301],
                    Normal,
                ),
                (
                    "hidden and maximized, mapped",
                    Some(Mapped),
                    &[301, 302, 303],
                    Maximized,
                ),
                (
                    "withdrawn is not minimized",
                    Some(Withdrawn),
                    &[301],
                    Normal,
                ),
                (
                    "withdrawn keeps its maximized state",
                    Some(Withdrawn),
                    &[302, 303],
                    Maximized,
                ),
            ];
            for (case, wm_state, atoms, expected) in table {
                let net = NetWmState::from_atoms(atoms, &KNOWN);
                assert_eq!(mode_of(mode_flags(*wm_state, net)), *expected, "{case}");
            }
        }

        #[test]
        fn net_wm_state_reads_only_known_atoms() {
            assert_eq!(NetWmState::from_atoms(&[], &KNOWN), NetWmState::default());
            assert_eq!(
                NetWmState::from_atoms(&[OTHER, 0, u32::MAX], &KNOWN),
                NetWmState::default()
            );
            assert_eq!(
                NetWmState::from_atoms(&[304, 301, 301], &KNOWN),
                NetWmState {
                    hidden: true,
                    fullscreen: true,
                    ..NetWmState::default()
                }
            );
        }

        #[test]
        fn wm_state_property_words() {
            // (case, property words, state)
            let table: &[(&str, &[u32], Option<WmState>)] = &[
                ("withdrawn", &[0, 0], Some(WmState::Withdrawn)),
                ("normal", &[1, 0], Some(WmState::Normal)),
                ("iconic", &[3, 0x0040_0001], Some(WmState::Iconic)),
                ("state word alone", &[3], Some(WmState::Iconic)),
                ("obsolete zoom state", &[2, 0], None),
                ("unknown state", &[7, 0], None),
                ("huge state", &[u32::MAX, 0], None),
                ("empty property", &[], None),
            ];
            for (case, words, expected) in table {
                assert_eq!(WmState::from_property(words), *expected, "{case}");
            }
        }

        /// A window not mapped yet asks for its mode in `_NET_WM_STATE`: the
        /// mode atoms are replaced, the others kept, and a property that
        /// already says so is not written again.
        #[test]
        fn an_unmapped_window_asks_its_mode_in_its_state_property() {
            use WindowMode::{Fullscreen, Maximized, Minimized, Normal};

            /// A case, the atoms held, the mode, the atoms written.
            type Row = (
                &'static str,
                &'static [u32],
                WindowMode,
                Option<&'static [u32]>,
            );

            let table: &[Row] = &[
                ("maximized from nothing", &[], Maximized, Some(&[302, 303])),
                ("fullscreen from nothing", &[], Fullscreen, Some(&[304])),
                ("normal from nothing", &[], Normal, None),
                ("minimized is no mode to map in", &[], Minimized, None),
                ("maximized again", &[302, 303], Maximized, None),
                (
                    "maximized, atoms in the other order",
                    &[303, 302],
                    Maximized,
                    Some(&[302, 303]),
                ),
                (
                    "fullscreen replaces maximized",
                    &[302, 303],
                    Fullscreen,
                    Some(&[304]),
                ),
                ("normal clears fullscreen", &[304], Normal, Some(&[])),
                (
                    "minimized clears maximized",
                    &[302, 303],
                    Minimized,
                    Some(&[]),
                ),
                (
                    "another state is kept",
                    &[OTHER, 304],
                    Maximized,
                    Some(&[OTHER, 302, 303]),
                ),
                ("only another state, normal", &[OTHER], Normal, None),
            ];
            for (case, current, mode, expected) in table {
                assert_eq!(
                    with_mode(current, *mode, &KNOWN).as_deref(),
                    *expected,
                    "{case}"
                );
            }
        }

        const LEVELS: LevelAtoms = LevelAtoms {
            above: 305,
            below: 306,
        };

        /// A window's level is what `_NET_WM_STATE` keeps it at, and a window
        /// not mapped yet asks for its level there: the level atoms are
        /// replaced, the mode's and the others kept, and a property that
        /// already says so is not written again.
        #[test]
        fn a_window_is_kept_at_the_level_its_state_property_names() {
            use flui_platform::WindowLevel::{AlwaysOnBottom, AlwaysOnTop, Normal};

            // (case, atoms held, level read)
            let read: &[(&str, &[u32], flui_platform::WindowLevel)] = &[
                ("no atoms", &[], Normal),
                ("above", &[OTHER, 305], AlwaysOnTop),
                ("below", &[306, 302, 303], AlwaysOnBottom),
                ("both is neither", &[305, 306], Normal),
                ("only other states", &[OTHER, 304], Normal),
            ];
            for (case, atoms, expected) in read {
                assert_eq!(level_of(atoms, &LEVELS), *expected, "{case}");
            }

            /// A case, the atoms held, the level, the atoms written.
            type Row = (
                &'static str,
                &'static [u32],
                flui_platform::WindowLevel,
                Option<&'static [u32]>,
            );
            let written: &[Row] = &[
                ("above from nothing", &[], AlwaysOnTop, Some(&[305])),
                ("below replaces above", &[305], AlwaysOnBottom, Some(&[306])),
                ("normal clears below", &[306], Normal, Some(&[])),
                ("normal from nothing", &[], Normal, None),
                ("above again", &[305], AlwaysOnTop, None),
                (
                    "the mode and other states are kept",
                    &[302, 303, OTHER, 306],
                    AlwaysOnTop,
                    Some(&[302, 303, OTHER, 305]),
                ),
            ];
            for (case, current, level, expected) in written {
                assert_eq!(
                    with_level(current, *level, &LEVELS).as_deref(),
                    *expected,
                    "{case}"
                );
            }
        }
    }
}

pub(crate) mod support {
    //! What an X11 window honours, from what the window manager says it
    //! supports.
    //!
    //! A window manager announces itself with `_NET_SUPPORTING_WM_CHECK` on the
    //! root window and lists the EWMH hints it understands in
    //! `_NET_SUPPORTED`. With none, a request to minimize, maximize or enter
    //! fullscreen reaches nobody, and nothing says a window is minimized: X11
    //! has the request, this session lacks what answers it, so those
    //! capabilities are unavailable on this device. A window manager that does
    //! not list a hint leaves that hint's command unavailable the same way.
    //! Placing, sizing, showing, hiding and focusing a window the server does
    //! itself. X11 takes no frame-rate request and draws no material behind a
    //! window.

    #![forbid(unsafe_code)]

    use flui_platform::{Availability, CapabilityAbsence, WindowCapabilities, WindowCapability};

    /// The `_NET_SUPPORTED` atoms this model reads, as the server numbered
    /// them.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) struct SupportAtoms {
        pub maximized_horz: u32,
        pub maximized_vert: u32,
        pub fullscreen: u32,
        pub moveresize: u32,
        pub above: u32,
        pub below: u32,
    }

    /// Which window manager runs on the screen.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub(crate) enum WindowManager {
        /// None runs: none owns the screen's `WM_S<n>` selection or answers
        /// `_NET_SUPPORTING_WM_CHECK`, or the one that did is gone.
        #[default]
        Absent,
        /// One owns the screen's `WM_S<n>` selection (ICCCM §2.8) and answers
        /// no `_NET_SUPPORTING_WM_CHECK`: it keeps `WM_STATE` on the windows
        /// it manages and iconifies them (ICCCM §4.1.3.1, §4.1.4), and nothing
        /// of EWMH is known of it.
        Icccm,
        /// One answers `_NET_SUPPORTING_WM_CHECK` (EWMH): what it lists in
        /// `_NET_SUPPORTED`, its `_NET_ACTIVE_WINDOW` and the frames it
        /// writes in `_NET_FRAME_EXTENTS` stand too.
        Extended,
    }

    /// What the window manager supports, as the root window and the screen's
    /// selection say.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub(crate) struct WindowManagerSupport {
        pub manager: WindowManager,
        /// It maximizes a window on both axes.
        pub maximizes: bool,
        /// It puts a window in fullscreen.
        pub fullscreen: bool,
        /// It moves and resizes a window from a press on a title bar or a
        /// border the application draws (`_NET_WM_MOVERESIZE`).
        pub moves_and_resizes: bool,
        /// It keeps a window above the others (`_NET_WM_STATE_ABOVE`).
        pub above: bool,
        /// It keeps a window below the others (`_NET_WM_STATE_BELOW`).
        pub below: bool,
        /// A compositing manager owns the screen's `_NET_WM_CM_S<n>`
        /// selection (EWMH): it redirects the windows, and the server reads
        /// every redirected window unobscured, so a covering is not told.
        pub composited: bool,
        /// The server's completions of the GPU driver's presents name the
        /// windows' frames (`presented`): the driver presents through the
        /// Present extension and numbers a swap chain's presents from 1. Not
        /// known, and so not said, before a window reported a frame shown.
        pub names_presents: bool,
    }

    impl WindowManagerSupport {
        /// This support with a compositing manager running (`composited`) or
        /// not.
        #[must_use]
        pub(crate) fn with_compositing(self, composited: bool) -> Self {
            Self { composited, ..self }
        }

        /// This support with the driver's presents naming the frames they
        /// show (`names_presents`) or not.
        #[must_use]
        pub(crate) fn with_presents(self, names_presents: bool) -> Self {
            Self {
                names_presents,
                ..self
            }
        }

        /// The support of `manager`, which lists `supported` in
        /// `_NET_SUPPORTED`. A list says something only of a window manager
        /// that answers `_NET_SUPPORTING_WM_CHECK`: one left by a window
        /// manager that quit, or written where none answers, says nothing.
        pub(crate) fn read(
            manager: WindowManager,
            supported: &[u32],
            atoms: &SupportAtoms,
        ) -> Self {
            let lists = |atom: u32| manager == WindowManager::Extended && supported.contains(&atom);
            Self {
                manager,
                maximizes: lists(atoms.maximized_horz) && lists(atoms.maximized_vert),
                fullscreen: lists(atoms.fullscreen),
                moves_and_resizes: lists(atoms.moveresize),
                above: lists(atoms.above),
                below: lists(atoms.below),
                composited: false,
                names_presents: false,
            }
        }

        /// A window manager runs, of either kind.
        pub(crate) fn managed(self) -> bool {
            self.manager != WindowManager::Absent
        }

        /// The window manager speaks EWMH: it is asked for the focus with
        /// `_NET_ACTIVE_WINDOW`, and says which window is active there. The
        /// host's window alone asks.
        #[cfg(x11_host)]
        pub(crate) fn extended(self) -> bool {
            self.manager == WindowManager::Extended
        }

        /// What the properties a window manager keeps on a window say
        /// (`written`: its mode in `WM_STATE` and `_NET_WM_STATE`, its frame
        /// in `_NET_FRAME_EXTENTS`), which stands only while a window manager
        /// runs. One that was killed or crashed leaves them on the windows it
        /// managed, and the server maps those again as its connection closes,
        /// so without a window manager they are a dead one's and say nothing:
        /// the window is in normal mode and has no frame. A window manager
        /// that answers no `_NET_SUPPORTING_WM_CHECK` still runs: what it
        /// wrote stands.
        pub(crate) fn kept<T: Default>(self, written: T) -> T {
            if self.managed() {
                written
            } else {
                T::default()
            }
        }
    }

    /// What an X11 window honours under `support`. A title bar of the
    /// application's is a window without decorations that the window manager
    /// moves and resizes at the window's request (ADR-0286 §10), so it needs a
    /// window manager that takes `_NET_WM_MOVERESIZE`.
    pub(crate) fn capabilities(support: WindowManagerSupport) -> WindowCapabilities {
        use WindowCapability::{Absent, Native};

        // What the window manager answers for, where one runs and lists it.
        let from_the_window_manager = |supported: bool| {
            if supported {
                Native
            } else {
                Absent(CapabilityAbsence::NOT_ON_THIS_DEVICE)
            }
        };
        // Each capability the window has is named, so one the contract gains
        // is absent here until this host carries it out. What stays as
        // `NONE` has it is the platform's: a material behind the window, the
        // keyboard's geometry and system gesture edges (X11 has no on-screen
        // keyboard protocol and no such edges), and a refresh-rate request.
        let mut capabilities = WindowCapabilities::NONE.into_parts();
        capabilities.sets_title = Native;
        // A property the window manager and the panel read, as the title is.
        capabilities.sets_icon = Native;
        capabilities.sets_position = Native;
        capabilities.sets_size = Native;
        capabilities.sets_constraints = Native;
        capabilities.sets_resizable = Native;
        capabilities.sets_frame = Native;
        capabilities.hides = Native;
        capabilities.shows = Native;
        capabilities.activates = Native;
        capabilities.closes = Native;
        capabilities.observes_position = Availability::Native;
        capabilities.places_at_open = Availability::Native;
        // The server tells a covering (`VisibilityNotify`), except of a window a
        // compositing manager redirects, which it reads unobscured.
        capabilities.reports_occlusion = if support.composited {
            Absent(CapabilityAbsence::NOT_ON_THIS_DEVICE)
        } else {
            Native
        };
        // The server says when it showed a present. A redirected window's is
        // copied into the window's picture then, which the compositing
        // manager puts on the screen at its next pass.
        capabilities.reports_presentation = match (support.names_presents, support.composited) {
            (false, _) => Absent(CapabilityAbsence::NOT_ON_THIS_DEVICE),
            (true, false) => Native,
            (true, true) => WindowCapability::Emulated,
        };
        capabilities.app_title_bar = from_the_window_manager(support.moves_and_resizes);
        capabilities.minimizes = from_the_window_manager(support.managed());
        capabilities.observes_minimized = if support.managed() {
            Availability::Native
        } else {
            Availability::Unavailable
        };
        capabilities.maximizes = from_the_window_manager(support.maximizes);
        capabilities.enters_fullscreen = from_the_window_manager(support.fullscreen);
        // A grab is the server's (`GrabPointer`, confined to the window); a
        // lock is that grab with a blank cursor, the pointer put back where
        // it was locked, and its motion read from XInput 2's raw events.
        capabilities.confines_cursor = Native;
        capabilities.locks_cursor = Native;
        // The levels are `_NET_WM_STATE_ABOVE` and `_NET_WM_STATE_BELOW`, which
        // a window manager that lists them keeps; the resize steps and the
        // proportion are `WM_NORMAL_HINTS`, which any window manager holds.
        capabilities.keeps_on_top = from_the_window_manager(support.above);
        capabilities.keeps_on_bottom = from_the_window_manager(support.below);
        capabilities.sets_resize_increments = from_the_window_manager(support.managed());
        capabilities.sets_aspect_ratio = from_the_window_manager(support.managed());
        // `UrgencyHint` is of the ICCCM, which any window manager speaks. The
        // protocol keeps no window out of what a client reads of the root.
        capabilities.requests_attention = from_the_window_manager(support.managed());
        // The server's saver suspended, and the desktop's session asked.
        capabilities.keeps_screen_on = WindowCapability::Emulated;
        // Override-redirect windows, which need no window manager.
        capabilities.popups = Native;
        // A Render picture made into a cursor.
        capabilities.cursor_image = Availability::Native;
        capabilities.into_capabilities()
    }

    #[cfg(test)]
    mod tests {
        use flui_platform::{
            AdmissionError, CapabilityParts, UnsupportedReason, WindowCommand, WindowMaterial,
            WindowMode,
        };

        use super::*;
        use crate::window::capabilities::CapabilityReading as _;

        const ATOMS: SupportAtoms = SupportAtoms {
            maximized_horz: 302,
            maximized_vert: 303,
            fullscreen: 304,
            moveresize: 305,
            above: 306,
            below: 307,
        };

        /// What a window manager lists decides what a window honours: with no
        /// window manager, or one that does not list a hint, the command is
        /// refused as missing on this device; what the server does itself is
        /// always honoured; the material and the frame-rate hint never are, and a
        /// title bar of the application's only where `_NET_WM_MOVERESIZE` is.
        #[test]
        fn what_the_window_manager_supports_is_what_a_window_honours() {
            use Availability::{Native, Unavailable};
            use WindowManager::{Absent, Extended, Icccm};

            // (case, the window manager, `_NET_SUPPORTED`, [minimizes,
            //  maximizes, enters fullscreen, observes minimized])
            let table: &[(&str, WindowManager, &[u32], [Availability; 4])] = &[
                (
                    "no window manager",
                    Absent,
                    &[],
                    [Unavailable, Unavailable, Unavailable, Unavailable],
                ),
                (
                    "a list left by a window manager that quit",
                    Absent,
                    &[302, 303, 304],
                    [Unavailable, Unavailable, Unavailable, Unavailable],
                ),
                (
                    "an ICCCM window manager, which iconifies",
                    Icccm,
                    &[],
                    [Native, Unavailable, Unavailable, Native],
                ),
                (
                    "a list where no window manager answers the check",
                    Icccm,
                    &[302, 303, 304, 305, 306, 307],
                    [Native, Unavailable, Unavailable, Native],
                ),
                (
                    "a window manager that lists nothing",
                    Extended,
                    &[],
                    [Native, Unavailable, Unavailable, Native],
                ),
                (
                    "maximized on one axis only",
                    Extended,
                    &[302],
                    [Native, Unavailable, Unavailable, Native],
                ),
                (
                    "both axes",
                    Extended,
                    &[303, 302],
                    [Native, Native, Unavailable, Native],
                ),
                (
                    "everything",
                    Extended,
                    &[302, 303, 304, 305, 306, 307, 999],
                    [Native, Native, Native, Native],
                ),
            ];
            for (case, manager, supported, [minimizes, maximizes, fullscreen, observes]) in table {
                let support = WindowManagerSupport::read(*manager, supported, &ATOMS);

                let honoured = capabilities(support);
                assert_eq!(
                    honoured.minimizes().availability(),
                    *minimizes,
                    "{case}: minimizes"
                );
                assert_eq!(
                    honoured.maximizes().availability(),
                    *maximizes,
                    "{case}: maximizes"
                );
                assert_eq!(
                    honoured.enters_fullscreen().availability(),
                    *fullscreen,
                    "{case}: fullscreen"
                );
                assert_eq!(honoured.observes_minimized(), *observes, "{case}: observes");
                for always in [
                    honoured.sets_title().availability(),
                    honoured.sets_icon().availability(),
                    honoured.sets_position().availability(),
                    honoured.sets_size().availability(),
                    honoured.sets_constraints().availability(),
                    honoured.sets_resizable().availability(),
                    honoured.sets_frame().availability(),
                    honoured.hides().availability(),
                    honoured.shows().availability(),
                    honoured.activates().availability(),
                    honoured.closes().availability(),
                    honoured.observes_position(),
                    honoured.places_at_open(),
                ] {
                    assert_eq!(always, Native, "{case}: what the server does itself");
                }
                assert_eq!(honoured.frame_rate_hint(), Unavailable, "{case}");
                assert_eq!(honoured.material().availability(), Unavailable, "{case}");
                let moves = *manager == Extended && supported.contains(&ATOMS.moveresize);
                assert_eq!(
                    honoured.app_title_bar().availability(),
                    if moves { Native } else { Unavailable },
                    "{case}: a title bar of the application's"
                );
            }
        }

        /// The mode a window manager wrote on a window is the window's while
        /// that window manager runs, whether or not it speaks EWMH: an
        /// iconic, fullscreen window whose window manager was killed is a
        /// mapped window in normal mode.
        #[test]
        fn what_a_window_manager_wrote_stands_while_it_runs() {
            use crate::window::linux::x11::mode::{NetWmState, WmState, mode_flags};
            use crate::window::state::mode_of;

            let written = || {
                mode_flags(
                    Some(WmState::Iconic),
                    NetWmState {
                        hidden: true,
                        fullscreen: true,
                        ..NetWmState::default()
                    },
                )
            };
            // (case, the window manager, mode)
            let table = [
                (
                    "its window manager runs",
                    WindowManager::Extended,
                    WindowMode::Minimized,
                ),
                (
                    "its window manager runs and answers no check",
                    WindowManager::Icccm,
                    WindowMode::Minimized,
                ),
                (
                    "its window manager is gone",
                    WindowManager::Absent,
                    WindowMode::Normal,
                ),
            ];
            for (case, manager, mode) in table {
                let support = WindowManagerSupport::read(manager, &[304], &ATOMS);
                assert_eq!(mode_of(support.kept(written())), mode, "{case}");
            }
        }

        /// A refused command says where it is missing: a mode on this session,
        /// the material on X11 itself.
        #[test]
        fn a_refused_command_says_where_it_is_missing() {
            let honoured = capabilities(WindowManagerSupport::default());
            let reason = |command: WindowCommand| match command.admit(
                &honoured
                    .publish()
                    .expect("the process has publications left"),
            ) {
                Err(AdmissionError::Unsupported(refused)) => Some(refused.reason),
                _ => None,
            };
            assert_eq!(
                reason(WindowCommand::SetMode(WindowMode::Maximized)),
                Some(UnsupportedReason::NotOnThisDevice)
            );
            assert_eq!(
                reason(WindowCommand::SetMode(WindowMode::Minimized)),
                Some(UnsupportedReason::NotOnThisDevice)
            );
            assert_eq!(
                reason(WindowCommand::SetMaterial(WindowMaterial::System)),
                Some(UnsupportedReason::NotOnThisPlatform)
            );
            assert_eq!(reason(WindowCommand::SetMode(WindowMode::Normal)), None);
        }

        /// A window reports a covering while no compositing manager runs, and
        /// says it cannot once one does: the server reads a redirected window
        /// unobscured. Red-check: keep `Native` whatever the compositing.
        /// ```diff
        /// src/window/linux/x11.rs
        /// -capabilities.reports_occlusion = if support.composited {
        /// +capabilities.reports_occlusion = if false {
        /// ```
        #[test]
        fn a_compositing_manager_takes_away_the_covering_report() {
            let support = WindowManagerSupport::read(WindowManager::Extended, &[], &ATOMS);
            assert_eq!(
                capabilities(support).reports_occlusion(),
                WindowCapability::Native
            );
            assert_eq!(
                capabilities(support.with_compositing(true)).reports_occlusion(),
                WindowCapability::Absent(CapabilityAbsence::NOT_ON_THIS_DEVICE)
            );
        }

        /// A window says it reports presentation once the driver's presents
        /// name its frames, and that the report is emulated under a compositing
        /// manager, which shows the frame at a later pass of its own. Red-check:
        /// answer `Native` whatever the compositing, or before a present names
        /// its frame.
        /// ```diff
        /// src/window/linux/x11.rs
        /// -(true, true) => WindowCapability::Emulated,
        /// +(true, true) => Native,
        /// ```
        /// ```diff
        /// src/window/linux/x11.rs
        /// -(false, _) => Absent(CapabilityAbsence::NOT_ON_THIS_DEVICE),
        /// +(false, _) => Native,
        /// ```
        #[test]
        fn a_window_reports_presentation_once_a_present_names_its_frame() {
            let support = WindowManagerSupport::read(WindowManager::Extended, &[], &ATOMS);
            for (names_presents, composited, expected) in [
                (
                    false,
                    false,
                    WindowCapability::Absent(CapabilityAbsence::NOT_ON_THIS_DEVICE),
                ),
                (
                    false,
                    true,
                    WindowCapability::Absent(CapabilityAbsence::NOT_ON_THIS_DEVICE),
                ),
                (true, false, WindowCapability::Native),
                (true, true, WindowCapability::Emulated),
            ] {
                let support = support
                    .with_presents(names_presents)
                    .with_compositing(composited);
                assert_eq!(
                    capabilities(support).reports_presentation(),
                    expected,
                    "names presents: {names_presents}, composited: {composited}"
                );
            }
        }

        /// Every capability of an X11 window under a window manager that lists
        /// everything, named: a capability the contract gains does not compile
        /// here until this host says whether its window has it, and none is
        /// had for not being taken away.
        #[test]
        fn an_x11_window_has_the_capabilities_it_names() {
            use WindowCapability::Native;

            let honoured = capabilities(WindowManagerSupport::read(
                WindowManager::Extended,
                &[302, 303, 304, 305, 306, 307],
                &ATOMS,
            ));
            assert_eq!(
                honoured.into_parts(),
                CapabilityParts {
                    sets_title: Native,
                    sets_position: Native,
                    sets_size: Native,
                    sets_constraints: Native,
                    sets_resizable: Native,
                    sets_frame: Native,
                    app_title_bar: Native,
                    minimizes: Native,
                    maximizes: Native,
                    enters_fullscreen: Native,
                    hides: Native,
                    shows: Native,
                    activates: Native,
                    closes: Native,
                    material: WindowCapability::NOT_ON_THIS_PLATFORM,
                    confines_cursor: Native,
                    locks_cursor: Native,
                    keeps_on_top: Native,
                    keeps_on_bottom: Native,
                    sets_resize_increments: Native,
                    sets_aspect_ratio: Native,
                    sets_icon: Native,
                    requests_attention: Native,
                    excludes_from_capture: WindowCapability::NOT_ON_THIS_PLATFORM,
                    keeps_screen_on: WindowCapability::Emulated,
                    turns_screen: WindowCapability::NOT_ON_THIS_PLATFORM,
                    locks_orientation: WindowCapability::NOT_ON_THIS_PLATFORM,
                    popups: WindowCapability::Native,
                    menu_bar: WindowCapability::NOT_ON_THIS_PLATFORM,
                    native_views: WindowCapability::NOT_ON_THIS_PLATFORM,
                    reports_presentation: WindowCapability::Absent(
                        CapabilityAbsence::NOT_ON_THIS_DEVICE
                    ),
                    reports_keyboard_inset: WindowCapability::NOT_ON_THIS_PLATFORM,
                    reports_system_gestures: WindowCapability::NOT_ON_THIS_PLATFORM,
                    reports_occlusion: Native,
                    observes_position: Availability::Native,
                    observes_minimized: Availability::Native,
                    places_at_open: Availability::Native,
                    frame_rate_hint: Availability::Unavailable,
                    cursor_image: Availability::Native,
                }
            );
        }
    }
}

pub(crate) mod placement {
    //! Where an X11 window is, in the numbers X11 takes and the window state
    //! publishes.
    //!
    //! X11 coordinates are signed 16-bit numbers and extents unsigned ones,
    //! which servers further hold to the signed range; a logical number is
    //! turned into one only when it is finite and fits, never by a saturating
    //! cast. The outer rectangle of a window is its content's, measured from
    //! the root window, grown by the frame the window manager reports
    //! (`_NET_FRAME_EXTENTS`), in 64-bit arithmetic so no frame overflows it.

    #![forbid(unsafe_code)]

    use flui_foundation::geometry::{Bounds, DevicePixelRatio, Point, Size};
    use flui_platform::{DisplaySnapshot, InvalidGeometry, WindowGeometry};

    use crate::window::desktop::{DisplayFrame, display_of_rect};

    /// A logical length at `scale` as a window extent in device pixels, by
    /// the hosts' one rule ([`state::device_extent`](crate::window::state::device_extent)),
    /// whose largest extent fits X11's 16 bits. `None` for a length that is
    /// not finite and positive.
    pub(crate) fn device_extent(logical: f64, scale: DevicePixelRatio) -> Option<u16> {
        u16::try_from(crate::window::state::device_extent(logical, scale)?).ok()
    }

    /// The frame a window manager put around a window, in device pixels, as
    /// `_NET_FRAME_EXTENTS` says it: left, right, top, bottom.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub(crate) struct FrameExtents {
        pub left: u32,
        pub right: u32,
        pub top: u32,
        pub bottom: u32,
    }

    impl FrameExtents {
        /// The frame `_NET_FRAME_EXTENTS` holds; `None` for a property that
        /// is not four numbers.
        pub(crate) fn from_property(words: &[u32]) -> Option<Self> {
            match *words {
                [left, right, top, bottom] => Some(Self {
                    left,
                    right,
                    top,
                    bottom,
                }),
                _ => None,
            }
        }

        /// What the frame adds to the content's width and height.
        pub(crate) fn added(self) -> Size<i32> {
            let sum =
                |a: u32, b: u32| i32::try_from(u64::from(a) + u64::from(b)).unwrap_or(i32::MAX);
            Size::new(sum(self.left, self.right), sum(self.top, self.bottom))
        }
    }

    /// `value` held to what an `i32` holds.
    fn saturate(value: i64) -> i32 {
        i32::try_from(value).unwrap_or(if value < 0 { i32::MIN } else { i32::MAX })
    }

    /// The outer rectangle of a window whose content's top-left corner is at
    /// `origin` on the root window and `content` large, inside `frame`, in
    /// device pixels; a side past what an `i32` holds is held at its edge.
    pub(crate) fn outer_bounds(
        origin: Point<i32>,
        content: Size<i32>,
        frame: FrameExtents,
    ) -> Bounds<i32> {
        Bounds::new(
            Point::new(
                saturate(i64::from(origin.x) - i64::from(frame.left)),
                saturate(i64::from(origin.y) - i64::from(frame.top)),
            ),
            Size::new(
                saturate(i64::from(content.width) + i64::from(frame.left) + i64::from(frame.right)),
                saturate(
                    i64::from(content.height) + i64::from(frame.top) + i64::from(frame.bottom),
                ),
            ),
        )
    }

    /// `bounds`, in device pixels, as the geometry the window state
    /// publishes: its position on the display it is on (`display`, which
    /// converts through its own origin and scale), and its extent at the
    /// window's `scale`. A window on no display has no position.
    ///
    /// # Errors
    /// [`InvalidGeometry`] when the rectangle over the scale describes no
    /// window.
    pub(crate) fn logical_geometry(
        bounds: Bounds<i32>,
        display: Option<DisplayFrame>,
        scale: DevicePixelRatio,
    ) -> Result<WindowGeometry, InvalidGeometry> {
        let logical = |device: i32| scale.to_logical(f64::from(device));
        WindowGeometry::try_new(
            display.and_then(|display| display.position(bounds.origin)),
            Size::new(logical(bounds.size.width), logical(bounds.size.height)),
        )
    }

    /// The scale a window on `display` has: the display's, else `last`, the
    /// window's last one.
    pub(crate) fn window_scale(
        display: Option<DisplayFrame>,
        last: DevicePixelRatio,
    ) -> DevicePixelRatio {
        display.map_or(last, DisplayFrame::scale)
    }

    /// The X11 coordinates position `at` on `display` names: the desktop
    /// pixel through the display's own origin and scale
    /// ([`DisplayFrame::to_desktop`]), when it fits X11's signed 16 bits;
    /// never a saturated coordinate.
    pub(crate) fn x11_coordinates(display: DisplayFrame, at: Point<f64>) -> Option<(i16, i16)> {
        let pixel = display.to_desktop(at)?;
        Some((i16::try_from(pixel.x).ok()?, i16::try_from(pixel.y).ok()?))
    }

    /// The display of `snapshot` a window at `bounds` is on: the one it
    /// overlaps most, the first of equals, else the nearest
    /// ([`display_of_rect`]); `None` for a snapshot with no display.
    pub(crate) fn display_of(
        snapshot: &DisplaySnapshot,
        bounds: Bounds<i32>,
    ) -> Option<DisplayFrame> {
        display_of_rect(snapshot, bounds)
    }

    #[cfg(test)]
    mod tests {
        use flui_platform::{DisplayKey, DisplayRegistry};

        use super::*;

        fn ratio(scale: f64) -> DevicePixelRatio {
            DevicePixelRatio::try_new(scale).expect("a positive ratio")
        }

        #[test]
        fn logical_numbers_become_x11_numbers_only_when_they_fit() {
            let max = u16::try_from(flui_platform::MAX_SURFACE_EXTENT)
                .expect("the largest surface fits X11's 16 bits");
            // (case, logical, scale, extent, coordinate on a display at the
            // desktop's origin)
            let table = [
                ("whole", 100.0, 1.0, Some(100), Some(100)),
                ("scaled and rounded", 10.3, 1.5, Some(15), Some(15)),
                ("a fraction of a pixel is one", 0.2, 1.0, Some(1), Some(0)),
                ("negative", -40.0, 2.0, None, Some(-80)),
                ("past the extent", 40_000.0, 1.0, Some(max), None),
                ("past 16 bits by scale", 20_000.0, 2.0, Some(max), None),
                (
                    "the last coordinate",
                    32_767.0,
                    1.0,
                    Some(max),
                    Some(32_767),
                ),
                ("the first coordinate", -32_768.0, 1.0, None, Some(-32_768)),
                ("not a number", f64::NAN, 1.0, None, None),
                ("infinite", f64::INFINITY, 1.0, None, None),
            ];
            for (case, logical, scale, extent, coordinate) in table {
                assert_eq!(
                    device_extent(logical, ratio(scale)),
                    extent,
                    "{case}: extent"
                );
                if logical.is_finite() {
                    let frame = DisplayFrame::of(&display("display", 0, scale));
                    assert_eq!(
                        x11_coordinates(frame, Point::new(logical, 0.0)).map(|(x, _)| x),
                        coordinate,
                        "{case}: coordinate"
                    );
                }
            }
        }

        #[test]
        fn the_outer_rectangle_is_the_content_grown_by_the_frame() {
            let frame = FrameExtents::from_property(&[2, 3, 30, 4]).expect("four numbers");
            assert_eq!(FrameExtents::from_property(&[1, 2, 3]), None);
            assert_eq!(frame.added(), Size::new(5, 34));
            assert_eq!(
                outer_bounds(Point::new(100, 80), Size::new(640, 480), frame),
                Bounds::new(Point::new(98, 50), Size::new(645, 514))
            );
            // A frame no real window manager reports does not overflow.
            let huge = FrameExtents {
                left: u32::MAX,
                right: u32::MAX,
                top: u32::MAX,
                bottom: u32::MAX,
            };
            assert_eq!(huge.added(), Size::new(i32::MAX, i32::MAX));
            let outer = outer_bounds(Point::new(i32::MIN, 0), Size::new(i32::MAX, 1), huge);
            assert_eq!(outer.origin.x, i32::MIN);
            assert_eq!(outer.size.width, i32::MAX);
            // On a 2x display whose corner is at device x 40: the position is
            // the corner's distance over that display's scale, the extent the
            // window's own pixels over its scale.
            let snapshot = DisplaySnapshot::empty()
                .successor(vec![display("hidpi", 40, 2.0)])
                .expect("a snapshot");
            let frame = DisplayFrame::find(&snapshot, snapshot.displays()[0].id);
            let geometry = logical_geometry(
                Bounds::new(Point::new(98, 50), Size::new(646, 514)),
                frame,
                ratio(2.0),
            )
            .expect("a rectangle");
            assert_eq!(
                geometry.position().map(flui_platform::WindowPosition::at),
                Some(Point::new(29.0, 25.0))
            );
            assert_eq!(geometry.size(), Size::new(323.0, 257.0));
            assert_eq!(
                logical_geometry(
                    Bounds::new(Point::new(98, 50), Size::new(646, 514)),
                    None,
                    ratio(2.0)
                )
                .map(WindowGeometry::position),
                Ok(None),
                "a window on no display has no position"
            );
        }

        fn display(name: &str, x: i32, scale: f64) -> flui_platform::DisplayDescription {
            let id = DisplayRegistry::new()
                .mint(&DisplayKey::Unkeyed)
                .expect("an id");
            let bounds = Bounds::new(Point::new(x, 0), Size::new(1920, 1080));
            flui_platform::DisplayDescription::from_device(id, name, bounds, bounds, ratio(scale))
                .expect("a display")
        }

        /// A window takes its display's scale, which is one by its type, and
        /// keeps its last one when it is on no display.
        #[test]
        fn a_window_takes_its_displays_scale() {
            let on = |scale: f64| DisplayFrame::of(&display("display", 0, scale));
            // (case, display scale, last, scale taken)
            let table = [
                ("a scale", Some(2.0), 1.0, 2.0),
                ("no display", None, 1.25, 1.25),
            ];
            for (case, scale, last, expected) in table {
                assert_eq!(
                    window_scale(scale.map(on), ratio(last)),
                    ratio(expected),
                    "{case}"
                );
            }
        }

        /// A window is on the display it overlaps most, the first of equals,
        /// and on the nearest one when it overlaps none: a window always has
        /// a display while the snapshot has one, so it always has a place.
        #[test]
        fn a_window_is_on_the_display_it_overlaps_most() {
            let (left, right) = (display("left", 0, 1.0), display("right", 1920, 1.0));
            let (left_id, right_id) = (left.id, right.id);
            let snapshot = DisplaySnapshot::empty()
                .successor(vec![left, right])
                .expect("a snapshot");
            let on = |x: i32, width: i32| {
                display_of(
                    &snapshot,
                    Bounds::new(Point::new(x, 100), Size::new(width, 300)),
                )
                .map(DisplayFrame::display)
            };
            // (case, window x, window width, display)
            let table = [
                ("inside the left", 100, 800, Some(left_id)),
                ("mostly right", 1800, 800, Some(right_id)),
                ("mostly left", 1500, 800, Some(left_id)),
                ("evenly across: the first", 1520, 800, Some(left_id)),
                ("off every display: the nearest", 5000, 800, Some(right_id)),
                ("no width: the one it touches", 100, 0, Some(left_id)),
                (
                    "at the edge of the range: the nearest",
                    i32::MAX - 10,
                    i32::MAX,
                    Some(right_id),
                ),
            ];
            for (case, x, width, expected) in table {
                assert_eq!(on(x, width), expected, "{case}");
            }
            assert_eq!(
                display_of(&DisplaySnapshot::empty(), Bounds::default()),
                None,
                "no display"
            );
        }
    }
}

pub(crate) mod hints {
    //! What an X11 window asks of the window manager in its properties: the
    //! content sizes it is held between, in `WM_NORMAL_HINTS` (ICCCM), and
    //! whether it is decorated, in `_MOTIF_WM_HINTS`, the property window
    //! managers read for it, its icon, in `_NET_WM_ICON` (EWMH), and that it
    //! takes the input focus and whether it asks for its user, in `WM_HINTS`
    //! (ICCCM).

    #![forbid(unsafe_code)]

    use flui_foundation::geometry::{DevicePixelRatio, Size};
    use flui_platform::{AspectRatio, IconImage, SizeConstraints, WindowExtent, WindowIcon};

    use crate::window::state::device_limits;

    /// The content sizes a window is held between, in device pixels.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub(crate) struct SizeLimits {
        pub min: Option<(i32, i32)>,
        pub max: Option<(i32, i32)>,
    }

    /// The limits `constraints`, in logical pixels, set at `scale`. A window
    /// the user cannot resize is held at `fixed`, in device pixels.
    pub(crate) fn size_limits(
        constraints: SizeConstraints,
        fixed: Option<Size<i32>>,
        scale: DevicePixelRatio,
    ) -> SizeLimits {
        if let Some(fixed) = fixed {
            let held = Some((fixed.width, fixed.height));
            return SizeLimits {
                min: held,
                max: held,
            };
        }
        // The hosts' one limit rule: a minimum up, a maximum down and never
        // below the minimum.
        let limits = device_limits(
            constraints.min.map(WindowExtent::get),
            constraints.max.map(WindowExtent::get),
            scale,
        );
        let signed = |(width, height): (u32, u32)| (width.cast_signed(), height.cast_signed());
        SizeLimits {
            min: limits.min.map(signed),
            max: limits.max.map(signed),
        }
    }

    /// What a window asks of the user's resize in `WM_NORMAL_HINTS` beside
    /// its limits, in device pixels.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub(crate) struct ResizeSteps {
        /// `PResizeInc`: the step of the width and of the height.
        pub increment: Option<(i32, i32)>,
        /// `PBaseSize`: the size the steps count from, the window's minimum;
        /// `None` beside a proportion, which a window manager would measure
        /// with the base size taken away (ICCCM §4.1.2.3). The steps count
        /// from the minimum without it.
        pub base: Option<(i32, i32)>,
        /// `PAspect`: the proportion, width to height, as both its least and
        /// its greatest.
        pub aspect: Option<(i32, i32)>,
    }

    /// The steps `step` (logical pixels) and the proportion `aspect` at
    /// `scale`, the steps counted from the device minimum `min` where the
    /// window has one. A step is at least one device pixel; a proportion
    /// whose terms an `i32` does not hold is halved once, which brings any
    /// `u32` within it.
    pub(crate) fn resize_steps(
        step: Option<WindowExtent>,
        aspect: Option<AspectRatio>,
        min: Option<(i32, i32)>,
        scale: DevicePixelRatio,
    ) -> ResizeSteps {
        let device = |logical: f64| {
            crate::window::state::device_extent(logical, scale).map_or(1, u32::cast_signed)
        };
        let increment = step.map(|step| (device(step.width()), device(step.height())));
        let aspect = aspect.map(|ratio| {
            let (width, height) = (ratio.width().get(), ratio.height().get());
            let halve = i32::try_from(width.max(height)).is_err();
            let term = |term: u32| {
                let term = if halve { (term >> 1).max(1) } else { term };
                i32::try_from(term).unwrap_or(i32::MAX)
            };
            (term(width), term(height))
        });
        ResizeSteps {
            increment,
            base: increment.and(min).filter(|_| aspect.is_none()),
            aspect,
        }
    }

    /// `_MOTIF_WM_HINTS` saying the window is `decorated` or not: the
    /// decorations field alone is set (`MWM_HINTS_DECORATIONS`), all of them
    /// or none.
    pub(crate) fn motif_hints(decorated: bool) -> [u32; 5] {
        const DECORATIONS: u32 = 1 << 1;
        [DECORATIONS, 0, u32::from(decorated), 0, 0]
    }

    /// `_NET_WM_ICON` (EWMH): each size of `icon` as its width, its height and
    /// its pixels, `0xAARRGGBB` with straight alpha, the smallest first.
    ///
    /// A window manager picks the nearest size and scales it to its title bar,
    /// panel or switcher, so the usual sizes of an icon theme are there beside
    /// the ones the application drew, up to the largest a theme has.
    #[cfg(any(x11_host, test))]
    pub(crate) fn net_wm_icon(icon: &WindowIcon) -> Vec<u32> {
        const THEME: [u16; 7] = [16, 24, 32, 48, 64, 128, LARGEST];
        const LARGEST: u16 = 256;

        let icon = icon.within(LARGEST);
        let drawn = || icon.images().iter().map(IconImage::side);
        let largest = drawn().next_back().unwrap_or(0);
        let mut sides: Vec<u16> = THEME
            .into_iter()
            .filter(|side| *side < largest)
            .chain(drawn())
            .collect();
        sides.sort_unstable();
        sides.dedup();
        let mut property = Vec::new();
        for side in sides {
            let image = icon.at_side(side);
            property.extend([u32::from(side); 2]);
            let (pixels, _) = image.rgba().as_chunks::<4>();
            property.extend(
                pixels.iter().map(|&[red, green, blue, alpha]| {
                    u32::from_be_bytes([alpha, red, green, blue])
                }),
            );
        }
        property
    }

    /// `WM_HINTS` (ICCCM §4.1.2.4) saying the window takes the input focus
    /// when the window manager gives it (`InputHint`, input `True`): a
    /// window manager that reads a missing hint as "never focus this window"
    /// still focuses it. An `urgent` window asks for its user as well
    /// (`UrgencyHint`), which every window manager that marks windows reads.
    /// No other field is set.
    #[cfg(x11_host)]
    pub(crate) const fn wm_hints(urgent: bool) -> [u32; 9] {
        const INPUT: u32 = 1;
        const URGENCY: u32 = 1 << 8;
        let flags = if urgent { INPUT | URGENCY } else { INPUT };
        [flags, 1, 0, 0, 0, 0, 0, 0, 0]
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// The property holds the theme's sizes below the largest the
        /// application drew, the drawn ones among them as drawn, and nothing
        /// above 256.
        #[test]
        fn an_icon_is_written_at_the_sizes_a_theme_has() {
            let plain = |side: u16, pixel: [u8; 4]| {
                IconImage::try_new(side, pixel.repeat(usize::from(side).pow(2))).expect("a square")
            };
            let red = [255, 0, 0, 128];
            let blue = [0, 0, 255, 255];
            let (red_argb, blue_argb) = (0x80FF_0000, 0xFF00_00FF);
            // (case, the images, the sizes written with their first pixel)
            type Drawn = (u16, [u8; 4]);
            type Written = (u32, u32);
            let table: [(&str, &[Drawn], &[Written]); 3] = [
                (
                    "one store picture",
                    &[(1024, blue)],
                    &[16, 24, 32, 48, 64, 128, 256].map(|side| (side, blue_argb)),
                ),
                (
                    "a small size drawn by hand, and one no theme has",
                    &[(16, red), (40, blue)],
                    &[
                        (16, red_argb),
                        (24, blue_argb),
                        (32, blue_argb),
                        (40, blue_argb),
                    ],
                ),
                ("a picture smaller than any", &[(8, red)], &[(8, red_argb)]),
            ];
            for (case, images, expected) in table {
                let icon =
                    WindowIcon::try_new(images.iter().map(|(side, pixel)| plain(*side, *pixel)))
                        .expect("sides apart");
                let property = net_wm_icon(&icon);
                let mut rest = property.as_slice();
                let mut written = Vec::new();
                while let [width, height, first, ..] = *rest {
                    assert_eq!(width, height, "{case}");
                    written.push((width, first));
                    rest = &rest[2 + (width * height) as usize..];
                }
                assert!(rest.is_empty(), "{case}: whole images");
                assert_eq!(written, expected, "{case}");
            }
        }

        #[test]
        fn a_window_asks_the_limits_it_was_given() {
            let constraints = SizeConstraints::try_new(
                Some(Size::new(200.0, 150.0)),
                Some(Size::new(2000.0, 1500.0)),
            )
            .expect("finite limits");
            let content = Size::new(640, 480);
            // (case, constraints, the fixed size, scale, limits)
            let table = [
                (
                    "both limits",
                    constraints,
                    None,
                    1.0,
                    SizeLimits {
                        min: Some((200, 150)),
                        max: Some((2000, 1500)),
                    },
                ),
                (
                    "scaled",
                    constraints,
                    None,
                    2.0,
                    SizeLimits {
                        min: Some((400, 300)),
                        max: Some((4000, 3000)),
                    },
                ),
                (
                    "none",
                    SizeConstraints::NONE,
                    None,
                    1.0,
                    SizeLimits::default(),
                ),
                (
                    "not resizable is held at its size",
                    constraints,
                    Some(content),
                    1.0,
                    SizeLimits {
                        min: Some((640, 480)),
                        max: Some((640, 480)),
                    },
                ),
                (
                    "a fractional scale rounds a minimum up and a maximum down",
                    SizeConstraints::try_new(
                        Some(Size::new(100.3, 100.3)),
                        Some(Size::new(500.3, 500.3)),
                    )
                    .expect("finite limits"),
                    None,
                    1.5,
                    SizeLimits {
                        min: Some((151, 151)),
                        max: Some((750, 750)),
                    },
                ),
                (
                    "equal fractional limits hold the window at the minimum",
                    SizeConstraints::try_new(
                        Some(Size::new(100.3, 100.3)),
                        Some(Size::new(100.3, 100.3)),
                    )
                    .expect("finite limits"),
                    None,
                    1.5,
                    SizeLimits {
                        min: Some((151, 151)),
                        max: Some((151, 151)),
                    },
                ),
                (
                    "a maximum just above the minimum is not sent below it",
                    SizeConstraints::try_new(
                        Some(Size::new(100.3, 100.3)),
                        Some(Size::new(100.4, 100.4)),
                    )
                    .expect("finite limits"),
                    None,
                    1.0,
                    SizeLimits {
                        min: Some((101, 101)),
                        max: Some((101, 101)),
                    },
                ),
                (
                    "a limit past the extent is held at it",
                    SizeConstraints::try_new(None, Some(Size::new(1.0e9, 10.0)))
                        .expect("finite limits"),
                    None,
                    1.0,
                    SizeLimits {
                        min: None,
                        max: Some((flui_platform::MAX_SURFACE_EXTENT.cast_signed(), 10)),
                    },
                ),
            ];
            for (case, constraints, fixed, scale, expected) in table {
                assert_eq!(
                    size_limits(
                        constraints,
                        fixed,
                        DevicePixelRatio::try_new(scale).expect("a positive ratio")
                    ),
                    expected,
                    "{case}"
                );
            }
        }

        /// The resize steps are device pixels at the window's scale, counted
        /// from its minimum where it has one, and the proportion is its
        /// lowest terms, as both the least and the greatest.
        #[test]
        fn a_window_asks_its_resize_steps_and_proportion() {
            use std::num::NonZeroU32;

            let ratio = |width: u32, height: u32| {
                AspectRatio::new(
                    NonZeroU32::new(width).expect("non-zero"),
                    NonZeroU32::new(height).expect("non-zero"),
                )
            };
            let cell = WindowExtent::try_new(Size::new(8.0, 16.0)).expect("an extent");
            let sliver = WindowExtent::try_new(Size::new(0.25, 0.25)).expect("an extent");
            // (case, step, proportion, minimum, scale, steps)
            let table = [
                (
                    "nothing asked",
                    None,
                    None,
                    Some((200, 150)),
                    1.0,
                    ResizeSteps::default(),
                ),
                (
                    "a step from the minimum",
                    Some(cell),
                    None,
                    Some((200, 150)),
                    1.0,
                    ResizeSteps {
                        increment: Some((8, 16)),
                        base: Some((200, 150)),
                        aspect: None,
                    },
                ),
                (
                    "a step at a scale, with no minimum",
                    Some(cell),
                    None,
                    None,
                    2.0,
                    ResizeSteps {
                        increment: Some((16, 32)),
                        base: None,
                        aspect: None,
                    },
                ),
                (
                    "a step under a pixel is one",
                    Some(sliver),
                    None,
                    None,
                    1.0,
                    ResizeSteps {
                        increment: Some((1, 1)),
                        base: None,
                        aspect: None,
                    },
                ),
                (
                    "a proportion alone keeps no base",
                    None,
                    Some(ratio(32, 18)),
                    Some((200, 150)),
                    1.0,
                    ResizeSteps {
                        increment: None,
                        base: None,
                        aspect: Some((16, 9)),
                    },
                ),
                (
                    "a proportion beside a step is the whole window's",
                    Some(cell),
                    Some(ratio(32, 18)),
                    Some((200, 150)),
                    1.0,
                    ResizeSteps {
                        increment: Some((8, 16)),
                        base: None,
                        aspect: Some((16, 9)),
                    },
                ),
                (
                    "terms past an i32 are halved",
                    None,
                    Some(ratio(u32::MAX, 1)),
                    None,
                    1.0,
                    ResizeSteps {
                        increment: None,
                        base: None,
                        aspect: Some((i32::MAX, 1)),
                    },
                ),
            ];
            for (case, step, aspect, min, scale, expected) in table {
                assert_eq!(
                    resize_steps(
                        step,
                        aspect,
                        min,
                        DevicePixelRatio::try_new(scale).expect("a positive ratio")
                    ),
                    expected,
                    "{case}"
                );
            }
        }

        #[test]
        fn decorations_are_all_or_none() {
            assert_eq!(motif_hints(true), [2, 0, 1, 0, 0]);
            assert_eq!(motif_hints(false), [2, 0, 0, 0, 0]);
        }
    }
}
