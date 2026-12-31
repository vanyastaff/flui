//! [`Dialog`] — the M3 dialog surface; [`AlertDialog`] — the title/content/
//! actions composition built on top of it; [`show_dialog`] — pushes either
//! one as a modal popup route.

use std::rc::Rc;

use flui_sdk::foundation::CreationSite;
use flui_sdk::geometry::Radius;
use flui_sdk::painting::paint::Clip;
use flui_sdk::painting::styling::BorderRadius;
use flui_sdk::painting::typography::TextStyle;
use flui_sdk::rendering::BoxConstraints;
use flui_sdk::rendering::objects::{
    CrossAxisAlignment, MainAxisAlignment, MainAxisSize, OverflowBarAlignment,
};
use flui_sdk::semantics::{SemanticsAnchor, SemanticsRole};
use flui_sdk::view::environment::MediaQuery;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    Align, Column, ConstrainedBox, DefaultTextStyle, Flexible, IntrinsicWidth, MergeSemantics,
    OverflowBar, Padding, PageError, PageHandle, PopupRoute, RouteResult, SafeArea, Semantics,
    WidgetsMessages,
};
use flui_sdk::{
    geometry::EdgeInsets,
    painting::{Alignment, styling::Color},
};

use crate::material::Material;
use crate::shape::MaterialShape;
use crate::theme::Theme;
use crate::theme_data::ThemeData;

/// The M3 dialog's default elevation.
const DEFAULT_ELEVATION: f64 = 6.0;
/// The M3 dialog's default corner radius.
const DEFAULT_CORNER_RADIUS: f64 = 28.0;
/// The fallback `constraints.minWidth` for a dialog.
const DEFAULT_MIN_WIDTH: f64 = 280.0;
/// The default horizontal inset padding around a dialog.
const INSET_PADDING_HORIZONTAL: f64 = 40.0;
/// The default vertical inset padding around a dialog.
const INSET_PADDING_VERTICAL: f64 = 24.0;

/// The Material dialog surface: an elevated, rounded, centered
/// [`Material`] panel inset from the screen edges.
///
/// Typically reached through [`AlertDialog`] rather than built directly.
///
/// ```rust
/// use flui_material::Dialog;
/// use flui_sdk::widgets::Text;
///
/// let _dialog = Dialog::new().child(Text::new("Dialog content"));
/// ```
///
/// ## `Dialog` — M3 defaults
///
/// | Token | Value | Flutter |
/// |---|---|---|
/// | `alignment` | `Alignment.center` | `_DialogDefaultsM3` constructor |
/// | `backgroundColor` | `ColorScheme.surfaceContainerHigh` | `_DialogDefaultsM3.backgroundColor` |
/// | `shadowColor` | `Colors.transparent` | `_DialogDefaultsM3.shadowColor` |
/// | `elevation` | `6.0` | `_DialogDefaultsM3` constructor |
/// | `shape` | `RoundedRectangleBorder(borderRadius: 28.0)` | `_DialogDefaultsM3` constructor |
/// | `clipBehavior` | `Clip.none` | `_DialogDefaultsM3` constructor |
/// | `insetPadding` | `EdgeInsets.symmetric(horizontal: 40.0, vertical: 24.0)` | `_defaultInsetPadding` |
/// | `constraints` | `BoxConstraints(minWidth: 280.0)` | `Dialog.build` |
///
/// A dialog has no surface tint: see [`Material`]'s "No surface tint".
///
/// The dialog stands in the room the soft keyboard leaves: its inset is counted from the
/// keyboard's edge ([`MediaQueryData::view_insets`]), in the frame the keyboard moves, and its
/// content reads no view insets, so it makes no room for the keyboard a second time. Flutter
/// follows the keyboard with a 100 ms `AnimatedPadding`, during which the dialog can be partly under
/// it; here there is no such time. The safe area is left to [`show_dialog`]. A keyboard that
/// floats over the window covers no edge, and the dialog does not move from it.
///
/// `insetAnimationDuration`/`insetAnimationCurve` are therefore not ported, and [`Material`] applies
/// every prop immediately (see its "no implicit shape/elevation animation" scope note).
///
/// [`MediaQueryData::view_insets`]: flui_sdk::view::environment::MediaQueryData::view_insets
///
/// `Dialog.fullscreen` (`_fullscreen`, `_DialogFullscreenDefaultsM3`) is not
/// ported either — no caller yet.
#[derive(Clone, StatelessView)]
pub struct Dialog {
    color: Option<Color>,
    elevation: Option<f64>,
    shadow_color: Option<Color>,
    shape: Option<MaterialShape>,
    clip_behavior: Option<Clip>,
    alignment: Option<Alignment>,
    inset_padding: Option<EdgeInsets>,
    constraints: Option<BoxConstraints>,
    /// `Dialog`, or `AlertDialog` when [`AlertDialog`] builds it.
    role: SemanticsRole,
    /// The title naming the dialog, when [`AlertDialog`] has one.
    labelled_by: Option<SemanticsAnchor>,
    child: Option<BoxedView>,
    #[view(site)]
    site: CreationSite,
}

impl std::fmt::Debug for Dialog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dialog")
            .field("color", &self.color)
            .field("elevation", &self.elevation)
            .field("shape", &self.shape)
            .field("clip_behavior", &self.clip_behavior)
            .field("alignment", &self.alignment)
            .field("inset_padding", &self.inset_padding)
            .finish_non_exhaustive()
    }
}

impl Default for Dialog {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl Dialog {
    /// A `Dialog` with no child, with every visual property falling
    /// through to `_DialogDefaultsM3` (see [`Dialog`]'s token table).
    /// Flutter's `Dialog.child` is nullable: an empty dialog is its
    /// surface at the minimum width.
    #[track_caller]
    pub fn new() -> Self {
        Self {
            color: None,
            elevation: None,
            shadow_color: None,
            shape: None,
            clip_behavior: None,
            alignment: None,
            inset_padding: None,
            constraints: None,
            role: SemanticsRole::Dialog,
            labelled_by: None,
            child: None,
            site: CreationSite::here(),
        }
    }

    /// Sets the content the dialog's surface holds.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Some(BoxedView::new(child.into_view()));
        self
    }

    /// Overrides the dialog surface's background color.
    #[must_use]
    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    /// Overrides the dialog's elevation.
    #[must_use]
    pub fn elevation(mut self, elevation: f64) -> Self {
        self.elevation = Some(elevation);
        self
    }

    /// Overrides the color of the shadow the elevation casts. Defaults to
    /// transparent: the M3 dialog casts no shadow at any elevation.
    #[must_use]
    pub fn shadow_color(mut self, color: Color) -> Self {
        self.shadow_color = Some(color);
        self
    }

    /// Overrides the dialog's shape.
    #[must_use]
    pub fn shape(mut self, shape: MaterialShape) -> Self {
        self.shape = Some(shape);
        self
    }

    /// Overrides the dialog's clip behavior. Defaults to [`Clip::None`].
    #[must_use]
    pub fn clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = Some(clip_behavior);
        self
    }

    /// Overrides where the dialog sits within its inset padding. Defaults to
    /// [`Alignment::CENTER`].
    #[must_use]
    pub fn alignment(mut self, alignment: Alignment) -> Self {
        self.alignment = Some(alignment);
        self
    }

    /// Overrides the padding between the screen edges and the dialog.
    /// Defaults to `EdgeInsets.symmetric(horizontal: 40.0, vertical: 24.0)`.
    #[must_use]
    pub fn inset_padding(mut self, inset_padding: EdgeInsets) -> Self {
        self.inset_padding = Some(inset_padding);
        self
    }

    /// Overrides the dialog's size constraints. Defaults to
    /// `BoxConstraints(minWidth: 280.0)`.
    #[must_use]
    pub fn constraints(mut self, constraints: BoxConstraints) -> Self {
        self.constraints = Some(constraints);
        self
    }
}

/// [`Dialog`]'s theme-resolved surface style — see [`resolve_style`]'s doc
/// comment for the widget → theme → default cascade. Factored out for the
/// same reason [`crate::app_bar`]'s `ResolvedAppBarStyle` is.
struct ResolvedDialogStyle {
    color: Color,
    elevation: f64,
    shadow_color: Color,
    shape: MaterialShape,
}

/// Resolve `Dialog`'s M3 defaults through the widget → theme → default
/// cascade, per field: `color`/`elevation`/`shape` each fall back through
/// `ThemeData.dialog_theme`'s own field before the `_DialogDefaultsM3`
/// constant: `backgroundColor ?? dialogTheme.backgroundColor ??
/// defaults.backgroundColor` (and the `elevation`/`shape` equivalents).
fn resolve_style(
    theme: &ThemeData,
    color: Option<Color>,
    elevation: Option<f64>,
    shadow_color: Option<Color>,
    shape: Option<MaterialShape>,
) -> ResolvedDialogStyle {
    let dialog_theme = theme.dialog_theme.as_ref();

    let color = color
        .or_else(|| dialog_theme.and_then(|t| t.background_color))
        .unwrap_or(theme.color_scheme.surface_container_high);
    let elevation = elevation
        .or_else(|| dialog_theme.and_then(|t| t.elevation))
        .unwrap_or(DEFAULT_ELEVATION);
    let shadow_color = shadow_color
        .or_else(|| dialog_theme.and_then(|t| t.shadow_color))
        .unwrap_or(Color::TRANSPARENT);
    let shape = shape
        .or_else(|| dialog_theme.and_then(|t| t.shape))
        .unwrap_or_else(|| {
            MaterialShape::RoundedRect(BorderRadius::all(Radius::circular(DEFAULT_CORNER_RADIUS)))
        });

    ResolvedDialogStyle {
        color,
        elevation,
        shadow_color,
        shape,
    }
}

impl StatelessView for Dialog {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let theme = Theme::of(ctx);
        let ResolvedDialogStyle {
            color,
            elevation,
            shadow_color,
            shape,
        } = resolve_style(
            &theme,
            self.color,
            self.elevation,
            self.shadow_color,
            self.shape,
        );
        let inset_padding = self.inset_padding.unwrap_or_else(|| {
            EdgeInsets::symmetric(INSET_PADDING_VERTICAL, INSET_PADDING_HORIZONTAL)
        });
        // The dialog makes room for the keyboard, so nothing in it does so again.
        let mut media = MediaQuery::of(ctx);
        media.view_padding = media.padding();
        let covered = std::mem::take(&mut media.view_insets);
        let constraints = self.constraints.unwrap_or_else(|| {
            BoxConstraints::new(DEFAULT_MIN_WIDTH, f64::INFINITY, 0.0, f64::INFINITY)
        });

        // One modal node for the whole surface: assistive technology
        // announces a dialog, named by its title, and stays inside it.
        let mut semantics = Semantics::new().container(true).role(self.role).modal(true);
        if let Some(title) = &self.labelled_by {
            semantics = semantics.labelled_by(title.clone());
        } else if self.role == SemanticsRole::AlertDialog {
            // An alert without a title is named for what it is, as Flutter
            // 3.50.1 names it by `alertDialogLabel`.
            semantics = semantics.label(WidgetsMessages::ALERT_DIALOG.resolve(ctx));
        }
        let mut material = Material::new()
            .color(color)
            .elevation(elevation)
            .shadow_color(shadow_color)
            .shape(shape)
            .clip_behavior(self.clip_behavior.unwrap_or(Clip::None));
        if let Some(child) = &self.child {
            material = material.child(child.clone());
        }
        Padding::new(covered + inset_padding).child(MediaQuery::new(
            media,
            Align::new(self.alignment.unwrap_or(Alignment::CENTER))
                .child(ConstrainedBox::new(constraints).child(semantics.child(material))),
        ))
    }
}

/// The 8px gap between adjacent `actions` — `(buttonPadding?.horizontal ??
/// 16) / 2` with `buttonPadding` at its `null` default.
const ACTION_SPACING: f64 = 8.0;

/// A Material Design alert dialog: an optional title, an optional content
/// body, and its actions, composed onto a [`Dialog`] surface.
///
/// See [`AlertDialog`]'s docs for the exact padding/style table and the named
/// deferrals (icon slot, scrollable content, semantics).
///
/// ```rust
/// use flui_material::AlertDialog;
/// use flui_sdk::view::ViewExt;
/// use flui_sdk::widgets::Text;
///
/// let _dialog = AlertDialog::new()
///     .title(Text::new("Delete this?"))
///     .content(Text::new("This cannot be undone."))
///     .actions(vec![Text::new("Cancel").boxed(), Text::new("Delete").boxed()]);
/// ```
///
/// ## `AlertDialog`
///
/// Ported: `title`, `content`, `actions`, composed into Flutter's
/// `Column(mainAxisSize: min, crossAxisAlignment: stretch)` wrapped in
/// `IntrinsicWidth`, with the fixed M3 padding/style defaults
/// `_DialogDefaultsM3` and `AlertDialog.build` compute when `icon`,
/// `titlePadding`, `contentPadding`, `actionsPadding`, and every alignment
/// knob are left at their Flutter defaults (which is the only configuration
/// this crate offers — see below). The non-scrollable `columnChildren` branch's
/// `if (contentWidget != null) Flexible(child: contentWidget)` is ported too —
/// content is wrapped in
/// [`Flexible`] (the default loose fit, matching
/// Flutter's own unqualified `Flexible(...)`) so content taller than the
/// `Dialog`'s available height shrinks instead of overflowing.
///
/// | Slot | Padding (`EdgeInsets`) | Text style |
/// |---|---|---|
/// | `title` | `left/top/right: 24, bottom: 0 if content else 20` | `TextTheme.headlineSmall` |
/// | `content` | `left/right/bottom: 24, top: 16` | `TextTheme.bodyMedium` |
/// | `actions` | `left/right/bottom: 24, top: 0` | — (each action keeps its own style) |
///
/// `TextTheme.headlineSmall`/`bodyMedium` are read straight off
/// [`ThemeData::text_theme`](crate::ThemeData::text_theme), which already
/// carries the M3 uniform-recolor-to-`onSurface` FLUI applies at
/// [`ThemeData::light`](crate::ThemeData::light)/[`dark`](crate::ThemeData::dark)
/// construction (see that module's `default_text_theme` doc) — Flutter's
/// own `Typography.material2021` reduces to the identical `onSurface` color
/// for every role regardless of brightness, so no extra recolor step is
/// needed here.
///
/// Actions are laid out in an [`OverflowBar`]: in a row at the trailing edge with 8 px between two
/// of them, and, where a narrow window, long labels or a large text size make that row too wide, in
/// a column at the same edge, the first action at the top. That is Flutter's
/// `OverflowBar(alignment: end, spacing: (buttonPadding?.horizontal ?? 16) / 2, overflowAlignment:
/// end)` with `buttonPadding` always at its `null` default. `buttonPadding` itself is not exposed:
/// Flutter only ever consumes it for that spacing calculation, never as a per-button pad, so
/// there is nothing else to wire.
///
/// ### Deferred, and named
///
/// - **`icon`/`iconPadding`/`iconColor`** — the optional icon slot above the
///   title.
/// - **`scrollable`** — the `SingleChildScrollView`-wrapped title/content
///   variant for overflow-prone dialogs.
/// - **`actionsOverflowAlignment`/`actionsOverflowDirection`/
///   `actionsOverflowButtonSpacing`**: the column of actions is always at the trailing edge,
///   downward, with no spacing between two.
/// - **Per-instance `titlePadding`/`contentPadding`/`actionsPadding`/
///   `actionsAlignment`/`buttonPadding` overrides**, and forwarding
///   `backgroundColor`/`elevation`/`shape`/`insetPadding`/`alignment`/
///   `constraints` through to the underlying [`Dialog`] — construct a
///   [`Dialog`] directly when any of those need to vary; `AlertDialog` is a
///   fixed M3 composition for now.
/// - **`semanticLabel`**: the dialog node is modal and announced by role
///   (`Dialog`, `AlertDialog`); an `AlertDialog` is named by its title
///   (ADR-0205), or without one by `WidgetsMessages::ALERT_DIALOG` ("Alert"),
///   and a bare `Dialog` by nothing. No label of the caller's replaces either.
/// - **`AlertDialog.adaptive`** — the Cupertino/Material platform switch.
#[derive(Clone, StatelessView)]
pub struct AlertDialog {
    title: Option<BoxedView>,
    content: Option<BoxedView>,
    actions: Vec<BoxedView>,
    #[view(site)]
    site: CreationSite,
}

impl std::fmt::Debug for AlertDialog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AlertDialog")
            .field("has_title", &self.title.is_some())
            .field("has_content", &self.content.is_some())
            .field("action_count", &self.actions.len())
            .finish_non_exhaustive()
    }
}

impl Default for AlertDialog {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl AlertDialog {
    /// An `AlertDialog` with no title, content, or actions.
    #[must_use]
    #[track_caller]
    pub fn new() -> Self {
        Self {
            title: None,
            content: None,
            actions: Vec::new(),
            site: CreationSite::here(),
        }
    }

    /// Sets the title, shown above the content in `TextTheme.headlineSmall`.
    #[must_use]
    pub fn title(mut self, title: impl IntoView) -> Self {
        self.title = Some(BoxedView::new(title.into_view()));
        self
    }

    /// Sets the content, shown below the title in `TextTheme.bodyMedium`.
    #[must_use]
    pub fn content(mut self, content: impl IntoView) -> Self {
        self.content = Some(BoxedView::new(content.into_view()));
        self
    }

    /// Sets the actions shown at the bottom: a row at the trailing edge, or a column there where the
    /// row is too wide. An action takes the width it needs: a `Spacer` or an `Expanded` is refused
    /// when the dialog is mounted. Pass each
    /// action already boxed (`.boxed()`, from [`ViewExt`]) since actions are
    /// typically a heterogeneous mix of button types.
    #[must_use]
    pub fn actions(mut self, actions: Vec<BoxedView>) -> Self {
        self.actions = actions;
        self
    }
}

/// `AlertDialog`'s title text style, through the theme → default cascade —
/// no per-instance `AlertDialog::title_style` override exists yet (named
/// deferral, see [`AlertDialog`]'s docs), so there is no widget tier here. The
/// cascade is `titleTextStyle ?? dialogTheme.titleTextStyle ??
/// defaults.titleTextStyle!`, narrowed to the theme/default tiers this
/// crate exposes. Factored out as a pure
/// function (like `Dialog`'s own `resolve_style`) so the cascade is
/// unit-testable without mounting a widget tree.
fn resolve_title_style(theme: &ThemeData) -> TextStyle {
    theme
        .dialog_theme
        .as_ref()
        .and_then(|t| t.title_text_style.clone())
        .unwrap_or_else(|| theme.text_theme.headline_small.clone().unwrap_or_default())
}

/// `AlertDialog`'s content text style — same theme → default cascade as
/// [`resolve_title_style`]: `contentTextStyle ??
/// dialogTheme.contentTextStyle ?? defaults.contentTextStyle!`.
fn resolve_content_style(theme: &ThemeData) -> TextStyle {
    theme
        .dialog_theme
        .as_ref()
        .and_then(|t| t.content_text_style.clone())
        .unwrap_or_else(|| {
            let body = theme.text_theme.body_medium.clone().unwrap_or_default();
            body.with_color(theme.color_scheme.on_surface_variant)
        })
}

impl StatelessView for AlertDialog {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let theme = Theme::of(ctx);
        let mut children: Vec<BoxedView> = Vec::new();
        // Created per build, for both ends at once: the title's node and the
        // dialog naming itself by it (ADR-0205).
        let title_anchor = self.title.as_ref().map(|_| SemanticsAnchor::new());

        if let (Some(title), Some(anchor)) = (&self.title, &title_anchor) {
            let title_bottom = if self.content.is_some() { 0.0 } else { 20.0 };
            children.push(
                Padding::new(EdgeInsets::new(24.0, 24.0, title_bottom, 24.0))
                    // Merged into one node with the anchor, so the node the
                    // dialog is named by carries the title's text even when
                    // the title forms semantics boundaries of its own.
                    .child(
                        MergeSemantics::new().child(Semantics::new().anchor(anchor.clone()).child(
                            DefaultTextStyle::new(resolve_title_style(&theme), title.clone()),
                        )),
                    )
                    .boxed(),
            );
        }

        if let Some(content) = &self.content {
            // The default loose fit lets content taller than the Dialog's
            // available height shrink instead of overflowing.
            children.push(
                Flexible::new(Padding::new(EdgeInsets::new(16.0, 24.0, 24.0, 24.0)).child(
                    DefaultTextStyle::new(resolve_content_style(&theme), content.clone()),
                ))
                .boxed(),
            );
        }

        if !self.actions.is_empty() {
            children.push(
                Padding::new(EdgeInsets::new(0.0, 24.0, 24.0, 24.0))
                    .child(
                        OverflowBar::new(self.actions.clone())
                            .alignment(MainAxisAlignment::End)
                            .spacing(ACTION_SPACING)
                            .overflow_alignment(OverflowBarAlignment::End),
                    )
                    .boxed(),
            );
        }

        Dialog {
            role: SemanticsRole::AlertDialog,
            labelled_by: title_anchor,
            ..Dialog::new().child(
                IntrinsicWidth::new().child(
                    Column::new(children)
                        .main_axis_size(MainAxisSize::Min)
                        .cross_axis_alignment(CrossAxisAlignment::Stretch),
                ),
            )
        }
    }
}

/// What [`show_dialog`] was given, its view boxed.
type DialogBuilder = Rc<dyn Fn(&dyn BuildContext) -> BoxedView>;

/// What `builder` builds, inside a [`SafeArea`]: it reads the safe area as already kept clear.
#[derive(Clone, StatelessView)]
#[view(always_rebuild)]
struct SafeDialog {
    builder: DialogBuilder,
}

impl StatelessView for SafeDialog {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        (self.builder)(ctx)
    }
}

/// `Colors.black54` — the Material dialog's default barrier color.
const BARRIER_COLOR: Color = Color::from_argb(0x8A00_0000);

/// Pushes `builder`'s content as a modal dialog over `page`: a dismissible
/// `Colors.black54` barrier over the current screen, with the dialog
/// centered above it.
///
/// See [`show_dialog`]'s docs for the full `showDialog` parity table, including why
/// this takes the opening page's [`PageHandle`] rather than a `BuildContext`,
/// and what the returned [`RouteResult<T>`] is.
///
/// # Errors
///
/// [`PageError`] when the call is made while the UI runtime builds, or once
/// `page` has left its navigator; no dialog is pushed.
///
/// ## `show_dialog`
///
/// Pushes `builder`'s content as a [`PopupRoute`] with the Material dialog
/// defaults (not a generic route's `0x80000000` barrier): `barrierDismissible:
/// true`, `barrierColor: Colors.black54` (`0x8A000000`), and the barrier named
/// by the localized "Dismiss" (`WidgetsMessages::DISMISS`,
/// the default of every dismissible popup), as Flutter's `DialogRoute` names
/// it `MaterialLocalizations.modalBarrierDismissLabel`. Under the Android, iOS
/// and macOS conventions that barrier is a button for assistive technology
/// whose click closes the dialog with no value, as a tap on it does.
///
/// **Takes the opening page's [`PageHandle`], not a `BuildContext`.** The
/// Flutter takes `context` and resolves `Navigator.of(context)` inside. A FLUI
/// event callback runs after `build` with no position in the tree, so the
/// caller resolves [`PageHandle::of`] in `build` and moves the handle into the
/// callback that opens the dialog (ADR-0330 §3). The dialog covers that page,
/// and belongs to it: `PageHandle::push_popup` names the navigator that holds it.
///
/// The dialog keeps clear of the window's safe area (Flutter's `useSafeArea`, `true` by default) and
/// of the soft keyboard ([`Dialog`]); the barrier covers the whole window.
///
/// **The transition** is the popup builder of the
/// [`PageTransitions`](flui_sdk::widgets::PageTransitions) hook in scope where
/// the navigator is mounted: the route sets none of its own, so under a
/// [`MaterialApp`](crate::MaterialApp) the dialog fades in over 150 ms along
/// `EASE_OUT` (`crate::page_transitions`). A navigator with no hook above it
/// cuts, as any `PopupRoute` does.
///
/// Return value: a [`RouteResult<T>`], a future of `Option<T>`: `Some(value)`
/// for the value the dialog was popped with, `None` when it closed without one.
/// `T` stays on the owner thread and needs no `Send`. A call made while the UI
/// runtime builds, or from a page that has left its navigator or whose run has
/// left its Router, pushes nothing and answers [`PageError`].
///
/// **Not ported**, and named:
///
/// - `routeSettings`, `traversalEdgeBehavior`, `anchorPoint`,
///   `fullscreenDialog`, `requestFocus`, `animationStyle`.
/// - `useRootNavigator`: from a page inside an `Outlet` the dialog covers its
///   Router's whole area, the shell included, as Flutter's default does; from
///   a page of a `Router` built inside another page, that Router's area.
/// - **No `barrierDismissible`/`barrierColor`/`barrierLabel` knobs.** These
///   are `showDialog` *parameters* in Flutter, not internal constants;
///   `show_dialog` hardcodes them (see above), so a non-dismissible dialog
///   or a custom barrier color is unreachable through this function.
///   Construct a [`PopupRoute`] directly (with
///   `.barrier_dismissible(false)`/`.barrier_color(...)`, its content a [`SafeArea`] around the
///   [`Dialog`]/[`AlertDialog`], as this function builds) when either
///   needs to vary. A custom barrier label is reachable through no route:
///   a public one waits for `show_dialog` to need it.
///
/// Local [`InheritedTheme`](flui_sdk::widgets::InheritedTheme) overrides
/// (`Theme`, `CupertinoTheme`) active where `page` was acquired via
/// [`PageHandle::of`] are captured into [`CapturedThemes`](flui_sdk::widgets::CapturedThemes)
/// and replayed around the dialog, including overrides on an `Outlet`'s shell
/// page, while themes mounted above the navigator remain live.
pub fn show_dialog<T, F, W>(page: &PageHandle, builder: F) -> Result<RouteResult<T>, PageError>
where
    T: 'static,
    F: Fn(&dyn BuildContext) -> W + 'static,
    W: IntoView,
{
    let builder: DialogBuilder = Rc::new(move |ctx| builder(ctx).into_view().boxed());
    page.push_popup(
        PopupRoute::<T>::new(move |_ctx, _animation, _secondary| {
            SafeArea::new(SafeDialog {
                builder: Rc::clone(&builder),
            })
            .boxed()
        })
        .barrier_dismissible(true)
        .barrier_color(BARRIER_COLOR),
    )
}
