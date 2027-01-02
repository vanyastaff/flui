//! [`Lerp`] for the theme values, so a theme change can animate.
//!
//! Colours interpolate in premultiplied Oklab like every other colour;
//! text styles follow `Lerp for TextStyle`. A brightness, and each optional
//! component theme, switches half way: they are choices, not magnitudes.

use flui_sdk::geometry::Lerp;
use flui_sdk::rendering::objects::FocusRingStyle;
use flui_sdk::widgets::SelectionStyle;

use crate::color_scheme::ColorScheme;
use crate::text_theme::TextTheme;
use crate::theme_data::ThemeData;

/// Every colour role interpolates; the brightness switches half way.
macro_rules! lerp_roles {
    ($from:expr, $to:expr, $t:expr, $($role:ident),* $(,)?) => {
        ColorScheme {
            brightness: if $t < 0.5 { $from.brightness } else { $to.brightness },
            $($role: $from.$role.lerp_to(&$to.$role, $t),)*
        }
    };
}

impl Lerp for ColorScheme {
    fn lerp_to(&self, other: &Self, t: f64) -> Self {
        lerp_roles!(
            self,
            other,
            t,
            primary,
            on_primary,
            primary_container,
            on_primary_container,
            primary_fixed,
            primary_fixed_dim,
            on_primary_fixed,
            on_primary_fixed_variant,
            secondary,
            on_secondary,
            secondary_container,
            on_secondary_container,
            secondary_fixed,
            secondary_fixed_dim,
            on_secondary_fixed,
            on_secondary_fixed_variant,
            tertiary,
            on_tertiary,
            tertiary_container,
            on_tertiary_container,
            tertiary_fixed,
            tertiary_fixed_dim,
            on_tertiary_fixed,
            on_tertiary_fixed_variant,
            error,
            on_error,
            error_container,
            on_error_container,
            surface,
            on_surface,
            surface_dim,
            surface_bright,
            surface_container_lowest,
            surface_container_low,
            surface_container,
            surface_container_high,
            surface_container_highest,
            on_surface_variant,
            outline,
            outline_variant,
            shadow,
            scrim,
            inverse_surface,
            on_inverse_surface,
            inverse_primary,
            surface_tint,
        )
    }
}

/// A role set on both ends interpolates; one set on one end only switches
/// half way.
fn lerp_role(
    from: Option<&flui_sdk::painting::typography::TextStyle>,
    to: Option<&flui_sdk::painting::typography::TextStyle>,
    t: f64,
) -> Option<flui_sdk::painting::typography::TextStyle> {
    match (from, to) {
        (Some(from), Some(to)) => Some(from.lerp_to(to, t)),
        _ if t < 0.5 => from.cloned(),
        _ => to.cloned(),
    }
}

/// Every type role interpolates.
macro_rules! lerp_text_roles {
    ($from:expr, $to:expr, $t:expr, $($role:ident),* $(,)?) => {
        TextTheme {
            $($role: lerp_role($from.$role.as_ref(), $to.$role.as_ref(), $t),)*
        }
    };
}

impl Lerp for TextTheme {
    fn lerp_to(&self, other: &Self, t: f64) -> Self {
        lerp_text_roles!(
            self,
            other,
            t,
            display_large,
            display_medium,
            display_small,
            headline_large,
            headline_medium,
            headline_small,
            title_large,
            title_medium,
            title_small,
            label_large,
            label_medium,
            label_small,
            body_large,
            body_medium,
            body_small,
        )
    }
}

/// The colour scheme, text theme, focus ring and selection interpolate; every component theme
/// switches half way.
impl Lerp for ThemeData {
    fn lerp_to(&self, other: &Self, t: f64) -> Self {
        let pick = if t < 0.5 { self } else { other };
        Self {
            color_scheme: self.color_scheme.lerp_to(&other.color_scheme, t),
            text_theme: self.text_theme.lerp_to(&other.text_theme, t),
            focus_ring: FocusRingStyle {
                outer: self.focus_ring.outer.lerp_to(&other.focus_ring.outer, t),
                inner: self.focus_ring.inner.lerp_to(&other.focus_ring.inner, t),
                outer_width: self
                    .focus_ring
                    .outer_width
                    .lerp_to(&other.focus_ring.outer_width, t),
                inner_width: self
                    .focus_ring
                    .inner_width
                    .lerp_to(&other.focus_ring.inner_width, t),
            },
            selection: SelectionStyle::new(
                self.selection.active.lerp_to(&other.selection.active, t),
                self.selection
                    .inactive
                    .lerp_to(&other.selection.inactive, t),
            ),
            elevated_button_theme: pick.elevated_button_theme.clone(),
            filled_button_theme: pick.filled_button_theme.clone(),
            outlined_button_theme: pick.outlined_button_theme.clone(),
            text_button_theme: pick.text_button_theme.clone(),
            icon_button_theme: pick.icon_button_theme.clone(),
            app_bar_theme: pick.app_bar_theme.clone(),
            card_theme: pick.card_theme.clone(),
            carousel_view_theme: pick.carousel_view_theme.clone(),
            dialog_theme: pick.dialog_theme.clone(),
            floating_action_button_theme: pick.floating_action_button_theme.clone(),
            input_decoration_theme: pick.input_decoration_theme.clone(),
            list_tile_theme: pick.list_tile_theme.clone(),
            divider_theme: pick.divider_theme.clone(),
            checkbox_theme: pick.checkbox_theme.clone(),
            chip_theme: pick.chip_theme.clone(),
            switch_theme: pick.switch_theme.clone(),
            radio_theme: pick.radio_theme.clone(),
            navigation_bar_theme: pick.navigation_bar_theme.clone(),
            tab_bar_theme: pick.tab_bar_theme.clone(),
            data_table_theme: pick.data_table_theme.clone(),
            style: pick.style,
            page_transitions_theme: pick.page_transitions_theme.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme_data::CardThemeData;

    #[test]
    fn theme_data_lerp_switches_component_themes_at_midpoint_without_cloning_text_theme_twice() {
        use flui_testing::heap::HeapCounts;

        let mut from = ThemeData::light();
        from.card_theme = Some(CardThemeData {
            elevation: Some(2.0),
            ..Default::default()
        });
        let mut to = ThemeData::dark();
        to.card_theme = Some(CardThemeData {
            elevation: Some(8.0),
            ..Default::default()
        });

        // Warm up once on the test thread.
        let _ = std::hint::black_box(from.lerp_to(&to, 0.25));

        let (counts, early) = HeapCounts::during(|| from.lerp_to(&to, 0.25));
        let late = from.lerp_to(&to, 0.75);
        assert_eq!(
            early.card_theme.and_then(|c| c.elevation),
            Some(2.0),
            "t < 0.5 keeps the source component theme"
        );
        assert_eq!(
            late.card_theme.and_then(|c| c.elevation),
            Some(8.0),
            "t >= 0.5 switches to the target component theme"
        );
        assert_eq!(
            counts.allocations, 0,
            "baseline ThemeData::lerp_to allocates nothing on the heap: {counts:?}"
        );
    }
}
