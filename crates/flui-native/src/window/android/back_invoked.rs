//! The callback Android calls for system Back, for [`super::AndroidWindow`]
//! (ADR-0255 decision 3, ADR-0377): an `OnBackAnimationCallback`, which hears
//! the whole gesture, from API 34, and an `OnBackInvokedCallback` on 33.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Weak};

use android_activity::AndroidApp;
use flui_foundation::sync::CrossThreadMutex;
use flui_platform::{PlatformSystemNavigation, SystemNavigationState};
use jni::objects::{Global, JClass, JObject, JObjectArray, JString};
use jni::sys::{jint, jlong};
use jni::{Env, EnvUnowned, JValue, NativeMethod, jni_sig, jni_str};

use crate::android_sdk::android::app::ActivityApi33;
use crate::android_sdk::android::content::Context;
use crate::android_sdk::android::window::BackEventApi34;
use crate::android_sdk::java::lang::reflect::Proxy;
use crate::owner::android::native_call::jni_native;
use crate::owner::panic_boundary::contain_owner_callback;
use crate::owner::signal::OwnerSignal;
use crate::owner::window_delivery::WindowDelivery;
use crate::version::gate::Since;
use crate::version::gate::android::{AndroidApi, BackAnimation, BackInvoked};
use crate::window::back_invoked::{
    BackCall, BackCalls, BackDelivery, BackInvokedRegistration, BackRegistrationStep, BackSwipe,
    PredictiveBackState,
};

/// `OnBackInvokedDispatcher.PRIORITY_DEFAULT`.
const PRIORITY_DEFAULT: jint = 0;

/// Binary name of `FluiCallback` in `flui-native`'s packaged `classes.dex`.
const CALLBACK_CLASS: &str = "dev.flui.platform.FluiCallback";

/// What the Java main thread leaves for the owner's turn, which it wakes.
struct CallbackTarget {
    calls: CrossThreadMutex<BackCalls>,
    signal: Weak<OwnerSignal>,
    /// The interface the callback implements.
    interface: &'static jni::strings::JNIStr,
}

impl CallbackTarget {
    fn hear(&self, call: BackCall) {
        self.calls.lock().push(call);
        self.wake();
    }

    fn cut_off(&self) {
        self.calls.lock().cut_off();
        self.wake();
    }

    fn wake(&self) {
        if let Some(signal) = self.signal.upgrade() {
            let _ = signal.wake();
        }
    }
}

/// The call of the method `name` with `arguments`; `None` for one that is not
/// the callback's.
fn read_call(
    env: &mut Env<'_>,
    name: &str,
    arguments: &JObjectArray<'_>,
) -> jni::errors::Result<Option<BackCall>> {
    Ok(match name {
        "onBackInvoked" => Some(BackCall::Invoked),
        "onBackCancelled" => Some(BackCall::Cancelled),
        "onBackStarted" => Some(BackCall::Started(read_swipe(env, arguments)?)),
        "onBackProgressed" => Some(BackCall::Progressed(read_swipe(env, arguments)?)),
        _ => None,
    })
}

fn read_swipe(env: &mut Env<'_>, arguments: &JObjectArray<'_>) -> jni::errors::Result<BackSwipe> {
    let event = arguments.get_element(env, 0)?;
    let event = env.cast_local::<BackEventApi34<'_>>(event)?;
    Ok(BackSwipe {
        edge: event.get_swipe_edge(env)?,
        progress: event.get_progress(env)?,
        x: event.get_touch_x(env)?,
        y: event.get_touch_y(env)?,
    })
}

#[expect(
    unsafe_code,
    reason = "FluiCallback hands back the leaked Arc<CallbackTarget> pointer"
)]
extern "system" fn called<'local>(
    mut env: EnvUnowned<'local>,
    _callback: JObject<'local>,
    handle: jlong,
    method: JString<'local>,
    arguments: JObjectArray<'local>,
) {
    jni_native(
        "FluiCallback.called",
        &mut env,
        |()| (),
        |env| {
            if handle != 0 {
                let method = method.try_to_string(env)?;
                if let Some(call) = read_call(env, &method, &arguments)? {
                    // SAFETY: `handle` came from `Arc::into_raw` when constructing
                    // the `FluiCallback` invoking this native method, and remains
                    // live until `FluiCallback`'s phantom reference fires `released`
                    // after that instance becomes unreachable. `called` is an
                    // instance method, so this call holds the instance
                    // (`_callback`, a local reference) until it returns.
                    let target = unsafe { &*(handle as *const CallbackTarget) };
                    target.hear(call);
                }
            }
            Ok(())
        },
    );
}

#[expect(
    unsafe_code,
    reason = "FluiCallback.released returns the one Arc<CallbackTarget> reference Java held"
)]
extern "system" fn released<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) {
    jni_native(
        "FluiCallback.released",
        &mut env,
        |()| (),
        |_| {
            if handle != 0 {
                // SAFETY: `FluiCallback`'s phantom-reference releaser passes each
                // non-zero `handle` once after the Java instance was collected and
                // can never call `called` again.
                drop(unsafe { Arc::from_raw(handle as *const CallbackTarget) });
            }
            Ok(())
        },
    );
}

#[expect(
    unsafe_code,
    reason = "RegisterNatives binds JNI entrypoints and failure reclaims the leaked Arc<CallbackTarget>"
)]
fn build_proxy(
    env: &mut Env<'_>,
    activity: &JObject<'_>,
    target: &Arc<CallbackTarget>,
) -> jni::errors::Result<Global<JObject<'static>>> {
    let loader = env
        .as_cast::<Context<'_>>(activity)?
        .get_class_loader(env)?;
    let binary_name = env.new_string(CALLBACK_CLASS)?;
    let callback_cls = loader.load_class(env, &binary_name)?;
    // SAFETY: `called` (an instance method, its receiver the callback) and
    // `released` (static, its receiver the class) are `extern "system"` JNI
    // entrypoints matching the exact descriptors declared in `FluiCallback.java`;
    // `RegisterNatives` is idempotent across re-registrations on the same class.
    let natives = unsafe {
        [
            NativeMethod::from_raw_parts(
                jni_str!("called"),
                jni_str!("(JLjava/lang/String;[Ljava/lang/Object;)V"),
                called as *mut std::ffi::c_void,
            ),
            NativeMethod::from_raw_parts(
                jni_str!("released"),
                jni_str!("(J)V"),
                released as *mut std::ffi::c_void,
            ),
        ]
    };
    // SAFETY: `callback_cls` is `dev.flui.platform.FluiCallback` and `natives`
    // holds valid static method descriptors and function pointers.
    unsafe { env.register_native_methods(&callback_cls, &natives) }?;

    let iface = env.find_class(target.interface)?;
    let interfaces = JObjectArray::<JClass<'_>>::new(env, 1, JClass::null())?;
    interfaces.set_element(env, 0, &iface)?;

    let leaked = Arc::into_raw(Arc::clone(target));
    let handler = match env.new_object(
        &callback_cls,
        jni_sig!("(J)V"),
        &[JValue::Long(leaked as jlong)],
    ) {
        Ok(handler) => handler,
        Err(error) => {
            // SAFETY: `FluiCallback.track` starts its releaser thread before
            // constructing or enqueuing `Release` (`PhantomReference`), so an
            // exception thrown during `new_object` leaves zero Java references
            // to `leaked`.
            drop(unsafe { Arc::from_raw(leaked) });
            return Err(error);
        }
    };
    let proxy = Proxy::new_proxy_instance(env, &loader, &interfaces, &handler)?;
    env.new_global_ref(&proxy)
}

struct BridgeShared {
    registration: BackInvokedRegistration,
    reconciling: bool,
    proxy: Option<Arc<Global<JObject<'static>>>>,
}

/// Owner-local system-navigation facet for `AndroidWindow`.
pub(super) struct AndroidSystemNavigation {
    app: AndroidApp,
    gate: Option<Since<BackInvoked>>,
    shared: Arc<CrossThreadMutex<BridgeShared>>,
    target: Arc<CallbackTarget>,
    /// The gesture the window's handler follows.
    gesture: Cell<PredictiveBackState>,
}

impl AndroidSystemNavigation {
    pub(super) fn new(app: AndroidApp, api: AndroidApi, signal: Weak<OwnerSignal>) -> Rc<Self> {
        let target = Arc::new(CallbackTarget {
            calls: CrossThreadMutex::default(),
            signal,
            interface: if api.since::<BackAnimation>().is_some() {
                jni_str!("android/window/OnBackAnimationCallback")
            } else {
                jni_str!("android/window/OnBackInvokedCallback")
            },
        });
        let attached = app.native_window().is_some();
        Rc::new(Self {
            app,
            gate: api.since::<BackInvoked>(),
            shared: Arc::new(CrossThreadMutex::new(BridgeShared {
                registration: BackInvokedRegistration::new(attached),
                reconciling: false,
                proxy: None,
            })),
            target,
            gesture: Cell::default(),
        })
    }

    /// Update whether the Activity currently holds a native window and
    /// reconcile `OnBackInvokedCallback` registration.
    pub(super) fn set_activity_attached(&self, attached: bool) {
        let needs_reconcile = {
            let mut shared = self.shared.lock();
            if shared.registration.is_retired() {
                false
            } else {
                shared.registration.set_activity_attached(attached);
                shared.registration.plan() != BackRegistrationStep::NoChange
            }
        };
        if needs_reconcile {
            self.schedule_reconcile();
        }
    }

    /// Tell `delivery` of the calls that wait, one at a time: one that panics
    /// leaves the rest in the line.
    pub(super) fn deliver_pending(&self, delivery: &WindowDelivery, scale: f64) {
        while let Some(call) = self.next_call() {
            let mut gesture = self.gesture.get();
            let told = gesture.hear(call, scale);
            self.gesture.set(gesture);
            match told {
                Some(BackDelivery::Gesture(event)) => {
                    contain_owner_callback(|| delivery.dispatch_back_gesture(event));
                }
                Some(BackDelivery::Requested) => {
                    contain_owner_callback(|| delivery.dispatch_back_requested());
                }
                None => {}
            }
        }
    }

    /// The oldest call, taken with the line let go: a handler that is told of
    /// it runs the application's code.
    fn next_call(&self) -> Option<BackCall> {
        self.target.calls.lock().pop()
    }

    /// The Activity loses its native window: a Back that happened before is
    /// served, and the gesture that goes on is cancelled.
    pub(super) fn cut_off(&self, delivery: &WindowDelivery, scale: f64) {
        self.target.calls.lock().cut_off();
        self.deliver_pending(delivery, scale);
    }

    /// The window ends: no Back is for it any more, and the gesture its
    /// handler follows is cancelled.
    pub(super) fn end(&self, delivery: &WindowDelivery) {
        self.target.calls.lock().clear();
        let mut gesture = self.gesture.get();
        let cancelled = gesture.cancel();
        self.gesture.set(gesture);
        if let Some(event) = cancelled {
            contain_owner_callback(|| delivery.dispatch_back_gesture(event));
        }
    }

    /// Unregister the callback as the window retires.
    pub(super) fn retire(&self) {
        let should_schedule = {
            let mut shared = self.shared.lock();
            if shared.registration.is_retired() {
                false
            } else {
                shared.registration.retire();
                shared.registration.is_registered() || shared.proxy.is_some()
            }
        };
        if should_schedule {
            self.schedule_reconcile();
        }
    }

    fn schedule_reconcile(&self) {
        let Some(_since_33) = self.gate else {
            return;
        };
        let app = self.app.clone();
        let shared = Arc::clone(&self.shared);
        let target = Arc::clone(&self.target);
        crate::owner::android::main_thread::run(&self.app, "OnBackInvokedCallback", move || {
            if let Err(error) = reconcile_on_main_thread(&app, &shared, &target) {
                tracing::warn!(
                    target: "flui_native::android",
                    %error,
                    "OnBackInvokedCallback registration was not updated"
                );
            }
        });
    }
}

struct ReconcileGuard<'a>(&'a CrossThreadMutex<BridgeShared>);

impl Drop for ReconcileGuard<'_> {
    fn drop(&mut self) {
        self.0.lock().reconciling = false;
    }
}

fn reconcile_on_main_thread(
    app: &AndroidApp,
    shared: &Arc<CrossThreadMutex<BridgeShared>>,
    target: &Arc<CallbackTarget>,
) -> Result<(), flui_platform::PreferenceQueryError> {
    {
        let mut guard = shared.lock();
        if guard.reconciling {
            return Ok(());
        }
        guard.reconciling = true;
    }
    let _active = ReconcileGuard(shared);

    crate::owner::android::activity::with_activity(app, |env, activity| {
        // Loop so a `desired` / `attached` / `retire` update arriving on the
        // owner thread while `shared` is unlocked across JNI is reconciled too.
        loop {
            let (step, retired, existing_proxy) = {
                let mut guard = shared.lock();
                let step = guard.registration.plan();
                let retired = guard.registration.is_retired();
                if step == BackRegistrationStep::NoChange {
                    let dropped_proxy = if retired { guard.proxy.take() } else { None };
                    drop(guard);
                    drop(dropped_proxy);
                    break;
                }
                (step, retired, guard.proxy.clone())
            };

            match step {
                BackRegistrationStep::NoChange => break,
                BackRegistrationStep::Register => {
                    let proxy = if let Some(proxy) = existing_proxy {
                        proxy
                    } else {
                        let built = Arc::new(build_proxy(env, activity, target)?);
                        shared.lock().proxy = Some(Arc::clone(&built));
                        built
                    };
                    let dispatcher = env
                        .as_cast::<ActivityApi33<'_>>(activity)?
                        .get_on_back_invoked_dispatcher(env)?;
                    if dispatcher.is_null() {
                        break;
                    }
                    dispatcher.register_on_back_invoked_callback(
                        env,
                        PRIORITY_DEFAULT,
                        proxy.as_obj(),
                    )?;
                    shared
                        .lock()
                        .registration
                        .commit(BackRegistrationStep::Register);
                }
                BackRegistrationStep::Unregister => {
                    target.cut_off();
                    if let Some(proxy) = existing_proxy {
                        let dispatcher = env
                            .as_cast::<ActivityApi33<'_>>(activity)?
                            .get_on_back_invoked_dispatcher(env)?;
                        if !dispatcher.is_null() {
                            dispatcher.unregister_on_back_invoked_callback(env, proxy.as_obj())?;
                        }
                    }
                    let dropped_proxy = {
                        let mut guard = shared.lock();
                        guard.registration.commit(BackRegistrationStep::Unregister);
                        if retired || guard.registration.is_retired() {
                            guard.proxy.take()
                        } else {
                            None
                        }
                    };
                    drop(dropped_proxy);
                }
            }
        }
        Ok(())
    })
}

impl PlatformSystemNavigation for AndroidSystemNavigation {
    fn set_state(&self, state: &SystemNavigationState) {
        let needs_reconcile = {
            let mut shared = self.shared.lock();
            if shared.registration.is_retired() {
                false
            } else {
                shared.registration.set_wanted(state.handles_back);
                shared.registration.plan() != BackRegistrationStep::NoChange
            }
        };
        if needs_reconcile {
            self.schedule_reconcile();
        }
    }
}
