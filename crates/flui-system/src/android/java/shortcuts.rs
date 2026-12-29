//! The quick actions as Android's dynamic shortcuts, through `ShortcutManager`
//! (Android 7.1): each views its link in this application, and is known by that link,
//! so one the user pinned to the home screen stays the action it was.

use flui_platform::capability::Activity;
use jni::Env;
use jni::objects::JObject;
use std::sync::Arc;

use super::super::UNNAMED_FAILURE;
use super::app::{AppContext, view};
use super::{Java, in_frame};
use crate::android_sdk::android::content::Context;
use crate::android_sdk::android::content::pm::{ShortcutInfoBuilderApi25, ShortcutManagerApi25};
use crate::android_sdk::android::os::BuildVERSION;
use crate::android_sdk::java::util::{ArrayList, Collection, List};
use crate::quick_actions::lane::ActionList;
use crate::quick_actions::{QuickAction, QuickActionChange, QuickActionError};

/// Whether this Android has shortcuts (7.1); none where the activity is gone or did not say.
pub(super) fn has_shortcuts(activity: &Activity) -> Option<bool> {
    activity
        .with_java(|frame| in_frame(frame, |env, _| Ok(BuildVERSION::SDK_INT(env)? >= 25)))
        .and_then(Result::ok)
}

/// The application's dynamic shortcuts.
#[derive(Clone)]
pub(super) struct DynamicShortcuts(AppContext);

impl DynamicShortcuts {
    /// The shortcuts of the application `activity` is of.
    pub(super) fn of(java: Arc<Java>, activity: &Activity) -> Option<Self> {
        AppContext::of(java, activity).map(Self)
    }
}

impl ActionList for DynamicShortcuts {
    fn set(&self, actions: &[QuickAction]) -> QuickActionChange {
        let is_set = self
            .0
            .run("setting the shortcuts", |env, context| {
                set(env, context, actions)
            })
            .ok_or(QuickActionError::Failed(UNNAMED_FAILURE))?;
        if is_set {
            Ok(())
        } else {
            Err(QuickActionError::TooOften)
        }
    }
}

/// Replace the shortcuts with `actions`, as many as a launcher takes; `false` where
/// Android takes no more changes for now.
fn set(
    env: &mut Env<'_>,
    context: &Context<'_>,
    actions: &[QuickAction],
) -> jni::errors::Result<bool> {
    let service = env.new_string("shortcut")?;
    let manager = context.get_system_service(env, &service)?;
    let manager = env.cast_local::<ShortcutManagerApi25<'_>>(manager)?;
    // The shortcuts the manifest lists count too, and a list past the room is refused whole.
    let listed = manager.get_manifest_shortcuts(env)?;
    let listed = env.as_cast::<Collection<'_>>(&listed)?.size(env)?;
    let room = manager.get_max_shortcut_count_per_activity(env)? - listed;
    let list = ArrayList::new(env)?;
    for (rank, action) in (0..room).zip(actions) {
        env.with_local_frame(ACTION_LOCALS, |env| add(env, context, &list, rank, action))?;
    }
    let list = env.as_cast::<List<'_>>(&list)?;
    manager.set_dynamic_shortcuts(env, &*list)
}

/// The local references one action makes, with room to spare.
const ACTION_LOCALS: usize = 32;

/// Add the shortcut of `action`, the `rank`th, to `list`.
fn add(
    env: &mut Env<'_>,
    context: &Context<'_>,
    list: &ArrayList<'_>,
    rank: i32,
    action: &QuickAction,
) -> jni::errors::Result<()> {
    let id = env.new_string(&action.link)?;
    let title = env.new_string(&action.title)?;
    let shortcut = ShortcutInfoBuilderApi25::new(env, context, &id)?;
    shortcut.set_short_label(env, &title)?;
    if let Some(detail) = &action.detail {
        let detail = env.new_string(detail)?;
        shortcut.set_long_label(env, &detail)?;
    }
    let intent = view(env, context, &action.link)?;
    shortcut.set_intent(env, &intent)?;
    shortcut.set_rank(env, rank)?;
    let shortcut = shortcut.build(env)?;
    env.as_cast::<Collection<'_>>(list)?
        .add(env, AsRef::<JObject<'_>>::as_ref(&shortcut))?;
    Ok(())
}
