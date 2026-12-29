//! The application, which outlives its Activity: calls made in its `Context`, and an
//! `Intent` that views one of its links in it.

use std::sync::Arc;

use flui_platform::capability::Activity;
use jni::Env;
use jni::objects::{Global, JObject};

use super::{Java, StringSetter, in_frame, with_string};
use crate::android_sdk::android::content::{Context, Intent};
use crate::android_sdk::android::net::Uri;

/// The local references one call makes, with room to spare; one that walks a list
/// takes a frame for each item.
const LOCALS: usize = 64;

/// The application's `Context`, reached from any thread.
#[derive(Clone)]
pub(super) struct AppContext {
    java: Arc<Java>,
    context: Arc<Global<JObject<'static>>>,
}

impl AppContext {
    /// The context of the application `activity` is of.
    pub(super) fn of(java: Arc<Java>, activity: &Activity) -> Option<Self> {
        let context = activity
            .with_java(|frame| {
                in_frame(frame, |env, activity| {
                    let context = env
                        .as_cast::<Context<'_>>(activity)?
                        .get_application_context(env)?;
                    env.new_global_ref(AsRef::<JObject<'_>>::as_ref(&context))
                })
            })
            .and_then(Result::ok)?;
        Some(Self {
            java,
            context: Arc::new(context),
        })
    }

    /// `call` with the `Context`, in a frame of its own; `None`, and a log line that
    /// says `what` failed, where a call of Java's threw.
    pub(super) fn run<R>(
        &self,
        what: &'static str,
        call: impl FnOnce(&mut Env<'_>, &Context<'_>) -> jni::errors::Result<R>,
    ) -> Option<R> {
        self.java
            .attached(|env| {
                env.with_local_frame(LOCALS, |env| {
                    let context = env.new_local_ref(self.context.as_obj())?;
                    let context = env.cast_local::<Context<'_>>(context)?;
                    call(env, &context)
                })
            })
            .inspect_err(|error| {
                tracing::warn!(target: "flui_system::android", %error, "{what} failed");
            })
            .ok()
    }
}

/// `Intent.FLAG_ACTIVITY_NEW_TASK`.
const NEW_TASK: i32 = 0x1000_0000;

/// What views `link` in this application alone, sent from outside it.
pub(super) fn view<'local>(
    env: &mut Env<'local>,
    context: &Context<'_>,
    link: &str,
) -> jni::errors::Result<Intent<'local>> {
    let action = env.new_string("android.intent.action.VIEW")?;
    let uri = env.new_string(link)?;
    let uri = Uri::parse(env, &uri)?;
    let intent = Intent::new2(env, &action, &uri)?;
    with_string(
        env,
        &intent,
        StringSetter::Category,
        "android.intent.category.BROWSABLE",
    )?;
    let package = context.get_package_name(env)?;
    intent.set_package(env, &package)?;
    intent.add_flags(env, NEW_TASK)?;
    Ok(intent)
}
