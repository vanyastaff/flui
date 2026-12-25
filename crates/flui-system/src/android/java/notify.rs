//! Android's notifications through `NotificationManager`: shown under the
//! id as their tag, with an `Intent` a press that views the link in this
//! application.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use flui_platform::SystemFailure;
use flui_platform::capability::{
    Activity, IntentFrame, NOTIFICATION_EXTRA, REQUEST_PERMISSIONS_ACTION,
    REQUEST_PERMISSIONS_EXTRA,
};
use jni::Env;
use jni::objects::{Global, JObject, JString};

use super::super::UNNAMED_FAILURE;
use super::super::notifications::PermissionQuestion;
use super::{Java, StringSetter, in_frame, put_string, string_array, with_string};
use crate::android_sdk::android::Rdrawable;
use crate::android_sdk::android::app::{
    NotificationActionBuilder, NotificationBigTextStyle, NotificationBuilder,
    NotificationBuilderApi26, NotificationChannelApi26, NotificationManager,
    NotificationManagerApi24, NotificationManagerApi26, PendingIntent,
};
use crate::android_sdk::android::content::pm::PackageItemInfo;
use crate::android_sdk::android::content::{Context, Intent};
use crate::android_sdk::android::net::Uri;
use crate::android_sdk::android::os::BuildVERSION;
use crate::notifications::lane::NotificationCentre;
use crate::notifications::{
    Notification, NotificationChange, NotificationError, NotificationId, NotificationPermission,
    PermissionAnswer,
};

/// The permission an application's manifest names to notify on Android 13 and
/// later.
pub(super) const PERMISSION: &str = "android.permission.POST_NOTIFICATIONS";
/// The one channel, which Android 8 and later file notifications under and
/// name in the user's settings.
const CHANNEL: &str = "flui";
/// `NotificationManager.IMPORTANCE_DEFAULT`.
const IMPORTANCE_DEFAULT: i32 = 3;
/// `NotificationManager.IMPORTANCE_NONE`: the user turned the channel off.
const IMPORTANCE_NONE: i32 = 0;
/// `PackageManager.GET_PERMISSIONS`.
const GET_PERMISSIONS: i32 = 0x1000;
/// `PendingIntent.FLAG_UPDATE_CURRENT` and `FLAG_IMMUTABLE`.
const PENDING: i32 = 0x0800_0000 | 0x0400_0000;
/// `Intent.FLAG_ACTIVITY_NEW_TASK`.
const NEW_TASK: i32 = 0x1000_0000;
/// The local references one call makes, with room to spare.
const LOCALS: usize = 64;

/// What the runtime's lane shows notifications through.
#[derive(Clone)]
pub(super) struct AndroidCentre {
    java: Arc<Java>,
    /// The application's `Context`, which outlives an Activity.
    context: Arc<Global<JObject<'static>>>,
    /// A file that is there once the user was asked: no call of Android's
    /// tells a user who was not asked from one who said no.
    asked: Option<PathBuf>,
}

/// Whether the application's manifest names [`PERMISSION`].
pub(super) fn declares_the_permission(activity: &Activity) -> Option<bool> {
    activity
        .with_java(|frame| {
            in_frame(frame, |env, activity| {
                let context = env.as_cast::<Context<'_>>(activity)?;
                let package = context.get_package_name(env)?;
                let info = context.get_package_manager(env)?.get_package_info(
                    env,
                    &package,
                    GET_PERMISSIONS,
                )?;
                let requested = info.requested_permissions(env)?;
                if requested.is_null() {
                    return Ok(false);
                }
                for index in 0..requested.len(env)? {
                    let name = requested.get_element(env, index)?;
                    if name.try_to_string(env)? == PERMISSION {
                        return Ok(true);
                    }
                }
                Ok(false)
            })
        })
        .and_then(Result::ok)
}

impl AndroidCentre {
    /// The centre of the application `activity` is of.
    pub(super) fn new(java: Arc<Java>, activity: &Activity) -> Option<Self> {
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
            asked: super::keystore::folder(activity)
                .ok()
                .map(|secrets| secrets.with_file_name("notifications-asked")),
        })
    }

    /// `call` with the application's `Context`, in a frame of its own.
    fn run<R>(
        &self,
        call: impl FnOnce(&mut Env<'_>, &Context<'_>) -> jni::errors::Result<R>,
    ) -> Result<R, NotificationError> {
        self.java
            .attached(|env| {
                env.with_local_frame(LOCALS, |env| {
                    let context = env.new_local_ref(self.context.as_obj())?;
                    let context = env.cast_local::<Context<'_>>(context)?;
                    call(env, &context)
                })
            })
            .map_err(|error| {
                tracing::warn!(
                    target: "flui_system::android",
                    %error,
                    "a notification call failed"
                );
                NotificationError::Failed(UNNAMED_FAILURE)
            })
    }

    fn read_permission(&self) -> PermissionAnswer {
        let (shows, asks) = self.run(|env, context| {
            let sdk = BuildVERSION::SDK_INT(env)?;
            // Before Android 7 no call says that the user turned them off.
            let shows = sdk < 24 || {
                let manager = manager(env, context)?;
                env.as_cast::<NotificationManagerApi24<'_>>(&manager)?
                    .are_notifications_enabled(env)?
                    && (sdk < 26 || is_channel_on(env, &manager)?)
            };
            Ok((shows, sdk >= 33 && !is_granted(env, context)?))
        })?;
        let was_asked = || self.asked.as_ref().is_none_or(|asked| asked.exists());
        Ok(if shows {
            NotificationPermission::Granted
        } else if asks && !was_asked() {
            NotificationPermission::NotAsked
        } else {
            NotificationPermission::Denied
        })
    }
}

/// Whether the user left the one channel on; one not made yet is.
fn is_channel_on(
    env: &mut Env<'_>,
    manager: &NotificationManager<'_>,
) -> jni::errors::Result<bool> {
    let id = env.new_string(CHANNEL)?;
    let channel = env
        .as_cast::<NotificationManagerApi26<'_>>(manager)?
        .get_notification_channel(env, &id)?;
    Ok(channel.is_null() || channel.get_importance(env)? != IMPORTANCE_NONE)
}

/// Whether the user granted [`PERMISSION`].
fn is_granted(env: &mut Env<'_>, context: &Context<'_>) -> jni::errors::Result<bool> {
    let permission = env.new_string(PERMISSION)?;
    Ok(context.check_self_permission(env, &permission)? == 0)
}

fn manager<'local>(
    env: &mut Env<'local>,
    context: &Context<'_>,
) -> jni::errors::Result<NotificationManager<'local>> {
    let service = env.new_string("notification")?;
    let manager = context.get_system_service(env, &service)?;
    env.cast_local::<NotificationManager<'_>>(manager)
}

/// What a press on part `part` of the notification `id` sends: the view of
/// `link` in this application alone, which takes the notification down as it
/// opens (`FluiHost.pressed`).
fn press<'local>(
    env: &mut Env<'local>,
    context: &Context<'_>,
    id: &NotificationId,
    part: usize,
    link: &str,
) -> jni::errors::Result<PendingIntent<'local>> {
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
    put_string(env, &intent, NOTIFICATION_EXTRA, Some(id.as_str()))?;
    PendingIntent::get_activity(env, context, code(id, part), &intent, PENDING)
}

/// The number a press is told apart by: Android gives two of one link the
/// same `PendingIntent`, the second one's extras in both, unless it differs.
fn code(id: &NotificationId, part: usize) -> i32 {
    let hash = [
        id.as_str().as_bytes(),
        &[u8::try_from(part).unwrap_or(u8::MAX)],
    ]
    .concat()
    .iter()
    .fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(*byte)).wrapping_mul(0x0100_0193)
    });
    hash.cast_signed()
}

fn show(
    env: &mut Env<'_>,
    context: &Context<'_>,
    id: &NotificationId,
    notification: &Notification,
) -> jni::errors::Result<()> {
    let manager = manager(env, context)?;
    let builder = if BuildVERSION::SDK_INT(env)? >= 26 {
        let channel = env.new_string(CHANNEL)?;
        let packages = context.get_package_manager(env)?;
        let application = context.get_application_info(env)?;
        let name = env
            .as_cast::<PackageItemInfo<'_>>(&application)?
            .load_label(env, &packages)?;
        let made = NotificationChannelApi26::new(env, &channel, &name, IMPORTANCE_DEFAULT)?;
        env.as_cast::<NotificationManagerApi26<'_>>(&manager)?
            .create_notification_channel(env, &made)?;
        let builder = NotificationBuilderApi26::new(env, context, &channel)?;
        env.cast_local::<NotificationBuilder<'_>>(builder)?
    } else {
        NotificationBuilder::new(env, context)?
    };
    // An application's own icon is a full picture, which the status bar shows
    // as a white square.
    builder.set_small_icon(env, Rdrawable::ic_dialog_info(env)?)?;
    let title = env.new_string(&notification.title)?;
    builder.set_content_title(env, &title)?;
    if let Some(body) = &notification.body {
        let body = env.new_string(body)?;
        builder.set_content_text(env, &body)?;
        let style = NotificationBigTextStyle::new(env)?;
        style.big_text(env, &body)?;
        builder.set_style(env, &style)?;
    }
    let pressed = press(env, context, id, 0, &notification.link)?;
    builder.set_content_intent(env, &pressed)?;
    builder.set_auto_cancel(env, true)?;
    for (index, button) in notification.buttons.iter().enumerate() {
        let pressed = press(env, context, id, index + 1, &button.link)?;
        let label = env.new_string(&button.label)?;
        let action =
            NotificationActionBuilder::new(env, JObject::null(), &label, &pressed)?.build(env)?;
        builder.add_action(env, &action)?;
    }
    let tag = env.new_string(id.as_str())?;
    let built = builder.build(env)?;
    manager.notify(env, &tag, 0, &built)
}

impl NotificationCentre for AndroidCentre {
    async fn post(&self, id: &NotificationId, notification: Notification) -> NotificationChange {
        // Android drops what it may not show without a word.
        if self.read_permission()? != NotificationPermission::Granted {
            return Err(NotificationError::Denied);
        }
        self.run(|env, context| show(env, context, id, &notification))
    }

    async fn withdraw(&self, id: &NotificationId) -> NotificationChange {
        self.run(|env, context| {
            let tag: JString<'_> = env.new_string(id.as_str())?;
            manager(env, context)?.cancel(env, &tag, 0)
        })
    }

    async fn permission(&self) -> PermissionAnswer {
        self.read_permission()
    }

    async fn ask(&self) -> PermissionAnswer {
        if let Some(asked) = &self.asked {
            fs::write(asked, []).map_err(|error| {
                NotificationError::Failed(
                    error
                        .raw_os_error()
                        .map_or(UNNAMED_FAILURE, SystemFailure::Os),
                )
            })?;
        }
        self.read_permission()
    }
}

/// The question through the Activity's own API.
pub(super) struct AndroidQuestion;

impl PermissionQuestion for AndroidQuestion {
    fn fill(&self, frame: IntentFrame) -> bool {
        in_frame(frame.activity(), |env, activity| {
            let context = env.as_cast::<Context<'_>>(activity)?;
            if BuildVERSION::SDK_INT(env)? < 33 || is_granted(env, &context)? {
                return Ok(false);
            }
            // SAFETY: the host lends its empty `Intent` with the frame, a
            // reference valid on this thread until its call returns.
            let intent = unsafe { JObject::from_raw(env, frame.intent().cast()) };
            let intent = env.as_cast::<Intent<'_>>(&intent)?;
            with_string(
                env,
                &intent,
                StringSetter::Action,
                REQUEST_PERMISSIONS_ACTION,
            )?;
            let extra = env.new_string(REQUEST_PERMISSIONS_EXTRA)?;
            let names = string_array(env, &[PERMISSION])?;
            intent.put_extra2_string_1d(env, &extra, &names)?;
            Ok(true)
        })
        .unwrap_or(false)
    }
}
