//! Android API 33+ `OnBackInvokedCallback` registration state and JNI bridge
//! (ADR-0255 decision 3, ADR-0377).
//!
//! Android 13 and later route system Back through the Activity's
//! `OnBackInvokedDispatcher` instead of `KEYCODE_BACK` when the manifest sets
//! `android:enableOnBackInvokedCallback="true"`. To preserve Android's native
//! predictive back-to-home animation at the root route, the window registers an
//! `OnBackInvokedCallback` proxy (at `PRIORITY_DEFAULT`, `0`) only while the
//! presentation's active route tree reports `handles_back == true`, and
//! unregisters it as soon as `handles_back` becomes `false` or the window
//! retires.

#[forbid(unsafe_code)]
pub(crate) mod state {
    /// What one state update asks of `OnBackInvokedDispatcher` on the Java main
    /// thread.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum BackRegistrationStep {
        /// Register the window's callback proxy at `PRIORITY_DEFAULT` (`0`).
        Register,
        /// Unregister the window's callback proxy.
        Unregister,
        /// Keep the dispatcher's registration as it stands.
        NoChange,
    }

    /// Tracks whether a window wants to intercept system Back, whether its
    /// Activity is attached, and whether its callback is currently registered
    /// with `OnBackInvokedDispatcher`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) struct BackInvokedRegistration {
        wanted: bool,
        attached: bool,
        registered: bool,
    }

    impl Default for BackInvokedRegistration {
        fn default() -> Self {
            Self::new(true)
        }
    }

    impl BackInvokedRegistration {
        /// A fresh tracker, with `attached` saying whether the Activity is
        /// currently live.
        #[must_use]
        pub(crate) const fn new(attached: bool) -> Self {
            Self {
                wanted: false,
                attached,
                registered: false,
            }
        }

        /// Record whether the presentation's route tree currently handles Back,
        /// returning the dispatcher step needed to reconcile registration.
        pub(crate) fn set_handles_back(&mut self, handles_back: bool) -> BackRegistrationStep {
            self.wanted = handles_back;
            self.reconcile()
        }

        /// Record whether the Activity is attached; detaching unregisters any
        /// live callback, and reattaching re-registers when `wanted` still holds.
        #[cfg_attr(
            not(test),
            expect(
                dead_code,
                reason = "exercised by the cross-host state-machine contract tests"
            )
        )]
        pub(crate) fn set_activity_attached(&mut self, attached: bool) -> BackRegistrationStep {
            self.attached = attached;
            self.reconcile()
        }

        /// Retire the window permanently, unregistering any live callback.
        pub(crate) fn retire(&mut self) -> BackRegistrationStep {
            self.wanted = false;
            self.attached = false;
            self.reconcile()
        }

        /// Whether the callback is currently registered with Android's dispatcher.
        #[cfg(test)]
        #[must_use]
        pub(crate) const fn is_registered(&self) -> bool {
            self.registered
        }

        fn reconcile(&mut self) -> BackRegistrationStep {
            let should_register = self.wanted && self.attached;
            match (self.registered, should_register) {
                (false, true) => {
                    self.registered = true;
                    BackRegistrationStep::Register
                }
                (true, false) => {
                    self.registered = false;
                    BackRegistrationStep::Unregister
                }
                (true, true) | (false, false) => BackRegistrationStep::NoChange,
            }
        }
    }
}

#[cfg(target_os = "android")]
pub(crate) mod android {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, OnceLock, Weak};

    use android_activity::AndroidApp;
    use flui_foundation::sync::CrossThreadMutex;
    use flui_platform::{PlatformSystemNavigation, SystemNavigationState};
    use jni::objects::{Global, JClass, JObject, JObjectArray, JString};
    use jni::sys::{jint, jlong};
    use jni::{Env, EnvUnowned, JValue, NativeMethod, jni_sig, jni_str};

    use super::state::{BackInvokedRegistration, BackRegistrationStep};
    use crate::android_sdk::android::app::ActivityApi33;
    use crate::android_sdk::android::content::Context;
    use crate::android_sdk::java::lang::reflect::Proxy;
    use crate::owner::android::native_call::jni_native;
    use crate::owner::signal::OwnerSignal;
    use crate::version::gate::Since;
    use crate::version::gate::android::{AndroidApi, BackInvoked};

    /// `OnBackInvokedDispatcher.PRIORITY_DEFAULT`.
    const PRIORITY_DEFAULT: jint = 0;

    /// Binary name of `FluiCallback` in `flui-native`'s packaged `classes.dex`.
    const CALLBACK_CLASS: &str = "dev.flui.platform.FluiCallback";

    /// JNI internal descriptor for `android.window.OnBackInvokedCallback`.
    const BACK_CALLBACK_INTERFACE: &jni::strings::JNIStr =
        jni_str!("android/window/OnBackInvokedCallback");

    /// Shared counter and owner-loop signal woken when Android invokes
    /// `OnBackInvokedCallback.onBackInvoked` on the Java main thread.
    struct CallbackTarget {
        pending: Arc<AtomicUsize>,
        signal: Weak<OwnerSignal>,
    }

    impl CallbackTarget {
        fn invoked(&self) {
            self.pending.fetch_add(1, Ordering::AcqRel);
            if let Some(signal) = self.signal.upgrade() {
                let _ = signal.wake();
            }
        }
    }

    #[expect(
        unsafe_code,
        reason = "FluiCallback hands back the leaked Arc<CallbackTarget> pointer"
    )]
    extern "system" fn called<'local>(
        mut env: EnvUnowned<'local>,
        _class: JClass<'local>,
        handle: jlong,
        method: JString<'local>,
        _argument: jint,
    ) {
        jni_native(
            "FluiCallback.called",
            &mut env,
            |()| (),
            |env| {
                if handle != 0 {
                    let method = method.try_to_string(env)?;
                    if method == "onBackInvoked" {
                        // SAFETY: `handle` is an `Arc<CallbackTarget>` leaked
                        // for the `FluiCallback` instance invoking this native
                        // method, which remains reachable for the call's life.
                        let target = unsafe { &*(handle as *const CallbackTarget) };
                        target.invoked();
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
                    // SAFETY: `FluiCallback`'s phantom-reference releaser passes
                    // each non-zero handle once after the Java callback is
                    // collected and can never invoke `called` again.
                    drop(unsafe { Arc::from_raw(handle as *const CallbackTarget) });
                }
                Ok(())
            },
        );
    }

    /// Cached global reference to `dev.flui.platform.FluiCallback` once its
    /// native methods are registered.
    static REGISTERED_CALLBACK_CLASS: OnceLock<Global<JClass<'static>>> = OnceLock::new();

    #[expect(unsafe_code, reason = "RegisterNatives takes function pointers")]
    fn callback_class<'local>(
        env: &mut Env<'local>,
        activity: &JObject<'_>,
    ) -> jni::errors::Result<&'static Global<JClass<'static>>> {
        if let Some(cached) = REGISTERED_CALLBACK_CLASS.get() {
            return Ok(cached);
        }
        let loader = env
            .as_cast::<Context<'_>>(activity)?
            .get_class_loader(env)?;
        let binary_name = env.new_string(CALLBACK_CLASS)?;
        let class = loader.load_class(env, &binary_name)?;
        // SAFETY: `called` and `released` are `extern "system"` static JNI
        // entrypoints matching the exact descriptors declared in FluiCallback.java.
        let natives = unsafe {
            [
                NativeMethod::from_raw_parts(
                    jni_str!("called"),
                    jni_str!("(JLjava/lang/String;I)V"),
                    called as *mut std::ffi::c_void,
                ),
                NativeMethod::from_raw_parts(
                    jni_str!("released"),
                    jni_str!("(J)V"),
                    released as *mut std::ffi::c_void,
                ),
            ]
        };
        // SAFETY: as above.
        unsafe { env.register_native_methods(&class, &natives) }?;
        let global = env.new_global_ref(&class)?;
        let _ = REGISTERED_CALLBACK_CLASS.set(global);
        Ok(REGISTERED_CALLBACK_CLASS
            .get()
            .expect("BUG: callback class was just stored in OnceLock"))
    }

    #[expect(
        unsafe_code,
        reason = "reclaims the leaked Arc<CallbackTarget> if FluiCallback construction throws"
    )]
    fn build_proxy(
        env: &mut Env<'_>,
        activity: &JObject<'_>,
        target: &Arc<CallbackTarget>,
    ) -> jni::errors::Result<Global<JObject<'static>>> {
        let callback_cls = callback_class(env, activity)?;
        let loader = env
            .as_cast::<Context<'_>>(activity)?
            .get_class_loader(env)?;
        let iface = env.find_class(BACK_CALLBACK_INTERFACE)?;
        let interfaces = JObjectArray::<JClass<'_>>::new(env, 1, JClass::null())?;
        interfaces.set_element(env, 0, &iface)?;

        let leaked = Arc::into_raw(Arc::clone(target));
        let handler = match env.new_object(
            callback_cls,
            jni_sig!("(J)V"),
            &[JValue::Long(leaked as jlong)],
        ) {
            Ok(handler) => handler,
            Err(error) => {
                // SAFETY: `new_object` threw before constructing `FluiCallback`,
                // so Java holds no phantom reference for `leaked`.
                drop(unsafe { Arc::from_raw(leaked) });
                return Err(error);
            }
        };
        let proxy = Proxy::new_proxy_instance(env, &loader, &interfaces, &handler)?;
        env.new_global_ref(&proxy)
    }

    struct BridgeShared {
        desired: bool,
        retired: bool,
        registration: BackInvokedRegistration,
        proxy: Option<Global<JObject<'static>>>,
    }

    /// Owner-local system-navigation facet for `AndroidWindow`.
    pub(crate) struct AndroidSystemNavigation {
        app: AndroidApp,
        gate: Option<Since<BackInvoked>>,
        shared: Arc<CrossThreadMutex<BridgeShared>>,
        target: Arc<CallbackTarget>,
        pending: Arc<AtomicUsize>,
        back_handler: RefCell<Option<Rc<dyn Fn()>>>,
    }

    impl AndroidSystemNavigation {
        pub(crate) fn new(app: AndroidApp, api: AndroidApi, signal: Weak<OwnerSignal>) -> Rc<Self> {
            let pending = Arc::new(AtomicUsize::new(0));
            let target = Arc::new(CallbackTarget {
                pending: Arc::clone(&pending),
                signal,
            });
            Rc::new(Self {
                app,
                gate: api.since::<BackInvoked>(),
                shared: Arc::new(CrossThreadMutex::new(BridgeShared {
                    desired: false,
                    retired: false,
                    registration: BackInvokedRegistration::new(true),
                    proxy: None,
                })),
                target,
                pending,
                back_handler: RefCell::new(None),
            })
        }

        /// Drain any `onBackInvoked` notifications delivered since the last
        /// owner turn and run the installed back handler on the owner thread.
        pub(crate) fn deliver_pending(&self) {
            let count = self.pending.swap(0, Ordering::AcqRel);
            if count == 0 {
                return;
            }
            let handler = self.back_handler.borrow().clone();
            if let Some(handler) = handler {
                for _ in 0..count {
                    handler();
                }
            }
        }

        /// Unregister any active `OnBackInvokedCallback` and release the owner
        /// callback when the window retires.
        pub(crate) fn retire(&self) {
            self.pending.store(0, Ordering::Release);
            let old_handler = self.back_handler.borrow_mut().take();
            drop(old_handler);
            {
                let mut shared = self.shared.lock();
                if shared.retired {
                    return;
                }
                shared.retired = true;
                shared.desired = false;
            }
            self.schedule_reconcile();
        }

        fn schedule_reconcile(&self) {
            let Some(_since_33) = self.gate else {
                return;
            };
            let app = self.app.clone();
            let shared = Arc::clone(&self.shared);
            let target = Arc::clone(&self.target);
            crate::owner::android::main_thread::run(
                &self.app,
                "OnBackInvokedCallback",
                move || {
                    if let Err(error) = reconcile_on_main_thread(&app, &shared, &target) {
                        tracing::warn!(
                            target: "flui_native::android",
                            %error,
                            "OnBackInvokedCallback registration was not updated"
                        );
                    }
                },
            );
        }
    }

    fn reconcile_on_main_thread(
        app: &AndroidApp,
        shared: &Arc<CrossThreadMutex<BridgeShared>>,
        target: &Arc<CallbackTarget>,
    ) -> Result<(), flui_platform::PreferenceQueryError> {
        crate::owner::android::activity::with_activity(app, |env, activity| {
            let mut guard = shared.lock();
            let step = if guard.retired {
                guard.registration.retire()
            } else {
                let desired = guard.desired;
                guard.registration.set_handles_back(desired)
            };
            match step {
                BackRegistrationStep::NoChange => {
                    if guard.retired {
                        guard.proxy = None;
                    }
                }
                BackRegistrationStep::Register => {
                    if guard.proxy.is_none() {
                        guard.proxy = Some(build_proxy(env, activity, target)?);
                    }
                    if let Some(proxy) = guard.proxy.as_ref() {
                        let dispatcher = env
                            .as_cast::<ActivityApi33<'_>>(activity)?
                            .get_on_back_invoked_dispatcher(env)?;
                        if !dispatcher.is_null() {
                            dispatcher.register_on_back_invoked_callback(
                                env,
                                PRIORITY_DEFAULT,
                                proxy.as_obj(),
                            )?;
                        }
                    }
                }
                BackRegistrationStep::Unregister => {
                    if let Some(proxy) = guard.proxy.as_ref() {
                        let dispatcher = env
                            .as_cast::<ActivityApi33<'_>>(activity)?
                            .get_on_back_invoked_dispatcher(env)?;
                        if !dispatcher.is_null() {
                            dispatcher.unregister_on_back_invoked_callback(env, proxy.as_obj())?;
                        }
                    }
                    if guard.retired {
                        guard.proxy = None;
                    }
                }
            }
            Ok(())
        })
    }

    impl PlatformSystemNavigation for AndroidSystemNavigation {
        fn set_state(&self, state: &SystemNavigationState) {
            let changed = {
                let mut shared = self.shared.lock();
                if shared.retired || shared.desired == state.handles_back {
                    false
                } else {
                    shared.desired = state.handles_back;
                    true
                }
            };
            if changed {
                self.schedule_reconcile();
            }
        }

        fn set_back_handler(&self, handler: Option<Rc<dyn Fn()>>) {
            let old = std::mem::replace(&mut *self.back_handler.borrow_mut(), handler);
            drop(old);
        }
    }
}

#[cfg(test)]
#[forbid(unsafe_code)]
mod tests {
    use super::state::{BackInvokedRegistration, BackRegistrationStep};

    #[test]
    fn back_invoked_registration_tracks_handles_back_and_activity_lifetime() {
        let mut state = BackInvokedRegistration::new(true);
        assert!(!state.is_registered());
        assert_eq!(
            state.set_handles_back(false),
            BackRegistrationStep::NoChange
        );

        // Transitioning to `handles_back = true` while attached registers once.
        assert_eq!(state.set_handles_back(true), BackRegistrationStep::Register);
        assert!(state.is_registered());
        assert_eq!(state.set_handles_back(true), BackRegistrationStep::NoChange);

        // Returning to root (`handles_back = false`) unregisters so predictive
        // back-to-home returns to Android's shell.
        assert_eq!(
            state.set_handles_back(false),
            BackRegistrationStep::Unregister
        );
        assert!(!state.is_registered());

        // Detaching the Activity while registered unregisters, and reattaching
        // restores registration while `handles_back` still holds.
        assert_eq!(state.set_handles_back(true), BackRegistrationStep::Register);
        assert_eq!(
            state.set_activity_attached(false),
            BackRegistrationStep::Unregister
        );
        assert!(!state.is_registered());
        assert_eq!(
            state.set_activity_attached(true),
            BackRegistrationStep::Register
        );
        assert!(state.is_registered());

        // Retirement unregisters and ignores subsequent `set_handles_back(true)`.
        assert_eq!(state.retire(), BackRegistrationStep::Unregister);
        assert!(!state.is_registered());
        assert_eq!(state.set_handles_back(true), BackRegistrationStep::NoChange);
    }
}
