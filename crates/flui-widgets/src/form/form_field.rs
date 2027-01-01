//! [`FormField`] and [`FormFieldHandle`] — one validated value in a [`Form`].

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_foundation::CreationSite;
use flui_view::element::ElementKind;
use flui_view::prelude::*;
use flui_view::{EventContextError, RebuildHandle, RebuildReason};

use super::{AutovalidateMode, Form, FormFieldEntry, FormHandle, FormInner};
use crate::interaction::Focus;
use flui_interaction::focus::FocusNode;
use flui_view::handler::{EventCallback, event_callback, ref_callback};

/// Checks a value; `Some(message)` is the error to show.
pub type FormFieldValidator<T> = Rc<dyn Fn(&T) -> Option<String>>;
/// Receives the value on `save`, with the
/// `&mut EventContext<'_>` the caller of [`FormHandle::save`] passed (ADR-0086).
pub type FormFieldSetter<T> = Rc<dyn Fn(&mut EventContext<'_>, &T)>;
/// Builds the field's content from its handle.
type FormFieldBuilder<T> = Rc<dyn Fn(&dyn BuildContext, &FormFieldHandle<T>) -> BoxedView>;

/// The field's state, shared by its handle, its widget state and its form.
struct FieldInner<T> {
    active_attachment: Cell<Option<u64>>,
    next_attachment: Cell<u64>,
    attachment_error_pending: Cell<bool>,
    writer: RefCell<Option<WriterSource>>,
    /// `None` until the field mounts.
    value: RefCell<Option<T>>,
    initial: RefCell<Option<T>>,
    error: RefCell<Option<String>>,
    interacted: Cell<bool>,
    validator: RefCell<Option<FormFieldValidator<T>>>,
    on_saved: RefCell<Option<FormFieldSetter<T>>>,
    on_reset: RefCell<Option<EventCallback>>,
    enabled: Cell<bool>,
    mode: Cell<AutovalidateMode>,
    force_error_text: RefCell<Option<String>>,
    /// The mounted field's rebuild; `None` while the handle is detached.
    rebuild: RefCell<Option<RebuildHandle>>,
    /// The node the mounted field's content stands under in the focus tree; `None` while the handle is
    /// detached.
    place: RefCell<Option<Rc<FocusNode>>>,
    /// The form this field is registered with.
    form: RefCell<Weak<FormInner>>,
    /// Where a value change is pushed back to — a text field's controller.
    value_sink: RefCell<Option<ValueSink<T>>>,
    /// Where the value is read from before it is used, when something other
    /// than the user's edits can change it — a text field's controller.
    value_source: RefCell<Option<ValueSource<T>>>,
}

/// Receives each value the field is set to, and why.
type ValueSink<T> = Rc<dyn Fn(&T, ValueWrite)>;

/// Why a value reaches a field's [`ValueSink`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ValueWrite {
    /// The value changed: an edit or the application setting it. What the
    /// sink already holds as that value stays as it is.
    Change,
    /// The form was reset to the value: the sink shows that value and
    /// nothing else, whatever it holds.
    Reset,
}
/// Supplies the field's current value.
type ValueSource<T> = Rc<dyn Fn() -> T>;

impl<T> Default for FieldInner<T> {
    fn default() -> Self {
        Self {
            active_attachment: Cell::new(None),
            next_attachment: Cell::new(0),
            attachment_error_pending: Cell::new(false),
            writer: RefCell::new(None),
            value: RefCell::new(None),
            initial: RefCell::new(None),
            error: RefCell::new(None),
            interacted: Cell::new(false),
            validator: RefCell::new(None),
            on_saved: RefCell::new(None),
            on_reset: RefCell::new(None),
            enabled: Cell::new(true),
            mode: Cell::new(AutovalidateMode::Disabled),
            force_error_text: RefCell::new(None),
            rebuild: RefCell::new(None),
            place: RefCell::new(None),
            form: RefCell::new(Weak::new()),
            value_sink: RefCell::new(None),
            value_source: RefCell::new(None),
        }
    }
}

/// A typed diagnostic emitted when one [`FormFieldHandle`] is requested by
/// two simultaneously mounted fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the FormFieldHandle is already attached to another mounted FormField")]
pub struct FormFieldHandleAlreadyAttached;

struct FieldAttachment<T: Clone + 'static> {
    inner: Rc<FieldInner<T>>,
    generation: u64,
}

impl<T: Clone + 'static> Drop for FieldAttachment<T> {
    fn drop(&mut self) {
        if self.inner.active_attachment.get() != Some(self.generation) {
            return;
        }
        self.inner.active_attachment.set(None);
        let form = self.inner.form();
        *self.inner.form.borrow_mut() = Weak::new();
        let writer = self.inner.writer.borrow_mut().take();
        let rebuild = self.inner.rebuild.borrow_mut().take();
        let place = self.inner.place.borrow_mut().take();
        // Take every user closure out of its `RefCell` before calling `source()`
        // or dropping any capture, so a re-entrant read or panicking destructor
        // neither trips a live borrow nor leaves remaining closures retained.
        let source = self.inner.value_source.borrow_mut().take();
        let validator = self.inner.validator.borrow_mut().take();
        let on_saved = self.inner.on_saved.borrow_mut().take();
        let on_reset = self.inner.on_reset.borrow_mut().take();
        let value_sink = self.inner.value_sink.borrow_mut().take();

        let mut first = flui_foundation::panic::FirstPanic::new();
        if let Some(form) = form {
            let entry: Rc<dyn FormFieldEntry> = self.inner.clone();
            first.contain(|| form.unregister(&entry));
            first.retire(form);
        }
        if let Some(source_fn) = source.as_ref()
            && let Some(value) = first.contain(|| source_fn())
        {
            let prev = self.inner.value.borrow_mut().replace(value);
            first.retire(prev);
        }
        first.retire(writer);
        first.retire(rebuild);
        first.retire(place);
        first.retire(validator);
        first.retire(on_saved);
        first.retire(on_reset);
        first.retire(value_sink);
        first.retire(source);
        first.resume();
    }
}

impl<T: Clone + 'static> FieldInner<T> {
    fn form(&self) -> Option<FormHandle> {
        FormHandle::upgrade(&self.form.borrow())
    }

    fn schedule_rebuild(&self) {
        let rebuild = self.rebuild.borrow().clone();
        if let Some(rebuild) = rebuild {
            rebuild.schedule(RebuildReason::StateChange);
        }
    }

    /// Adopt the source's value, when the field has one, without counting
    /// it as the user's edit.
    fn sync_from_source(&self) {
        let source = self.value_source.borrow().clone();
        if let Some(source) = source {
            let value = source();
            *self.value.borrow_mut() = Some(value);
        }
    }

    fn current(&self) -> Option<T> {
        self.sync_from_source();
        self.value.borrow().clone()
    }

    /// The validator's verdict on the current value, `force_error_text`
    /// first — without showing it. Runs with no borrow held.
    fn verdict(&self) -> Option<String> {
        let forced = self.force_error_text.borrow().clone();
        if forced.is_some() {
            return forced;
        }
        let validator = self.validator.borrow().clone();
        let value = self.current();
        match (validator, value) {
            (Some(validator), Some(value)) => validator(&value),
            _ => None,
        }
    }

    /// Validate and show the result. Rebuilds only when the shown error changed.
    fn run_validate(&self) {
        let error = self.verdict();
        let changed = *self.error.borrow() != error;
        *self.error.borrow_mut() = error;
        if changed {
            self.schedule_rebuild();
        }
    }

    /// The field-level autovalidation.
    /// The field's own mode only: it does not fall back to the form's.
    fn autovalidate(&self) {
        if !self.enabled.get() {
            return;
        }
        let validate = match self.mode.get() {
            AutovalidateMode::Always => true,
            AutovalidateMode::OnUserInteraction => self.interacted.get(),
            AutovalidateMode::OnUserInteractionIfError => {
                self.interacted.get() && self.error.borrow().is_some()
            }
            AutovalidateMode::Disabled | AutovalidateMode::OnUnfocus => false,
        };
        if validate {
            self.run_validate();
        }
    }

    /// Whether losing focus validates: the field is enabled and either its
    /// mode is `OnUnfocus`, or the form's is and the field's is not `Always`.
    fn validates_on_unfocus(&self) -> bool {
        if !self.enabled.get() {
            return false;
        }
        let own = self.mode.get();
        own == AutovalidateMode::OnUnfocus
            || (own != AutovalidateMode::Always
                && self
                    .form()
                    .is_some_and(|form| form.mode() == AutovalidateMode::OnUnfocus))
    }

    fn push_to_sink(&self, value: &T, write: ValueWrite) {
        let sink = self.value_sink.borrow().clone();
        if let Some(sink) = sink {
            sink(value, write);
        }
    }

    fn did_change(&self, ctx: &mut EventContext<'_>, value: T) -> Result<(), EventContextError> {
        self.check_context(ctx)?;
        *self.value.borrow_mut() = Some(value.clone());
        self.interacted.set(true);
        self.push_to_sink(&value, ValueWrite::Change);
        self.autovalidate();
        self.schedule_rebuild();
        if let Some(form) = self.form() {
            form.field_did_change(ctx);
        }
        Ok(())
    }

    fn reset(&self, ctx: &mut EventContext<'_>) -> Result<(), EventContextError> {
        self.check_context(ctx)?;
        let initial = self.initial.borrow().clone();
        self.value.borrow_mut().clone_from(&initial);
        self.interacted.set(false);
        *self.error.borrow_mut() = None;
        // The reset state is already committed. Mark it visible before
        // entering external code: the controller sink or `on_reset` may
        // unwind, and that does not roll back the value, interaction or error
        // mutations above.
        self.schedule_rebuild();
        if let Some(initial) = &initial {
            self.push_to_sink(initial, ValueWrite::Reset);
        }
        let on_reset = self.on_reset.borrow().clone();
        if let Some(on_reset) = on_reset {
            on_reset(ctx);
        }
        if let Some(form) = self.form() {
            form.field_did_change(ctx);
        }
        Ok(())
    }
}

impl<T: Clone + 'static> FormFieldEntry for FieldInner<T> {
    fn check_context(&self, ctx: &EventContext<'_>) -> Result<(), EventContextError> {
        self.writer
            .borrow()
            .as_ref()
            .ok_or(EventContextError::Detached)?
            .check_context(ctx)?;
        if let Some(form) = self.form() {
            form.check_context(ctx)?;
        }
        Ok(())
    }
    fn validate(&self) -> bool {
        self.run_validate();
        self.error.borrow().is_none()
    }

    fn save(&self, ctx: &mut EventContext<'_>) -> Result<(), EventContextError> {
        self.check_context(ctx)?;
        let on_saved = self.on_saved.borrow().clone();
        if let (Some(on_saved), Some(value)) = (on_saved, self.current()) {
            on_saved(ctx, &value);
        }
        Ok(())
    }

    fn reset(&self, ctx: &mut EventContext<'_>) -> Result<(), EventContextError> {
        Self::reset(self, ctx)
    }

    fn has_interacted_by_user(&self) -> bool {
        self.interacted.get()
    }

    fn has_error(&self) -> bool {
        self.error.borrow().is_some()
    }

    fn is_enabled(&self) -> bool {
        self.enabled.get()
    }

    fn place(&self) -> Option<Rc<FocusNode>> {
        self.place.borrow().clone()
    }
}

// ============================================================================
// FormFieldHandle
// ============================================================================

/// One field's imperative surface, reached
/// by a handle the caller creates and passes to [`FormField::handle`], and
/// handed to the field's builder.
///
/// Cheap to clone; every clone names the same field. Owner-thread only.
/// A handle binds to at most one mounted field at a time. A simultaneous
/// duplicate is diagnosed and receives an isolated internal handle: it cannot
/// replace or later detach the first field's value binding, callbacks or
/// presentation binding. Once the owner unmounts, the handle can attach again.
///
/// A mounted field given a different handle on a later rebuild moves onto
/// it: the new handle takes the field's value, error, interaction and place
/// in the form, and the old one is detached — it keeps its last value but no
/// longer reaches the field.
///
/// # Reads are not tracked
///
/// The getters ([`Self::value`], [`Self::error_text`], [`Self::has_error`],
/// [`Self::is_valid`], [`Self::has_interacted_by_user`]) read plain state,
/// not a signal, so a `build` that calls them does not subscribe. The field
/// rebuilds its own content when its error changes; any other widget that
/// shows a field's state — a submit button enabled by [`Self::is_valid`] —
/// is rebuilt by the caller, for example from [`Form::on_changed`]. The
/// getters are meant for event handlers and the field's own builder.
pub struct FormFieldHandle<T> {
    inner: Rc<FieldInner<T>>,
}

impl<T> Clone for FormFieldHandle<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Rc::clone(&self.inner),
        }
    }
}

impl<T> Default for FormFieldHandle<T> {
    fn default() -> Self {
        Self {
            inner: Rc::new(FieldInner::default()),
        }
    }
}

impl<T> std::fmt::Debug for FormFieldHandle<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FormFieldHandle")
            .field("mounted", &self.inner.active_attachment.get().is_some())
            .field("error", &self.inner.error.borrow())
            .field("interacted", &self.inner.interacted.get())
            .finish_non_exhaustive()
    }
}

impl<T: Clone + 'static> FormFieldHandle<T> {
    /// A handle for a field not mounted yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Take the duplicate-attachment diagnostic recorded during mounting.
    ///
    /// The refused field is isolated behind its own internal handle, so it
    /// cannot mutate this handle's owner.
    pub fn take_attachment_error(&self) -> Option<FormFieldHandleAlreadyAttached> {
        self.inner
            .attachment_error_pending
            .replace(false)
            .then_some(FormFieldHandleAlreadyAttached)
    }

    /// Attach the handle to the mounted field that `writer` and `rebuild`
    /// reach; they stay on the handle until the attachment drops.
    fn try_attach(
        &self,
        writer: &WriterSource,
        rebuild: &RebuildHandle,
        place: &Rc<FocusNode>,
    ) -> Option<FieldAttachment<T>> {
        if self.inner.active_attachment.get().is_some() {
            return None;
        }
        *self.inner.writer.borrow_mut() = Some(writer.clone());
        *self.inner.rebuild.borrow_mut() = Some(rebuild.clone());
        *self.inner.place.borrow_mut() = Some(Rc::clone(place));
        let generation = self
            .inner
            .next_attachment
            .get()
            .checked_add(1)
            .expect("BUG: a FormFieldHandle attachment generation cannot exhaust u64");
        self.inner.next_attachment.set(generation);
        self.inner.active_attachment.set(Some(generation));
        Some(FieldAttachment {
            inner: Rc::clone(&self.inner),
            generation,
        })
    }

    /// The field's current value.
    ///
    /// # Panics
    ///
    /// Before the field mounts.
    #[must_use]
    pub fn value(&self) -> T {
        self.inner
            .current()
            .expect("FormFieldHandle::value() was called before its FormField mounted")
    }

    /// The error the field shows, if any.
    #[must_use]
    pub fn error_text(&self) -> Option<String> {
        self.inner.error.borrow().clone()
    }

    /// Whether the field shows an error.
    #[must_use]
    pub fn has_error(&self) -> bool {
        self.inner.error.borrow().is_some()
    }

    /// Whether the value passes validation, without showing the result.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.inner.verdict().is_none()
    }

    /// Whether the user has edited the field since it mounted or was reset.
    #[must_use]
    pub fn has_interacted_by_user(&self) -> bool {
        self.inner.interacted.get()
    }

    /// A user edit: set the value, mark the field interacted, run the
    /// field's and the form's autovalidation, and report the change to the
    /// form.
    ///
    /// Takes the `&mut EventContext<'_>` of the event callback that made the edit
    /// and passes it to [`Form::on_changed`] (ADR-0086 §6).
    ///
    /// # Errors
    /// Refuses a detached field, foreign presentation or build-time call
    /// before changing the value or invoking callbacks.
    pub fn did_change(
        &self,
        ctx: &mut EventContext<'_>,
        value: T,
    ) -> Result<(), EventContextError> {
        self.inner.did_change(ctx, value)
    }

    /// Set the value without marking interaction, validating or rebuilding.
    ///
    /// A text form field's value is its controller's text, so there this
    /// writes the text into the controller too, so the two never disagree.
    pub fn set_value(&self, value: T) {
        *self.inner.value.borrow_mut() = Some(value.clone());
        self.inner.push_to_sink(&value, ValueWrite::Change);
    }

    /// Validate, show the result, and report whether it passed.
    pub fn validate(&self) -> bool {
        FormFieldEntry::validate(&*self.inner)
    }

    /// Back to the initial value, error and interaction cleared, then
    /// `on_reset`. The caller's
    /// `&mut EventContext<'_>` reaches `on_reset` and [`Form::on_changed`].
    ///
    /// # Errors
    /// Refuses a detached field, foreign presentation or build-time call
    /// before changing the value or invoking callbacks.
    pub fn reset(&self, ctx: &mut EventContext<'_>) -> Result<(), EventContextError> {
        self.inner.reset(ctx)
    }

    /// Whether `self` and `other` name the same field.
    pub(crate) fn same_field(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }

    fn as_entry(&self) -> Rc<dyn FormFieldEntry> {
        Rc::clone(&self.inner) as Rc<dyn FormFieldEntry>
    }
}

// ============================================================================
// FormField
// ============================================================================

/// One validated value in a [`Form`].
///
/// The builder receives the field's [`FormFieldHandle`] and reads the value
/// and error from it; an edit reports back through
/// [`FormFieldHandle::did_change`].
pub struct FormField<T> {
    initial_value: T,
    builder: FormFieldBuilder<T>,
    pub(super) validator: Option<FormFieldValidator<T>>,
    pub(super) on_saved: Option<FormFieldSetter<T>>,
    pub(super) on_reset: Option<EventCallback>,
    enabled: bool,
    autovalidate_mode: AutovalidateMode,
    pub(super) force_error_text: Option<String>,
    handle: Option<FormFieldHandle<T>>,
    value_sink: Option<ValueSink<T>>,
    value_source: Option<ValueSource<T>>,
    site: CreationSite,
}

impl<T: Clone> Clone for FormField<T> {
    fn clone(&self) -> Self {
        Self {
            initial_value: self.initial_value.clone(),
            builder: Rc::clone(&self.builder),
            validator: self.validator.clone(),
            on_saved: self.on_saved.clone(),
            on_reset: self.on_reset.clone(),
            enabled: self.enabled,
            autovalidate_mode: self.autovalidate_mode,
            force_error_text: self.force_error_text.clone(),
            handle: self.handle.clone(),
            value_sink: self.value_sink.clone(),
            value_source: self.value_source.clone(),
            site: self.site,
        }
    }
}

impl<T> std::fmt::Debug for FormField<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FormField")
            .field("validator", &self.validator.is_some())
            .field("enabled", &self.enabled)
            .field("autovalidate_mode", &self.autovalidate_mode)
            .field("force_error_text", &self.force_error_text)
            .finish_non_exhaustive()
    }
}

impl<T: Clone + 'static> FormField<T> {
    /// A field starting at `initial_value`, its content built by `builder`.
    #[must_use]
    #[track_caller]
    pub fn new(
        initial_value: T,
        builder: impl Fn(&dyn BuildContext, &FormFieldHandle<T>) -> BoxedView + 'static,
    ) -> Self {
        Self {
            initial_value,
            builder: Rc::new(builder),
            validator: None,
            on_saved: None,
            on_reset: None,
            enabled: true,
            autovalidate_mode: AutovalidateMode::Disabled,
            force_error_text: None,
            handle: None,
            value_sink: None,
            value_source: None,
            site: CreationSite::here(),
        }
    }

    /// Check the value; `Some(message)` is the error to show.
    #[must_use]
    pub fn validator(mut self, validator: impl Fn(&T) -> Option<String> + 'static) -> Self {
        self.validator = Some(Rc::new(validator));
        self
    }

    /// Receive the value when the form saves, with the `&mut EventContext<'_>`
    /// passed to [`FormHandle::save`].
    #[must_use]
    #[track_caller]
    pub fn on_saved<F, R>(mut self, on_saved: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, &T) -> R + 'static,
        R: EventOutcome,
    {
        self.on_saved = Some(ref_callback(on_saved));
        self
    }

    /// Called after the field resets, with the `&mut EventContext<'_>` passed to
    /// the reset.
    #[must_use]
    #[track_caller]
    pub fn on_reset<F, R>(mut self, on_reset: F) -> Self
    where
        F: Fn(&mut EventContext<'_>) -> R + 'static,
        R: EventOutcome,
    {
        self.on_reset = Some(event_callback(on_reset));
        self
    }

    /// Whether the field autovalidates (default `true`); an explicit
    /// `validate()` still runs.
    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// When the field validates on its own — the field's mode only; it does
    /// not fall back to the form's.
    #[must_use]
    pub fn autovalidate_mode(mut self, mode: AutovalidateMode) -> Self {
        self.autovalidate_mode = mode;
        self
    }

    /// Show `text` as the error, whatever the validator says.
    #[must_use]
    pub fn force_error_text(mut self, text: impl Into<String>) -> Self {
        self.force_error_text = Some(text.into());
        self
    }

    /// Drive the field through `handle`. A different handle on a later
    /// rebuild takes the mounted field over (see [`FormFieldHandle`]).
    #[must_use]
    pub fn handle(mut self, handle: FormFieldHandle<T>) -> Self {
        self.handle = Some(handle);
        self
    }

    /// Keep an adapter-owned value source and sink with the field. Stored on
    /// the view until attachment admission succeeds, so a duplicate mount
    /// cannot rebind the live handle before it is refused.
    pub(crate) fn value_binding(mut self, sink: ValueSink<T>, source: ValueSource<T>) -> Self {
        self.value_sink = Some(sink);
        self.value_source = Some(source);
        self
    }
}

impl<T: Clone + 'static> View for FormField<T> {
    flui_view::__adopt_element!(flui_view::element::StatefulElement<Self>);

    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

/// The state behind [`FormField`].
pub struct FormFieldState<T: Clone + 'static> {
    handle: FormFieldHandle<T>,
    attachment: Option<FieldAttachment<T>>,
    form: Option<FormHandle>,
    /// What every handle this field attaches carries.
    writer: WriterSource,
    rebuild: RebuildHandle,
    place: Rc<FocusNode>,
}

impl<T: Clone + 'static> std::fmt::Debug for FormFieldState<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FormFieldState")
            .field("handle", &self.handle)
            .field("registered", &self.form.is_some())
            .finish_non_exhaustive()
    }
}

impl<T: Clone + 'static> FormFieldState<T> {
    fn attach(view: &FormField<T>, writer: WriterSource, rebuild: RebuildHandle) -> Self {
        let place = FocusNode::with_debug_label("FormField");
        let requested = view.handle.clone().unwrap_or_default();
        let (handle, attachment) =
            if let Some(attachment) = requested.try_attach(&writer, &rebuild, &place) {
                (requested, attachment)
            } else {
                tracing::error!(
                    "FormFieldHandle is already attached to a mounted FormField; the duplicate \
                 field uses an isolated internal handle so it cannot mutate or detach the \
                 existing owner"
                );
                requested.inner.attachment_error_pending.set(true);
                let handle = FormFieldHandle::new();
                let attachment = handle
                    .try_attach(&writer, &rebuild, &place)
                    .expect("BUG: a fresh FormFieldHandle has no existing attachment");
                (handle, attachment)
            };
        let state = Self {
            handle,
            attachment: Some(attachment),
            form: None,
            writer,
            rebuild,
            place,
        };
        state.configure(view);
        *state.handle.inner.value.borrow_mut() = Some(view.initial_value.clone());
        state
            .handle
            .inner
            .error
            .borrow_mut()
            .clone_from(&view.force_error_text);
        state
    }

    fn configure(&self, view: &FormField<T>) {
        let inner = &self.handle.inner;
        inner.validator.borrow_mut().clone_from(&view.validator);
        inner.on_saved.borrow_mut().clone_from(&view.on_saved);
        inner.on_reset.borrow_mut().clone_from(&view.on_reset);
        inner.enabled.set(view.enabled);
        inner.mode.set(view.autovalidate_mode);
        inner
            .force_error_text
            .borrow_mut()
            .clone_from(&view.force_error_text);
        inner.value_sink.borrow_mut().clone_from(&view.value_sink);
        inner
            .value_source
            .borrow_mut()
            .clone_from(&view.value_source);
        *inner.initial.borrow_mut() = Some(view.initial_value.clone());
    }

    /// Move the mounted field onto `handle`: the field's state moves across,
    /// the new handle takes the old one's place in the form, and the old
    /// handle is detached — it keeps its last value, error and interaction
    /// but no longer rebuilds the field, writes its controller or belongs to
    /// the form.
    fn try_adopt(&mut self, handle: FormFieldHandle<T>) {
        let Some(attachment) = handle.try_attach(&self.writer, &self.rebuild, &self.place) else {
            tracing::error!(
                "FormFieldHandle is already attached to a mounted FormField; retaining the \
                 current attachment until a later update can acquire the requested handle"
            );
            handle.inner.attachment_error_pending.set(true);
            return;
        };
        let old = std::mem::replace(&mut self.handle, handle);
        let (from, to) = (&old.inner, &self.handle.inner);
        // The attachment gave `to` this field's writer and rebuild; `from`
        // no longer reaches the field.
        from.writer.borrow_mut().take();
        to.value.borrow_mut().clone_from(&from.value.borrow());
        to.error.borrow_mut().clone_from(&from.error.borrow());
        to.interacted.set(from.interacted.get());
        from.rebuild.borrow_mut().take();
        from.place.borrow_mut().take();
        // A text field binds its controller to the new handle itself; a
        // plain field's value binding, if any, moves across.
        let sink = from.value_sink.borrow_mut().take();
        if to.value_sink.borrow().is_none() {
            *to.value_sink.borrow_mut() = sink;
        }
        let source = from.value_source.borrow_mut().take();
        if to.value_source.borrow().is_none() {
            *to.value_source.borrow_mut() = source;
        }
        *to.form.borrow_mut() = std::mem::take(&mut *from.form.borrow_mut());
        if let Some(form) = &self.form {
            form.replace(&old.as_entry(), self.handle.as_entry());
        }
        let old_attachment = self.attachment.replace(attachment);
        drop(old_attachment);
    }

    /// Move this field's registration to the form enclosing it now.
    fn register_with(&mut self, form: Option<FormHandle>) {
        let unchanged = match (&self.form, &form) {
            (Some(held), Some(new)) => held.same_form(new),
            (None, None) => true,
            _ => false,
        };
        if unchanged {
            return;
        }
        let entry = self.handle.as_entry();
        if let Some(old) = self.form.take() {
            old.unregister(&entry);
        }
        *self.handle.inner.form.borrow_mut() =
            form.as_ref().map_or_else(Weak::new, FormHandle::downgrade);
        if let Some(form) = &form {
            form.register(entry);
            // An enabled field joining a form whose mode is `Always` validates, as the
            // form's next build would.
            if form.mode() == AutovalidateMode::Always && self.handle.inner.enabled.get() {
                self.handle.inner.run_validate();
            }
        }
        self.form = form;
    }
}

impl<T: Clone + 'static> StatefulView for FormField<T> {
    type State = FormFieldState<T>;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> FormFieldState<T> {
        FormFieldState::attach(self, ctx.writer_source(), ctx.rebuild_handle())
    }
}

impl<T: Clone + 'static> ViewState<FormField<T>> for FormFieldState<T> {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.register_with(Form::maybe_of(ctx));
        self.handle.inner.autovalidate();
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.register_with(Form::maybe_of(ctx));
    }

    fn did_update_view(&mut self, old_view: &FormField<T>, new_view: &FormField<T>) {
        match (&old_view.handle, &new_view.handle) {
            (_, Some(handle)) if !handle.same_field(&self.handle) => {
                self.try_adopt(handle.clone());
            }
            (Some(_), None) => {
                self.try_adopt(FormFieldHandle::new());
            }
            _ => {}
        }
        // Asked before the forced error below goes: it may be the error the mode looks for.
        let form_validates = self
            .form
            .as_ref()
            .is_some_and(FormHandle::autovalidates_its_fields);
        self.configure(new_view);
        if old_view.force_error_text != new_view.force_error_text {
            // A forced error shows as given; withdrawing it re-runs the
            // validator only when the field's mode or its form's would.
            self.handle
                .inner
                .error
                .borrow_mut()
                .clone_from(&new_view.force_error_text);
        }
        // A new configuration re-runs the autovalidation, the form's or the field's own: the
        // form's pass came before this field had its new validator.
        if form_validates && self.handle.inner.enabled.get() {
            self.handle.inner.run_validate();
        } else {
            self.handle.inner.autovalidate();
        }
    }

    fn dispose(&mut self) {
        if let Some(form) = self.form.take() {
            form.unregister(&self.handle.as_entry());
        }
        drop(self.attachment.take());
    }

    fn build(&self, view: &FormField<T>, ctx: &dyn BuildContext) -> impl IntoView {
        let content = (view.builder)(ctx, &self.handle);
        // Always wrapped, so a mode change never remounts the content; the
        // wrapper validates on focus loss only when the modes ask for it.
        // Not focusable, which also keeps traversal off it, so Tab moves
        // between the fields inside, never onto the wrapper.
        let inner = Rc::clone(&self.handle.inner);
        Focus::new(content)
            .can_request_focus(false)
            .include_semantics(false)
            .focus_node(Rc::clone(&self.place))
            .on_focus_change(move |_ctx, focused| {
                if !focused && inner.validates_on_unfocus() {
                    inner.run_validate();
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ReentrantValidatorDrop {
        handle: FormFieldHandle<String>,
        panics: bool,
    }

    impl Drop for ReentrantValidatorDrop {
        fn drop(&mut self) {
            // Re-entrantly query `validate()` / `value()` while `FieldAttachment::drop` retires `validator`!
            let _ = self.handle.is_valid();
            let _ = self.handle.value();
            assert!(
                !self.panics,
                "intentional validator capture drop panic during FieldAttachment::drop"
            );
        }
    }

    #[test]
    fn field_attachment_drop_releases_borrows_and_clears_remaining_callbacks_on_panic() {
        let handle = FormFieldHandle::<String>::new();
        let guard = ReentrantValidatorDrop {
            handle: handle.clone(),
            panics: true,
        };
        *handle.inner.value.borrow_mut() = Some("draft".to_owned());
        *handle.inner.validator.borrow_mut() = Some(Rc::new(move |_val| {
            let _ = &guard;
            None
        }));
        *handle.inner.on_saved.borrow_mut() = Some(Rc::new(|_ctx, _val| {}));
        *handle.inner.value_source.borrow_mut() = Some(Rc::new(|| "final".to_owned()));
        handle.inner.active_attachment.set(Some(1));
        let attachment = FieldAttachment {
            inner: Rc::clone(&handle.inner),
            generation: 1,
        };

        let caught = flui_foundation::panic::catch(|| drop(attachment));
        assert!(
            caught.is_err(),
            "validator capture drop panic must propagate"
        );
        let caught = caught.unwrap_err();
        let msg = caught.text().unwrap_or("");
        assert!(
            msg.contains("intentional validator capture drop panic"),
            "must not fail earlier with RefCell BorrowError, got: {msg}"
        );
        assert_eq!(handle.value(), "final");
        assert!(
            handle.inner.on_saved.borrow().is_none()
                && handle.inner.value_source.borrow().is_none(),
            "FieldAttachment::drop must clear all remaining callback cells even when one destructor panics"
        );
    }
}
