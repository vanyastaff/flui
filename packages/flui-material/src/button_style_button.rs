//! [`ButtonStyleButtonCore`] — the composition machinery shared by every M3
//! button (`ElevatedButton`, `FilledButton`, `OutlinedButton`, `TextButton`).
//!
//! # Structure
//!
//! Rust has no implementation inheritance, so there is no abstract button base
//! class: each concrete button (`elevated_button.rs` etc.)
//! is a thin [`StatelessView`] that reads
//! the ambient [`Theme`](crate::Theme), names its own `default_style` table
//! with that theme ([`DefaultStyle`], which the core's state computes once
//! per theme), reads its own `ThemeData` component-theme slot (`elevated_button_theme`
//! and friends), and hands all three to this module's [`ButtonStyleButtonCore`]
//! — the `StatefulView` that owns the interactive-state machinery and the
//! actual composition. **Named reduction**: there is no standalone
//! per-button theme widget (so a subtree cannot override just that button's
//! style without touching the whole `ThemeData`); FLUI has no per-widget
//! inherited-theme wrappers yet, so every concrete button reads only its
//! `ThemeData` slot via `Theme::of` — see each concrete button's own module
//! docs for the simplified chain this collapses to.
//!
//! # The resolve-then-coalesce cascade
//!
//! For each property, the widget's own style wins, then the theme's, then the
//! button's default: each tier is resolved against the current states and the
//! first that yields a value is used. [`resolve_property`] does this: three
//! tiers, each independently resolved against the *current* [`WidgetStates`]
//! and coalesced with `Option::or_else`.
//!
//! `theme_style` is threaded in via [`ButtonStyleButtonCore::theme_style`] —
//! each concrete button passes its own `ThemeData` component-theme slot's
//! `style` (when configured) at the same `Theme::of` read it already
//! performs to name `default_style`. A button whose slot is unset passes
//! nothing, so `theme_style` stays `None` and the cascade falls straight
//! through to `default_style`.
//!
//! # Composition
//!
//! The widget tree is trimmed to the properties [`crate::ButtonStyle`]
//! actually carries (see that module's docs for the omitted slots this
//! composition therefore also skips — `visual_density`/`tap_target_size` drop
//! the tap-target padding wrapper, and
//! there is no tooltip layer). What ships, outermost to innermost:
//!
//! ```text
//! ConstrainedBox(min/fixed/max size)
//!   Material(color and elevation read from the state's source at paint, shape)
//!     InkWell(overlay_color, shared states controller, enabled = on_pressed.is_some(),
//!             description: button, identifier, toggled: selected when a toggle)
//!       Padding(padding)
//!         Align(alignment, as large as the label)
//!           DefaultTextStyle(text_style with foreground_color folded into its `color`)
//!             child
//! ```
//!
//! Flutter wraps all of this in `Semantics(container: true, button: true,
//! enabled: …)`. Here the well's own interactive node carries that
//! description, so the button is one semantics node with the same role,
//! enabled state, toggle state and actions, and no `Semantics` element of
//! its own (ADR-0322 §1). The role is always the button's: every concrete
//! button this core composes for is semantically a button.
//!
//! # Own `WidgetStatesController`, shared with the inner `InkWell`
//!
//! Every resolved property (background/foreground/elevation/…) depends on
//! the *current* interactive state, which only changes through
//! hover/press/focus events the inner `InkWell` observes. So this type owns
//! its own [`WidgetStatesController`] — created once in `create_state`,
//! seeded with `Disabled` from `on_pressed.is_some()` before its listener
//! attaches, and handed to the inner `InkWell` via
//! [`InkWell::states_controller`] — mirroring
//! `crate::ink_well::InkWellState`'s own `create_state`/`did_update_view`
//! ordering precisely (see that module's docs for why the sync-before-listen
//! order is load-bearing). Both this state and the inner `InkWell` state end
//! up listening on the *same* controller and syncing the *same* `Disabled`
//! bit from the *same* `enabled` predicate — redundant but harmless (each
//! sync is idempotent). A toggle button's `Selected` bit is synced the same
//! way, by this state alone: the `InkWell` never touches it.
//!
//! # Painted fields are read at paint (ADR-0423)
//!
//! The state resolves the whole style against the controller's states in one
//! function, into locals, in the controller's listener and in `build`, which
//! follows every change of the view or of a dependency. The painted fields
//! (background and elevation) are one `PaintedRecord` in the
//! `ButtonStyleSource` the state shares with its listener: a `PaintSource`,
//! one allocation that also holds the style tiers and the source's listener
//! list. The `Material` surface reads both fields from that source at paint,
//! by `SURFACE_FILL` and `SURFACE_ELEVATION`, through one subscription, so a
//! hover or a press that moves only those repaints the surface and builds
//! nothing. The listener schedules a rebuild only when a field the build
//! reads (padding, the three sizes, shape, the text style with the
//! foreground folded in) or `Disabled` resolves otherwise than at the last
//! build, or when the states move under it as below, and schedules it
//! before a panic of the record's reader resumes. A resolver that panics in
//! the listener changes no field and schedules a rebuild, whose `build`
//! resolves again and raises the panic at the button. A resolver or a reader
//! of the record that writes the controller re-enters the listener, which
//! finds the resolve running and returns. The running resolve reads the
//! states again after it resolves, a bounded number of times, and again
//! after it commits: the listener then asks for a rebuild, and the build
//! resolves and commits once more, so the record ends holding the colours of
//! the states the controller holds (`ResolveStyle::follow_states`,
//! `ResolveStyle::compose`). A write the
//! controller takes while a control under it disposes
//! (`WidgetStatesController::is_disposing`) resolves nothing: the listener
//! schedules a rebuild, which a button being removed never runs.
//!
//! The label still takes the foreground at build, folded into its text
//! style, so a style whose foreground varies by state rebuilds on that
//! change; the label reading it at paint is ADR-0423 §4, not built yet.
//!
//! [`overlay_color`](crate::ButtonStyle::overlay_color) is the one property
//! NOT baked to a single value here: it is handed to `InkWell` as a live
//! [`WidgetStateProperty`] (closing over the widget/default styles) so
//! `InkWell`'s own internal rebuilds (e.g. its press-deactivation timer,
//! which fires independently of this type's rebuild — see `ink_well.rs`)
//! keep resolving it fresh.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_sdk::foundation::panic::{FirstPanic, discard_payload};
use flui_sdk::foundation::{Listenable, ListenerCallback, Subscription};
use flui_sdk::geometry::EdgeInsets;
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::typography::TextStyle;
use flui_sdk::painting::{Alignment, PaintRecord, PaintSource, PaintValue, RecordField};
use flui_sdk::rendering::BoxConstraints;
use flui_sdk::rendering::objects::RenderPhysicalShape;
use flui_sdk::semantics::{SemanticsRole, Toggled};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    Align, ConstrainedBox, DefaultTextStyle, Padding, WidgetState, WidgetStateProperty,
    WidgetStates, WidgetStatesController,
};

use crate::button_style::ButtonStyle;
use crate::ink_well::InkWell;
use crate::material::Material;
use crate::shape::MaterialShape;
use crate::theme_data::ThemeData;
use flui_sdk::view::handler::EventCallback;
use flui_sdk::widgets::__private::node::Description;

/// Resolves one [`ButtonStyle`] property through the widget → theme →
/// default cascade — see the module docs.
///
/// `default` is `Option`, not a bare reference, because a concrete button's
/// default table may leave some slots unset (`fixed_size` and `side`, in
/// every default table).
pub(crate) fn resolve_property<T: Clone + Default>(
    states: &WidgetStates,
    widget: Option<&WidgetStateProperty<Option<T>>>,
    theme: Option<&WidgetStateProperty<Option<T>>>,
    default: Option<&WidgetStateProperty<Option<T>>>,
) -> Option<T> {
    widget
        .and_then(|property| property.resolve(states))
        .or_else(|| theme.and_then(|property| property.resolve(states)))
        .or_else(|| default.and_then(|property| property.resolve(states)))
}

/// Resolves every field of one [`ButtonStyle`] against `styles` for
/// `states`, tier-by-tier — the per-property expansion of
/// [`resolve_property`] used by `ButtonStyleSource::resolve`.
macro_rules! resolve_field {
    ($states:expr, $widget:expr, $theme:expr, $default:expr, $field:ident) => {
        resolve_property(
            $states,
            $widget.and_then(|s: &ButtonStyle| s.$field.as_ref()),
            $theme.and_then(|s: &ButtonStyle| s.$field.as_ref()),
            $default.and_then(|s: &ButtonStyle| s.$field.as_ref()),
        )
    };
}

/// A concrete button's default style, as the table that computes it from a
/// theme (its port of the button's `_*DefaultsM3` class) and the theme it reads. The core's
/// state computes the style once and again only when the theme or the table
/// changes, so a rebuild under the same theme allocates no style.
#[derive(Clone)]
pub(crate) struct DefaultStyle {
    theme: Rc<ThemeData>,
    table: fn(&ThemeData) -> ButtonStyle,
}

impl DefaultStyle {
    /// `table` computed against `theme`.
    pub(crate) fn new(theme: Rc<ThemeData>, table: fn(&ThemeData) -> ButtonStyle) -> Self {
        Self { theme, table }
    }

    /// Whether `other` computes the same style: the same theme, compared by
    /// its `Rc`, and the same table. A table compared unequal only costs a
    /// recomputation.
    fn same_source(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.theme, &other.theme) && std::ptr::fn_addr_eq(self.table, other.table)
    }

    fn compute(&self) -> ButtonStyle {
        (self.table)(&self.theme)
    }
}

/// The shared machinery every M3 button composes through: resolves its
/// [`ButtonStyle`] (widget-level `style`, falling through to
/// `default_style`) against the current interactive states, then wires
/// [`Material`] + [`InkWell`] + padding + size constraints + the resolved
/// text style around `child` — see the module docs.
#[derive(Clone, StatefulView)]
pub(crate) struct ButtonStyleButtonCore {
    on_pressed: Option<EventCallback>,
    style: Option<Rc<ButtonStyle>>,
    theme_style: Option<Rc<ButtonStyle>>,
    default_style: DefaultStyle,
    identifier: Option<std::sync::Arc<str>>,
    selected: Option<bool>,
    child: BoxedView,
}

impl ButtonStyleButtonCore {
    /// `child` wrapped with no press handler (disabled) and no style
    /// override; `default_style` is the concrete button's own
    /// `_TokenDefaultsM3` table against the ambient theme, computed by the
    /// core's state.
    pub(crate) fn new(default_style: DefaultStyle, child: BoxedView) -> Self {
        Self {
            on_pressed: None,
            style: None,
            theme_style: None,
            default_style,
            identifier: None,
            selected: None,
            child,
        }
    }

    /// Sets the press handler. Its presence is what makes this button
    /// [`enabled`](Self::is_interactive) (a long-press handler is not part of
    /// this crate).
    #[must_use]
    pub(crate) fn on_pressed(mut self, callback: EventCallback) -> Self {
        self.on_pressed = Some(callback);
        self
    }

    /// Sets the widget-level style override — the highest-precedence tier
    /// in the resolve cascade.
    #[must_use]
    pub(crate) fn style(mut self, style: Option<Rc<ButtonStyle>>) -> Self {
        self.style = style;
        self
    }

    /// Sets the theme-level style — the middle tier in the resolve cascade,
    /// between [`style`](Self::style) (widget-explicit, highest precedence)
    /// and `default_style` (lowest). The caller passes its own `ThemeData`
    /// component-theme slot's `style` here; leaving this unset (the default
    /// from [`new`](Self::new)) means the cascade skips straight from
    /// `style` to `default_style`, exactly as it did before this tier
    /// existed.
    #[must_use]
    pub(crate) fn theme_style(mut self, style: Rc<ButtonStyle>) -> Self {
        self.theme_style = Some(style);
        self
    }

    /// Sets the identifier the button's node carries (ADR-0240).
    #[must_use]
    pub(crate) fn identifier(mut self, identifier: Option<std::sync::Arc<str>>) -> Self {
        self.identifier = identifier;
        self
    }

    /// Makes the button a toggle: `Some(selected)` keeps
    /// [`WidgetState::Selected`] in the states every property resolves
    /// against and reports [`Toggled`] on the node; `None` is a plain button.
    #[must_use]
    pub(crate) fn selected(mut self, selected: Option<bool>) -> Self {
        self.selected = selected;
        self
    }

    fn is_interactive(&self) -> bool {
        self.on_pressed.is_some()
    }

    fn is_selected(&self) -> bool {
        self.selected == Some(true)
    }
}

impl std::fmt::Debug for ButtonStyleButtonCore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ButtonStyleButtonCore")
            .field("enabled", &self.is_interactive())
            .field("style", &self.style)
            .finish_non_exhaustive()
    }
}

/// The three tiers a button's style resolves through, as the state last saw
/// them: set in `create_state` and replaced in `did_update_view`.
struct StyleTiers {
    widget: Option<Rc<ButtonStyle>>,
    theme: Option<Rc<ButtonStyle>>,
    /// The view's [`DefaultStyle`] computed, held in the source's own
    /// allocation and recomputed when the view names another theme or table.
    default: ButtonStyle,
}

impl StyleTiers {
    /// Whether the padding, a size or the shape can resolve otherwise for
    /// other states: a tier the resolution consults before the first one
    /// that sets a constant value resolves through a function or a map.
    fn layout_varies(&self) -> bool {
        macro_rules! field_varies {
            ($field:ident) => {
                varies_by_state([
                    self.widget.as_deref().and_then(|s| s.$field.as_ref()),
                    self.theme.as_deref().and_then(|s| s.$field.as_ref()),
                    self.default.$field.as_ref(),
                ])
            };
        }
        field_varies!(padding)
            || field_varies!(minimum_size)
            || field_varies!(fixed_size)
            || field_varies!(maximum_size)
            || field_varies!(shape)
    }
}

/// Whether [`resolve_property`] over `tiers` can return otherwise for other
/// states: it takes the first tier that resolves to a value, so a constant
/// `Some` ends the walk, a constant `None` passes to the next tier, and a
/// function or a map may resolve either way.
fn varies_by_state<T>(tiers: [Option<&WidgetStateProperty<Option<T>>>; 3]) -> bool {
    for property in tiers.into_iter().flatten() {
        match property {
            WidgetStateProperty::All(Some(_)) => return false,
            WidgetStateProperty::All(None) => {}
            _ => return true,
        }
    }
    false
}

/// The fields of a resolved style the build reads: a state change that
/// moves one of them rebuilds the button (ADR-0423 §6).
#[derive(Clone, Debug, PartialEq)]
struct BuildFields {
    padding: EdgeInsets,
    constraints: BoxConstraints,
    shape: MaterialShape,
    /// The label's text style, the foreground folded into its colour: the
    /// label reads its colour at build until it reads it at paint
    /// (ADR-0423 §4).
    text_style: TextStyle,
    /// Semantics and the node's switches read it (ADR-0322 §2).
    disabled: bool,
}

/// What the listener compares a resolution with: the build fields of the
/// last build, the padding, the sizes and the shape only when they can
/// resolve otherwise for other states.
#[derive(Debug)]
struct Built {
    /// The padding, the constraints and the shape the build composed with,
    /// kept apart only when a tier their resolution consults varies by state
    /// ([`StyleTiers::layout_varies`]): `None` holds them as unable to move
    /// before the next build, which records again after every change of the
    /// tiers.
    layout: Option<Box<(EdgeInsets, BoxConstraints, MaterialShape)>>,
    text_style: TextStyle,
    disabled: bool,
}

impl Built {
    /// `build` as recorded, reusing `previous`'s layout allocation when the
    /// layout still varies.
    fn record(previous: Option<Self>, build: &BuildFields, layout_varies: bool) -> Self {
        let layout = (build.padding, build.constraints, build.shape);
        let layout = match (previous.and_then(|built| built.layout), layout_varies) {
            (Some(mut kept), true) => {
                *kept = layout;
                Some(kept)
            }
            (None, true) => Some(Box::new(layout)),
            (_, false) => None,
        };
        Self {
            layout,
            text_style: build.text_style.clone(),
            disabled: build.disabled,
        }
    }

    /// Whether `build` differs from this record in a field it keeps.
    fn differs(&self, build: &BuildFields) -> bool {
        self.disabled != build.disabled
            || self.text_style != build.text_style
            || self
                .layout
                .as_deref()
                .is_some_and(|(padding, constraints, shape)| {
                    *padding != build.padding
                        || *constraints != build.constraints
                        || *shape != build.shape
                })
    }
}

/// The fields of a resolved style the surface reads at paint: a state
/// change that moves only these repaints it without a build (ADR-0423 §2).
#[derive(Clone, Copy, Debug, PartialEq)]
struct PaintedFields {
    /// The surface's fill.
    background: Color,
    /// The surface's elevation, as
    /// [`RenderPhysicalShape::shadow_elevation`] paints it, so the record
    /// notifies only for a change the surface paints.
    elevation: f64,
}

impl PaintedFields {
    /// What a button paints before its style first resolves: no fill and
    /// no shadow.
    const UNRESOLVED: Self = Self {
        background: Color::TRANSPARENT,
        elevation: 0.0,
    };

    /// `background` and the elevation the surface paints for `elevation`.
    fn new(background: Color, elevation: f64) -> Self {
        Self {
            background,
            elevation: RenderPhysicalShape::shadow_elevation(elevation),
        }
    }

    /// The record the source holds, in the order [`SURFACE_FILL`] and
    /// [`SURFACE_ELEVATION`] read it.
    fn record(self) -> PaintedRecord {
        (self.background, self.elevation)
    }
}

/// What the surface reads from the button's source at paint: its fill,
/// then its elevation.
type PaintedRecord = (Color, f64);

/// The surface's fill, read from the button's source at paint.
const SURFACE_FILL: RecordField<0> = RecordField;

/// The surface's elevation, read from the button's source at paint.
const SURFACE_ELEVATION: RecordField<1> = RecordField;

/// A style resolved against one set of states: what the surface paints from
/// the control's source, and what the build reads.
struct ResolvedStyle {
    /// The states it was resolved for.
    states: WidgetStates,
    painted: PaintedFields,
    build: BuildFields,
}

/// What one call of the controller's listener did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Followed {
    /// It resolved the controller's states, and committed the resolution or
    /// asked for a rebuild.
    Resolved,
    /// A resolve of the same source was running further up the stack: a
    /// resolver or a reader of the painted record wrote the controller. This
    /// call changed nothing; the running resolve reads the controller again
    /// after its resolve and after its commit.
    Busy,
    /// A control that writes the controller wrote it as it disposed
    /// ([`WidgetStatesController::is_disposing`]): no resolver ran, and the
    /// call asked for a rebuild, which runs if the button still builds.
    Deferred,
}

/// What resolving reads and the build it last composed, beside the painted
/// record in the button's [`ButtonStyleSource`].
struct ButtonStyleOwner {
    /// Replaced only by `did_update_view`, which never runs inside a
    /// resolve, so a resolve reads it under a shared borrow.
    tiers: RefCell<StyleTiers>,
    /// The build fields the last build composed with, as the listener
    /// compares them; `None` before the first build and after a build that
    /// failed to commit its resolution.
    built: RefCell<Option<Built>>,
    /// Whether a resolve and its commit are running, held by a
    /// [`Resolving`]: the listener a resolver or a reader of the painted
    /// record runs by writing the controller finds it set and returns
    /// [`Followed::Busy`].
    resolving: Cell<bool>,
}

/// What the button's state, its controller's listener and its surface
/// share, in the one allocation the button makes for its painted state: the
/// painted record the surface reads at paint ([`SURFACE_FILL`],
/// [`SURFACE_ELEVATION`]), the listener list that tells the surface once per
/// commit that changed a field, and the [`ButtonStyleOwner`] (the tiers
/// resolving reads, the default style inline, and the build fields of the
/// last build).
type ButtonStyleSource = PaintSource<PaintedRecord, ButtonStyleOwner>;

/// A source resolving through `tiers`, painting `UNRESOLVED` until the
/// first build commits, with no build recorded.
fn button_style_source(tiers: StyleTiers) -> Rc<ButtonStyleSource> {
    PaintRecord::source(
        PaintedFields::UNRESOLVED.record(),
        ButtonStyleOwner {
            tiers: RefCell::new(tiers),
            built: RefCell::new(None),
            resolving: Cell::new(false),
        },
    )
}

/// The one resolve of a [`ButtonStyleSource`] that is running; clears the
/// mark when it drops, on unwind included.
struct Resolving<'a>(&'a Cell<bool>);

impl Drop for Resolving<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

/// How a button's state and its controller's listener resolve the style
/// into the [`ButtonStyleSource`] they share.
trait ResolveStyle {
    /// The painted fields as last committed: what the surface reads, read
    /// here by this module's tests.
    #[cfg(test)]
    fn painted(&self) -> PaintedFields;
    /// Marks a resolve as running, or `None` when one already is.
    fn begin(&self) -> Option<Resolving<'_>>;
    /// Stores `painted`, then notifies the surface once when a field changed.
    fn commit(&self, painted: PaintedFields, failure: &mut FirstPanic);
    /// Resolves every painted and build field against `states`.
    fn resolve(&self, states: &WidgetStates) -> ResolvedStyle;
    /// Resolves against the controller's states until they hold still.
    fn resolve_current(&self, controller: &WidgetStatesController) -> (ResolvedStyle, bool);
    /// The controller's listener.
    fn follow_states(
        &self,
        controller: &WidgetStatesController,
        rebuild: impl FnOnce(),
    ) -> Followed;
    /// The build's resolve.
    fn compose(&self, controller: &WidgetStatesController) -> BuildFields;
}

impl ResolveStyle for ButtonStyleSource {
    #[cfg(test)]
    fn painted(&self) -> PaintedFields {
        let (background, elevation) = self.record();
        PaintedFields {
            background,
            elevation,
        }
    }

    fn begin(&self) -> Option<Resolving<'_>> {
        (!self.resolving.replace(true)).then(|| Resolving(&self.resolving))
    }

    /// Stores `painted` as one record, then notifies the surface once when a
    /// field changed. A reader's first panic is kept in `failure` for the
    /// caller to resume once its own work is done; the record is stored
    /// whatever its readers do.
    fn commit(&self, painted: PaintedFields, failure: &mut FirstPanic) {
        let record = painted.record();
        if self.replace_record(record) != record {
            failure.contain(|| self.notify());
        }
    }

    /// Resolves every painted and build field of the style against
    /// `states` into locals. Runs the style's resolvers, which are
    /// application code, under a shared borrow of the tiers: a resolver
    /// that writes the controller re-enters only the listener, which finds
    /// the resolve running and reads nothing.
    fn resolve(&self, states: &WidgetStates) -> ResolvedStyle {
        let tiers = self.tiers.borrow();
        let widget_style = tiers.widget.as_deref();
        let theme_style = tiers.theme.as_deref();
        let default_style = Some(&tiers.default);

        let background = resolve_field!(
            states,
            widget_style,
            theme_style,
            default_style,
            background_color
        )
        .unwrap_or(Color::TRANSPARENT);
        let foreground = resolve_field!(
            states,
            widget_style,
            theme_style,
            default_style,
            foreground_color
        );
        let elevation = resolve_field!(states, widget_style, theme_style, default_style, elevation)
            .unwrap_or(0.0);
        let padding = resolve_field!(states, widget_style, theme_style, default_style, padding)
            .unwrap_or_default();
        let minimum_size = resolve_field!(
            states,
            widget_style,
            theme_style,
            default_style,
            minimum_size
        )
        .unwrap_or(flui_sdk::geometry::Size::ZERO);
        let fixed_size =
            resolve_field!(states, widget_style, theme_style, default_style, fixed_size);
        let maximum_size = resolve_field!(
            states,
            widget_style,
            theme_style,
            default_style,
            maximum_size
        )
        .unwrap_or(flui_sdk::geometry::Size::INFINITY);
        // `side` is NOT resolved here: `Material`/`MaterialShape` has no
        // border-side painting path yet (see `ButtonStyle::side`'s doc
        // comment), so nothing in this composition would consume it. Each
        // button's `default_style` (and any widget-level override) still
        // carries the slot; `OutlinedButton`'s own tests exercise its
        // resolution directly.
        let shape = resolve_field!(states, widget_style, theme_style, default_style, shape)
            .unwrap_or_default();
        let text_style =
            resolve_field!(states, widget_style, theme_style, default_style, text_style);

        ResolvedStyle {
            states: *states,
            painted: PaintedFields::new(background, elevation),
            build: BuildFields {
                padding,
                constraints: effective_constraints(minimum_size, maximum_size, fixed_size),
                shape,
                text_style: fold_foreground_into_text_style(text_style, foreground),
                disabled: states.contains_state(WidgetState::Disabled),
            },
        }
    }

    /// Resolves the style against the controller's states, and again each
    /// time a resolver moved them while it ran, at most [`RESOLVE_ROUNDS`]
    /// times. Returns the last resolution and whether the controller still
    /// holds the states it was resolved for.
    ///
    /// The caller holds the source's [`Resolving`] mark: a
    /// resolver that writes the controller runs its listener, which finds
    /// the resolve running and returns [`Followed::Busy`], so the states
    /// move under this loop and it reads them again.
    fn resolve_current(&self, controller: &WidgetStatesController) -> (ResolvedStyle, bool) {
        let mut states = controller.value();
        let mut round = 1;
        loop {
            let resolved = self.resolve(&states);
            let now = controller.value();
            if now == states {
                return (resolved, true);
            }
            if round == RESOLVE_ROUNDS {
                return (resolved, false);
            }
            states = now;
            round += 1;
        }
    }

    /// The controller's listener: resolves the style for its states,
    /// commits the painted fields and calls `rebuild` when a build field
    /// differs from the last build's (ADR-0423 §2, §6).
    ///
    /// It holds the source's [`Resolving`] mark over the resolve
    /// and the commit, so a resolver or a reader of the painted record that
    /// writes the controller re-enters it as [`Followed::Busy`]: nothing
    /// nests deeper than that one call, and the only readers that run are
    /// this call's own, outside the containment of the resolvers. Resolvers
    /// that keep moving the states past [`RESOLVE_ROUNDS`] commit nothing and
    /// ask for a rebuild, whose build commits its own last resolution; a
    /// reader that moves them during the commit asks for a rebuild too.
    ///
    /// `rebuild` runs before a reader's panic resumes, so a panicking reader
    /// cannot drop the rebuild. A resolver that panics changes no field and
    /// asks for a rebuild, whose build resolves again and raises the panic at
    /// the control. A write a control makes as it disposes
    /// ([`WidgetStatesController::is_disposing`]: the well's node tearing
    /// down, a cancelled contact and its last clear included) runs no
    /// resolver: it asks for a rebuild, which runs only if the button still
    /// builds.
    fn follow_states(
        &self,
        controller: &WidgetStatesController,
        rebuild: impl FnOnce(),
    ) -> Followed {
        let Some(_resolving) = self.begin() else {
            return Followed::Busy;
        };
        if controller.is_disposing() {
            rebuild();
            return Followed::Deferred;
        }
        let mut failure = FirstPanic::new();
        let Some((resolved, settled)) = failure.contain(|| self.resolve_current(controller)) else {
            if let Some(payload) = failure.into_payload() {
                discard_payload(payload);
            }
            rebuild();
            return Followed::Resolved;
        };
        if !settled {
            rebuild();
            return Followed::Resolved;
        }
        let differs = self
            .built
            .borrow()
            .as_ref()
            .is_none_or(|built| built.differs(&resolved.build));
        self.commit(resolved.painted, &mut failure);
        if differs || controller.value() != resolved.states {
            rebuild();
        }
        failure.resume();
        Followed::Resolved
    }

    /// The build's resolve: resolves the style against the controller's
    /// states, commits the painted fields and records the build fields it
    /// returns. Uncontained, so a resolver's panic reaches the build and its
    /// error view.
    ///
    /// A reader of the record that writes the controller during the commit
    /// finds the listener [`Followed::Busy`], so the build reads the states
    /// again after its commit and resolves and commits again when they
    /// moved, within [`RESOLVE_ROUNDS`] commits; the record then holds the
    /// colours of the states the controller holds. The build fields are
    /// recorded only when the resolution is committed whole: after a
    /// resolver's or a reader's panic the record stays empty, so the
    /// listener's next change rebuilds whatever it resolves and the error
    /// view goes. A build whose resolvers or readers keep moving the states
    /// composes its last resolution and asks for nothing: a rebuild asked
    /// during a build joins the same frame's drain, where a resolver that
    /// never settles would never let the frame end. The next change of the
    /// states resolves them again.
    fn compose(&self, controller: &WidgetStatesController) -> BuildFields {
        let _resolving = self
            .begin()
            .expect("BUG: a build never runs inside its controller's listener");
        let previous = self.built.borrow_mut().take();
        let mut failure = FirstPanic::new();
        let mut commits = 1;
        let resolved = loop {
            let (resolved, settled) = self.resolve_current(controller);
            self.commit(resolved.painted, &mut failure);
            let moved = controller.value() != resolved.states;
            if !settled || !moved || failure.is_held() || commits == RESOLVE_ROUNDS {
                break resolved;
            }
            commits += 1;
        };
        if !failure.is_held() {
            let layout_varies = self.tiers.borrow().layout_varies();
            *self.built.borrow_mut() =
                Some(Built::record(previous, &resolved.build, layout_varies));
        }
        failure.resume();
        resolved.build
    }
}

/// How many times one resolution of a button's style runs when its
/// resolvers keep writing the states controller it resolves against.
const RESOLVE_ROUNDS: u32 = 4;

/// Persistent state behind [`ButtonStyleButtonCore`] — see
/// `crate::ink_well::InkWellState`, whose `create_state`/`did_update_view`
/// ordering this mirrors exactly (see the module docs).
pub(crate) struct ButtonStyleButtonCoreState {
    states: WidgetStatesController,
    source: Rc<ButtonStyleSource>,
    /// Resolves the style on every change of `states`, commits its painted
    /// fields and rebuilds only when a build field changed; detaches when
    /// the state drops.
    _states_listener: Subscription,
}

impl StatefulView for ButtonStyleButtonCore {
    type State = ButtonStyleButtonCoreState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        // Seeded BEFORE listening (ADR-0322 §3): this build reads `Disabled`
        // above the node, which writes the same value during it.
        let mut initial = WidgetStates::NONE;
        if !self.is_interactive() {
            initial = initial.with_state(WidgetState::Disabled);
        }
        if self.is_selected() {
            initial = initial.with_state(WidgetState::Selected);
        }
        let states = WidgetStatesController::new(initial);
        let source = button_style_source(StyleTiers {
            widget: self.style.clone(),
            theme: self.theme_style.clone(),
            default: self.default_style.compute(),
        });
        // The record holds `UNRESOLVED` until the first build commits its
        // resolution, before the surface that reads them is created.
        let rebuild = ctx.rebuild_handle();
        let states_listener = states.listen(follow_listener(&states, &source, move || {
            rebuild.schedule(flui_sdk::view::RebuildReason::StateChange);
        }));
        ButtonStyleButtonCoreState {
            states,
            source,
            _states_listener: states_listener,
        }
    }
}

/// The controller's listener `create_state` subscribes: it follows the
/// controller's states into `source` and runs `rebuild` when the button has
/// to build again. It holds the controller and the source; dropping its
/// subscription with the state lets both go.
fn follow_listener(
    states: &WidgetStatesController,
    source: &Rc<ButtonStyleSource>,
    rebuild: impl Fn() + 'static,
) -> ListenerCallback {
    let (states, source) = (states.clone(), Rc::clone(source));
    Rc::new(move || {
        // `Busy` and `Deferred` need nothing here: the running resolve reads
        // the controller again, and a deferred change asked for the rebuild.
        let _: Followed = source.follow_states(&states, &rebuild);
    })
}

impl ViewState<ButtonStyleButtonCore> for ButtonStyleButtonCoreState {
    fn did_update_view(
        &mut self,
        old_view: &ButtonStyleButtonCore,
        new_view: &ButtonStyleButtonCore,
    ) {
        // The tiers first, so a listener the state updates below fire
        // resolves against the new view's style. A default computed again
        // is computed before the borrow.
        let default = (!new_view.default_style.same_source(&old_view.default_style))
            .then(|| new_view.default_style.compute());
        let replaced = {
            let mut tiers = self.source.tiers.borrow_mut();
            (
                std::mem::replace(&mut tiers.widget, new_view.style.clone()),
                std::mem::replace(&mut tiers.theme, new_view.theme_style.clone()),
                default.map(|default| std::mem::replace(&mut tiers.default, default)),
            )
        };
        // The replaced styles drop after the borrow ends: their resolvers'
        // captures are application values.
        drop(replaced);
        if new_view.is_interactive() != old_view.is_interactive() {
            self.states
                .update(WidgetState::Disabled, !new_view.is_interactive());
        }
        if new_view.is_selected() != old_view.is_selected() {
            self.states
                .update(WidgetState::Selected, new_view.is_selected());
        }
        // A style changed with no state change reaches the painted record in
        // the build that follows.
    }

    fn build(&self, view: &ButtonStyleButtonCore, _ctx: &dyn BuildContext) -> impl IntoView {
        // Every change of the view or of a dependency builds, so the build
        // is where the painted record takes a new style's colours.
        let BuildFields {
            padding,
            constraints,
            shape,
            text_style,
            disabled: _,
        } = self.source.compose(&self.states);

        let (overlay_color, alignment) = {
            let tiers = self.source.tiers.borrow();
            let overlay_color = overlay_color_property(
                tiers.widget.as_deref(),
                tiers.theme.as_deref(),
                &tiers.default,
            );
            // The first tier that sets one, as for a state property.
            let alignment = tiers
                .widget
                .as_deref()
                .and_then(|style| style.alignment)
                .or_else(|| tiers.theme.as_deref().and_then(|style| style.alignment))
                .or(tiers.default.alignment)
                .unwrap_or_else(|| Alignment::CENTER.into());
            (overlay_color, alignment)
        };

        // Flutter's `Semantics(container: true, button: true, enabled: …)`
        // around the button is the well's own node here: one element and one
        // semantics node, with the role, the identifier and the toggle state
        // of this description, `enabled` from the node's switch, and the tap
        // and focus the node adds (ADR-0322 §1).
        let mut description =
            Description::container(SemanticsRole::Button).identifier(view.identifier.clone());
        if let Some(selected) = view.selected {
            description = description.toggled(Toggled::from_bool(selected));
        }
        let mut ink_well = InkWell::new()
            .child(
                Padding::new(padding).child(
                    // A button larger than its label is not stretched by the `Align`: its factors keep
                    // it at the label's size wherever the constraints leave a choice.
                    Align::new(alignment)
                        .width_factor(1.0)
                        .height_factor(1.0)
                        .child(DefaultTextStyle::new(text_style, view.child.clone())),
                ),
            )
            .shape(shape)
            .overlay_color(overlay_color)
            .states_controller(self.states.clone())
            // The switch this button seeds `Disabled` from, given to the
            // well whose node writes it.
            .enabled(view.is_interactive())
            .description(description);
        if let Some(on_pressed) = view.on_pressed.clone() {
            ink_well = ink_well.on_tap(move |ctx| on_pressed(ctx));
        }

        // The surface reads its fill and elevation from the source at paint,
        // through one subscription, so a state change that moves only them
        // repaints it without a build.
        ConstrainedBox::new(constraints).child(
            Material::new()
                .color(PaintValue::live(Rc::clone(&self.source), SURFACE_FILL))
                .elevation(PaintValue::live(Rc::clone(&self.source), SURFACE_ELEVATION))
                .shape(shape)
                .child(ink_well),
        )
    }
}

/// Folds `foreground_color` into `text_style`'s own `color`.
/// `foreground_color` takes precedence over whatever color `text_style` already carries (see
/// [`ButtonStyle::foreground_color`](crate::ButtonStyle::foreground_color)'s
/// doc comment).
fn fold_foreground_into_text_style(
    text_style: Option<TextStyle>,
    foreground_color: Option<Color>,
) -> TextStyle {
    let text_style = text_style.unwrap_or_default();
    match foreground_color {
        Some(color) => text_style.with_color(color),
        None => text_style,
    }
}

/// Builds the [`BoxConstraints`] the button's `ConstrainedBox` enforces from
/// its three resolved size slots, for the slots only (no `visual_density`
/// adjustment — see [`ButtonStyle`]'s docs).
///
/// `minimum`/`maximum` build the base envelope; `fixed`, if present, is
/// clamped INTO that already-built envelope before pinning `min == max` on each of its finite
/// axes — clamping first, not pinning `fixed` directly, is load-bearing: a
/// `fixed` smaller than `minimum` (or larger than `maximum`) would otherwise
/// invert `min > max` into a malformed [`BoxConstraints`] instead of
/// clamping to the envelope's edge.
fn effective_constraints(
    minimum: flui_sdk::geometry::Size,
    maximum: flui_sdk::geometry::Size,
    fixed: Option<flui_sdk::geometry::Size>,
) -> BoxConstraints {
    let mut constraints =
        BoxConstraints::new(minimum.width, maximum.width, minimum.height, maximum.height);
    let Some(fixed) = fixed else {
        return constraints;
    };

    let clamped = constraints.constrain(fixed);
    if fixed.width.is_finite() {
        constraints.min_width = clamped.width;
        constraints.max_width = clamped.width;
    }
    if fixed.height.is_finite() {
        constraints.min_height = clamped.height;
        constraints.max_height = clamped.height;
    }
    constraints
}

/// Builds the live [`WidgetStateProperty`] handed to the inner `InkWell` —
/// see the module docs on why `overlay_color` is not baked to a single
/// value like every other property. It resolves through all three cascade
/// tiers (widget/theme/default), as `ButtonStyleSource::resolve`'s
/// own per-property resolution does, so a theme-configured `overlay_color`
/// reaches the live property too. It holds only the tiers' overlay
/// properties, and a single tier's is handed on as it is.
fn overlay_color_property(
    widget_style: Option<&ButtonStyle>,
    theme_style: Option<&ButtonStyle>,
    default_style: &ButtonStyle,
) -> WidgetStateProperty<Option<Color>> {
    let overlay = |style: Option<&ButtonStyle>| style.and_then(|style| style.overlay_color.clone());
    match (
        overlay(widget_style),
        overlay(theme_style),
        default_style.overlay_color.clone(),
    ) {
        (Some(only), None, None) | (None, Some(only), None) | (None, None, Some(only)) => only,
        (None, None, None) => WidgetStateProperty::all(None),
        (widget, theme, default) => {
            WidgetStateProperty::resolve_with(move |states: &WidgetStates| {
                resolve_property(states, widget.as_ref(), theme.as_ref(), default.as_ref())
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use flui_sdk::widgets::WidgetStates;

    use super::*;

    fn all_property<T: Clone>(value: T) -> WidgetStateProperty<Option<T>> {
        WidgetStateProperty::all(Some(value))
    }

    #[test]
    fn widget_tier_wins_when_all_three_are_set() {
        let widget = all_property(1_u32);
        let default = all_property(3_u32);
        let resolved = resolve_property(&WidgetStates::NONE, Some(&widget), None, Some(&default));
        assert_eq!(resolved, Some(1));
    }

    /// The live overlay resolves tier by tier for each state, whether one
    /// tier or several set it.
    #[test]
    fn the_overlay_property_resolves_through_the_tiers_that_set_it() {
        let hovered = WidgetStates::NONE.with_state(WidgetState::Hovered);
        let red = Color::rgb(255, 0, 0);
        let blue = Color::rgb(0, 0, 255);
        let only_hovered = WidgetStateProperty::resolve_with(move |states: &WidgetStates| {
            states.contains_state(WidgetState::Hovered).then_some(red)
        });
        let default = ButtonStyle {
            overlay_color: Some(all_property(blue)),
            ..ButtonStyle::default()
        };
        let widget = ButtonStyle {
            overlay_color: Some(only_hovered),
            ..ButtonStyle::default()
        };

        let alone = overlay_color_property(None, None, &default);
        assert_eq!(alone.resolve(&WidgetStates::NONE), Some(blue));

        let layered = overlay_color_property(Some(&widget), None, &default);
        assert_eq!(layered.resolve(&hovered), Some(red));
        assert_eq!(layered.resolve(&WidgetStates::NONE), Some(blue));

        let themed = overlay_color_property(None, Some(&widget), &ButtonStyle::default());
        assert_eq!(themed.resolve(&hovered), Some(red));
        assert_eq!(themed.resolve(&WidgetStates::NONE), None);
    }

    /// A source resolving `style` over the default style, with no build
    /// recorded.
    fn source_for(style: ButtonStyle) -> Rc<ButtonStyleSource> {
        button_style_source(StyleTiers {
            widget: Some(Rc::new(style)),
            theme: None,
            default: ButtonStyle::default(),
        })
    }

    /// Records `controller`'s states as built: what `build` stores.
    fn build_now(source: &ButtonStyleSource, controller: &WidgetStatesController) {
        let _: BuildFields = source.compose(controller);
    }

    /// Runs the listener `follow_states` is, reporting whether it asked for
    /// a rebuild and whether a panic left it.
    fn follow(source: &ButtonStyleSource, controller: &WidgetStatesController) -> (bool, bool) {
        let rebuilt = Cell::new(false);
        let mut failure = FirstPanic::new();
        let returned = failure
            .contain(|| source.follow_states(controller, || rebuilt.set(true)))
            .is_some();
        if let Some(payload) = failure.into_payload() {
            discard_payload(payload);
        }
        (rebuilt.get(), !returned)
    }

    /// The listener keeps the padding, the sizes and the shape of the last
    /// build only when one of them can move with the states: a constant
    /// layout is not kept, a tier that sets no value passes the walk to the
    /// next one, and a varying tier there keeps the layout, so pressing
    /// rebuilds.
    ///
    /// Red-check: end the walk at a constant `None` as at a constant value,
    /// and the press asks for no rebuild.
    #[test]
    fn the_layout_is_kept_only_where_a_consulted_tier_varies() {
        let narrow = EdgeInsets::all(4.0);
        let wide = EdgeInsets::all(12.0);
        let constant = source_for(ButtonStyle {
            padding: Some(all_property(narrow)),
            ..ButtonStyle::default()
        });
        let controller = WidgetStatesController::new(WidgetStates::NONE);
        build_now(&constant, &controller);
        assert!(
            constant
                .built
                .borrow()
                .as_ref()
                .is_some_and(|built| built.layout.is_none()),
            "a constant layout is not kept"
        );

        let passing = button_style_source(StyleTiers {
            widget: Some(Rc::new(ButtonStyle {
                padding: Some(WidgetStateProperty::all(None)),
                ..ButtonStyle::default()
            })),
            theme: Some(Rc::new(ButtonStyle {
                padding: Some(WidgetStateProperty::resolve_with(
                    move |states: &WidgetStates| {
                        Some(if states.contains_state(WidgetState::Pressed) {
                            wide
                        } else {
                            narrow
                        })
                    },
                )),
                ..ButtonStyle::default()
            })),
            default: ButtonStyle::default(),
        });
        build_now(&passing, &controller);
        assert!(
            passing
                .built
                .borrow()
                .as_ref()
                .is_some_and(|built| built.layout.is_some()),
            "the theme's padding varies, behind a widget tier that sets none"
        );
        controller.update(WidgetState::Pressed, true);
        assert_eq!(
            follow(&passing, &controller),
            (true, false),
            "the press moves the padding and rebuilds"
        );
    }

    /// A property that resolves to `pressed` while the control is pressed
    /// and to `idle` otherwise.
    fn by_press<T: Clone + 'static>(idle: T, pressed: T) -> WidgetStateProperty<Option<T>> {
        WidgetStateProperty::resolve_with(move |states: &WidgetStates| {
            Some(if states.contains_state(WidgetState::Pressed) {
                pressed.clone()
            } else {
                idle.clone()
            })
        })
    }

    /// Each field the build lays out with, varying alone with the press,
    /// rebuilds the button when it is pressed: the listener keeps it and
    /// compares it. A style whose only varying field is painted rebuilds
    /// nothing.
    ///
    /// Red-check: drop a field's arm from `StyleTiers::layout_varies`, or
    /// the constraints' or the shape's comparison from `Built::differs`, and
    /// its row's press asks for no rebuild.
    #[test]
    fn each_layout_field_that_varies_with_the_press_rebuilds() {
        use flui_sdk::geometry::Size;

        let rows: [(&str, ButtonStyle, bool); 6] = [
            (
                "padding",
                ButtonStyle {
                    padding: Some(by_press(EdgeInsets::all(4.0), EdgeInsets::all(12.0))),
                    ..ButtonStyle::default()
                },
                true,
            ),
            (
                "minimum size",
                ButtonStyle {
                    minimum_size: Some(by_press(Size::new(10.0, 10.0), Size::new(20.0, 20.0))),
                    ..ButtonStyle::default()
                },
                true,
            ),
            (
                "fixed size",
                ButtonStyle {
                    fixed_size: Some(by_press(Size::new(40.0, 30.0), Size::new(60.0, 30.0))),
                    ..ButtonStyle::default()
                },
                true,
            ),
            (
                "maximum size",
                ButtonStyle {
                    maximum_size: Some(by_press(Size::INFINITY, Size::new(200.0, 100.0))),
                    ..ButtonStyle::default()
                },
                true,
            ),
            (
                "shape",
                ButtonStyle {
                    shape: Some(by_press(MaterialShape::rectangle(), MaterialShape::Stadium)),
                    ..ButtonStyle::default()
                },
                true,
            ),
            (
                "background only",
                ButtonStyle {
                    background_color: Some(by_press(Color::rgb(1, 1, 1), Color::rgb(9, 9, 9))),
                    ..ButtonStyle::default()
                },
                false,
            ),
        ];
        for (field, style, rebuilds) in rows {
            let source = source_for(style);
            let controller = WidgetStatesController::new(WidgetStates::NONE);
            build_now(&source, &controller);
            controller.update(WidgetState::Pressed, true);
            assert_eq!(
                follow(&source, &controller),
                (rebuilds, false),
                "{field}: whether the press rebuilds"
            );
        }
    }

    /// A resolver that panics after an earlier field resolved changes no
    /// field: the style resolves into locals and is committed only whole
    /// (ADR-0423 §2). The listener asks for the rebuild whose build raises
    /// it, and contains the panic.
    #[test]
    fn a_resolver_that_panics_commits_no_field() {
        let idle = Color::rgb(1, 1, 1);
        let lit = Color::rgb(9, 9, 9);
        let style = ButtonStyle {
            background_color: Some(WidgetStateProperty::resolve_with(
                move |states: &WidgetStates| {
                    Some(if states.contains_state(WidgetState::Hovered) {
                        lit
                    } else {
                        idle
                    })
                },
            )),
            // Resolved after the background.
            text_style: Some(WidgetStateProperty::resolve_with(
                |states: &WidgetStates| {
                    assert!(!states.contains_state(WidgetState::Hovered), "no hover");
                    None
                },
            )),
            ..ButtonStyle::default()
        };
        let source = source_for(style);
        let controller = WidgetStatesController::new(WidgetStates::NONE);
        build_now(&source, &controller);
        assert_eq!(
            follow(&source, &controller),
            (false, false),
            "the same states move no build field"
        );
        assert_eq!(source.painted().background, idle);

        controller.update(WidgetState::Hovered, true);
        assert_eq!(
            follow(&source, &controller),
            (true, false),
            "a resolver's panic asks for a rebuild and stays in the listener"
        );
        assert_eq!(
            source.painted().background,
            idle,
            "the background resolved before the panic is not committed"
        );
    }

    /// A reader of the painted record that panics when the listener commits does not
    /// drop the rebuild a build field asked for: the listener decides and
    /// schedules it, then resumes the reader's panic.
    ///
    /// Red-check: resume the reader's panic before scheduling the rebuild,
    /// or let it unwind out of the commit, and the press asks for no rebuild.
    /// The decision reads only the last build's fields, which the commit
    /// does not touch, so its order against the commit is not what this pins.
    #[test]
    fn a_panicking_record_reader_does_not_drop_the_rebuild() {
        let idle = Color::rgb(1, 1, 1);
        let pressed = Color::rgb(9, 9, 9);
        let by_press = move |states: &WidgetStates, when: EdgeInsets, otherwise: EdgeInsets| {
            if states.contains_state(WidgetState::Pressed) {
                when
            } else {
                otherwise
            }
        };
        let style = ButtonStyle {
            background_color: Some(WidgetStateProperty::resolve_with(
                move |states: &WidgetStates| {
                    Some(if states.contains_state(WidgetState::Pressed) {
                        pressed
                    } else {
                        idle
                    })
                },
            )),
            padding: Some(WidgetStateProperty::resolve_with(
                move |states: &WidgetStates| {
                    Some(by_press(
                        states,
                        EdgeInsets::all(12.0),
                        EdgeInsets::all(4.0),
                    ))
                },
            )),
            ..ButtonStyle::default()
        };
        let source = source_for(style);
        let controller = WidgetStatesController::new(WidgetStates::NONE);
        build_now(&source, &controller);
        let _refusing = source.listen(Rc::new(|| panic!("the reader refuses")));

        controller.update(WidgetState::Pressed, true);
        assert_eq!(
            follow(&source, &controller),
            (true, true),
            "the padding asks for a rebuild, and the reader's panic resumes after it"
        );
        assert_eq!(
            source.painted().background,
            pressed,
            "the record took its value before its reader ran"
        );
    }

    /// A resolver that writes the controller while the listener resolves
    /// runs the listener again for the newer states inside the first call;
    /// the first call then resolves again rather than committing the colours
    /// of the states the controller no longer holds.
    ///
    /// Red-check: resolve once and commit, and the hover's colour overwrites
    /// the press's.
    #[test]
    fn a_resolver_that_writes_the_states_commits_the_newest() {
        let idle = Color::rgb(1, 1, 1);
        let hovered = Color::rgb(5, 5, 5);
        let pressed = Color::rgb(9, 9, 9);
        let controller = WidgetStatesController::new(WidgetStates::NONE);
        let style = ButtonStyle {
            background_color: Some(WidgetStateProperty::resolve_with({
                let controller = controller.clone();
                move |states: &WidgetStates| {
                    // A hover presses the button, from inside the resolver.
                    if states.contains_state(WidgetState::Hovered)
                        && !states.contains_state(WidgetState::Pressed)
                    {
                        controller.update(WidgetState::Pressed, true);
                        return Some(hovered);
                    }
                    Some(if states.contains_state(WidgetState::Pressed) {
                        pressed
                    } else {
                        idle
                    })
                }
            })),
            ..ButtonStyle::default()
        };
        let source = source_for(style);
        build_now(&source, &controller);
        let rebuilds = Rc::new(Cell::new(0_u32));
        let _listening = controller.listen(Rc::new({
            let (controller, source, rebuilds) =
                (controller.clone(), Rc::clone(&source), Rc::clone(&rebuilds));
            move || {
                let _: Followed =
                    source.follow_states(&controller, || rebuilds.set(rebuilds.get() + 1));
            }
        }));

        controller.update(WidgetState::Hovered, true);
        assert_eq!(
            controller.value(),
            WidgetStates::NONE
                .with_state(WidgetState::Hovered)
                .with_state(WidgetState::Pressed)
        );
        assert_eq!(
            source.painted().background,
            pressed,
            "the colours of the states the controller holds are the last committed"
        );
        assert_eq!(rebuilds.get(), 0, "no build field moved");
    }

    const IDLE: Color = Color::rgb(1, 1, 1);
    const HOVERED: Color = Color::rgb(5, 5, 5);
    const PRESSED: Color = Color::rgb(9, 9, 9);

    /// The background for `states`: pressed over hovered over idle.
    fn by_state(states: &WidgetStates) -> Color {
        if states.contains_state(WidgetState::Pressed) {
            PRESSED
        } else if states.contains_state(WidgetState::Hovered) {
            HOVERED
        } else {
            IDLE
        }
    }

    /// A style whose background follows the states and whose resolver,
    /// once `armed`, flips `Pressed` on `controller` at every call, counting
    /// its calls in `resolves`: a resolver that never settles.
    fn toggling_style(
        controller: &WidgetStatesController,
        armed: &Rc<Cell<bool>>,
        resolves: &Rc<Cell<u32>>,
    ) -> ButtonStyle {
        let (controller, armed, resolves) =
            (controller.clone(), Rc::clone(armed), Rc::clone(resolves));
        ButtonStyle {
            background_color: Some(WidgetStateProperty::resolve_with(
                move |states: &WidgetStates| {
                    resolves.set(resolves.get() + 1);
                    if armed.get() {
                        controller.update(
                            WidgetState::Pressed,
                            !states.contains_state(WidgetState::Pressed),
                        );
                    }
                    Some(by_state(states))
                },
            )),
            ..ButtonStyle::default()
        }
    }

    /// A resolver that flips the states at every call re-enters the
    /// listener through the controller at every call; each nested call finds
    /// the resolve running and returns `Busy`, so the listener resolves
    /// `RESOLVE_ROUNDS` times, commits nothing and asks for a rebuild.
    ///
    /// Red-check: let a nested call resolve (drop the `begin` check), and
    /// each one resolves and writes again until the stack overflows.
    #[test]
    fn a_resolver_that_flips_the_states_ends_in_one_rebuild() {
        let controller = WidgetStatesController::new(WidgetStates::NONE);
        let armed = Rc::new(Cell::new(false));
        let resolves = Rc::new(Cell::new(0_u32));
        let source = source_for(toggling_style(&controller, &armed, &resolves));
        build_now(&source, &controller);
        let (rebuilds, busy) = (Rc::new(Cell::new(0_u32)), Rc::new(Cell::new(0_u32)));
        let _listening = controller.listen(Rc::new({
            let (controller, source) = (controller.clone(), Rc::clone(&source));
            let (rebuilds, busy) = (Rc::clone(&rebuilds), Rc::clone(&busy));
            move || {
                let followed =
                    source.follow_states(&controller, || rebuilds.set(rebuilds.get() + 1));
                if followed == Followed::Busy {
                    busy.set(busy.get() + 1);
                }
            }
        }));

        armed.set(true);
        resolves.set(0);
        controller.update(WidgetState::Hovered, true);
        assert_eq!(
            resolves.get(),
            RESOLVE_ROUNDS,
            "the rounds bound the resolve"
        );
        assert_eq!(
            busy.get(),
            RESOLVE_ROUNDS,
            "each write of a resolver re-entered the listener and found it busy"
        );
        assert_eq!(
            rebuilds.get(),
            1,
            "the unsettled resolve asks for a rebuild"
        );
        assert_eq!(source.painted().background, IDLE, "and commits nothing");
    }

    /// The listener's resolve that does not settle within `RESOLVE_ROUNDS`
    /// commits nothing and asks for a rebuild, whose build composes the
    /// states the controller holds then.
    ///
    /// Red-check: delete the `!settled` branch, and the listener commits the
    /// colour of the last states it resolved, which the controller no longer
    /// holds.
    #[test]
    fn a_resolve_that_never_settles_commits_nothing_and_rebuilds() {
        let controller = WidgetStatesController::new(WidgetStates::NONE);
        let armed = Rc::new(Cell::new(false));
        let resolves = Rc::new(Cell::new(0_u32));
        let source = source_for(toggling_style(&controller, &armed, &resolves));
        build_now(&source, &controller);
        controller.update(WidgetState::Hovered, true);

        armed.set(true);
        assert_eq!(
            follow(&source, &controller),
            (true, false),
            "an unsettled resolve asks for a rebuild"
        );
        assert_eq!(
            source.painted().background,
            IDLE,
            "an unsettled resolve commits nothing"
        );
    }

    /// A reader of the painted record that writes the controller at every commit re-enters
    /// the listener, which finds the commit running and returns `Busy`; the
    /// listener then asks for a rebuild, whose build resolves the states the
    /// reader wrote.
    ///
    /// Red-check: end the resolving mark before the commit, and each reader
    /// call resolves and commits again until the stack overflows; drop the
    /// check of the states after the commit, and no rebuild is asked.
    #[test]
    fn a_record_reader_that_writes_the_states_ends_in_one_rebuild() {
        let controller = WidgetStatesController::new(WidgetStates::NONE);
        let source = source_for(ButtonStyle {
            background_color: Some(WidgetStateProperty::resolve_with(
                |states: &WidgetStates| Some(by_state(states)),
            )),
            ..ButtonStyle::default()
        });
        build_now(&source, &controller);
        let _flipping = source.listen(Rc::new({
            let controller = controller.clone();
            move || {
                let pressed = controller.value().contains_state(WidgetState::Pressed);
                controller.update(WidgetState::Pressed, !pressed);
            }
        }));
        let rebuilds = Rc::new(Cell::new(0_u32));
        let _listening = controller.listen(Rc::new({
            let (controller, source, rebuilds) =
                (controller.clone(), Rc::clone(&source), Rc::clone(&rebuilds));
            move || {
                let _: Followed =
                    source.follow_states(&controller, || rebuilds.set(rebuilds.get() + 1));
            }
        }));

        controller.update(WidgetState::Hovered, true);
        assert_eq!(
            controller.value(),
            WidgetStates::NONE
                .with_state(WidgetState::Hovered)
                .with_state(WidgetState::Pressed),
            "the reader ran once"
        );
        assert_eq!(source.painted().background, HOVERED);
        assert_eq!(
            rebuilds.get(),
            1,
            "the states the reader wrote are left to the rebuild"
        );
    }

    /// A reader of the painted record that panics during the build's commit leaves no build
    /// fields recorded: the next change of the states, a colour-only one
    /// included, rebuilds the button, so its error view goes.
    ///
    /// Red-check: record the build fields before resuming the reader's
    /// panic, and the hover asks for no rebuild.
    #[test]
    fn a_build_whose_record_reader_panics_rebuilds_on_the_next_change() {
        let controller = WidgetStatesController::new(WidgetStates::NONE);
        let source = source_for(ButtonStyle {
            background_color: Some(WidgetStateProperty::resolve_with(
                |states: &WidgetStates| Some(by_state(states)),
            )),
            ..ButtonStyle::default()
        });
        build_now(&source, &controller);
        let refusing = source.listen(Rc::new(|| panic!("the reader refuses")));

        controller.update(WidgetState::Pressed, true);
        let mut failure = FirstPanic::new();
        assert!(
            failure
                .contain(|| build_now(&source, &controller))
                .is_none(),
            "the reader's panic reaches the build"
        );
        if let Some(payload) = failure.into_payload() {
            discard_payload(payload);
        }
        drop(refusing);

        controller.update(WidgetState::Hovered, true);
        assert_eq!(
            follow(&source, &controller),
            (true, false),
            "a colour-only change after the failed build rebuilds"
        );
        assert_eq!(source.painted().background, PRESSED);
    }

    /// After the first hover, a hover and a press of an `ElevatedButton`
    /// under the M3 light theme allocate nothing from the controller to the
    /// surface's relay: the listener `create_state` subscribes resolves the
    /// whole style, commits the painted record in the source's own
    /// allocation and notifies the relay of a mounted
    /// `RenderPhysicalShape`, which marks the shape for paint; no rebuild is
    /// asked.
    ///
    /// The count covers the four state changes of a cycle and the marks
    /// they leave; the frame that paints them, which input routing, paint and
    /// the scene cost, is outside it, as is the drain of the marks between
    /// cycles.
    ///
    /// Red-check: allocate in `follow_states` (a `Box::new(0)` before the
    /// commit), and the cycle counts one allocation per state change.
    #[test]
    fn a_hover_and_press_after_the_first_allocate_nothing() {
        use flui_rendering::testing::RenderTester;
        use flui_rendering::testing::tree::box_node;
        use flui_testing::heap::{CountingAllocator, HeapCounts};

        assert!(
            CountingAllocator::is_installed(),
            "the lib's test binary counts its allocations"
        );
        let theme = Rc::new(ThemeData::light());
        let source = button_style_source(StyleTiers {
            widget: None,
            theme: None,
            default: DefaultStyle::new(theme, crate::elevated_button::default_style).compute(),
        });
        let controller = WidgetStatesController::new(WidgetStates::NONE);
        build_now(&source, &controller);
        let mut surface = RenderTester::mount(box_node(
            RenderPhysicalShape::new(PaintValue::live(Rc::clone(&source), SURFACE_FILL))
                .with_elevation(PaintValue::live(Rc::clone(&source), SURFACE_ELEVATION)),
        ))
        .run_frame();
        assert_eq!(source.listener_count(), 1, "the mounted surface's relay");
        let rebuilds = Rc::new(Cell::new(0_u32));
        let _listening = controller.listen(follow_listener(&controller, &source, {
            let rebuilds = Rc::clone(&rebuilds);
            move || rebuilds.set(rebuilds.get() + 1)
        }));
        let step = |state: WidgetState, value: bool| {
            HeapCounts::during(|| controller.update(state, value)).0
        };
        let cycle = |surface: &mut flui_rendering::testing::FrameRun| {
            let mut heap = Vec::with_capacity(4);
            let mut marked = 0;
            for (state, value) in [
                (WidgetState::Hovered, true),
                (WidgetState::Pressed, true),
                (WidgetState::Pressed, false),
                (WidgetState::Hovered, false),
            ] {
                heap.push(step(state, value));
                marked += surface.owner_mut().drain_pending_dirty();
            }
            (heap, marked)
        };

        let (_, first) = cycle(&mut surface);
        assert!(first > 0, "the M3 elevation moves with the states");
        let (heap, second) = cycle(&mut surface);
        assert_eq!(
            heap.iter().map(|counts| counts.allocations).sum::<u64>(),
            0,
            "a hover and a press after the first allocate nothing: {heap:?}"
        );
        assert_eq!(
            second, first,
            "the second cycle marked the surface as the first did"
        );
        assert_eq!(rebuilds.get(), 0, "no build field moved");
    }

    /// A reader of the painted record that writes the states once during the
    /// build's commit re-enters the listener as `Busy`; the build reads the
    /// states again after its commit and commits the colours of the states
    /// the controller holds.
    ///
    /// Red-check: return after the first commit, and the record keeps the
    /// colours of the states the reader moved away from.
    #[test]
    fn a_record_reader_that_writes_the_states_during_the_build_commits_the_newest() {
        let controller = WidgetStatesController::new(WidgetStates::NONE);
        let source = source_for(ButtonStyle {
            background_color: Some(WidgetStateProperty::resolve_with(
                |states: &WidgetStates| Some(by_state(states)),
            )),
            ..ButtonStyle::default()
        });
        build_now(&source, &controller);
        // The hover lands before the button listens, so the build below is
        // the first to commit it.
        controller.update(WidgetState::Hovered, true);
        let rebuilds = Rc::new(Cell::new(0_u32));
        let _listening = controller.listen(follow_listener(&controller, &source, {
            let rebuilds = Rc::clone(&rebuilds);
            move || rebuilds.set(rebuilds.get() + 1)
        }));
        // Presses the button when the record shows a hover.
        let _pressing = source.listen(Rc::new({
            let (controller, source) = (controller.clone(), Rc::downgrade(&source));
            move || {
                let hovered = source
                    .upgrade()
                    .is_some_and(|source| source.painted().background == HOVERED);
                if hovered {
                    controller.update(WidgetState::Pressed, true);
                }
            }
        }));

        let _: BuildFields = source.compose(&controller);
        assert_eq!(
            controller.value(),
            WidgetStates::NONE
                .with_state(WidgetState::Hovered)
                .with_state(WidgetState::Pressed),
            "the reader pressed during the build's commit"
        );
        assert_eq!(
            source.painted().background,
            PRESSED,
            "the build committed the states the reader wrote"
        );
        assert_eq!(rebuilds.get(), 0, "the listener found the build running");
    }

    // ------------------------------------------------------------------
    // effective_constraints — min/max envelope + fixed-size clamping
    // ------------------------------------------------------------------
}
