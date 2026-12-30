//! What FLUI's windows ask of their Activity's screen: whether the system bars
//! are hidden, which icons they draw and how the screen is turned (ADR-0567).
//! The record and the constants it becomes, apart from the JNI calls that write
//! them (`window::android`), so every host's tests run them.
//!
//! All of it belongs to the Activity and outlasts a window, and below API 30 the
//! bars and their icons are bits of one word that a dialog and a keyboard clear.
//! So there is one record, which Android's main thread writes whole: again as
//! the window regains the focus and as the system reports other insets.

#![forbid(unsafe_code)]

use flui_foundation::sync::CrossThreadMutex;
use flui_painting::styling::OpaqueColor;
use flui_platform::{ScreenOrientation, SystemBar, SystemUiOverlayStyle};

use crate::version::gate::android::{AndroidApi, NavigationBarContrast, NavigationBarIcons};
use crate::window::activity_insets::Edges;
use crate::window::bar_icons::icons_over;

/// `View.SYSTEM_UI_FLAG_HIDE_NAVIGATION`.
const FLAG_HIDE_NAVIGATION: i32 = 0x2;
/// `View.SYSTEM_UI_FLAG_FULLSCREEN`.
const FLAG_FULLSCREEN: i32 = 0x4;
/// `View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY`: a swipe from the edge shows the bars
/// over the content for a moment, and the flags stay.
const FLAG_IMMERSIVE_STICKY: i32 = 0x1000;
/// `View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR`: a light bar, so dark icons.
const FLAG_LIGHT_STATUS_BAR: i32 = 0x2000;
/// `View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR` (API 26).
const FLAG_LIGHT_NAVIGATION_BAR: i32 = 0x10;

/// `WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS`.
const APPEARANCE_LIGHT_STATUS_BARS: i32 = 0x8;
/// `WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS`.
const APPEARANCE_LIGHT_NAVIGATION_BARS: i32 = 0x10;

/// An `@ColorInt` that paints nothing.
pub(crate) const CLEAR: i32 = 0;
/// The scrims behind the navigation bar's icons that AndroidX's `enableEdgeToEdge` draws where the
/// system has none (`EdgeToEdge.kt`, `DefaultLightScrim` and `DefaultDarkScrim`).
const LIGHT_SCRIM: i32 = 0xe6ff_ffff_u32.cast_signed();
const DARK_SCRIM: i32 = 0x801b_1b1b_u32.cast_signed();

/// What the windows ask of the Activity.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ScreenRequest {
    /// The bars are hidden.
    pub(crate) fullscreen: bool,
    /// The icons of the status bar the content asked for.
    status_icons: Option<SystemUiOverlayStyle>,
    /// The icons of the navigation bar the content asked for.
    navigation_icons: Option<SystemUiOverlayStyle>,
    /// The icons seen over the window's own colour, which a bar has while the content asks for
    /// none; `None` leaves what the theme says.
    ground_icons: Option<SystemUiOverlayStyle>,
    /// How the screen is held; `None` turns it as the manifest says.
    pub(crate) orientation: Option<ScreenOrientation>,
}

/// `flags` with `mask` set where the bar draws dark icons, cleared where it
/// draws light ones and as it is where nobody asked.
fn with_icons(flags: i32, mask: i32, icons: Option<SystemUiOverlayStyle>) -> i32 {
    match icons {
        Some(SystemUiOverlayStyle::Dark) => flags | mask,
        Some(_) => flags & !mask,
        None => flags,
    }
}

impl ScreenRequest {
    /// From API 30: the `appearance` and the `mask` of
    /// `WindowInsetsController.setSystemBarsAppearance`.
    pub(crate) fn appearance(self) -> (i32, i32) {
        let of = |mask: i32, icons: Option<SystemUiOverlayStyle>| {
            (
                with_icons(0, mask, icons),
                if icons.is_some() { mask } else { 0 },
            )
        };
        let (status, status_mask) = of(APPEARANCE_LIGHT_STATUS_BARS, self.status());
        let (navigation, navigation_mask) = of(APPEARANCE_LIGHT_NAVIGATION_BARS, self.navigation());
        (status | navigation, status_mask | navigation_mask)
    }

    /// Whether the content chose the icons of the navigation bar, and so wants no
    /// scrim behind them.
    pub(crate) fn styles_navigation(self) -> bool {
        self.navigation_icons.is_some()
    }

    /// The icons the status bar is to draw.
    fn status(self) -> Option<SystemUiOverlayStyle> {
        self.status_icons.or(self.ground_icons)
    }

    /// The icons the navigation bar is to draw.
    fn navigation(self) -> Option<SystemUiOverlayStyle> {
        self.navigation_icons.or(self.ground_icons)
    }

    /// Whether the status bar is to be clear, so that its icons stand on the content they were
    /// chosen for: before Android 15 the theme paints the bar.
    pub(crate) fn clears_status(self) -> bool {
        self.status().is_some()
    }

    /// The colour of the navigation bar, which the theme paints before Android 15; `None` leaves
    /// the theme's.
    ///
    /// The bar is clear where the content chose the icons, and where the system draws a scrim
    /// behind them. Without one the bar has the scrim itself, since a list scrolls under it, and a
    /// dark one where the bar has light icons alone.
    pub(crate) fn navigation_color(self, api: AndroidApi) -> Option<i32> {
        let icons = self.navigation()?;
        let dark_icons = api.since::<NavigationBarIcons>().is_some();
        Some(match icons {
            SystemUiOverlayStyle::Dark if !dark_icons => DARK_SCRIM,
            _ if self.styles_navigation() => CLEAR,
            _ if api.since::<NavigationBarContrast>().is_some() => CLEAR,
            SystemUiOverlayStyle::Dark => LIGHT_SCRIM,
            _ => DARK_SCRIM,
        })
    }
}

/// The `ActivityInfo.SCREEN_ORIENTATION_*` value that holds the screen in
/// `orientation`.
pub(crate) const fn requested_orientation(orientation: ScreenOrientation) -> i32 {
    /// `ActivityInfo.SCREEN_ORIENTATION_PORTRAIT`.
    const PORTRAIT: i32 = 1;
    /// `ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE`: either way up, as the
    /// device lies.
    const SENSOR_LANDSCAPE: i32 = 6;
    /// `ActivityInfo.SCREEN_ORIENTATION_LOCKED`.
    const LOCKED: i32 = 14;
    match orientation {
        ScreenOrientation::Portrait => PORTRAIT,
        ScreenOrientation::Landscape => SENSOR_LANDSCAPE,
        ScreenOrientation::Current => LOCKED,
    }
}

/// Below API 30: what the bars take of the window, whose `stable` insets keep
/// the space of a hidden bar.
pub(crate) fn bars_shown(stable: Edges, fullscreen: bool) -> Edges {
    if fullscreen { [0; 4] } else { stable }
}

/// The record of an Activity: the loop's thread asks, and Android's main thread,
/// which owns the window's attributes, writes and says what came of it.
#[derive(Debug, Default)]
pub(crate) struct ActivityScreen(CrossThreadMutex<Screen>);

#[derive(Debug, Default)]
struct Screen {
    asked: ScreenRequest,
    /// `None` until the first write: Android keeps the orientation of an
    /// Activity whose process ended while a page held it.
    written: Option<ScreenRequest>,
    /// The Activity shares its display (split screen, a floating window), where
    /// Android hides no bars.
    shares_display: bool,
    /// Whether the window's mode changed since the loop last looked.
    changed: bool,
}

impl Screen {
    /// Not from the moment it is asked out, so that a page asked in at once after
    /// it is a second answer.
    fn is_fullscreen(&self) -> bool {
        let hidden = self.written.is_some_and(|written| written.fullscreen);
        hidden && self.asked.fullscreen && !self.shares_display
    }
}

/// A write of the record that Android's main thread owes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use = "the record is written, and the write settled"]
pub(crate) struct OwedWrite {
    pub(crate) asked: ScreenRequest,
    /// What the last write that finished asked.
    written: Option<ScreenRequest>,
}

impl OwedWrite {
    /// Whether the screen is to be turned, or given back to the manifest.
    pub(crate) fn turns(self) -> bool {
        self.written.map(|written| written.orientation) != Some(self.asked.orientation)
    }

    /// Whether the bars are to be hidden or shown.
    pub(crate) fn moves_bars(self) -> bool {
        self.wrote_fullscreen() != self.asked.fullscreen
    }

    fn wrote_fullscreen(self) -> bool {
        self.written.is_some_and(|written| written.fullscreen)
    }

    /// Below API 30: the decor view's system UI visibility in place of `current`.
    /// The bits FLUI never asked for, the layout flags among them, stay.
    pub(crate) fn visibility_flags(self, current: i32, api: AndroidApi) -> i32 {
        const IMMERSIVE: i32 = FLAG_FULLSCREEN | FLAG_HIDE_NAVIGATION | FLAG_IMMERSIVE_STICKY;
        let mut flags = if self.asked.fullscreen {
            current | IMMERSIVE
        } else if self.wrote_fullscreen() {
            current & !IMMERSIVE
        } else {
            current
        };
        flags = with_icons(flags, FLAG_LIGHT_STATUS_BAR, self.asked.status());
        if api.since::<NavigationBarIcons>().is_some() {
            flags = with_icons(flags, FLAG_LIGHT_NAVIGATION_BAR, self.asked.navigation());
        }
        flags
    }
}

impl ActivityScreen {
    /// Change what is asked; whether that asks for something new.
    fn ask(&self, asked: impl FnOnce(ScreenRequest) -> ScreenRequest) -> bool {
        self.change(|screen| {
            let before = screen.asked;
            screen.asked = asked(before);
            screen.asked != before
        })
    }

    /// A window opens, in fullscreen or not. The one before it lets go of the
    /// orientation it held.
    pub(crate) fn open_window(&self, fullscreen: bool) -> bool {
        self.ask(|asked| ScreenRequest {
            fullscreen,
            orientation: None,
            ..asked
        })
    }

    pub(crate) fn ask_fullscreen(&self, fullscreen: bool) -> bool {
        self.ask(|asked| ScreenRequest {
            fullscreen,
            ..asked
        })
    }

    pub(crate) fn ask_orientation(&self, orientation: Option<ScreenOrientation>) -> bool {
        self.ask(|asked| ScreenRequest {
            orientation,
            ..asked
        })
    }

    pub(crate) fn ask_icons(&self, bar: SystemBar, style: SystemUiOverlayStyle) -> bool {
        self.ask(|asked| match bar {
            SystemBar::Status => ScreenRequest {
                status_icons: Some(style),
                ..asked
            },
            SystemBar::Navigation => ScreenRequest {
                navigation_icons: Some(style),
                ..asked
            },
            // A bar the contract adds later is none of Android's.
            _ => asked,
        })
    }

    /// The window's frames clear to `ground`.
    pub(crate) fn stand_on(&self, ground: OpaqueColor) -> bool {
        self.ask(|asked| ScreenRequest {
            ground_icons: Some(icons_over(ground)),
            ..asked
        })
    }

    /// The write owed now: always the newest request, so the order the main
    /// thread runs its writes in does not matter.
    pub(crate) fn owed(&self) -> OwedWrite {
        let screen = self.0.lock();
        OwedWrite {
            asked: screen.asked,
            written: screen.written,
        }
    }

    /// The main thread wrote `asked`.
    pub(crate) fn wrote(&self, asked: ScreenRequest) {
        self.change(|screen| screen.written = Some(asked));
    }

    /// The main thread read whether the Activity shares its display.
    pub(crate) fn found_display_shared(&self, shared: bool) {
        self.change(|screen| screen.shares_display = shared);
    }

    fn change<R>(&self, change: impl FnOnce(&mut Screen) -> R) -> R {
        let mut screen = self.0.lock();
        let before = screen.is_fullscreen();
        let changed = change(&mut screen);
        screen.changed |= screen.is_fullscreen() != before;
        changed
    }

    /// Whether the bars are hidden and the window has the display to itself.
    pub(crate) fn is_fullscreen(&self) -> bool {
        self.0.lock().is_fullscreen()
    }

    /// Whether [`is_fullscreen`](Self::is_fullscreen) changed since this was
    /// last asked.
    pub(crate) fn take_change(&self) -> bool {
        std::mem::take(&mut self.0.lock().changed)
    }
}

#[cfg(test)]
mod tests {
    use flui_platform::ScreenOrientation::{Current, Landscape, Portrait};
    use flui_platform::SystemUiOverlayStyle::{Dark, Light};

    use super::*;

    const LAYOUT: i32 = 0x700;

    fn flags(screen: &ActivityScreen, current: i32, api: u32) -> i32 {
        let api = AndroidApi::from_level(api);
        screen.owed().visibility_flags(current, api)
    }

    /// Below API 30 the bars and their icons share a word with the layout flags:
    /// each write keeps what is not its own, puts back what a dialog cleared, and
    /// takes the bars' bits away once, after FLUI set them.
    #[test]
    fn the_flags_below_api_30_are_written_whole() {
        let screen = ActivityScreen::default();
        assert_eq!(flags(&screen, LAYOUT, 29), LAYOUT, "nothing asked");
        let theirs = LAYOUT | FLAG_FULLSCREEN;
        assert_eq!(flags(&screen, theirs, 29), theirs, "set by somebody else");

        assert!(screen.ask_fullscreen(true));
        assert!(!screen.ask_fullscreen(true), "asked once");
        assert!(screen.ask_icons(SystemBar::Status, Dark));
        assert!(screen.ask_icons(SystemBar::Navigation, Dark));
        assert_eq!(flags(&screen, LAYOUT, 29), LAYOUT | 0x1006 | 0x2010);
        assert_eq!(
            flags(&screen, LAYOUT, 25),
            LAYOUT | 0x1006 | 0x2000,
            "the navigation bar has no dark icons before API 26"
        );
        screen.wrote(screen.owed().asked);
        assert_eq!(
            flags(&screen, LAYOUT, 29),
            LAYOUT | 0x1006 | 0x2010,
            "cleared by a dialog and written again"
        );

        assert!(screen.ask_fullscreen(false));
        assert!(screen.ask_icons(SystemBar::Status, Light));
        assert_eq!(flags(&screen, LAYOUT | 0x3016, 29), LAYOUT | 0x10);
        screen.wrote(screen.owed().asked);
        assert_eq!(flags(&screen, theirs, 29), theirs | 0x10);
    }

    /// From API 30 only the icons somebody asked for are in the mask.
    #[test]
    fn the_appearance_names_the_bars_that_were_asked_for() {
        let screen = ActivityScreen::default();
        assert_eq!(screen.owed().asked.appearance(), (0, 0));
        assert!(!screen.owed().asked.styles_navigation());
        assert!(screen.ask_icons(SystemBar::Navigation, Light));
        assert_eq!(screen.owed().asked.appearance(), (0, 0x10));
        assert!(screen.owed().asked.styles_navigation());
        assert!(screen.ask_icons(SystemBar::Status, Dark));
        assert_eq!(screen.owed().asked.appearance(), (0x8, 0x18));
    }

    /// While the content asks for nothing a bar has the icons that are seen on the window's own
    /// colour. The content's own go before them, for its bar alone.
    #[test]
    fn a_bar_nobody_styled_stands_on_the_windows_colour() {
        let screen = ActivityScreen::default();
        assert_eq!(
            screen
                .owed()
                .asked
                .navigation_color(AndroidApi::from_level(29)),
            None
        );
        assert!(!screen.owed().asked.clears_status(), "the theme's bars");

        assert!(screen.stand_on(OpaqueColor::WHITE));
        assert!(!screen.stand_on(OpaqueColor::WHITE), "told once");
        assert_eq!(screen.owed().asked.appearance(), (0x18, 0x18));
        assert_eq!(flags(&screen, LAYOUT, 29), LAYOUT | 0x2010);
        assert!(screen.owed().asked.clears_status());
        assert!(!screen.owed().asked.styles_navigation(), "keeps its scrim");

        assert!(screen.ask_icons(SystemBar::Status, Light));
        assert_eq!(screen.owed().asked.appearance(), (0x10, 0x18));
        assert!(screen.stand_on(OpaqueColor::BLACK));
        assert_eq!(screen.owed().asked.appearance(), (0, 0x18));
        assert!(!screen.open_window(false));
        assert_eq!(screen.owed().asked.appearance(), (0, 0x18), "kept");
    }

    /// The navigation bar is clear where the system draws the scrim or the content chose the
    /// icons, and has a scrim of its own on an older system.
    #[test]
    fn the_navigation_bar_has_one_scrim() {
        let colors = |ask: &dyn Fn(&ActivityScreen) -> bool| {
            let screen = ActivityScreen::default();
            assert!(ask(&screen));
            [25, 28, 29].map(|api| {
                let api = AndroidApi::from_level(api);
                screen.owed().asked.navigation_color(api)
            })
        };
        assert_eq!(
            colors(&|screen| screen.stand_on(OpaqueColor::WHITE)),
            [Some(DARK_SCRIM), Some(LIGHT_SCRIM), Some(CLEAR)]
        );
        assert_eq!(
            colors(&|screen| screen.stand_on(OpaqueColor::BLACK)),
            [Some(DARK_SCRIM), Some(DARK_SCRIM), Some(CLEAR)]
        );
        assert_eq!(
            colors(&|screen| screen.ask_icons(SystemBar::Navigation, Dark)),
            [Some(DARK_SCRIM), Some(CLEAR), Some(CLEAR)]
        );
        assert_eq!(
            colors(&|screen| screen.ask_icons(SystemBar::Navigation, Light)),
            [Some(CLEAR); 3]
        );
        assert_eq!(
            colors(&|screen| screen.ask_icons(SystemBar::Status, Dark)),
            [None; 3],
            "the other bar"
        );
    }

    /// The window is fullscreen once the bars were hidden and while it has the
    /// display to itself, and the loop hears of each change once.
    #[test]
    fn a_window_is_fullscreen_while_it_has_the_display() {
        let screen = ActivityScreen::default();
        assert!(screen.ask_fullscreen(true));
        assert!(!screen.is_fullscreen(), "asked, not written");
        assert!(!screen.take_change());
        screen.wrote(screen.owed().asked);
        assert!(screen.is_fullscreen());
        assert!(screen.take_change());
        assert!(!screen.take_change(), "told once");
        screen.found_display_shared(true);
        assert!(!screen.is_fullscreen() && screen.take_change());
        screen.found_display_shared(true);
        assert!(!screen.take_change(), "the same again");
        screen.found_display_shared(false);
        assert!(screen.is_fullscreen() && screen.take_change());

        assert!(screen.ask_fullscreen(false));
        assert!(!screen.is_fullscreen(), "asked out");
        assert!(screen.take_change());
        assert!(screen.ask_fullscreen(true));
        assert!(
            screen.is_fullscreen() && screen.take_change(),
            "a page after another is told that it is there"
        );
        assert!(!screen.owed().moves_bars(), "the bars never came back");
    }

    /// An Activity may be made anew while Android keeps the orientation the
    /// process before held: the first write gives it back, and no later one.
    #[test]
    fn the_first_write_gives_the_manifest_its_orientation_back() {
        let screen = ActivityScreen::default();
        assert!(screen.owed().turns());
        assert!(!screen.owed().moves_bars());
        screen.wrote(screen.owed().asked);
        assert!(!screen.owed().turns());
        assert!(screen.ask_orientation(Some(Portrait)));
        assert!(screen.owed().turns());
    }

    /// A window that opens takes neither the fullscreen nor the orientation of
    /// the one it replaces, and keeps the icons until it says which it wants.
    #[test]
    fn a_window_opens_without_what_the_one_before_asked() {
        let screen = ActivityScreen::default();
        assert!(!screen.open_window(false), "nothing to take back");
        assert!(screen.ask_fullscreen(true));
        assert!(screen.ask_orientation(Some(Landscape)));
        assert!(screen.ask_icons(SystemBar::Status, Dark));
        assert!(screen.open_window(false));
        let asked = screen.owed().asked;
        assert_eq!((asked.fullscreen, asked.orientation), (false, None));
        assert_eq!(asked.appearance(), (0x8, 0x8));
        assert!(screen.open_window(true), "or it opens in fullscreen");
        assert!(screen.owed().asked.fullscreen);
    }

    /// `ActivityInfo`'s values, and the bars' space below API 30.
    #[test]
    fn an_orientation_is_one_of_androids_and_a_hidden_bar_takes_no_space() {
        assert_eq!(
            [Portrait, Landscape, Current].map(requested_orientation),
            [1, 6, 14]
        );
        let stable = [63, 0, 126, 0];
        assert_eq!(bars_shown(stable, false), stable);
        assert_eq!(bars_shown(stable, true), [0; 4]);
    }
}
