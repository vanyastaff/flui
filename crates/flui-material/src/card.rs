//! [`Card`]: a [`Material`] surface with the M3 card token
//! defaults: an elevated, filled or outlined rounded panel wrapped in a
//! fixed margin.

use flui_sdk::foundation::CreationSite;
use flui_sdk::geometry::EdgeInsets;
use flui_sdk::geometry::Radius;
use flui_sdk::painting::paint::Clip;
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::styling::{BorderRadius, BorderSide, BorderStyle};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::Padding;

use crate::material::Material;
use crate::shape::MaterialShape;
use crate::theme::Theme;
use crate::theme_data::ThemeData;

/// The M3 card's corner radius.
const DEFAULT_CORNER_RADIUS: f64 = 12.0;
/// The M3 elevated card's elevation.
const DEFAULT_ELEVATION: f64 = 1.0;
/// The M3 card's margin.
const DEFAULT_MARGIN: f64 = 4.0;

/// A Material Design card: a panel with rounded corners, wrapped in a fixed
/// outer margin, in the three variants of M3.
///
/// ```rust
/// use flui_material::Card;
/// use flui_sdk::widgets::Text;
///
/// let _card = Card::new().child(Text::new("A related panel of content"));
/// ```
///
/// # Variants
///
/// | | [`Card::new`], elevated | [`Card::filled`] | [`Card::outlined`] |
/// |---|---|---|---|
/// | `color` | `surface_container_low` | `surface_container_highest` | `surface` |
/// | `elevation` | 1 | 0 | 0 |
/// | [`side`](Card::side) | none | none | 1 wide, `outline_variant` |
///
/// Each has a shadow in `ColorScheme.shadow`, corners of 12, a margin of 4 and
/// no clip. The theme's [`CardThemeData`](crate::CardThemeData) comes before
/// the defaults of every variant.
///
/// A card has no surface tint: see [`Material`]'s "No surface tint".
///
/// The M3 card also wraps the child in two `Semantics` nodes (semantic
/// container / explicit child nodes) and threads a border-on-foreground flag
/// (painting the shape's border in front of vs. behind the child) — neither
/// has a home in this crate yet ([`Material::side`] is painted under the
/// child, and FLUI's semantics tree has no container merge knob wired to
/// a `StatelessView` this shallow). Both are named, not silently dropped.
///
/// # Deferred, and named
///
/// - **`borderOnForeground`**, **`semanticContainer`** — see above.
#[derive(Clone, StatelessView)]
pub struct Card {
    variant: CardVariant,
    side: Option<BorderSide>,
    color: Option<Color>,
    elevation: Option<f64>,
    shadow_color: Option<Color>,
    shape: Option<MaterialShape>,
    clip_behavior: Option<Clip>,
    margin: Option<EdgeInsets>,
    child: Option<BoxedView>,
    #[view(site)]
    site: CreationSite,
}

/// Which of the M3 cards gives the defaults.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CardVariant {
    Elevated,
    Filled,
    Outlined,
}

impl std::fmt::Debug for Card {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Card")
            .field("variant", &self.variant)
            .field("side", &self.side)
            .field("color", &self.color)
            .field("elevation", &self.elevation)
            .field("shape", &self.shape)
            .field("clip_behavior", &self.clip_behavior)
            .field("margin", &self.margin)
            .finish_non_exhaustive()
    }
}

impl Default for Card {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl Card {
    /// An elevated card with no child: its margin around an empty surface.
    #[must_use]
    #[track_caller]
    pub fn new() -> Self {
        Self::of(CardVariant::Elevated)
    }

    /// A card told from the page by a stronger fill, with no shadow of its own.
    #[must_use]
    #[track_caller]
    pub fn filled() -> Self {
        Self::of(CardVariant::Filled)
    }

    /// A card told from the page by a line along its edge, with no shadow of its own.
    #[must_use]
    #[track_caller]
    pub fn outlined() -> Self {
        Self::of(CardVariant::Outlined)
    }

    #[track_caller]
    fn of(variant: CardVariant) -> Self {
        Self {
            variant,
            side: None,
            color: None,
            elevation: None,
            shadow_color: None,
            shape: None,
            clip_behavior: None,
            margin: None,
            child: None,
            site: CreationSite::here(),
        }
    }

    /// Sets the content the card's surface holds.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Some(BoxedView::new(child.into_view()));
        self
    }

    /// Overrides the line along the card's shape ([`Material::side`]).
    #[must_use]
    pub fn side(mut self, side: BorderSide) -> Self {
        self.side = Some(side);
        self
    }

    /// Overrides the card's [`Material`] fill color.
    #[must_use]
    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    /// Overrides the card's elevation. Must be non-negative (the same
    /// contract [`Material::elevation`] enforces on its render object).
    #[must_use]
    pub fn elevation(mut self, elevation: f64) -> Self {
        self.elevation = Some(elevation);
        self
    }

    /// Overrides the color of the shadow the elevation casts. Defaults to
    /// `ColorScheme.shadow`.
    #[must_use]
    pub fn shadow_color(mut self, color: Color) -> Self {
        self.shadow_color = Some(color);
        self
    }

    /// Overrides the card's shape.
    #[must_use]
    pub fn shape(mut self, shape: MaterialShape) -> Self {
        self.shape = Some(shape);
        self
    }

    /// Overrides the card's clip behavior. Defaults to [`Clip::None`].
    #[must_use]
    pub fn clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = Some(clip_behavior);
        self
    }

    /// Overrides the outer margin. Defaults to `EdgeInsets::all(4.0)`.
    #[must_use]
    pub fn margin(mut self, margin: EdgeInsets) -> Self {
        self.margin = Some(margin);
        self
    }
}

/// [`Card`]'s theme-resolved color/elevation/shape/margin — see
/// [`resolve_style`]'s doc comment for the widget → theme → default cascade.
/// Factored out for the same reason [`crate::app_bar`]'s
/// `ResolvedAppBarStyle` is: directly unit-testable without mounting a
/// widget tree.
struct ResolvedCardStyle {
    color: Color,
    elevation: f64,
    shadow_color: Color,
    shape: MaterialShape,
    margin: EdgeInsets,
}

/// Resolve `Card`'s M3 defaults through the widget → theme → default
/// cascade, per field: `color`/`elevation`/`shape`/`margin` each fall back
/// through `ThemeData.card_theme`'s own field before the M3 default
/// constant.
fn resolve_style(
    colors: &crate::color_scheme::ColorScheme,
    card_theme: Option<&crate::theme_data::CardThemeData>,
    view: &Card,
) -> ResolvedCardStyle {
    let color = view
        .color
        .or_else(|| card_theme.and_then(|t| t.color))
        .unwrap_or(match view.variant {
            CardVariant::Elevated => colors.surface_container_low,
            CardVariant::Filled => colors.surface_container_highest,
            CardVariant::Outlined => colors.surface,
        });
    let elevation = view
        .elevation
        .or_else(|| card_theme.and_then(|t| t.elevation))
        .unwrap_or(match view.variant {
            CardVariant::Elevated => DEFAULT_ELEVATION,
            CardVariant::Filled | CardVariant::Outlined => 0.0,
        });
    let shadow_color = view
        .shadow_color
        .or_else(|| card_theme.and_then(|t| t.shadow_color))
        .unwrap_or(colors.shadow);
    let shape = view
        .shape
        .or_else(|| card_theme.and_then(|t| t.shape))
        .unwrap_or_else(|| {
            MaterialShape::RoundedRect(BorderRadius::all(Radius::circular(DEFAULT_CORNER_RADIUS)))
        });
    let margin = view
        .margin
        .or_else(|| card_theme.and_then(|t| t.margin))
        .unwrap_or_else(|| EdgeInsets::all(DEFAULT_MARGIN));

    ResolvedCardStyle {
        color,
        elevation,
        shadow_color,
        shape,
        margin,
    }
}

impl StatelessView for Card {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let (
            ResolvedCardStyle {
                color,
                elevation,
                shadow_color,
                shape,
                margin,
            },
            outline_variant,
        ) = Theme::of_fields(ctx, |fields| {
            let colors = fields.get(ThemeData::FIELD_COLOR_SCHEME);
            let card_theme = fields.get(ThemeData::FIELD_CARD_THEME).as_ref();
            (
                resolve_style(colors, card_theme, self),
                colors.outline_variant,
            )
        });

        let mut material = Material::new()
            .color(color)
            .elevation(elevation)
            .shadow_color(shadow_color)
            .shape(shape)
            .clip_behavior(self.clip_behavior.unwrap_or(Clip::None));
        let outline = (self.variant == CardVariant::Outlined)
            .then(|| BorderSide::new(outline_variant, 1.0, BorderStyle::Solid));
        if let Some(side) = self.side.or(outline) {
            material = material.side(side);
        }
        if let Some(child) = &self.child {
            material = material.child(child.clone());
        }
        Padding::new(margin).child(material)
    }
}
