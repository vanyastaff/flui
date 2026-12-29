//! [`Icon`] — draws a single glyph from an icon font.

use flui_foundation::{CreationSite, TextDirection};
use flui_objects::RenderIcon;
use flui_painting::PaintValue;
use flui_painting::styling::Color;
use flui_painting::typography::{FontVariation, OpenTypeTag, SharedSlice, TextFill, TextStyle};
use flui_rendering::protocol::BoxProtocol;
use flui_view::prelude::StatelessView;
use flui_view::{BuildContext, IntoView, RenderView, ViewExt, impl_render_view};

use crate::Directionality;
use crate::Semantics;
use crate::icon::symbol_effect::{ContentKey, SymbolEffectHost};
use crate::icon::{IconData, IconTheme, IconThemeData, SymbolEffect};
use flui_view::environment::MediaQuery;

/// A graphical icon drawn from a glyph in an icon font, described by an
/// [`IconData`].
///
/// `build` resolves the ambient
/// [`IconTheme`] and supplies authored inputs to a leaf [`RenderIcon`].
/// The box and glyph keep that logical size by default. With
/// [`IconThemeData::apply_text_scaling`] enabled, both use the nearest
/// [`MediaQuery`]'s text sizing policy once, during measurement.
///
/// # Glyphs
///
/// The codepoint reaches [`RenderIcon`], and the bounded
/// `size × size` box is exact and font-independent. The glyph comes from
/// [`IconData::font_family`]. Each icon face FLUI ships is embedded only
/// where something asks for it (ADR-0397): the Material Icons face (family
/// `"Material Icons"`) when the application depends on `flui-material` or
/// turns on the facade's `material-icons` feature, the Cupertino Icons face
/// (family `"CupertinoIcons"`) when it turns on `cupertino-icons`. A build
/// that embeds a face holds it in every `FontCollection`, so that family's
/// codepoints shape to real glyphs in measurement and paint alike; a host's
/// own copy of either family is never used. Any other icon font, or one of
/// these families in a build that does not embed its face, must be registered
/// first with `flui::app::register_font` (before the application starts, so
/// the first frame has it), which
/// loads it for measurement, paint and carets alike and lays laid-out text
/// out again on the next frame. Without a registration its codepoints shape
/// to tofu (the "missing glyph" box).
///
/// # Deferred
///
/// - Font weight, blend mode, and per-call shadow/text-direction
///   overrides are not supported yet.
#[derive(Clone, Debug, StatelessView)]
pub struct Icon {
    data: Option<IconData>,
    size: Option<f64>,
    color: Option<Color>,
    semantic_label: Option<String>,
    effect: Option<SymbolEffect>,
    #[view(site)]
    site: CreationSite,
}

impl Default for Icon {
    #[track_caller]
    fn default() -> Self {
        Self {
            data: None,
            size: None,
            color: None,
            semantic_label: None,
            effect: None,
            site: CreationSite::here(),
        }
    }
}

impl Icon {
    /// An icon drawing the glyph described by `data`.
    #[must_use]
    #[track_caller]
    pub fn new(data: IconData) -> Self {
        Self {
            data: Some(data),
            ..Self::default()
        }
    }

    /// An icon with no glyph: reserves an empty `size × size` square and
    /// draws nothing.
    #[must_use]
    #[track_caller]
    pub fn none() -> Self {
        Self::default()
    }

    /// Override the icon's side length in logical pixels. Defaults to the
    /// ambient [`IconTheme`]'s size, or `24.0` with no ancestor theme.
    #[must_use]
    pub fn size(mut self, size: f64) -> Self {
        self.size = Some(size);
        self
    }

    /// Override the icon's color. Defaults to the ambient [`IconTheme`]'s
    /// color, or opaque black with no ancestor theme.
    #[must_use]
    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    /// Set the accessibility label announced for this icon.
    ///
    /// A labelled icon contributes its label, and no role of its own, including
    /// when no glyph is set: inside a control the label names the control's
    /// node, as Flutter's `Icon` does. An unlabelled icon is decorative and
    /// contributes no glyph label.
    #[must_use]
    pub fn semantic_label(mut self, semantic_label: impl Into<String>) -> Self {
        self.semantic_label = Some(semantic_label.into());
        self
    }

    /// Moves the icon with `effect`: a bounce, a pulse, a cross-fade when its glyph
    /// changes; see [`SymbolEffect`]. A glyph has no paths to draw on, so an icon takes no
    /// [`PathEffect`](super::PathEffect); [`AnimatedIcon`](super::AnimatedIcon) does.
    /// It takes the place of the ambient [`IconThemeData::symbol_effect`].
    #[must_use]
    pub fn symbol_effect(mut self, effect: SymbolEffect) -> Self {
        self.effect = Some(effect);
        self
    }

    /// The font-variation axes this icon's [`TextStyle`] carries, built from
    /// the resolved theme's `fill`/`weight`/`grade`/`optical_size`.
    fn font_variations(theme: &IconThemeData) -> SharedSlice<FontVariation> {
        [
            theme
                .fill
                .map(|fill| FontVariation::new(OpenTypeTag::new(*b"FILL"), fill)),
            theme
                .weight
                .map(|weight| FontVariation::new(OpenTypeTag::new(*b"wght"), weight)),
            theme
                .grade
                .map(|grade| FontVariation::new(OpenTypeTag::new(*b"GRAD"), grade)),
            theme
                .optical_size
                .map(|optical_size| FontVariation::new(OpenTypeTag::new(*b"opsz"), optical_size)),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// Build the [`TextStyle`] `icon`'s glyph paints with, at the resolved
    /// `size`, against the resolved ambient `theme`, in `color` where that is no live one.
    ///
    /// Numeric growth is deferred to the render object; this retains the authored size.
    fn style_for(
        icon: &IconData,
        size: f64,
        theme: &IconThemeData,
        color: Option<Color>,
    ) -> TextStyle {
        TextStyle::new()
            .with_font_family_or_inherit(icon.font_family.clone())
            .with_fill(color.map(TextFill::Color))
            .with_font_size(size)
            .with_font_family_fallback(icon.font_family_fallback.clone())
            .with_height(1.0)
            .with_font_variations(Self::font_variations(theme))
            .with_shadows(theme.shadows.clone())
    }
}

impl StatelessView for Icon {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let theme = IconTheme::of(ctx);
        let size = self.size.or(theme.size).unwrap_or(24.0);
        let color = self
            .color
            .map(PaintValue::Fixed)
            .or_else(|| theme.color.clone())
            .unwrap_or(PaintValue::Fixed(Color::BLACK));
        // The theme's opacity scales the alpha of the colour: of a fixed one here, of a live one
        // where it is read.
        let opacity = theme
            .opacity
            .filter(|opacity| opacity.is_finite())
            .map_or(1.0, |opacity| opacity.clamp(0.0, 1.0));
        let (fixed, live_color) = match color {
            PaintValue::Fixed(color) if opacity < 1.0 => {
                let alpha = f64::from(color.opacity()) * opacity;
                (Some(color.with_opacity(alpha)), None)
            }
            PaintValue::Fixed(color) => (Some(color), None),
            live @ PaintValue::Live(_) => (None, Some(live)),
        };
        let icon = ResolvedIcon {
            size,
            glyph: self
                .data
                .as_ref()
                .and_then(|icon| char::from_u32(icon.code_point)),
            style: self.data.as_ref().map_or_else(TextStyle::default, |icon| {
                Self::style_for(icon, size, &theme, fixed)
            }),
            sizing: if theme.apply_text_scaling.unwrap_or(false) {
                MediaQuery::text_sizing_of(ctx)
            } else {
                Some(flui_painting::TextSizing::fixed())
            },
            weight_adjustment: MediaQuery::font_weight_adjustment_of(ctx).unwrap_or(0),
            live_color,
            opacity,
            mirrored: self.data.as_ref().is_some_and(|d| d.match_text_direction)
                && Directionality::maybe_of(ctx).unwrap_or(TextDirection::Ltr)
                    == TextDirection::Rtl,
        };
        let mut semantics = Semantics::new();
        if let Some(label) = self.semantic_label.as_ref() {
            semantics = semantics.label(label.clone());
        }
        let built = semantics.child(icon).boxed();
        match self.effect.as_ref().or(theme.symbol_effect.as_ref()) {
            Some(effect) => {
                SymbolEffectHost::new(effect.clone(), ContentKey::Glyph(self.data.clone()), built)
                    .boxed()
            }
            None => built,
        }
    }
}

#[derive(Clone, Debug)]
struct ResolvedIcon {
    size: f64,
    glyph: Option<char>,
    style: TextStyle,
    sizing: Option<flui_painting::TextSizing>,
    weight_adjustment: i32,
    mirrored: bool,
    live_color: Option<PaintValue<Color>>,
    opacity: f64,
}

impl RenderView for ResolvedIcon {
    type Protocol = BoxProtocol;
    type RenderObject = RenderIcon;

    fn create_render_object(&self, _ctx: &flui_view::RenderObjectContext<'_>) -> RenderIcon {
        let mut icon = RenderIcon::new(self.size, self.glyph, self.style.clone())
            .with_text_sizing(self.sizing.clone())
            .with_font_weight_adjustment(self.weight_adjustment)
            .with_mirrored(self.mirrored);
        let _: flui_rendering::RenderUpdateImpact =
            icon.set_live_color(self.live_color.clone(), self.opacity);
        icon
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        object: &mut RenderIcon,
    ) -> flui_rendering::RenderUpdateImpact {
        object.update(
            self.size,
            self.glyph,
            self.style.clone(),
            self.sizing.clone(),
            self.weight_adjustment,
        ) | object.set_mirrored(self.mirrored)
            | object.set_live_color(self.live_color.clone(), self.opacity)
    }
}

impl_render_view!(ResolvedIcon);
