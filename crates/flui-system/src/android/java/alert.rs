//! The message box: an `AlertDialog` built, shown and dismissed in jobs on
//! Java's main thread, whose three listeners are one proxy.

use flui_foundation::sync::{CrossThreadMutex, CrossThreadMutexGuard};
use std::sync::Arc;

use flui_platform::capability::{Activity, Completion, CompletionSource, MainThreadRefused};
use jni::objects::{Global, JObject};
use jni::{Env, jni_str};

use super::super::message_box::{
    BoxEvent, BoxLayout, Dismissal, body, dismiss_until_landed, event_of,
};
use super::{CallbackSlot, Java, in_frame};
use crate::android_sdk::android::Rdrawable;
use crate::android_sdk::android::app::{AlertDialogBuilder, Dialog};
use crate::android_sdk::android::content::{Context, DialogInterface};
use crate::android_sdk::android::view::View;
use crate::dialog::{MessageBoxRequest, MessageLevel};

/// A message box between the owner thread, which may let it go, and Java's
/// main thread, which shows and dismisses it.
#[derive(Default)]
pub(crate) struct BoxOnScreen(CrossThreadMutex<BoxState>);

#[derive(Default)]
struct BoxState {
    /// The dialog, once it is shown, until it is dismissed.
    dialog: Option<Global<JObject<'static>>>,
    /// The box's hold was dropped: a box not shown yet is not shown.
    let_go: bool,
}

impl BoxOnScreen {
    fn state(&self) -> CrossThreadMutexGuard<'_, BoxState> {
        self.0.lock()
    }
}

impl Java {
    /// The `AlertDialog` of `request`, built and shown; its buttons, a
    /// back press and its dismissal call `listener`.
    fn show_dialog(
        &self,
        env: &mut Env<'_>,
        activity: &JObject<'_>,
        request: &MessageBoxRequest,
        layout: &BoxLayout,
        listener: &Arc<CallbackSlot>,
    ) -> jni::errors::Result<Global<JObject<'static>>> {
        let listener = self.proxy(
            env,
            &[
                jni_str!("android/content/DialogInterface$OnClickListener"),
                jni_str!("android/content/DialogInterface$OnCancelListener"),
                jni_str!("android/content/DialogInterface$OnDismissListener"),
            ],
            listener,
        )?;
        let context = env.as_cast::<Context<'_>>(activity)?;
        let builder = AlertDialogBuilder::new(env, &context)?;
        let message = env.new_string(body(request))?;
        builder.set_message(env, &message)?;
        if let Some(title) = &request.title {
            let title = env.new_string(title)?;
            builder.set_title(env, &title)?;
        }
        let icon = match request.level {
            MessageLevel::Info => Rdrawable::ic_dialog_info(env)?,
            MessageLevel::Warning | MessageLevel::Error => Rdrawable::ic_dialog_alert(env)?,
        };
        builder.set_icon(env, icon)?;
        let [positive, negative, neutral] = layout.labels(request);
        if let Some(label) = positive {
            let label = env.new_string(label)?;
            builder.set_positive_button(env, &label, &listener)?;
        }
        if let Some(label) = negative {
            let label = env.new_string(label)?;
            builder.set_negative_button(env, &label, &listener)?;
        }
        if let Some(label) = neutral {
            let label = env.new_string(label)?;
            builder.set_neutral_button(env, &label, &listener)?;
        }
        builder.set_on_cancel_listener(env, &listener)?;
        builder.set_on_dismiss_listener(env, &listener)?;
        let dialog = builder.create(env)?;
        let leavable = layout.is_leavable();
        let window = AsRef::<Dialog<'_>>::as_ref(&dialog);
        window.set_cancelable(env, leavable)?;
        window.set_canceled_on_touch_outside(env, leavable)?;
        let shown = env.new_global_ref(AsRef::<JObject<'_>>::as_ref(&dialog))?;
        window.show(env)?;
        // The default answer's button takes the focus once the dialog is up
        // (its buttons exist only then), so Return presses it.
        if let Some(which) = layout.button_of(request.default_answer()) {
            let button = dialog.get_button(env, which)?;
            if !button.is_null() {
                env.as_cast::<View<'_>>(&button)?.request_focus(env)?;
            }
        }
        Ok(shown)
    }

    /// Ask for the message box of `request` on Java's main thread, where it
    /// is shown unless `on_screen` was let go meanwhile; `heard` hears each
    /// event of the box, `NotShown` when it could not be built. The
    /// completion says whether the host ran the work there at all.
    pub(crate) fn show_box(
        self: &Arc<Self>,
        activity: &Activity,
        completions: &CompletionSource,
        request: MessageBoxRequest,
        layout: BoxLayout,
        on_screen: &Arc<BoxOnScreen>,
        heard: impl Fn(BoxEvent) + Send + Sync + 'static,
    ) -> Completion<Result<(), MainThreadRefused>> {
        let java = Arc::clone(self);
        let on_screen = Arc::clone(on_screen);
        activity.on_main_thread(completions, move |frame| {
            if on_screen.state().let_go {
                return;
            }
            let heard = Arc::new(heard);
            let by_listener = Arc::clone(&heard);
            let listener = CallbackSlot::new(move |_, method, which, _| {
                if let Some(event) = event_of(method, which) {
                    by_listener(event);
                }
            });
            let shown = in_frame(frame, |env, activity| {
                let shown = java.show_dialog(env, activity, &request, &layout, &listener);
                if shown.is_err() {
                    env.exception_clear();
                }
                Ok(shown.ok())
            });
            if let Ok(Some(dialog)) = shown {
                on_screen.state().dialog = Some(dialog);
            } else {
                heard(BoxEvent::NotShown);
            }
        })
    }

    /// Let the box of `on_screen` go: one not shown yet is not shown, and
    /// one on screen is dismissed on Java's main thread.
    pub(crate) fn dismiss_box(
        activity: &Activity,
        completions: &CompletionSource,
        on_screen: &Arc<BoxOnScreen>,
    ) {
        on_screen.state().let_go = true;
        let on_screen = Arc::clone(on_screen);
        let make: Dismissal = std::rc::Rc::new(move || {
            let on_screen = Arc::clone(&on_screen);
            Box::new(move |frame| {
                let dialog = on_screen.state().dialog.take();
                if let Some(dialog) = dialog {
                    let _ = in_frame(frame, |env, _| {
                        let dismissed = env
                            .as_cast::<DialogInterface<'_>>(dialog.as_obj())
                            .and_then(|dialog| dialog.dismiss(env));
                        if dismissed.is_err() {
                            env.exception_clear();
                        }
                        Ok(())
                    });
                }
            })
        });
        dismiss_until_landed(activity, completions, make);
    }
}
