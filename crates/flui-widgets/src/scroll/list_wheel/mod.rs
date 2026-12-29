//! [`ListWheelScrollView`]: a list whose items stand round a cylinder, the one at the centre
//! selected, as in a picker (ADR-0544).
//!
//! `run` gives an offset its meaning in items and is replaced whole; `snap` brings every
//! scroll to rest on an item; `controller` is the application's handle.

mod controller;
mod copies;
mod run;
mod snap;
mod view;

pub use controller::ListWheelController;
pub use view::{ListWheelScrollView, ListWheelScrollViewState};
