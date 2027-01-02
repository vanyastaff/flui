//! The fields a window shows that the system may fill from what it saved,
//! and the host that hands them to it (ADR-0647).
//!
//! An input method serves the focused field; a password manager fills a
//! user name and a password at once, and offers to save both once the form
//! they stand in was sent. So the window tells its host of every such field
//! it shows, by form, whether or not one of them has the focus: a browser
//! gets a real `<form>`, Android a structure of virtual views.
//!
//! - [`AutofillHost`]: the platform's side. It is told the whole list each
//!   time something in it changed, and compares it with what it showed.
//! - [`AutofillTarget`]: the window's side, which a host fills a field,
//!   reads it and gives it the focus through.
//!
//! The list carries the text of a password field, which its text store
//! refuses to read out: saving a password is handing it to the system. It
//! goes to the host alone, and no `Debug` of it shows a text.

use std::num::NonZeroU64;
use std::rc::Weak;

use flui_foundation::AtomicIdMint;
use flui_foundation::geometry::{Bounds, Point};

use super::store::Autofill;

/// A field that the system may fill, for as long as it is mounted. Never
/// used again for another field of the process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AutofillFieldId(NonZeroU64);

/// A form that fields stand in, for as long as it is mounted. Never used
/// again for another form of the process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AutofillFormId(NonZeroU64);

static NEXT_FIELD: AtomicIdMint<NonZeroU64> = AtomicIdMint::new();
static NEXT_FORM: AtomicIdMint<NonZeroU64> = AtomicIdMint::new();

impl AutofillFieldId {
    /// The id of a field that mounts now.
    ///
    /// # Panics
    ///
    /// After 2^64 - 1 fields.
    #[must_use]
    pub fn mint() -> Self {
        Self(
            NEXT_FIELD
                .next()
                .expect("BUG: a process mounts fewer than 2^64 - 1 fields"),
        )
    }

    /// The number a platform that names its views by one is given.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

impl AutofillFormId {
    /// The id of a form that mounts now.
    ///
    /// # Panics
    ///
    /// After 2^64 - 1 forms.
    #[must_use]
    pub fn mint() -> Self {
        Self(
            NEXT_FORM
                .next()
                .expect("BUG: a process mounts fewer than 2^64 - 1 forms"),
        )
    }

    /// The number a platform that names its views by one is given.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

/// The form a field stands in, as the field reads it now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "which form, and how often it was sent"
)]
pub struct AutofillForm {
    /// Which form.
    pub id: AutofillFormId,
    /// How often the form was sent: what a host compares to see that it was
    /// sent again.
    pub submissions: u64,
}

/// A field that the system may fill, as the window shows it now.
#[derive(Clone, PartialEq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "what a host tells the system of a field; each host reads all of it"
)]
pub struct FillableField {
    /// Which field.
    pub id: AutofillFieldId,
    /// What it may be filled with.
    pub content: Autofill,
    /// Its text is hidden on the screen.
    pub protected: bool,
    /// It is the field the input method edits, its store the one the window's
    /// text host was given last.
    pub focused: bool,
    /// The part of it the window shows, in window-root logical pixels;
    /// `None` while it shows none of it (scrolled away, on a page under
    /// another).
    pub shown: Option<Bounds<f64>>,
    /// What it holds, a password in clear.
    pub text: String,
}

impl std::fmt::Debug for FillableField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FillableField")
            .field("id", &self.id)
            .field("content", &self.content)
            .field("protected", &self.protected)
            .field("focused", &self.focused)
            .field("shown", &self.shown)
            .finish_non_exhaustive()
    }
}

/// A form with the fields of it that the system may fill.
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "a form and its fields; each host reads all of it"
)]
pub struct FillableForm {
    /// The form.
    pub form: AutofillForm,
    /// Its fields, in the order they were mounted; never empty.
    pub fields: Vec<FillableField>,
}

/// The platform's side of autofill for one window
/// ([`TextStoreHost::autofill`](super::store::TextStoreHost::autofill)).
///
/// Called on the owner thread, with no borrow held, after a frame or an
/// event changed what the window shows.
pub trait AutofillHost {
    /// Whom the host fills fields through from now on. `None` once the
    /// window's content is gone: the host forgets every form, and offers to
    /// save none of them.
    fn set_target(&self, target: Option<Weak<dyn AutofillTarget>>);

    /// The forms the window shows are `forms` now, all of them. A form that
    /// was sent again, or is no longer among them, is one the user is done
    /// with: the host has the system offer to save what it holds.
    fn show_forms(&self, forms: &[FillableForm]);
}

/// What a host reaches the fields of a window through.
///
/// Called on the owner thread, with no borrow held: each call may run the
/// application's code. A field that is gone takes nothing and answers as
/// one that is not there.
pub trait AutofillTarget {
    /// Replace the text of `field` with `text`, as the user typing it does:
    /// the application hears the change.
    fn fill(&self, field: AutofillFieldId, text: &str);

    /// Give `field` the focus. Whether it has it now.
    fn focus(&self, field: AutofillFieldId) -> bool;

    /// What `field` holds now, a password in clear.
    fn text(&self, field: AutofillFieldId) -> Option<String>;

    /// Whether a press at `point` (window-root logical pixels) would land on
    /// `field`, and not on something drawn over it.
    fn takes_press(&self, field: AutofillFieldId, point: Point<f64>) -> bool;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_printed_field_shows_no_text() {
        let field = FillableField {
            id: AutofillFieldId::mint(),
            content: Autofill::CurrentPassword,
            protected: true,
            focused: false,
            shown: None,
            text: "hunter2".to_owned(),
        };
        let form = FillableForm {
            form: AutofillForm {
                id: AutofillFormId::mint(),
                submissions: 0,
            },
            fields: vec![field],
        };
        assert!(!format!("{form:?}").contains("hunter2"));
    }
}
