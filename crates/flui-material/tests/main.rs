//! flui-material's root `tests/*.rs` files, compiled as modules of one binary. A test
//! that writes process-global state keeps its own `[[test]]` target instead (see
//! `Cargo.toml`).
//!
//! `common` is declared once here and every suite imports it with
//! `use crate::common;` -- a per-suite `mod common;` would load
//! `tests/common/mod.rs` once per suite (`clippy::duplicate_mod`).

mod common;

#[path = "animated_icon_data.rs"]
mod animated_icon_data;
#[path = "animated_icons.rs"]
mod animated_icons;

#[path = "app_bar.rs"]
mod app_bar;

#[path = "card.rs"]
mod card;
#[path = "carousel_view.rs"]
mod carousel_view;

#[path = "checkbox.rs"]
mod checkbox;

#[path = "checkbox_states_at_paint.rs"]
mod checkbox_states_at_paint;

#[path = "child_form.rs"]
mod child_form;

#[path = "chip.rs"]
mod chip;

#[path = "control_inks.rs"]
mod control_inks;

#[path = "control_rings.rs"]
mod control_rings;

#[path = "data_table.rs"]
mod data_table;

#[path = "dialog.rs"]
mod dialog;

#[path = "divider.rs"]
mod divider;

#[path = "drawer.rs"]
mod drawer;

#[path = "button_states_at_paint.rs"]
mod button_states_at_paint;

#[path = "elevated_button.rs"]
mod elevated_button;

#[path = "flexible_space_bar.rs"]
mod flexible_space_bar;

#[path = "floating_action_button.rs"]
mod floating_action_button;

#[path = "gesture_alternatives.rs"]
mod gesture_alternatives;

#[path = "icon_button.rs"]
mod icon_button;

#[path = "icon_face.rs"]
mod icon_face;

#[path = "ink_ripple.rs"]
mod ink_ripple;

#[path = "ink_well.rs"]
mod ink_well;

#[path = "input_decorator.rs"]
mod input_decorator;

#[path = "list_tile.rs"]
mod list_tile;

#[path = "material.rs"]
mod material;

#[path = "material_app.rs"]
mod material_app;

#[path = "named_by_semantics.rs"]
mod named_by_semantics;

#[path = "navigation_bar.rs"]
mod navigation_bar;

#[path = "open_container.rs"]
mod open_container;

#[path = "page_transitions.rs"]
mod page_transitions;

mod performs;

#[path = "progress_indicator.rs"]
mod progress_indicator;

#[path = "progress_variants.rs"]
mod progress_variants;

#[path = "radio.rs"]
mod radio;

#[path = "rebuild_exactness.rs"]
mod rebuild_exactness;

#[path = "scaffold.rs"]
mod scaffold;

#[path = "show_dialog.rs"]
mod show_dialog;

#[path = "sliver_app_bar.rs"]
mod sliver_app_bar;

#[path = "sliver_data_table.rs"]
mod sliver_data_table;

#[path = "snack_bar.rs"]
mod snack_bar;

#[path = "switch.rs"]
mod switch;

#[path = "tab_bar_view.rs"]
mod tab_bar_view;

#[path = "tabs.rs"]
mod tabs;
#[path = "tabs_model.rs"]
mod tabs_model;

#[path = "selection_states_at_paint.rs"]
mod selection_states_at_paint;

#[path = "selection_toolbar.rs"]
mod selection_toolbar;

#[path = "selection_handles.rs"]
mod selection_handles;

#[path = "text_field.rs"]
mod text_field;

#[path = "text_form_field.rs"]
mod text_form_field;
mod text_limits;
#[path = "theme.rs"]
mod theme;

#[path = "theme_fields.rs"]
mod theme_fields;

#[path = "tooltip.rs"]
mod tooltip;
