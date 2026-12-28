//! Framework seams shared by the `flui-*` widget crates.
//!
//! **Only for crates in this workspace (`crates/flui-*`, and the official
//! packages under `packages/`, which reach it as
//! `flui_sdk::widgets::__private`). No semver guarantees**: anything here may
//! change or disappear in any release.
//! Applications, examples and third-party crates must not import it.
//!
//! Each item is widget-crate plumbing that a sibling crate (scrolling,
//! navigation, text editing) needs from this one but that is not author API:
//! focus-tree wiring, the render-id anchor, a repaint-boundary keying
//! option, the impl macro for generic multi-child render views, the state
//! every text form field shares whichever input it draws, the flight seat
//! a widget leaves behind while a copy of it flies in an overlay, the one
//! element a catalog control mounts for its behaviours (`node`), the focus of a
//! shell's kept tabs (`slot_focus`), and the view
//! an application shell hands its theme's background to the window with
//! (`WindowBackground`).

pub use crate::__generic_render_view_element as generic_render_view_element;
pub use crate::anchored_box::AnchoredBox;
pub use crate::form::text_form_field_core::{
    TextFormFieldConfig, TextFormFieldCore, TextFormFieldInput,
};
pub use crate::interaction::focus::{enclosing_focus_parent, install_rect_provider};
// `InteractiveNode`, the one element a catalog control mounts for its
// behaviours (ADR-0322 §1).
pub use crate::interaction::node;
// The focus of a shell's kept tabs.
pub use crate::interaction::slot_focus;
pub use crate::navigator::flight_seat::{FlightSeat, SeatClaim, SeatHold};
pub use crate::paint::repaint_boundary::SaltingChildKey;
// The theme's background an application shell hands its window (ADR-0469 §1).
pub use crate::app::window_background::{WindowBackground, WindowBackgroundState};
