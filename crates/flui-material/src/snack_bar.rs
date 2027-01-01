//! [`SnackBar`] — a lightweight message with an optional action, shown via
//! [`crate::ScaffoldMessengerHandle::show_snack_bar`] — and
//! [`SnackBarAction`], its single-fire action button.

use std::cell::Cell;
use std::rc::Rc;

use std::time::Duration;

use flui_sdk::animation::{Animation, AnimationController, Curve, curves};
use flui_sdk::foundation::{CreationSite, Listenable, TextDirection};
use flui_sdk::painting::paint::Clip;
use flui_sdk::semantics::SemanticsRole;
use flui_sdk::view::RebuildHandle;
use flui_sdk::view::handler::event_callback;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    Align, AnimatedBuilder, ClipRect, DefaultTextStyle, Directionality, Expanded, MouseRegion,
    Padding, Row, SafeArea, Semantics, WidgetStateProperty,
};
use flui_sdk::{
    geometry::EdgeInsets,
    painting::{Alignment, styling::Color},
};

use crate::button_style::ButtonStyle;
use crate::horizontal_side::horizontal_insets;
use crate::material::Material;
use crate::scaffold_messenger::{
    ScaffoldMessengerScope, SnackBarClosedReason, SnackBarHoverTarget,
};
use crate::text_button::TextButton;
use crate::theme::Theme;
use crate::theme_data::ThemeData;

/// `_snackBarDisplayDuration` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/snack_bar.dart:29`) — the default
/// [`SnackBar::duration`].
const DEFAULT_DISPLAY_DURATION: Duration = Duration::from_secs(4);
/// `_singleLineVerticalPadding` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/snack_bar.dart:27`).
const SINGLE_LINE_VERTICAL_PADDING: f64 = 14.0;
/// `_SnackbarDefaultsM3.elevation` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/snack_bar.dart:980`).
const DEFAULT_ELEVATION: f64 = 6.0;
/// Fixed behavior's content horizontal padding — `isFloatingSnackBar ? 16.0 :
/// 24.0` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/snack_bar.dart:687`), always the `false` branch here.
const HORIZONTAL_PADDING: f64 = 24.0;

/// A lightweight message with an optional action, briefly shown near the
/// bottom of the screen via
/// [`crate::ScaffoldMessengerHandle::show_snack_bar`].
///
/// See [`SnackBar`]'s docs for the fixed-only scope.
///
/// # Examples
///
/// ```rust
/// use flui_material::SnackBar;
/// use flui_sdk::widgets::Text;
///
/// let _snack_bar = SnackBar::new(Text::new("Saved")).duration(std::time::Duration::from_secs(2));
/// ```
///
/// # Scope
///
/// Narrowed to `SnackBarBehavior.fixed`; the second "Scope" section below lists
/// what that leaves out. M3 token values are cited per value below.
///
/// ## Entrance animation
///
/// Fixed behavior always takes Flutter's LAST transition branch
/// (`_SnackBarState.build`, `flutter/flutter@3.50.1 packages/flutter/lib/src/material/snack_bar.dart:851-875`): `accessibleNavigation` is not ported
/// (no `MediaQuery.accessibleNavigation` consumer exists yet), and
/// `isFloatingSnackBar` is always `false` (fixed-only), so the
/// `ValueListenableBuilder`-over-`_heightAnimation` branch is the only one
/// this crate ever takes — an `Align(alignment: topStart, heightFactor:
/// value)` grown by [`curves::FAST_OUT_SLOW_IN`] (`_snackBarHeightCurve`,
/// `flutter/flutter@3.50.1 packages/flutter/lib/src/material/snack_bar.dart:30`), applied symmetrically on entrance and exit (Flutter sets no
/// `reverseCurve` on `_heightAnimation`, `flutter/flutter@3.50.1 packages/flutter/lib/src/material/snack_bar.dart:576`). Wrapped in
/// [`AnimatedBuilder`] rather than a `ValueListenableBuilder`+`CurvedAnimation`
/// pair — this crate applies the curve inline in the builder closure,
/// which is equivalent and needs no extra `CurvedAnimation` object.
/// **`FadeTransition` is never used**: Flutter's inner `Material`-wrapping
/// fade (`_fadeOutAnimation`) is skipped whenever `accessibleNavigation ||
/// useMaterial3` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/snack_bar.dart:809`) — this crate is M3-only, so that condition is
/// always true.
///
/// ## Scope
///
/// `SnackBarBehavior` is **not exposed** — fixed only, wrapped in
/// `SafeArea(top: false)` unconditionally (Flutter: `flutter/flutter@3.50.1 packages/flutter/lib/src/material/snack_bar.dart:790-792`), no
/// `width`/`margin`/floating positioning, no action-overflow-to-a-second-row
/// layout (`actionOverflowThreshold`, `flutter/flutter@3.50.1 packages/flutter/lib/src/material/snack_bar.dart:735-740` — the action always shares
/// the content's row; a very long label may visually crowd the content,
/// which Flutter avoids by wrapping — a named, cosmetic-only
/// simplification). No close icon (`showCloseIcon` — pulls in
/// `SnackBarClosedReason::Dismiss`, which this crate has no other
/// producer for yet either). No `Hero`/`Dismissible`/swipe-to-dismiss — see
/// [`ScaffoldMessengerHandle`](crate::ScaffoldMessengerHandle)'s docs for the reachable
/// [`crate::SnackBarClosedReason`] set. `SnackBarThemeData` — no such
/// component-theme extension slot exists in [`crate::ThemeData`] yet (same
/// deferral shape as `crate::drawer`'s `DrawerTheme` note); every value below
/// is the hand-coded M3 default with no theme/instance override lens beyond
/// [`SnackBar::background_color`]/[`SnackBar::elevation`].
#[derive(Clone)]
pub struct SnackBar {
    content: BoxedView,
    action: Option<SnackBarAction>,
    duration: Duration,
    background_color: Option<Color>,
    elevation: Option<f64>,
}

impl SnackBar {
    /// A snack bar showing `content`, `DEFAULT_DISPLAY_DURATION` (4000ms),
    /// no action, M3 default colors/elevation.
    #[must_use]
    pub fn new(content: impl IntoView) -> Self {
        Self {
            content: content.into_view().boxed(),
            action: None,
            duration: DEFAULT_DISPLAY_DURATION,
            background_color: None,
            elevation: None,
        }
    }

    /// Sets the action button, shown at the row's end.
    #[must_use]
    pub fn action(mut self, action: SnackBarAction) -> Self {
        self.action = Some(action);
        self
    }

    /// Overrides how long the snack bar stays visible before auto-dismissing.
    /// Defaults to `DEFAULT_DISPLAY_DURATION` (4000ms).
    #[must_use]
    pub fn duration(mut self, duration: Duration) -> Self {
        self.duration = duration;
        self
    }

    /// Overrides the background color. Defaults to
    /// `ColorScheme.inverseSurface`.
    #[must_use]
    pub fn background_color(mut self, color: Color) -> Self {
        self.background_color = Some(color);
        self
    }

    /// Overrides the elevation; a negative or non-finite one casts no shadow
    /// (the physical model stores it as `0.0`). Defaults to
    /// `DEFAULT_ELEVATION` (6.0).
    #[must_use]
    pub fn elevation(mut self, elevation: f64) -> Self {
        self.elevation = Some(elevation);
        self
    }

    /// The configured display duration, which the messenger's display timer
    /// sleeps for once the entrance has settled.
    #[must_use]
    pub(crate) fn configured_duration(&self) -> Duration {
        self.duration
    }
}

impl std::fmt::Debug for SnackBar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SnackBar")
            .field("has_action", &self.action.is_some())
            .field("duration", &self.duration)
            .finish_non_exhaustive()
    }
}

/// A button for a [`SnackBar`], known as an "action". Single-fire: a second
/// press after the first is ignored, and the button visually disables
/// (`disabledTextColor`) once pressed.
///
/// # Examples
///
/// ```rust
/// use flui_material::SnackBarAction;
///
/// let _action = SnackBarAction::new("UNDO", |_ctx| {});
/// ```
#[derive(Clone, StatefulView)]
pub struct SnackBarAction {
    label: String,
    on_pressed: std::rc::Rc<dyn Fn(&mut flui_sdk::view::EventContext<'_>)>,
    #[view(site)]
    site: CreationSite,
}

impl SnackBarAction {
    /// An action labeled `label`, calling `on_pressed` at most once when
    /// pressed.
    #[must_use]
    #[track_caller]
    pub fn new<F, R>(label: impl Into<String>, on_pressed: F) -> Self
    where
        F: Fn(&mut EventContext<'_>) -> R + 'static,
        R: EventOutcome,
    {
        Self {
            label: label.into(),
            on_pressed: event_callback(on_pressed),
            site: CreationSite::here(),
        }
    }
}

impl std::fmt::Debug for SnackBarAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SnackBarAction")
            .field("label", &self.label)
            .finish_non_exhaustive()
    }
}

/// Retains the one-shot claim across rebuilds. The installed press closure
/// shares the latch so another activation before the next build is ignored.
#[derive(Debug)]
pub struct SnackBarActionState {
    triggered: Rc<Cell<bool>>,
    rebuild: RebuildHandle,
}

impl StatefulView for SnackBarAction {
    type State = SnackBarActionState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        SnackBarActionState {
            triggered: Rc::new(Cell::new(false)),
            rebuild: ctx.rebuild_handle(),
        }
    }
}

impl ViewState<SnackBarAction> for SnackBarActionState {
    fn build(&self, view: &SnackBarAction, ctx: &dyn BuildContext) -> impl IntoView {
        let theme = Theme::of(ctx);
        let colors = theme.color_scheme;
        // `_SnackbarDefaultsM3.actionTextColor`/`.disabledActionTextColor`
        // (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/snack_bar.dart:952-970`) both resolve to `inversePrimary` — the
        // disabled state is distinguished visually by the button becoming
        // unpressable, not by a different disabled color, matching
        // Flutter's own (slightly surprising, but verbatim) token table.
        let foreground_color = WidgetStateProperty::all(Some(colors.inverse_primary));
        let style = ButtonStyle {
            foreground_color: Some(foreground_color),
            ..ButtonStyle::default()
        };

        let mut button =
            TextButton::new(flui_sdk::widgets::Text::new(view.label.clone())).style(style);
        if !self.triggered.get() {
            let messenger = ScaffoldMessengerScope::maybe_of(ctx);
            let on_pressed = view.on_pressed.clone();
            let triggered = Rc::clone(&self.triggered);
            let rebuild = self.rebuild.clone();
            button = button.on_pressed(move |ctx| {
                if triggered.replace(true) {
                    return;
                }
                rebuild.schedule(flui_sdk::view::RebuildReason::StateChange);
                let entry_id = messenger
                    .as_ref()
                    .and_then(crate::ScaffoldMessengerHandle::current_entry_id);
                on_pressed(ctx);
                if let (Some(messenger), Some(entry_id)) = (&messenger, entry_id) {
                    messenger.hide_entry_if_current(entry_id, SnackBarClosedReason::Action);
                }
            });
        }
        button
    }
}

/// Builds the static (non-animated) visual content of a [`SnackBar`]:
/// `Material(color, elevation) > SafeArea(top: false) > Padding > Row[content,
/// action?]`, narrowed to the fixed-behavior branches (see [`SnackBar`]'s docs).
fn build_content(snack_bar: &SnackBar, theme: &ThemeData, direction: TextDirection) -> BoxedView {
    let colors = theme.color_scheme;
    let background_color = snack_bar.background_color.unwrap_or(colors.inverse_surface);
    let elevation = snack_bar.elevation.unwrap_or(DEFAULT_ELEVATION);
    let content_text_style = theme
        .text_theme
        .body_medium
        .clone()
        .unwrap_or_default()
        .with_color(colors.on_inverse_surface);

    let has_action = snack_bar.action.is_some();
    let content_padding = horizontal_insets(
        HORIZONTAL_PADDING,
        if has_action { 0.0 } else { HORIZONTAL_PADDING },
        direction,
    );

    let mut row_children: Vec<BoxedView> = vec![
        Expanded::new(
            Padding::new(EdgeInsets::symmetric(SINGLE_LINE_VERTICAL_PADDING, 0.0)).child(
                DefaultTextStyle::new(content_text_style, snack_bar.content.clone()),
            ),
        )
        .boxed(),
    ];
    if let Some(action) = &snack_bar.action {
        row_children.push(
            Padding::new(EdgeInsets::symmetric(0.0, HORIZONTAL_PADDING / 2.0))
                .child(action.clone())
                .boxed(),
        );
    }

    let padded = Padding::new(content_padding).child(Row::new(row_children));
    let safe_area = SafeArea::new(padded).top(false);

    // A status message: announced politely when it appears, without moving
    // the user to it.
    Semantics::new()
        .container(true)
        .role(SemanticsRole::Status)
        .child(
            Material::new()
                .color(background_color)
                .elevation(elevation)
                .clip_behavior(Clip::HardEdge)
                .child(safe_area),
        )
        .boxed()
}

/// The [`SnackBar`] presenter mounted at `crate::scaffold::SLOT_SNACK_BAR` —
/// wraps [`build_content`] in the [`curves::FAST_OUT_SLOW_IN`] `heightFactor`
/// entrance/exit animation, re-rendering on every `animation` tick via
/// [`AnimatedBuilder`]. See [`SnackBar`]'s "Entrance animation" section.
#[derive(Clone, StatefulView)]
pub(crate) struct SnackBarPresenter {
    #[view(key)]
    key: flui_sdk::view::ValueKey<u64>,
    snack_bar: SnackBar,
    animation: AnimationController,
    hover: SnackBarHoverTarget,
}

impl SnackBarPresenter {
    pub(crate) fn new(
        snack_bar: SnackBar,
        animation: AnimationController,
        hover: SnackBarHoverTarget,
    ) -> Self {
        let key = flui_sdk::view::ValueKey::new(hover.entry_id());
        Self {
            key,
            snack_bar,
            animation,
            hover,
        }
    }
}

impl std::fmt::Debug for SnackBarPresenter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SnackBarPresenter").finish_non_exhaustive()
    }
}

struct HoverLease {
    target: SnackBarHoverTarget,
    state: Cell<HoverState>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HoverState {
    Idle,
    Hovered,
    Retired,
}

impl HoverLease {
    fn set(&self, hovered: bool) {
        if self.state.get() == HoverState::Retired {
            return;
        }
        let next = if hovered {
            HoverState::Hovered
        } else {
            HoverState::Idle
        };
        if self.state.replace(next) != next {
            self.target.set_hovered(hovered);
        }
    }

    fn retire(&self) {
        if self.state.replace(HoverState::Retired) == HoverState::Hovered {
            self.target.set_hovered(false);
        }
    }
}

impl Drop for HoverLease {
    fn drop(&mut self) {
        let mut failure = flui_sdk::foundation::panic::FirstPanic::new();
        failure.contain(|| self.retire());
        failure.resume();
    }
}

pub(crate) struct SnackBarPresenterState {
    hover: Rc<HoverLease>,
}

impl std::fmt::Debug for SnackBarPresenterState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SnackBarPresenterState")
            .field("hover", &self.hover.state.get())
            .finish()
    }
}

impl StatefulView for SnackBarPresenter {
    type State = SnackBarPresenterState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        SnackBarPresenterState {
            hover: Rc::new(HoverLease {
                target: self.hover.clone(),
                state: Cell::new(HoverState::Idle),
            }),
        }
    }
}

impl ViewState<SnackBarPresenter> for SnackBarPresenterState {
    fn did_update_view(&mut self, _old: &SnackBarPresenter, new: &SnackBarPresenter) {
        if self.hover.target.is_same(&new.hover) {
            return;
        }
        let hovered = self.hover.state.get() == HoverState::Hovered;
        let next = Rc::new(HoverLease {
            target: new.hover.clone(),
            state: Cell::new(HoverState::Idle),
        });
        let outgoing = std::mem::replace(&mut self.hover, next);
        let mut failure = flui_sdk::foundation::panic::FirstPanic::new();
        failure.contain(|| self.hover.set(hovered));
        failure.retire(outgoing);
        failure.resume();
    }

    fn dispose(&mut self) {
        self.hover.retire();
    }

    fn build(&self, view: &SnackBarPresenter, ctx: &dyn BuildContext) -> impl IntoView {
        let theme = Theme::of(ctx);
        let direction = Directionality::maybe_of(ctx).unwrap_or(TextDirection::Ltr);
        let content = build_content(&view.snack_bar, &theme, direction);
        let animation = view.animation.clone();
        let listenable = std::rc::Rc::new(view.animation.clone()) as std::rc::Rc<dyn Listenable>;
        let enter = Rc::downgrade(&self.hover);
        let exit = Rc::downgrade(&self.hover);

        // The outermost wrap is
        // `ClipRect(clipBehavior: widget.clipBehavior, child: snackBarTransition)`,
        // around the exact `Align(heightFactor:)`
        // transition this builds. `Align`/`RenderPositionedBox` lays its
        // child out LOOSE at that child's full natural height regardless of
        // `heightFactor` — only `Align`'s own REPORTED size shrinks — and
        // paints the child unclipped at that full size in `Align`'s local
        // coordinate space. Mid-entrance (a partially-grown `heightFactor`),
        // that full-height paint bleeds past `Align`'s own (still-shrunk)
        // box into whatever paints below it (an adjacent scaffold's own
        // snack bar, in the multi-scaffold case) unless something clips to
        // `Align`'s reported box. `ClipRect`'s own layout is a pass-through
        // (it reports exactly its child's size), so wrapping it here clips
        // paint to the CURRENT animated height every tick, not a stale one.
        MouseRegion::new()
            .on_enter(move |_, _, _| {
                if let Some(hover) = enter.upgrade() {
                    hover.set(true);
                }
            })
            .on_exit(move |_, _, _| {
                if let Some(hover) = exit.upgrade() {
                    hover.set(false);
                }
            })
            .child(
                ClipRect::new().child(AnimatedBuilder::new(listenable, move || {
                    let height_factor =
                        curves::FAST_OUT_SLOW_IN.transform(animation.value().clamp(0.0, 1.0));
                    Align::new(Alignment::TOP_LEFT)
                        .height_factor(height_factor)
                        .child(content.clone())
                })),
            )
    }
}
