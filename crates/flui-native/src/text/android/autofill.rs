//! Android's side of autofill (ADR-0647): the window's fields as virtual views
//! of `FluiView`, and what the system's `AutofillManager` is told of them.
//!
//! [`AutofillSession`] is the decidable half, built for tests on every host:
//! from the forms the window shows it makes the virtual fields and the
//! [`AutofillNotice`]s, in the order the system takes them. The system keeps
//! one session for the window, from the first field the user goes into until
//! a form is done with: it then offers to save what the fields held, and hears
//! of no change until the user goes into a field again.

#![forbid(unsafe_code)]

use flui_foundation::geometry::Bounds;
use flui_platform::text::autofill::{AutofillFieldId, AutofillFormId, FillableField, FillableForm};
use flui_platform::text::store::Autofill;

#[cfg(target_os = "android")]
pub(super) mod host;
#[cfg(test)]
mod tests;

/// A field as a virtual view of `FluiView`.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct VirtualField {
    /// The virtual view's id, which Android counts in an `int`.
    pub(crate) id: i32,
    pub(crate) field: AutofillFieldId,
    form: AutofillFormId,
    /// The autofill hint of its content.
    pub(crate) hint: &'static str,
    /// Its text is hidden on the screen.
    pub(crate) concealed: bool,
    pub(crate) text: String,
    /// Left, top, right and bottom in the view's pixels; `None` while the
    /// window shows none of it.
    pub(crate) place: Option<[i32; 4]>,
}

impl std::fmt::Debug for VirtualField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VirtualField")
            .field("id", &self.id)
            .field("hint", &self.hint)
            .field("place", &self.place)
            .finish_non_exhaustive()
    }
}

impl VirtualField {
    /// `field` at `scale` pixels to a logical one; `None` past the ids Android
    /// counts.
    fn of(form: AutofillFormId, field: &FillableField, scale: f64) -> Option<Self> {
        Some(Self {
            id: i32::try_from(field.id.get()).ok()?,
            field: field.id,
            form,
            hint: hint(field.content),
            concealed: field.protected,
            text: field.text.clone(),
            place: field.shown.and_then(|shown| pixels(shown, scale)),
        })
    }
}

/// What the `AutofillManager` is told, in order.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum AutofillNotice {
    /// `notifyValueChanged`: the field holds this text.
    Changed(i32, String),
    /// `notifyViewVisibilityChanged`.
    Shown(i32, bool),
    /// `notifyViewExited`: the user left the field.
    Exited(i32),
    /// `commit`: a form is done with, and the system offers to save it.
    Commit,
    /// `cancel`: the window is gone, and nothing of it is saved.
    Cancel,
    /// `notifyViewEntered`: the user went into the field.
    Entered(i32),
}

impl std::fmt::Debug for AutofillNotice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Changed(id, _) => write!(f, "Changed({id})"),
            Self::Shown(id, shown) => write!(f, "Shown({id}, {shown})"),
            Self::Exited(id) => write!(f, "Exited({id})"),
            Self::Commit => f.write_str("Commit"),
            Self::Cancel => f.write_str("Cancel"),
            Self::Entered(id) => write!(f, "Entered({id})"),
        }
    }
}

/// The window's autofill as the system was told of it last.
#[derive(Debug, Default)]
pub(crate) struct AutofillSession {
    fields: Vec<VirtualField>,
    /// The field the user is in, shown or not.
    focused: Option<i32>,
    /// The field the system was told the user is in.
    entered: Option<i32>,
    /// The forms whose fields the user went into since the last commit.
    visited: Vec<AutofillFormId>,
    /// The field that kept the focus as its form was sent: it is entered
    /// again once the user edits it, and until then the system asks nothing
    /// over its own offer to save.
    sent_from: Option<i32>,
}

impl AutofillSession {
    /// The fields the window shows, as virtual views.
    pub(crate) fn fields(&self) -> &[VirtualField] {
        &self.fields
    }

    /// The field behind the virtual view `id`, while the window has it.
    pub(crate) fn field(&self, id: i32) -> Option<AutofillFieldId> {
        (self.fields.iter())
            .find(|field| field.id == id)
            .map(|field| field.field)
    }

    /// The window shows `forms` now, at `scale` pixels to a logical one: what
    /// the system is told once it has the new [`fields`](Self::fields).
    pub(crate) fn show(&mut self, forms: &[FillableForm], scale: f64) -> Vec<AutofillNotice> {
        let fields: Vec<VirtualField> = (forms.iter())
            .flat_map(|form| form.fields.iter().map(move |field| (form.id, field)))
            .filter_map(|(form, field)| VirtualField::of(form, field, scale))
            .collect();
        let before = std::mem::replace(&mut self.fields, fields);
        let mut notices = Vec::new();
        // The system ends its session by itself as the last field it follows
        // goes out of view: a field that is not shown is left, and entered
        // again as it comes back.
        let focused = (forms.iter().flat_map(|form| &form.fields))
            .find(|field| field.focused)
            .and_then(|focused| self.fields.iter().find(|field| field.field == focused.id));
        self.focused = focused.map(|field| field.id);
        let open = focused.filter(|field| field.place.is_some());
        if self.entered != open.map(|field| field.id)
            && let Some(left) = self.entered.take()
        {
            notices.push(AutofillNotice::Exited(left));
        }
        for known in &before {
            let now = self.fields.iter().find(|field| field.id == known.id);
            if let Some(now) = now
                && now.text != known.text
            {
                notices.push(AutofillNotice::Changed(now.id, now.text.clone()));
                if self.sent_from == Some(now.id) && !now.text.is_empty() {
                    self.sent_from = None;
                }
            }
            let shown = now.is_some_and(|now| now.place.is_some());
            if shown != known.place.is_some() {
                notices.push(AutofillNotice::Shown(known.id, shown));
            }
        }
        // One that was told before comes back into the view of a session
        // that saw it go; of a new one the system takes no note.
        let came = (self.fields.iter())
            .filter(|now| now.place.is_some() && !before.iter().any(|known| known.id == now.id));
        notices.extend(came.map(|now| AutofillNotice::Shown(now.id, true)));
        // A field that is not told for a while, as one that is read-only
        // during the sign-in, is still the one the form was sent from.
        if let Some(sent_from) = self.sent_from
            && self.fields.iter().any(|field| field.id == sent_from)
            && focused.map(|field| field.id) != Some(sent_from)
        {
            self.sent_from = None;
        }
        let gone = |form: &AutofillFormId| !forms.iter().any(|now| now.id == *form);
        if self.visited.iter().any(gone) {
            self.visited.clear();
            notices.push(AutofillNotice::Commit);
            self.entered = None;
        }
        if let Some(field) = open
            && self.entered.is_none()
            && self.sent_from != Some(field.id)
        {
            self.entered = Some(field.id);
            if !self.visited.contains(&field.form) {
                self.visited.push(field.form);
            }
            notices.push(AutofillNotice::Entered(field.id));
        }
        notices
    }

    /// The user sent `form`, whose fields held what it says: what the system
    /// is told. Nothing where the user went into none of its fields, as the
    /// system follows no other.
    pub(crate) fn submit(&mut self, form: &FillableForm) -> Vec<AutofillNotice> {
        if !self.visited.contains(&form.id) {
            return Vec::new();
        }
        let mut notices = Vec::new();
        for sent in &form.fields {
            if let Some(known) = self.fields.iter_mut().find(|field| field.field == sent.id)
                && known.text != sent.text
            {
                known.text.clone_from(&sent.text);
                notices.push(AutofillNotice::Changed(known.id, sent.text.clone()));
            }
        }
        notices.push(AutofillNotice::Commit);
        self.visited.clear();
        let entered = self.entered.take();
        let focused = (self.focused).and_then(|id| self.fields.iter().find(|field| field.id == id));
        match focused {
            Some(field) if field.form == form.id => self.sent_from = Some(field.id),
            // The commit ended the session of the form the user is still in.
            Some(field) if entered == Some(field.id) => {
                self.entered = entered;
                self.visited.push(field.form);
                notices.push(AutofillNotice::Entered(field.id));
            }
            _ => {}
        }
        notices
    }

    /// The system heard nothing of `missed`, and is told this instead: the
    /// form that was to be saved, and then how the window stands.
    pub(crate) fn tell_again(&self, mut missed: Vec<AutofillNotice>) -> Vec<AutofillNotice> {
        let saved = (missed.iter()).rposition(|notice| *notice == AutofillNotice::Commit);
        let after = missed.split_off(saved.map_or(0, |commit| commit + 1));
        missed.extend(
            (after.into_iter()).filter(|notice| matches!(notice, AutofillNotice::Exited(_))),
        );
        missed.extend((self.fields.iter()).flat_map(|field| {
            [
                AutofillNotice::Changed(field.id, field.text.clone()),
                AutofillNotice::Shown(field.id, field.place.is_some()),
            ]
        }));
        missed.extend(self.entered.map(AutofillNotice::Entered));
        missed
    }

    /// The window is gone: what the system is told, if it was shown a field.
    pub(crate) fn close(&mut self) -> Vec<AutofillNotice> {
        let shown = !std::mem::take(self).fields.is_empty();
        if shown {
            vec![AutofillNotice::Cancel]
        } else {
            Vec::new()
        }
    }
}

/// `shown` in whole pixels at `scale`, around all of it; `None` for one with
/// no pixel, or outside what Android counts.
fn pixels(shown: Bounds<f64>, scale: f64) -> Option<[i32; 4]> {
    let whole = |value: f64| {
        let in_range = value >= f64::from(i32::MIN) && value <= f64::from(i32::MAX);
        #[expect(clippy::cast_possible_truncation, reason = "checked to be in range")]
        in_range.then_some(value as i32)
    };
    let (origin, size) = (shown.origin, shown.size);
    let place = [
        whole((origin.x * scale).floor())?,
        whole((origin.y * scale).floor())?,
        whole(((origin.x + size.width) * scale).ceil())?,
        whole(((origin.y + size.height) * scale).ceil())?,
    ];
    (place[0] < place[2] && place[1] < place[3]).then_some(place)
}

/// The autofill hint that asks for `content`: the platform's own
/// (`View.AUTOFILL_HINT_*`) and, for what it has no constant of, the ones
/// AndroidX names (`androidx.autofill.HintConstants`), which services read.
const fn hint(content: Autofill) -> &'static str {
    match content {
        Autofill::Username => "username",
        Autofill::NewPassword => "newPassword",
        Autofill::OneTimeCode => "smsOTPCode",
        // An existing one, and any content added later.
        _ => "password",
    }
}
