//! The iOS-style application shell.
//!
//! Implementation notes: the shell composes `flui-widgets`' design-neutral
//! `WidgetsApp` (ADR-0042 §5, ADR-0028), which knows nothing about it. The
//! shell publishes the authored theme, not a resolution of it, so each
//! reader resolves it for its own context: a nested `MediaQuery` that
//! changes brightness or contrast changes the theme below it. The shell also
//! resolves the theme in its own `build` for the application text style, so
//! the dependencies that resolution registers rebuild the shell when the
//! platform brightness, contrast or accent changes. The published
//! [`CupertinoTheme`] and the page transition sit above the `WidgetsApp` so
//! its navigator and a `Router` read them.

use std::fmt;
use std::rc::Rc;

use flui_sdk::animation::{Curve, Interval, curves};
use flui_sdk::foundation::CreationSite;
use flui_sdk::painting::styling::{Color, HslColor, OpaqueColor};
use flui_sdk::platform::Locale;
use flui_sdk::rendering::objects::FocusRingStyle;
use flui_sdk::view::BoxedView;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::__private::WindowBackground;
use flui_sdk::widgets::{
    AppBuilder, BoxedLocalizationsDelegate, DefaultFocusRingStyle, DefaultSelectionControls,
    DefaultSelectionStyle, Opacity, PageTransitions, ParallaxPageTransition, RefreshIndicatorPhase,
    RefreshIndicatorStyle, Routable, Router, SelectionStyle, SizedBox, WidgetsApp,
};

use crate::activity_indicator::CupertinoActivityIndicator;
use crate::selection_handles::CupertinoHandles;
use crate::selection_toolbar::CupertinoSelectionMenu;
use crate::theme::{CupertinoTheme, CupertinoThemeData};

/// The dim under a page while the next one slides over it
/// (`_kCupertinoPageTransitionBarrierColor`,
/// `flutter/flutter@3.50.1 packages/flutter/lib/src/cupertino/route.dart:48`).
const PAGE_BARRIER: Color = Color::from_argb(0x1800_0000);

/// The radius of a refresh indicator's activity indicator
/// (`_kActivityIndicatorRadius`,
/// `flutter/flutter@3.50.2 packages/flutter/lib/src/cupertino/refresh.dart:21`).
const REFRESH_INDICATOR_RADIUS: f64 = 14.0;

/// The opacity of the primary colour a selection is highlighted with
/// (`flutter/flutter@3.50.2 packages/flutter/lib/src/cupertino/app.dart:671`).
const SELECTION_OPACITY: f64 = 0.2;

/// Flutter's Cupertino focus colour is the control's colour at this opacity,
/// with its lightness and saturation set to the two values below
/// (`kCupertinoFocusColorOpacity`, `kCupertinoFocusColorBrightness`,
/// `kCupertinoFocusColorSaturation`,
/// `flutter/flutter@3.50.2 packages/flutter/lib/src/cupertino/constants.dart:40-42`).
const FOCUS_OPACITY: f64 = 0.80;
/// See [`FOCUS_OPACITY`].
const FOCUS_LIGHTNESS: f32 = 0.69;
/// See [`FOCUS_OPACITY`].
const FOCUS_SATURATION: f32 = 0.835;
/// The width of a Cupertino focus outline
/// (`CupertinoButton`'s `BorderSide(width: 3.5, strokeAlign: strokeAlignOutside)`,
/// `flutter/flutter@3.50.2 packages/flutter/lib/src/cupertino/button.dart`).
const FOCUS_WIDTH: f64 = 3.5;

/// An iOS-style application shell: `WidgetsApp` under a published
/// [`CupertinoTheme`].
///
/// # Brightness
///
/// There is no `ThemeMode` (ADR-0042 §2). The theme's optional
/// [`brightness`](CupertinoThemeData::brightness) override wins when
/// set; otherwise every dynamic color resolves against the
/// `MediaQueryData::platform_brightness` of the context that reads the
/// theme, and a platform-brightness change re-resolves it.
///
/// # Page transition
///
/// The app installs `ParallaxPageTransition` (ADR-0221) as the ambient page
/// transition, so a [`Router`]'s pages slide in as Flutter's `CupertinoPage`
/// does: a page pops on a swipe from the leading edge, and the page below
/// dims under the incoming one (barrier color `0x18000000`) while it slides.
/// A page is a router route value, so `CupertinoPageRoute`'s `title`,
/// `previousTitle`, `fullscreenDialog` and `delegatedTransition` have no
/// counterpart.
///
/// # Selection, refresh and focus
///
/// The app highlights every selection below it with the theme's primary
/// colour at 20 %, focused or not, through `DefaultSelectionStyle`, and a
/// `RefreshIndicator` below it shows a `CupertinoActivityIndicator` of
/// radius 14: the ticks the pull has revealed, fading in over its first
/// 35 %, then spinning while the refresh runs, as Flutter's
/// `CupertinoSliverRefreshControl` draws it. Flutter's armed and done modes
/// have no phase here: the indicator spins from the release and goes when
/// the refresh completes. A focused control below draws one 3.5 px band of
/// Flutter's Cupertino focus colour, derived from the primary colour as
/// `CupertinoButton` derives it from its fill (`CupertinoColors.activeBlue`
/// by default), through `DefaultFocusRingStyle`; the band lies inside the
/// control's box, where Flutter strokes it outside the control's shape. A
/// selection below shows Flutter's Cupertino touch handles through
/// `DefaultSelectionControls`: a stem the height of the line with a knob
/// above it at the left end and below it at the right, in
/// `CupertinoColors::SYSTEM_BLUE`, and an invisible box over a caret's line,
/// reaching 5.25 px above and below it, that a drag of the caret starts on.
/// On iOS, Android and Fuchsia its commands show on Flutter's Cupertino toolbar: a
/// bar with corners of radius 8 and an arrow pointing at the selection,
/// one-pixel dividers between the commands, and chevrons stepping between
/// pages when they do not fit; on other platforms the plain toolbar.
///
/// # Not implemented
///
/// - `CupertinoThemeData.selectionHandleColor`: the touch handles are always
///   `CupertinoColors::SYSTEM_BLUE`, Flutter's default for it.
/// - No [`CupertinoUserInterfaceLevel`](crate::CupertinoUserInterfaceLevel)
///   is installed: without one a subtree is at the base level, the level
///   Flutter's app installs.
/// - The cursor colour Flutter's `DefaultSelectionStyle` also carries
///   (the primary colour): FLUI's `SelectionStyle` has no cursor colour.
/// - `CupertinoScrollBehavior`: the app installs no `ScrollConfiguration`, so
///   scroll views follow `DefaultScrollBehavior`.
/// - `HeroControllerScope` is not needed: the navigator installs a default
///   hero controller.
/// - `CupertinoLocalizations`: Cupertino's strings are messages of a catalog
///   (ADR-0550 §8), so the app adds no localizations delegate of its own.
/// - `Title`, `color`, restoration and debug overlays are not provided by the
///   `WidgetsApp` layer either.
///
/// Flutter reference: `flutter/flutter@3.50.1 packages/flutter/lib/src/cupertino/app.dart`.
///
/// # Example
///
/// ```rust,ignore
/// use flui_cupertino::{CupertinoApp, CupertinoThemeData};
/// use flui_sdk::platform::Brightness;
///
/// // Optional: pin brightness instead of following the platform.
/// let mut theme = CupertinoThemeData::default();
/// theme.brightness = Some(Brightness::Dark);
/// flui::run_app(CupertinoApp::new(MyHome::new()).theme(theme))?;
/// ```
#[derive(Clone, StatelessView)]
pub struct CupertinoApp {
    routing: Routing,
    builder: Option<AppBuilder>,
    theme: Option<CupertinoThemeData>,
    locale: Option<Locale>,
    supported_locales: Option<Vec<Locale>>,
    localizations_delegates: Vec<BoxedLocalizationsDelegate>,
    #[view(site)]
    site: CreationSite,
}

impl fmt::Debug for CupertinoApp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CupertinoApp")
            .field("routing", &self.routing)
            .field("has_builder", &self.builder.is_some())
            .field("has_theme", &self.theme.is_some())
            .finish_non_exhaustive()
    }
}

impl CupertinoApp {
    #[track_caller]
    fn bare(routing: Routing) -> Self {
        Self {
            routing,
            builder: None,
            theme: None,
            locale: None,
            supported_locales: None,
            localizations_delegates: Vec::new(),
            site: CreationSite::here(),
        }
    }

    /// A Cupertino app showing `home`, Flutter's `CupertinoApp(home:)`: one
    /// page with no URL, on which popups open — see `WidgetsApp::new` for the
    /// seeding contract.
    #[must_use]
    #[track_caller]
    pub fn new(home: impl IntoView) -> Self {
        Self::bare(Routing::Home(home.into_view().boxed()))
    }

    /// A Cupertino app rooted in `router`, Flutter's `CupertinoApp.router`:
    /// the [`Router`] is the app's routing subtree, under the published
    /// [`CupertinoTheme`], and its navigator is the app's only one
    /// (ADR-0330 §4).
    ///
    /// ```
    /// use flui_cupertino::CupertinoApp;
    /// use flui_sdk::view::prelude::*;
    /// use flui_sdk::widgets::{Routable, Router, Text};
    ///
    /// #[derive(Routable, Clone, PartialEq)]
    /// enum AppRoute {
    ///     #[route("/")]
    ///     Home,
    /// }
    ///
    /// let app = CupertinoApp::router(Router::new(AppRoute::Home, |_route: &AppRoute, _ctx| {
    ///     Text::new("Home").into_view().boxed()
    /// }));
    /// # let _ = app;
    /// ```
    #[must_use]
    #[track_caller]
    pub fn router<R: Routable>(router: Router<R>) -> Self {
        Self::bare(Routing::Router(Box::new(WidgetsApp::router(router))))
    }

    /// A Cupertino app with no navigator: `builder` receives `None` and
    /// supplies the whole subtree — see `WidgetsApp::with_builder`. The
    /// [`CupertinoTheme`] still wraps it.
    #[must_use]
    #[track_caller]
    pub fn with_builder(
        builder: impl Fn(&dyn BuildContext, Option<BoxedView>) -> BoxedView + 'static,
    ) -> Self {
        Self {
            builder: Some(Rc::new(builder)),
            ..Self::bare(Routing::Builder)
        }
    }

    /// The app-wide theme, default
    /// [`CupertinoThemeData::default`]. Its optional brightness override is
    /// the only brightness knob (there is no `ThemeMode`).
    #[must_use]
    pub fn theme(mut self, theme: CupertinoThemeData) -> Self {
        self.theme = Some(theme);
        self
    }

    /// Wraps the routing subtree. The published [`CupertinoTheme`] sits above
    /// the whole `WidgetsApp`, so the builder's context resolves it without
    /// a wrapper of its own; what the builder returns is wrapped in turn in the
    /// app's selection menu, so a `DefaultSelectionControls` the builder
    /// returns still decides for the subtree below it.
    #[must_use]
    pub fn builder(
        mut self,
        builder: impl Fn(&dyn BuildContext, Option<BoxedView>) -> BoxedView + 'static,
    ) -> Self {
        self.builder = Some(Rc::new(builder));
        self
    }

    /// Force this locale — see `WidgetsApp::locale` for the
    /// resolved-against-supported contract.
    #[must_use]
    pub fn locale(mut self, locale: Locale) -> Self {
        self.locale = Some(locale);
        self
    }

    /// The locales this application supports — see
    /// `WidgetsApp::supported_locales`, its default included.
    ///
    /// # Panics
    ///
    /// An empty list always fails: debug builds panic here, at
    /// construction; release builds panic later, during build, when locale
    /// resolution reads the first supported locale.
    #[must_use]
    pub fn supported_locales(mut self, locales: Vec<Locale>) -> Self {
        debug_assert!(
            !locales.is_empty(),
            "BUG: supported_locales requires at least one locale \
             (Flutter asserts supportedLocales.isNotEmpty)"
        );
        self.supported_locales = Some(locales);
        self
    }

    /// Delegates producing this application's localized resources — see
    /// `WidgetsApp::localizations_delegates` for the ordering contract.
    #[must_use]
    pub fn localizations_delegates(mut self, delegates: Vec<BoxedLocalizationsDelegate>) -> Self {
        self.localizations_delegates = delegates;
        self
    }
}

impl StatelessView for CupertinoApp {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let theme = self.theme.clone().unwrap_or_default();
        // Resolved in this element's own context for the application-level
        // text style; the dependencies it registers re-run this build when
        // the ambient brightness, contrast or accent changes.
        let resolved = theme.resolve(ctx);
        let text_style = resolved.text_theme.text_style;

        let app = match &self.routing {
            Routing::Home(home) => self
                .configure(WidgetsApp::new(home.clone()), text_style)
                .boxed(),
            Routing::Router(app) => self.configure((**app).clone(), text_style).boxed(),
            Routing::Builder => {
                let builder = self
                    .builder
                    .clone()
                    .expect("BUG: CupertinoApp::with_builder always sets a builder");
                // `configure` installs the builder again; the shell needs one
                // to start from.
                self.configure(
                    WidgetsApp::with_builder(move |ctx, child| builder(ctx, child)),
                    text_style,
                )
                .boxed()
            }
        };

        // The published theme, the selection and refresh styles and the page
        // transition sit ABOVE the WidgetsApp, so its navigator and a
        // Router's read them. The theme is the authored data: each reader
        // resolves it for its own context. A selection is highlighted with
        // the primary colour as resolved here, focused or not, as Flutter's
        // `CupertinoApp` does (it has no dimmed highlight).
        let app = PageTransitions::new(app)
            .page(Rc::new(ParallaxPageTransition::new().barrier(PAGE_BARRIER)));
        let app = RefreshIndicatorStyle::new(cupertino_refresh_indicator, app);
        let highlight = resolved.primary_color.with_opacity(SELECTION_OPACITY);
        let app = DefaultSelectionStyle::new(SelectionStyle::new(highlight, highlight), app);
        let app = DefaultFocusRingStyle::new(focus_ring(resolved.primary_color), app);
        // A selection below takes the stem-and-knob handles; WidgetsApp's own
        // scope beneath sets only the menu, so these reach every page.
        let app = DefaultSelectionControls::new(app).handles(CupertinoHandles);
        // The window clears to the colour a page scaffold paints by default,
        // so no frame shows white under a dark theme (ADR-0469 §1); a
        // translucent background leaves the window's colour as it is.
        let background = OpaqueColor::try_new(resolved.scaffold_background_color).ok();
        CupertinoTheme::new(theme, WindowBackground::new(background, app))
    }
}

/// The indicator a `RefreshIndicator` shows under a [`CupertinoApp`], as
/// Flutter's `CupertinoSliverRefreshControl.buildRefreshIndicator` builds it
/// (`flutter/flutter@3.50.2 packages/flutter/lib/src/cupertino/refresh.dart:378-437`):
/// while pulling, the ticks the pull has revealed, fading in over the first
/// 35% of the pull; while refreshing, the spinning indicator.
fn cupertino_refresh_indicator(phase: RefreshIndicatorPhase) -> Option<BoxedView> {
    match phase {
        RefreshIndicatorPhase::Pulling { progress } => {
            let opacity = Interval::new(0.0, 0.35, curves::EASE_IN_OUT).transform(progress);
            Some(
                Opacity::new(opacity)
                    .child(
                        CupertinoActivityIndicator::partially_revealed(progress)
                            .radius(REFRESH_INDICATOR_RADIUS),
                    )
                    .boxed(),
            )
        }
        RefreshIndicatorPhase::Refreshing => Some(
            CupertinoActivityIndicator::new()
                .radius(REFRESH_INDICATOR_RADIUS)
                .boxed(),
        ),
        _ => None,
    }
}

/// The focus ring every control below a [`CupertinoApp`] draws: one band of
/// Flutter's Cupertino focus colour, derived from `primary` as
/// `CupertinoButton` derives it from `CupertinoColors.activeBlue`, the
/// default primary colour. A control draws its ring inside its own box, as
/// every FLUI ring is drawn, where Flutter strokes the outline outside the
/// control's rounded shape.
fn focus_ring(primary: Color) -> FocusRingStyle {
    let focus = HslColor::from(primary.with_opacity(FOCUS_OPACITY))
        .with_lightness(FOCUS_LIGHTNESS)
        .with_saturation(FOCUS_SATURATION);
    FocusRingStyle {
        outer: Color::from(focus),
        inner: Color::TRANSPARENT,
        outer_width: FOCUS_WIDTH,
        inner_width: 0.0,
    }
}

impl CupertinoApp {
    /// The shell configuration every routing form shares.
    fn configure(
        &self,
        app: WidgetsApp,
        text_style: flui_sdk::painting::typography::TextStyle,
    ) -> WidgetsApp {
        // Every selection below takes Cupertino's toolbar. WidgetsApp's own
        // selection scope installs the plain menu above its builder, so the
        // menu is installed here, around what the builder returns.
        let user_builder = self.builder.clone();
        let app = app.builder(move |ctx, child| {
            let content = match &user_builder {
                Some(builder) => builder(ctx, child),
                None => child.unwrap_or_else(|| SizedBox::shrink().boxed()),
            };
            DefaultSelectionControls::new(content)
                .menu(CupertinoSelectionMenu)
                .boxed()
        });
        let app = app
            .localizations_delegates(self.localizations_delegates.clone())
            .text_style(text_style);
        let app = match &self.supported_locales {
            Some(locales) => app.supported_locales(locales.clone()),
            None => app,
        };
        match &self.locale {
            Some(locale) => app.locale(locale.clone()),
            None => app,
        }
    }
}

/// What a [`CupertinoApp`] routes with.
#[derive(Clone)]
enum Routing {
    /// [`CupertinoApp::new`]: one home page.
    Home(BoxedView),
    /// [`CupertinoApp::router`]: the router shell, already built.
    Router(Box<WidgetsApp>),
    /// [`CupertinoApp::with_builder`]: no routing.
    Builder,
}

impl fmt::Debug for Routing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Home(_) => "Home",
            Self::Router(_) => "Router",
            Self::Builder => "Builder",
        })
    }
}
