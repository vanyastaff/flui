//! [`ButtonStyle`] — the property bag the M3 button family resolves against.
//!
//! A bag of optional, per-state property slots. Every field is `None` by
//! default; a button's visible style comes from resolving each slot through
//! `crate::button_style_button`'s widget → theme → default cascade — see
//! that module's docs for how the cascade consumes this shape.

use flui_sdk::painting::AlignmentGeometry;
use flui_sdk::painting::styling::BorderSide;
use flui_sdk::painting::typography::TextStyle;
use flui_sdk::widgets::WidgetStateProperty;
use flui_sdk::{
    geometry::{EdgeInsets, Size},
    painting::styling::Color,
};

use crate::shape::MaterialShape;

/// The visual properties most buttons have in common.
///
/// Every field is `None` by default. Build one with a struct literal and `..Default::default()`:
///
/// ```rust
/// use flui_material::ButtonStyle;
/// use flui_sdk::widgets::WidgetStateProperty;
/// use flui_sdk::painting::styling::Color;
///
/// let style = ButtonStyle {
///     background_color: Some(WidgetStateProperty::all(Some(Color::rgb(0, 255, 0)))),
///     ..Default::default()
/// };
/// assert!(style.foreground_color.is_none());
/// ```
///
/// See [`ButtonStyle`]'s docs for the double-`Option` slot shape, why this type is
/// deliberately not `#[non_exhaustive]`, and the slot list.
///
/// # Slot shape: `Option<WidgetStateProperty<Option<V>>>`
///
/// The double `Option` encodes two independent "unset" signals:
///
/// - **Outer `Option`** — this property was never configured at all (the
///   whole slot falls through to the next tier: widget → theme → default).
/// - **Inner `Option<V>` inside the [`WidgetStateProperty`]** — the property
///   IS configured, but has nothing to say for the *current* states (that one
///   resolution falls through, per [`WidgetStateProperty`]'s own
///   `Option`-fallthrough contract — see the `widget_state` module docs of `flui-widgets`).
///
/// Both signals fall through identically in
/// `crate::button_style_button`'s resolver: an unset *property* and a property
/// that *resolves* to `None` behave the same way.
///
/// # Shape: an all-optional patch, not `#[non_exhaustive]`
///
/// Every field here is already `Option`-wrapped: `ButtonStyle` is a patch
/// callers build with a struct literal and `..Default::default()`
/// (`ButtonStyle { background_color: Some(…), ..Default::default() }`), not
/// a value with meaningful non-`None` defaults of its own. A patch struct
/// built exclusively through `..Default::default()` deliberately stays OFF
/// `#[non_exhaustive]`: `#[non_exhaustive]` blocks external-crate
/// struct-literal construction even with a functional update, which would
/// break the only construction path this type has. A later slot is still
/// additive for any caller already writing `..Default::default()`.
///
/// # Slots
///
/// `text_style`, `background_color`, `foreground_color`,
/// `overlay_color`, `elevation`, `shadow_color`, `padding`, `minimum_size`, `fixed_size`,
/// `maximum_size`, `side`, `shape`, `alignment`: the thirteen slots every M3 default table
/// in the button family populates.
///
/// Named omissions, not silently dropped:
///
/// - **`mouse_cursor`** — FLUI has no `MouseCursor` type yet.
/// - **`icon_color` / `icon_size`** — arrive with a future `.icon()`
///   constructor on each button type; nothing consumes them yet.
/// - **`animation_duration` / `enable_feedback` / `splash_factory`** — no
///   implicit shape/elevation animation (`material.rs`'s own named
///   deferral); the platform's sound and haptic are switched off for a subtree
///   ([`PressFeedbackMode`](flui_sdk::widgets::PressFeedbackMode)), not by a style;
///   and one ripple (`InkWell`'s own, configured through `RippleScope`) stands
///   in place of a splash factory.
/// - **`visual_density` / `tap_target_size`** — FLUI has no `VisualDensity`
///   type; every button below skips the tap-target padding and
///   density-adjustment step.
/// - **`surface_tint_color`**: [`Material`](crate::Material) has no surface
///   tint; a button's fill is its `background_color`.
/// - **`icon_alignment` / `background_builder` / `foreground_builder`** —
///   all three presuppose the icon constructor and/or an extension point
///   (`crate::button_style_button`'s composition is currently fixed, not
///   builder-customizable).
/// - **`ButtonStyle::lerp`** — `AnimatedTheme` switches component themes,
///   button styles included, half way; a button style interpolates once a
///   component needs its colours to blend during a theme change.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ButtonStyle {
    /// The style for the button's text descendants.
    pub text_style: Option<WidgetStateProperty<Option<TextStyle>>>,

    /// The button's background fill color.
    pub background_color: Option<WidgetStateProperty<Option<Color>>>,

    /// The color for the button's text descendants — takes precedence over
    /// [`text_style`](Self::text_style)'s own color.
    pub foreground_color: Option<WidgetStateProperty<Option<Color>>>,

    /// The state-overlay highlight color, resolved and handed to the
    /// button's `InkWell` as a live property (not a single baked value —
    /// see `crate::button_style_button`'s docs).
    pub overlay_color: Option<WidgetStateProperty<Option<Color>>>,

    /// The elevation of the button's `Material`.
    pub elevation: Option<WidgetStateProperty<Option<f64>>>,

    /// The color of the shadow the [`elevation`](Self::elevation) casts.
    pub shadow_color: Option<WidgetStateProperty<Option<Color>>>,

    /// The padding between the button's boundary and its child (an
    /// `EdgeInsets`; a directional variant has no FLUI consumer yet).
    pub padding: Option<WidgetStateProperty<Option<EdgeInsets>>>,

    /// The minimum size of the button itself.
    pub minimum_size: Option<WidgetStateProperty<Option<Size>>>,

    /// The button's fixed size, overriding [`minimum_size`](Self::minimum_size)/
    /// [`maximum_size`](Self::maximum_size) on whichever axis is finite.
    pub fixed_size: Option<WidgetStateProperty<Option<Size>>>,

    /// The maximum size of the button itself.
    pub maximum_size: Option<WidgetStateProperty<Option<Size>>>,

    /// The color and weight of the button's outline.
    ///
    /// **Data-complete, not yet painted**: this slot resolves correctly
    /// (exercised by [`OutlinedButton`](crate::OutlinedButton)'s
    /// resolved-style tests), but [`MaterialShape`] is fill-and-clip-only —
    /// `Material.shape`'s border painting is a pre-existing named deferral
    /// (see `shape.rs`'s "Named deferral: `OutlinedBorder` sides"). An
    /// `OutlinedButton` in this crate resolves an outline color/width but does not
    /// yet draw a stroke.
    pub side: Option<WidgetStateProperty<Option<BorderSide>>>,

    /// The shape of the button's underlying `Material` (a
    /// [`MaterialShape`]; an open border hierarchy is `Material`'s own named
    /// deferral).
    pub shape: Option<WidgetStateProperty<Option<MaterialShape>>>,

    /// Where the label sits in a button larger than it, as one held to [`minimum_size`](Self::minimum_size)
    /// or stretched by its parent is; every button's default is the centre. One value for every state.
    pub alignment: Option<AlignmentGeometry>,
}
