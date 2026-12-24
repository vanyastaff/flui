//! [`MaterialApp`] and [`ThemeMode`] — the Material application shell.
//!
//! Composed over `flui-widgets`' design-neutral `WidgetsApp`
//! (ADR-0042 §5, ADR-0028): `WidgetsApp`
//! knows nothing about this widget; this widget adds theme *selection*
//! ([`ThemeMode`] resolved against the ambient
//! `MediaQueryData::platform_brightness`) and theme *publication* (the
//! resolved [`ThemeData`] through the inherited [`Theme`](crate::Theme)), per presentation
//! — two windows resolving different brightness get different themes with
//! no process-global anything (ADR-0027, ADR-0042 §1).

use std::fmt;
use std::rc::Rc;

use flui_sdk::foundation::CreationSite;
use flui_sdk::painting::styling::{Color, OpaqueColor};
use flui_sdk::painting::typography::{FontWeight, TextFill, TextStyle};
use flui_sdk::platform::{Brightness, Locale};
use flui_sdk::view::BoxedView;
use flui_sdk::view::environment::{MediaQuery, PlatformConvention};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::__private::WindowBackground;
use flui_sdk::widgets::{
    AppBuilder, BoxedLocalizationsDelegate, DefaultSelectionControls, PageTransitions,
    RefreshIndicatorPhase, RefreshIndicatorStyle, Routable, Router, SizedBox, WidgetsApp,
};

use crate::page_transitions::dialog_transition;
use crate::progress_indicator::{CircularProgressIndicator, LoadingIndicator};
use crate::scaffold_messenger::ScaffoldMessenger;
use crate::selection_handles::MaterialHandles;
use crate::selection_toolbar::MaterialSelectionMenu;
use crate::theme::AnimatedTheme;
use crate::theme_data::MaterialStyle;
use crate::theme_data::ThemeData;

/// Which theme a [`MaterialApp`] uses.
///
/// Lives in `flui-material`, next to the [`ThemeData`] it selects between —
/// theme *selection* belongs to the design system that defines the tokens,
/// not the application framework (ADR-0042 §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a theme follows the platform or picks one of its two brightnesses"
)]
pub enum ThemeMode {
    /// Follow the platform's light/dark preference, read from the ambient
    /// `MediaQueryData::platform_brightness`.
    #[default]
    System,
    /// Select the light palette, regardless of platform brightness. Contrast
    /// still follows the ambient preference.
    Light,
    /// Select the dark palette, regardless of platform brightness. Contrast
    /// still follows the ambient preference; absent dark palettes fall back to
    /// [`MaterialApp::theme`].
    Dark,
}

impl ThemeMode {
    /// Whether this is [`ThemeMode::System`].
    #[must_use]
    pub fn is_system(self) -> bool {
        self == Self::System
    }

    /// Whether this is [`ThemeMode::Light`].
    #[must_use]
    pub fn is_light(self) -> bool {
        self == Self::Light
    }

    /// Whether this is [`ThemeMode::Dark`].
    #[must_use]
    pub fn is_dark(self) -> bool {
        self == Self::Dark
    }
}

/// The deliberately ugly fallback style for text rendered outside a
/// `Material`/`DefaultTextStyle`, passed to `WidgetsApp` as the
/// application-level text style. It has no underline decoration — FLUI's
/// [`TextStyle`] carries no decoration fields yet.
fn error_text_style() -> TextStyle {
    TextStyle {
        fill: Some(TextFill::Color(Color::from_argb(0xD0FF_0000))),
        font_family: Some("monospace".into()),
        font_size: Some(48.0),
        font_weight: Some(FontWeight::W900),
        ..TextStyle::default()
    }
}

/// Brightness selects a palette family; contrast selects an authored variant
/// within that family. Missing contrast variants retain ordinary selection.
fn resolve_theme(
    mode: ThemeMode,
    theme: Option<&Rc<ThemeData>>,
    dark_theme: Option<&Rc<ThemeData>>,
    high_contrast_theme: Option<&Rc<ThemeData>>,
    high_contrast_dark_theme: Option<&Rc<ThemeData>>,
    ctx: &dyn BuildContext,
) -> Rc<ThemeData> {
    let use_dark = mode.is_dark()
        || (mode.is_system()
            && MediaQuery::platform_brightness_of(ctx).unwrap_or(Brightness::Light)
                == Brightness::Dark);
    let contrast = if use_dark {
        high_contrast_dark_theme
    } else {
        high_contrast_theme
    };
    if let Some(contrast) = contrast
        && MediaQuery::high_contrast_of(ctx).unwrap_or(false)
    {
        return Rc::clone(contrast);
    }
    if use_dark && let Some(dark) = dark_theme {
        return Rc::clone(dark);
    }
    theme.map_or_else(|| Rc::new(ThemeData::default()), Rc::clone)
}

/// A Material application shell: [`WidgetsApp`] plus [`ThemeMode`]
/// resolution against the ambient platform brightness and publication of
/// the resolved [`ThemeData`] through [`Theme`](crate::Theme), with a
/// [`ScaffoldMessenger`] installed above the routing subtree.
///
/// See [`MaterialApp`]'s docs for composition order, named deferrals, and
/// documented behavior.
///
/// # Example
///
/// ```rust,ignore
/// use flui_material::{MaterialApp, ThemeData, ThemeMode};
///
/// flui::run_app(
///     MaterialApp::new(MyHome::new())
///         .theme(ThemeData::light())
///         .dark_theme(ThemeData::dark())
///         .theme_mode(ThemeMode::System),
/// )?;
/// ```
///
/// ## Deferred (named gaps, not silent ones)
///
/// - **`MaterialScrollBehavior`** — the app installs no `ScrollConfiguration`,
///   so its scroll views follow `DefaultScrollBehavior` until the Material
///   behavior lands with its scrollbar and overscroll indicator.
/// - **Material hero motion** — Material spec heroes fly along an arc; FLUI
///   has no arc tween yet, and the `Navigator`'s auto-installed default
///   controller already provides (linear) flights, so no hero-controller scope
///   is inserted here.
/// - **`MaterialLocalizations`** — FLUI ships no Material resource set yet;
///   when one lands its delegate is appended here. Caller delegates pass
///   through to `WidgetsApp` unchanged.
/// - **`Title`/`color`, restoration, debug overlays**
///   — deferred at the `WidgetsApp` layer; see its module docs.
///
/// ## Documented behavior
///
/// - With **no `MediaQuery` ancestor**, [`ThemeMode::System`] resolves against
///   `MediaQueryData::default()`'s brightness (light) rather than failing.
///   Under `run_app` the UI runtime always installs the live
///   root `MediaQuery`, so this path is reachable only from embedders and
///   harnesses that bypass it — and a panic inside `build` would surface as
///   a silently-childless subtree (the framework's build-error boundary),
///   which hides more than the fallback does.
///
/// ## Composition
///
/// `MaterialApp` hands `WidgetsApp` a builder that wraps the routing subtree
/// in, outermost first:
///
/// 1. [`Theme`](crate::Theme) — publishing the [`ThemeData`] resolved by
///    [`ThemeMode`] × ambient platform brightness and contrast preference.
/// 2. [`DefaultSelectionControls`], so the selection areas and text fields
///    below show Material's touch handles: drops in the theme's primary
///    colour, each with its square corner on the end it moves, and Material's
///    toolbar over a touch selection on Android: a card with round ends, 44 px
///    tall (the plain toolbar elsewhere).
/// 3. [`PageTransitions`]: the page transition
///    [`ThemeData::page_transitions_theme`] names for the tree's [`PlatformConvention`],
///    and the dialog fade for popups, which routes given no transitions of
///    their own adopt when the navigator installs them (ADR-0221). Material
///    page pushes therefore animate.
/// 4. [`RefreshIndicatorStyle`], so every `RefreshIndicator` below shows a
///    [`CircularProgressIndicator`], or a [`LoadingIndicator`] under a
///    [`MaterialStyle::Expressive`] theme: determinate with the pull's progress while
///    pulling, indeterminate while refreshing (ADR-0235).
/// 5. [`ScaffoldMessenger`], so `Scaffold`s anywhere below share one
///    snack-bar rail.
/// 6. The caller's [`builder`](MaterialApp::builder) hook, run from its own
///    child element so its context resolves the `Theme` published in step 1
///    (a builder nested inside a `Builder`).
#[derive(Clone, StatelessView)]
pub struct MaterialApp {
    routing: Routing,
    user_builder: Option<AppBuilder>,
    theme: Option<Rc<ThemeData>>,
    dark_theme: Option<Rc<ThemeData>>,
    high_contrast_theme: Option<Rc<ThemeData>>,
    high_contrast_dark_theme: Option<Rc<ThemeData>>,
    theme_mode: ThemeMode,
    locale: Option<Locale>,
    supported_locales: Option<Vec<Locale>>,
    localizations_delegates: Vec<BoxedLocalizationsDelegate>,
    #[view(site)]
    site: CreationSite,
}

impl fmt::Debug for MaterialApp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MaterialApp")
            .field("routing", &self.routing)
            .field("has_builder", &self.user_builder.is_some())
            .field("theme_mode", &self.theme_mode)
            .field("has_dark_theme", &self.dark_theme.is_some())
            .finish_non_exhaustive()
    }
}

impl MaterialApp {
    #[track_caller]
    fn bare() -> Self {
        Self {
            routing: Routing::Builder,
            user_builder: None,
            theme: None,
            dark_theme: None,
            high_contrast_theme: None,
            high_contrast_dark_theme: None,
            theme_mode: ThemeMode::System,
            locale: None,
            supported_locales: None,
            localizations_delegates: Vec::new(),
            site: CreationSite::here(),
        }
    }

    /// A Material app showing `home`, Flutter's `MaterialApp(home:)`: one page
    /// with no URL, on which popups open — see `WidgetsApp::new` for the
    /// seeding contract.
    #[must_use]
    #[track_caller]
    pub fn new(home: impl IntoView) -> Self {
        Self {
            routing: Routing::Home(home.into_view().boxed()),
            ..Self::bare()
        }
    }

    /// A Material app rooted in `router`, Flutter's `MaterialApp.router`: the
    /// [`Router`] is the app's routing subtree, below the Material bands, and
    /// its navigator is the app's only one (ADR-0330 §4).
    ///
    /// ```
    /// use flui_material::MaterialApp;
    /// use flui_sdk::view::prelude::*;
    /// use flui_sdk::widgets::{Routable, Router, Text};
    ///
    /// #[derive(Routable, Clone, PartialEq)]
    /// enum AppRoute {
    ///     #[route("/")]
    ///     Home,
    ///     #[route("/note/:id")]
    ///     Note { id: u32 },
    /// }
    ///
    /// let app = MaterialApp::router(Router::new(AppRoute::Home, |route: &AppRoute, _ctx| {
    ///     match route {
    ///         AppRoute::Home => Text::new("Home").into_view().boxed(),
    ///         AppRoute::Note { id } => Text::new(format!("Note {id}")).into_view().boxed(),
    ///     }
    /// }));
    /// # let _ = app;
    /// ```
    #[must_use]
    #[track_caller]
    pub fn router<R: Routable>(router: Router<R>) -> Self {
        Self {
            routing: Routing::Router(Box::new(WidgetsApp::router(router))),
            ..Self::bare()
        }
    }

    /// A Material app with no navigator: `builder` receives `None` and
    /// supplies the whole subtree — see `WidgetsApp::with_builder`. The
    /// Material bands ([`Theme`](crate::Theme), [`ScaffoldMessenger`]) still wrap it.
    #[must_use]
    #[track_caller]
    pub fn with_builder(
        builder: impl Fn(&dyn BuildContext, Option<BoxedView>) -> BoxedView + 'static,
    ) -> Self {
        Self {
            user_builder: Some(Rc::new(builder)),
            ..Self::bare()
        }
    }

    /// The light (or only) theme. Defaults to
    /// [`ThemeData::default`] (the M3 light baseline) when absent.
    #[must_use]
    pub fn theme(mut self, theme: impl Into<Rc<ThemeData>>) -> Self {
        self.theme = Some(theme.into());
        self
    }

    /// The theme used when dark is selected.
    /// Without one, dark selection falls back to [`theme`](Self::theme)
    /// (never an automatic dark derivation).
    #[must_use]
    pub fn dark_theme(mut self, theme: impl Into<Rc<ThemeData>>) -> Self {
        self.dark_theme = Some(theme.into());
        self
    }

    /// Light palette used when high contrast is requested. Without it, light
    /// selection uses [`theme`](Self::theme), then the default theme.
    #[must_use]
    pub fn high_contrast_theme(mut self, theme: impl Into<Rc<ThemeData>>) -> Self {
        self.high_contrast_theme = Some(theme.into());
        self
    }

    /// Dark palette used when high contrast is requested. Without it, dark
    /// selection uses [`dark_theme`](Self::dark_theme), then [`theme`](Self::theme),
    /// then the default theme. The light high-contrast slot is not a dark fallback.
    #[must_use]
    pub fn high_contrast_dark_theme(mut self, theme: impl Into<Rc<ThemeData>>) -> Self {
        self.high_contrast_dark_theme = Some(theme.into());
        self
    }

    /// How [`theme`](Self::theme) vs [`dark_theme`](Self::dark_theme) is
    /// chosen; default [`ThemeMode::System`].
    #[must_use]
    pub fn theme_mode(mut self, mode: ThemeMode) -> Self {
        self.theme_mode = mode;
        self
    }

    /// Wrap the routing subtree. Runs **below**
    /// the published [`Theme`](crate::Theme) and [`ScaffoldMessenger`], so `Theme::of`
    /// inside it resolves the theme this app just selected.
    #[must_use]
    pub fn builder(
        mut self,
        builder: impl Fn(&dyn BuildContext, Option<BoxedView>) -> BoxedView + 'static,
    ) -> Self {
        self.user_builder = Some(Rc::new(builder));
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

impl StatelessView for MaterialApp {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        // The Material builder, handed to `WidgetsApp` as its
        // builder: resolves the theme against the ambient MediaQuery *at the
        // builder's own altitude* (below `Localizations`, above routing) and
        // wraps the routing subtree in the Material bands. Field-specific
        // dependencies rerun this closure when the selected palette changes.
        let theme = self.theme.clone();
        let dark_theme = self.dark_theme.clone();
        let high_contrast_theme = self.high_contrast_theme.clone();
        let high_contrast_dark_theme = self.high_contrast_dark_theme.clone();
        let mode = self.theme_mode;
        let user_builder = self.user_builder.clone();
        let material_builder = move |ctx: &dyn BuildContext, child: Option<BoxedView>| {
            let resolved = resolve_theme(
                mode,
                theme.as_ref(),
                dark_theme.as_ref(),
                high_contrast_theme.as_ref(),
                high_contrast_dark_theme.as_ref(),
                ctx,
            );
            let inner: BoxedView = match &user_builder {
                // The nested-builder trick: the caller's builder runs from
                // its own element BELOW the Theme published here, so
                // `Theme::of` inside it resolves this resolved theme.
                Some(builder) => MaterialBuilderScope {
                    builder: Rc::clone(builder),
                    child,
                }
                .boxed(),
                None => child.unwrap_or_else(|| SizedBox::shrink().boxed()),
            };
            // Above the routing subtree, so its navigator adopts these for every
            // route given no transitions of its own (ADR-0221 D3).
            let page = resolved
                .page_transitions_theme
                .transition_for(PlatformConvention::of(ctx))
                .builder();
            let routes = PageTransitions::new(ScaffoldMessenger::new(inner))
                .page(page)
                .popup(dialog_transition());
            // Every `RefreshIndicator` below shows the theme's Material indicator.
            let style = resolved.style;
            let routes = RefreshIndicatorStyle::new(
                move |phase| material_refresh_indicator(style, phase),
                routes,
            );
            // Every selection below takes Material's drops, in the primary
            // colour of the theme this builder publishes, and its toolbar.
            let routes = DefaultSelectionControls::new(routes)
                .handles(MaterialHandles)
                .menu(MaterialSelectionMenu);
            // The window clears to the colour a `Scaffold` paints by default,
            // so no frame shows white under a dark theme (ADR-0469 §1); a
            // translucent surface leaves the window's colour as it is.
            let background = OpaqueColor::try_new(resolved.color_scheme.surface).ok();
            WindowBackground::new(background, AnimatedTheme::new(resolved, routes)).boxed()
        };

        match &self.routing {
            Routing::Home(home) => self
                .configure(WidgetsApp::new(home.clone()).builder(material_builder))
                .boxed(),
            Routing::Router(app) => self
                .configure((**app).clone().builder(material_builder))
                .boxed(),
            Routing::Builder => self
                .configure(WidgetsApp::with_builder(material_builder))
                .boxed(),
        }
    }
}

impl MaterialApp {
    /// The shell configuration both routing forms share.
    fn configure(&self, app: WidgetsApp) -> WidgetsApp {
        let app = app
            .localizations_delegates(self.localizations_delegates.clone())
            .text_style(error_text_style());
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

/// What a [`MaterialApp`] routes with.
#[derive(Clone)]
enum Routing {
    /// [`MaterialApp::new`]: one home page.
    Home(BoxedView),
    /// [`MaterialApp::router`]: the router shell, already built.
    Router(Box<WidgetsApp>),
    /// [`MaterialApp::with_builder`]: no routing.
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

/// Runs the caller's builder hook from its own element, below the [`Theme`](crate::Theme)
/// and [`ScaffoldMessenger`] bands: without an element boundary between them,
/// `Theme::of` inside the caller's builder could not see the theme published
/// above it.
#[derive(Clone, StatelessView)]
struct MaterialBuilderScope {
    builder: AppBuilder,
    child: Option<BoxedView>,
}

impl fmt::Debug for MaterialBuilderScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MaterialBuilderScope")
            .field("has_child", &self.child.is_some())
            .finish_non_exhaustive()
    }
}

impl StatelessView for MaterialBuilderScope {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        (self.builder)(ctx, self.child.clone())
    }
}

/// The indicator a [`RefreshIndicatorStyle`] under [`MaterialApp`] shows: for the baseline a
/// [`CircularProgressIndicator`], for Material 3 Expressive a [`LoadingIndicator`], each
/// filling with the pull, then running while refreshing.
fn material_refresh_indicator(
    style: MaterialStyle,
    phase: RefreshIndicatorPhase,
) -> Option<BoxedView> {
    let value = match phase {
        RefreshIndicatorPhase::Pulling { progress } => Some(progress),
        RefreshIndicatorPhase::Refreshing => None,
        _ => return None,
    };
    Some(match style {
        MaterialStyle::Expressive => LoadingIndicator::new().value(value).boxed(),
        _ => CircularProgressIndicator::new().value(value).boxed(),
    })
}
