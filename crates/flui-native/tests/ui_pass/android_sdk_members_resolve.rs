//! The generated Android SDK bindings compile off Android, and listed members resolve.

#[path = "../../src/android_sdk/mod.rs"]
mod android_sdk;

use android_sdk::android::app::ActivityApi33;
use android_sdk::android::os::VibratorApi26;
use android_sdk::java::lang::reflect::Proxy;

fn amplitude_control(env: &mut jni::Env<'_>, vibrator: &VibratorApi26<'_>) -> bool {
    vibrator.has_amplitude_control(env).unwrap_or(false)
}

fn back_invoked_and_proxy(
    env: &mut jni::Env<'_>,
    activity: &ActivityApi33<'_>,
    loader: &jni::objects::JClassLoader<'_>,
    interfaces: &jni::objects::JObjectArray<jni::objects::JClass<'_>>,
    handler: &jni::objects::JObject<'_>,
) -> jni::errors::Result<()> {
    let proxy = Proxy::new_proxy_instance(env, loader, interfaces, handler)?;
    let dispatcher = activity.get_on_back_invoked_dispatcher(env)?;
    dispatcher.register_on_back_invoked_callback(env, 0, &proxy)?;
    dispatcher.unregister_on_back_invoked_callback(env, &proxy)?;
    Ok(())
}

fn main() {
    let _ = amplitude_control;
    let _ = back_invoked_and_proxy;
}
