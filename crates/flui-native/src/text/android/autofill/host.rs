//! The window's [`AutofillHost`]: posts each list of fields and its notices
//! to `FluiView`'s `FluiAutofill` in one call on the Java main thread, and
//! hands what the system filled to the window.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::Arc;

use flui_platform::text::autofill::{AutofillHost, AutofillTarget, FillableForm};
use jni::objects::JObject;
use jni::{Env, JValue, jni_sig, jni_str};

use super::{AutofillNotice, AutofillSession, VirtualField};
use crate::owner::android::java_view::JavaView;
use crate::version::gate::Since;
use crate::version::gate::android::VirtualAutofill;

/// Has the window tell the view again what it missed, on the owner thread.
type Retell = fn(&JavaView, Vec<AutofillNotice>);

/// The fields of the window as the system's autofill sees them.
pub(in crate::text::android) struct ViewAutofill {
    view: Arc<JavaView>,
    /// The view's `FluiAutofill` is there.
    _virtual_views: Since<VirtualAutofill>,
    /// Queues [`ViewAutofill::tell_again`] for the owner.
    retell: Retell,
    target: RefCell<Option<Weak<dyn AutofillTarget>>>,
    /// What the window showed last, for a view whose scale
    /// changed.
    forms: RefCell<Vec<FillableForm>>,
    session: RefCell<AutofillSession>,
}

impl ViewAutofill {
    pub(in crate::text::android) fn new(
        view: Arc<JavaView>,
        virtual_views: Since<VirtualAutofill>,
        retell: Retell,
    ) -> Rc<Self> {
        Rc::new(Self {
            view,
            _virtual_views: virtual_views,
            retell,
            target: RefCell::new(None),
            forms: RefCell::default(),
            session: RefCell::default(),
        })
    }

    /// The system filled the virtual view `id` with `text`.
    pub(in crate::text::android) fn fill(&self, id: i32, text: &str) {
        let field = self.session.borrow().field(id);
        let target = self.target.borrow().as_ref().and_then(Weak::upgrade);
        // A field that left meanwhile takes nothing.
        if let (Some(field), Some(target)) = (field, target) {
            target.fill(field, text);
        }
    }

    /// The window's scale changed: its fields stand elsewhere in pixels.
    pub(in crate::text::android) fn rescale(&self) {
        let notices = (self.session.borrow_mut()).show(&self.forms.borrow(), self.scale());
        self.post(notices, Some(self.retell));
    }

    /// The view took none of a post with `missed`: it is told once more. A
    /// second failure is only logged.
    pub(in crate::text::android) fn tell_again(&self, missed: Vec<AutofillNotice>) {
        let notices = self.session.borrow().tell_again(missed);
        self.post(notices, None);
    }

    fn scale(&self) -> f64 {
        self.view.scale().get()
    }

    fn post(&self, notices: Vec<AutofillNotice>, retell: Option<Retell>) {
        let fields = self.session.borrow().fields().to_vec();
        let notices = Arc::new(notices);
        let missed = Arc::clone(&notices);
        self.view.post_or(
            move |env, view| tell(env, view, &fields, &notices).map(|()| true),
            move |view| {
                if let Some(retell) = retell {
                    retell(view, missed.to_vec());
                }
            },
        );
    }
}

impl AutofillHost for ViewAutofill {
    fn set_target(&self, target: Option<Weak<dyn AutofillTarget>>) {
        let gone = target.is_none();
        self.target.replace(target);
        if gone {
            self.forms.take();
            let notices = self.session.borrow_mut().close();
            if !notices.is_empty() {
                self.post(notices, None);
            }
        }
    }

    fn show_forms(&self, forms: &[FillableForm]) {
        let notices = self.session.borrow_mut().show(forms, self.scale());
        self.forms.replace(forms.to_vec());
        self.post(notices, Some(self.retell));
    }

    fn submit_form(&self, form: &FillableForm) {
        let notices = self.session.borrow_mut().submit(form);
        if !notices.is_empty() {
            self.post(notices, Some(self.retell));
        }
    }
}

/// The view has `fields` now, and its `AutofillManager` hears of `notices`.
fn tell(
    env: &mut Env<'_>,
    view: &JObject<'_>,
    fields: &[VirtualField],
    notices: &[AutofillNotice],
) -> jni::errors::Result<()> {
    let autofill = env
        .call_method(
            view,
            jni_str!("autofill"),
            jni_sig!("()Ldev/flui/platform/FluiAutofill;"),
            &[],
        )?
        .l()?;
    env.call_method(&autofill, jni_str!("begin"), jni_sig!("()V"), &[])?;
    for field in fields {
        let [left, top, right, bottom] = field.place.unwrap_or_default();
        env.with_local_frame(4, |env| -> jni::errors::Result<()> {
            let hint = env.new_string(field.hint)?;
            let text = env.new_string(&field.text)?;
            env.call_method(
                &autofill,
                jni_str!("add"),
                jni_sig!("(ILjava/lang/String;Ljava/lang/String;ZIIII)V"),
                &[
                    JValue::Int(field.id),
                    JValue::Object(&hint),
                    JValue::Object(&text),
                    JValue::Bool(field.concealed),
                    JValue::Int(left),
                    JValue::Int(top),
                    JValue::Int(right),
                    JValue::Int(bottom),
                ],
            )
            .map(drop)
        })?;
    }
    env.call_method(&autofill, jni_str!("show"), jni_sig!("()V"), &[])?;
    for notice in notices {
        notify(env, &autofill, notice)?;
    }
    Ok(())
}

fn notify(
    env: &mut Env<'_>,
    autofill: &JObject<'_>,
    notice: &AutofillNotice,
) -> jni::errors::Result<()> {
    match notice {
        AutofillNotice::Changed(id, text) => {
            env.with_local_frame(2, |env| -> jni::errors::Result<()> {
                let text = env.new_string(text)?;
                env.call_method(
                    autofill,
                    jni_str!("changed"),
                    jni_sig!("(ILjava/lang/String;)V"),
                    &[JValue::Int(*id), JValue::Object(&text)],
                )
                .map(drop)
            })
        }
        AutofillNotice::Shown(id, shown) => env
            .call_method(
                autofill,
                jni_str!("shown"),
                jni_sig!("(IZ)V"),
                &[JValue::Int(*id), JValue::Bool(*shown)],
            )
            .map(drop),
        AutofillNotice::Exited(id) => env
            .call_method(
                autofill,
                jni_str!("exited"),
                jni_sig!("(I)V"),
                &[JValue::Int(*id)],
            )
            .map(drop),
        AutofillNotice::Entered(id) => env
            .call_method(
                autofill,
                jni_str!("entered"),
                jni_sig!("(I)V"),
                &[JValue::Int(*id)],
            )
            .map(drop),
        AutofillNotice::Commit => env
            .call_method(autofill, jni_str!("commit"), jni_sig!("()V"), &[])
            .map(drop),
        AutofillNotice::Cancel => env
            .call_method(autofill, jni_str!("cancel"), jni_sig!("()V"), &[])
            .map(drop),
    }
}
