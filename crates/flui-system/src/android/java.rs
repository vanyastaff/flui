//! Android as the providers call it through JNI, and the registration.
//!
//! The library keeps no `JavaVM` of its own: a UI runtime's first provider
//! reads the VM, the Activity's class loader and the application's content
//! resolver in a frame the host's Activity lends ([`Java::load`]) and keeps
//! them with the runtime (`ProviderContext::runtime_local`). A call on the
//! owner thread that needs the Activity runs in a frame it lends; a worker
//! attaches itself to the VM for each call; work for Java's main thread goes
//! through the host (`Activity::on_main_thread`), which runs it inside its
//! panic boundary and refuses it past its deadline.
//!
//! The crate's own classes are reached only by the providers that need them
//! ([`Java::classes`]): the launcher and the share sheet hand files through
//! `FluiDocuments`, and the message box's listeners are a
//! `java.lang.reflect.Proxy` whose handler is `FluiCallback`. They are read
//! once, `FluiCallback.PROTOCOL` is checked before anything is bound, and the
//! user's folders, the system information and the file dialogs work without
//! them. Each `FluiCallback` holds a handle, an [`Arc`] of a [`CallbackSlot`]
//! the library leaked for it: `FluiCallback.called` runs the slot's closure,
//! and `FluiCallback.released`, once the object is collected, gives the
//! reference back.
//!
//! Calls into Android's own classes go through the typed bindings of
//! `android_sdk`. Spelled here by hand, with no compiler to check them: the
//! names and signatures of the crate's own classes (`FluiCallback`,
//! `FluiDocuments`), the SDK exception classes `is_a` tests for and
//! the listener interfaces `Java::proxy` implements.

mod alert;
mod app;
mod keystore;
mod notify;
mod saf;
mod shortcuts;
mod sounds;
mod spelling;
mod starts;

use flui_foundation::sync::CrossThreadMutex;
use std::cell::RefCell;
use std::sync::{Arc, OnceLock};

use flui_platform::capability::{Activity, Capability, JniFrame, ProviderContext, Resolver};
use flui_platform::launch::{Launcher, LauncherCapability};
use flui_platform::{Unsupported, UnsupportedReason};
use jni::objects::{Global, JCharSequence, JClass, JObject, JObjectArray, JString, JThrowable};
use jni::strings::JNIStr;
use jni::sys::{jint, jlong};
use jni::{Env, EnvUnowned, JValue, JavaVM, NativeMethod, jni_sig, jni_str};

pub(crate) use alert::BoxOnScreen;
use saf::{JavaPicker, JavaReach};
pub(crate) use starts::{Started, view};

use super::documents::{self, MAX_NAME_UNITS};
use super::notifications::AndroidNotifications;
use super::{CALLBACK_CLASS, DOCUMENTS_CLASS, PROTOCOL};
use crate::android_sdk::android::content::{Context, Intent};
use crate::android_sdk::android::os::Environment;
use crate::android_sdk::android::webkit::MimeTypeMap;
use crate::android_sdk::java::lang::ClassLoader;
use crate::android_sdk::java::lang::reflect::Proxy;
use crate::dialog::{FileDialogCapability, MessageBoxCapability, MessageBoxes};
use crate::grant::{GrantCapability, Grants};
use crate::notifications::lane::LaneNotifications;
use crate::notifications::{NotificationCapability, Notifications};
use crate::off_owner::OffOwner;
use crate::os::Os;
use crate::owner::android::native_call::jni_native;
use crate::providers::{Providers, Provision};
use crate::quick_actions::lane::LaneQuickActions;
use crate::quick_actions::{QuickActionCapability, QuickActions};
use crate::secrets::lane::{LaneSecrets, blocking};
use crate::secrets::sealed::SealedFiles;
use crate::secrets::{SecretCapability, Secrets};
use crate::share::{Share, ShareCapability};
use crate::user_dirs::{UserDirCapability, UserDirs};

/// What a call Android makes through a `FluiCallback` runs: it is given the
/// calling thread's environment, the interface method's name, the `int`
/// the method carries (`OnClickListener.onClick`'s button), else 0, and the
/// method's first argument, else `null`.
type Called = Box<dyn FnMut(&mut Env<'_>, &str, i32, &JObject<'_>) + Send>;

/// The closure one `FluiCallback` runs, for as long as Java holds the
/// object.
struct CallbackSlot(CrossThreadMutex<Option<Called>>);

impl CallbackSlot {
    fn new(
        called: impl FnMut(&mut Env<'_>, &str, i32, &JObject<'_>) + Send + 'static,
    ) -> Arc<Self> {
        Arc::new(Self(CrossThreadMutex::new(Some(Box::new(called)))))
    }

    /// Run the closure for one call. It runs outside the lock, so a call
    /// Android makes from inside it finds nothing to run and returns.
    fn call(&self, env: &mut Env<'_>, method: &str, argument: i32, first: &JObject<'_>) {
        let taken = self.0.lock().take();
        let Some(mut called) = taken else {
            return;
        };
        called(env, method, argument, first);
        *self.0.lock() = Some(called);
    }
}

extern "system" fn called<'local>(
    mut env: EnvUnowned<'local>,
    _callback: JObject<'local>,
    handle: jlong,
    method: JString<'local>,
    argument: jint,
    first: JObject<'local>,
) {
    jni_native(
        "FluiCallback.called",
        &mut env,
        |()| (),
        |env| {
            if handle != 0 {
                let method = method.try_to_string(env)?;
                // SAFETY: a non-zero handle is an `Arc<CallbackSlot>` leaked
                // by `Java::proxy` for the `FluiCallback` that passes it.
                // `called` is an instance method, so this call holds that
                // callback (`_callback`, a local reference) until it returns:
                // it is not collected, and `released`, the one place the
                // reference is given back, has not run for it.
                let slot = unsafe { &*(handle as *const CallbackSlot) };
                slot.call(env, &method, argument, &first);
            }
            Ok(())
        },
    );
}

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
                // SAFETY: a non-zero handle is an `Arc<CallbackSlot>` leaked
                // by `Java::proxy`; `FluiCallback` passes it here once, from
                // the phantom reference enqueued after its object was
                // collected, so nothing calls the object again and this takes
                // back the one reference Java held.
                drop(unsafe { Arc::from_raw(handle as *const CallbackSlot) });
            }
            Ok(())
        },
    );
}

/// Run `call` with the environment and the object a host's call lends in
/// `frame`.
fn in_frame<R>(
    frame: JniFrame,
    call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<R>,
) -> jni::errors::Result<R> {
    // SAFETY: the host lends the `JNIEnv*` of this thread, valid until its
    // call returns; the guard stays on this stack frame, inside that call.
    let mut guard = unsafe { jni::AttachGuard::from_unowned(frame.env().cast()) };
    let env = guard.borrow_env_mut();
    // SAFETY: the host lends a reference valid on this thread until its call
    // returns, and keeps its own wrapper of it out of this call's reach.
    let lent = unsafe { JObject::from_raw(env, frame.object().cast()) };
    call(env, &lent)
}

/// The exception a failed call left pending, taken off the thread.
fn thrown<'local>(env: &mut Env<'local>) -> Option<JThrowable<'local>> {
    let exception = env.exception_occurred();
    env.exception_clear();
    exception
}

/// Whether `exception` is an instance of the class named `class`.
fn is_a(env: &mut Env<'_>, exception: &JThrowable<'_>, class: &JNIStr) -> bool {
    let is = env.is_instance_of(exception, class).unwrap_or(false);
    // A class this Android does not have leaves its own exception.
    env.exception_clear();
    is
}

/// `value` as a Java string, `null` for none.
fn nullable<'local>(
    env: &mut Env<'local>,
    value: Option<&str>,
) -> jni::errors::Result<JString<'local>> {
    match value {
        Some(value) => env.new_string(value),
        None => Ok(JString::null()),
    }
}

/// `values` as a `String[]`.
fn string_array<'local>(
    env: &mut Env<'local>,
    values: &[&str],
) -> jni::errors::Result<JObjectArray<'local, JString<'local>>> {
    let array = JObjectArray::<JString<'_>>::new(env, values.len(), JString::null())?;
    for (index, value) in values.iter().enumerate() {
        let value = env.new_string(value)?;
        array.set_element(env, index, &value)?;
    }
    Ok(array)
}

/// The string `value` holds when it has at most `max_units` UTF-16 units;
/// `None` for `null` and for a longer one, which is not copied.
fn bounded_string(
    env: &mut Env<'_>,
    value: JString<'_>,
    max_units: usize,
) -> jni::errors::Result<Option<String>> {
    if value.is_null() {
        return Ok(None);
    }
    let units = env.as_cast::<JCharSequence<'_>>(&value)?.length(env)?;
    if usize::try_from(units).is_ok_and(|units| units <= max_units) {
        value.try_to_string(env).map(Some)
    } else {
        Ok(None)
    }
}

/// `Intent.putExtra(String, String)` on `intent`, for a value there is.
fn put_string(
    env: &mut Env<'_>,
    intent: &Intent<'_>,
    extra: &str,
    value: Option<&str>,
) -> jni::errors::Result<()> {
    let Some(value) = value else {
        return Ok(());
    };
    let extra = env.new_string(extra)?;
    let value = env.new_string(value)?;
    intent.put_extra2_string(env, &extra, &value).map(drop)
}

/// The `Intent` methods that take one string and answer the `Intent`.
#[derive(Clone, Copy)]
enum StringSetter {
    Action,
    Type,
    Category,
}

/// A call on `intent` of the method `setter` names, with `value`.
fn with_string(
    env: &mut Env<'_>,
    intent: &Intent<'_>,
    setter: StringSetter,
    value: &str,
) -> jni::errors::Result<()> {
    let value = env.new_string(value)?;
    match setter {
        StringSetter::Action => intent.set_action(env, &value),
        StringSetter::Type => intent.set_type(env, &value),
        StringSetter::Category => intent.add_category(env, &value),
    }
    .map(drop)
}

/// An answer that two threads race to give: a message box's listener on
/// Java's main thread, and its hold or the refusal of its work on the owner
/// thread. Whichever takes it first answers.
pub(crate) struct Waiting<T: Send>(Arc<CrossThreadMutex<Option<Resolver<T>>>>);

impl<T: Send> Clone for Waiting<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T: Send + 'static> Waiting<T> {
    /// `answer`, waiting for its value.
    pub(crate) fn new(answer: Resolver<T>) -> Self {
        Self(Arc::new(CrossThreadMutex::new(Some(answer))))
    }

    /// The answer, for whoever takes it first.
    pub(crate) fn take(&self) -> Option<Resolver<T>> {
        // The lock is held for the take alone.
        self.0.lock().take()
    }

    /// Answer `value`, unless the answer was taken already.
    pub(crate) fn answer(&self, value: T) {
        if let Some(answer) = self.take() {
            // The owner retiring first leaves nothing waiting.
            let _ = answer.resolve(value);
        }
    }
}

/// Why the crate's Java classes were not reached.
#[derive(Clone, Copy, Debug, thiserror::Error)]
enum NotLoaded {
    /// The Activity's class loader lacks them: the APK was packed without
    /// the crate's dex.
    #[error("the APK holds no dev.flui.system classes")]
    NotPackaged,
    /// The classes in the APK state another protocol than the library's.
    #[error("the APK's classes state protocol {0}, the library {PROTOCOL}")]
    OtherProtocol(i32),
    /// Android never attached `FluiDocuments`: the manifest declares no
    /// `<provider>` of the class.
    #[error("the manifest declares no provider of dev.flui.system.FluiDocuments")]
    NoProvider,
    /// A JNI call failed; the failure was logged.
    #[error("a JNI call failed")]
    Jni,
}

/// The class `loader` finds by the binary name `name`, or `None` when it
/// throws (`ClassNotFoundException`); the exception is cleared.
fn load_class<'local>(
    env: &mut Env<'local>,
    loader: &JObject<'_>,
    name: &str,
) -> jni::errors::Result<Option<JClass<'local>>> {
    let binary_name = env.new_string(name)?;
    let loaded = env
        .as_cast::<ClassLoader<'_>>(loader)?
        .load_class(env, &binary_name);
    match loaded {
        Ok(class) => Ok(Some(class)),
        Err(jni::errors::Error::JavaException) => {
            env.exception_clear();
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// The crate's own classes, read and bound once.
struct Classes {
    callback: Global<JClass<'static>>,
    documents: Global<JClass<'static>>,
}

/// What the providers of one UI runtime call Android through.
pub(crate) struct Java {
    vm: JavaVM,
    /// The Activity's class loader, which holds the crate's classes and
    /// defines the proxies.
    loader: Global<JObject<'static>>,
    /// The application's `ContentResolver`, which outlives an Activity.
    resolver: Global<JObject<'static>>,
    /// The crate's classes, once a provider that needs them asked.
    classes: OnceLock<Result<Classes, NotLoaded>>,
}

impl Java {
    /// Read the class loader and the content resolver through the Activity
    /// lent in `frame`.
    fn load(frame: JniFrame) -> jni::errors::Result<Self> {
        in_frame(frame, |env, activity| {
            let activity = env.as_cast::<Context<'_>>(activity)?;
            let loader = activity.get_class_loader(env)?;
            let context = activity.get_application_context(env)?;
            let resolver = context.get_content_resolver(env)?;
            // SAFETY: the host lends the process's `JavaVM*`, which lives as
            // long as the process.
            let vm = unsafe { JavaVM::from_raw(frame.vm().cast()) };
            Ok(Self {
                vm,
                loader: env.new_global_ref(AsRef::<JObject<'_>>::as_ref(&loader))?,
                resolver: env.new_global_ref(AsRef::<JObject<'_>>::as_ref(&resolver))?,
                classes: OnceLock::new(),
            })
        })
    }

    /// The crate's classes: read through the Activity's class loader the
    /// first time, their protocol checked before `FluiCallback`'s natives
    /// are bound, and `FluiDocuments` attached by Android under the
    /// authority the manifest gives it.
    fn classes(&self) -> Result<&Classes, NotLoaded> {
        self.classes
            .get_or_init(|| {
                self.attached(|env| self.read_classes(env))
                    .unwrap_or_else(|error| {
                        tracing::warn!(
                            target: "flui_system::android",
                            %error,
                            "reading flui-system's Java classes failed"
                        );
                        Err(NotLoaded::Jni)
                    })
            })
            .as_ref()
            .map_err(|not_loaded| *not_loaded)
    }

    fn read_classes(&self, env: &mut Env<'_>) -> jni::errors::Result<Result<Classes, NotLoaded>> {
        let (Some(callback), Some(documents)) = (
            load_class(env, &self.loader, CALLBACK_CLASS)?,
            load_class(env, &self.loader, DOCUMENTS_CLASS)?,
        ) else {
            return Ok(Err(NotLoaded::NotPackaged));
        };
        let protocol = env
            .get_static_field(&callback, jni_str!("PROTOCOL"), jni_sig!("I"))?
            .i()?;
        if protocol != PROTOCOL {
            return Ok(Err(NotLoaded::OtherProtocol(protocol)));
        }
        let authority = env
            .call_static_method(
                &documents,
                jni_str!("authority"),
                jni_sig!("()Ljava/lang/String;"),
                &[],
            )?
            .l()?;
        if authority.is_null() {
            return Ok(Err(NotLoaded::NoProvider));
        }
        // SAFETY: `called` and `released` are `extern "system"` functions
        // whose parameters are the JNI environment, the receiver (the
        // callback for the instance method `called`, the class for the
        // static `released`), and what each signature names: a `long`, a
        // `String`, an `int` and an `Object`, and a `long`; each returns `void`.
        let natives = unsafe {
            [
                NativeMethod::from_raw_parts(
                    jni_str!("called"),
                    jni_str!("(JLjava/lang/String;ILjava/lang/Object;)V"),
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
        unsafe { env.register_native_methods(&callback, &natives) }?;
        Ok(Ok(Classes {
            callback: env.new_global_ref(&callback)?,
            documents: env.new_global_ref(&documents)?,
        }))
    }

    /// `FluiDocuments`, once [`classes`](Self::classes) answered.
    fn documents(&self) -> jni::errors::Result<&Global<JClass<'static>>> {
        self.classes()
            .map(|classes| &classes.documents)
            .map_err(|_| jni::errors::Error::NullPtr("FluiDocuments"))
    }

    /// Run `call` with this thread's environment, attaching the thread for
    /// the call when it is not attached; a Java exception `call` leaves is
    /// its error, and is cleared.
    fn attached<R>(
        &self,
        call: impl FnOnce(&mut Env<'_>) -> jni::errors::Result<R>,
    ) -> jni::errors::Result<R> {
        self.vm.attach_current_thread(call)
    }

    /// An object that implements `interfaces`, each call of which runs
    /// `slot`'s closure on the thread Android calls it on.
    fn proxy<'local>(
        &self,
        env: &mut Env<'local>,
        interfaces: &[&JNIStr],
        slot: &Arc<CallbackSlot>,
    ) -> jni::errors::Result<JObject<'local>> {
        let callback = &self
            .classes()
            .map_err(|_| jni::errors::Error::NullPtr("FluiCallback"))?
            .callback;
        let classes = JObjectArray::<JClass<'_>>::new(env, interfaces.len(), JClass::null())?;
        for (index, interface) in interfaces.iter().enumerate() {
            let class = env.find_class(interface)?;
            classes.set_element(env, index, &class)?;
        }
        let leaked = Arc::into_raw(Arc::clone(slot));
        let handler = env.new_object(callback, jni_sig!("(J)V"), &[JValue::Long(leaked as jlong)]);
        let handler = match handler {
            Ok(handler) => handler,
            Err(error) => {
                // SAFETY: `leaked` came from `Arc::into_raw` above, and no
                // `FluiCallback` was made to hold it, so this is the one
                // place that gives the reference back.
                drop(unsafe { Arc::from_raw(leaked) });
                return Err(error);
            }
        };
        let loader = env.as_cast::<ClassLoader<'_>>(self.loader.as_obj())?;
        Proxy::new_proxy_instance(env, &loader, &classes, &handler)
    }

    /// The MIME type Android maps `extension` to (`MimeTypeMap`), if any.
    pub(crate) fn mime_type_of(&self, extension: &str) -> Option<String> {
        self.attached(|env| {
            let map = MimeTypeMap::get_singleton(env)?;
            let extension = env.new_string(extension)?;
            let mime_type = map.get_mime_type_from_extension(env, &extension)?;
            bounded_string(env, mime_type, MAX_NAME_UNITS)
        })
        .ok()
        .flatten()
    }
}

/// The folder `Environment` names for `kind`
/// (`getExternalStoragePublicDirectory`), as a path, read in the frame the
/// Activity lends. It reads no storage and needs none of the crate's
/// classes.
///
/// # Errors
///
/// The JNI call failed.
pub(crate) fn public_folder(frame: JniFrame, kind: &str) -> jni::errors::Result<Option<String>> {
    in_frame(frame, |env, _activity| {
        let kind = env.new_string(kind)?;
        let folder = Environment::get_external_storage_public_directory(env, &kind)?;
        if folder.is_null() {
            return Ok(None);
        }
        let path = folder.get_absolute_path(env)?;
        bounded_string(env, path, MAX_NAME_UNITS)
    })
}

/// One UI runtime's way to Android, read with its first provider.
#[derive(Default)]
struct Loaded(RefCell<Option<Arc<Java>>>);

/// Whether a provider calls the crate's own Java classes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// It calls `FluiDocuments` or `FluiCallback`: an APK without them, or
    /// with another version of them, refuses it.
    OwnClasses,
    /// It calls Android's classes alone.
    FrameworkOnly,
}

/// The Activity and the JNI state a provider of `C` works through.
///
/// A runtime whose host offers no Activity (a headless one) has no path to
/// Android and is refused with `NotYetOnThisHost`. A provider that needs the
/// crate's classes is refused with `NotDeclared` by an APK packed without
/// them, with another version of them, or whose manifest declares no
/// `FluiDocuments`.
fn host<C: Capability>(
    ctx: &ProviderContext<'_>,
    reach: Reach,
) -> Result<(Activity, Arc<Java>), Unsupported> {
    let refused = |reason| Unsupported::of::<C>(reason);
    let activity = ctx
        .activity()
        .ok_or_else(|| refused(UnsupportedReason::NotYetOnThisHost))?;
    let loaded = ctx.runtime_local::<Loaded>();
    let cached = loaded.0.borrow().clone();
    let java = match cached {
        Some(java) => java,
        // The log line follows the host's call, with nothing of its lent.
        None => match activity.with_java(Java::load) {
            Some(Ok(java)) => {
                let java = Arc::new(java);
                loaded.0.replace(Some(Arc::clone(&java)));
                java
            }
            Some(Err(error)) => {
                tracing::warn!(
                    target: "flui_system::android",
                    %error,
                    "the Activity's class loader and content resolver were not read"
                );
                return Err(refused(UnsupportedReason::Unavailable));
            }
            None => return Err(refused(UnsupportedReason::Unavailable)),
        },
    };
    if reach == Reach::OwnClasses
        && let Err(not_loaded) = java.classes()
    {
        tracing::warn!(
            target: "flui_system::android",
            reason = %not_loaded,
            "flui-system's Java classes were not reached"
        );
        return Err(refused(match not_loaded {
            NotLoaded::NotPackaged | NotLoaded::OtherProtocol(_) | NotLoaded::NoProvider => {
                UnsupportedReason::NotDeclared {
                    what: "flui-system's Java classes and content provider, which `flui build` packs and declares from the crate's declarations",
                }
            }
            NotLoaded::Jni => UnsupportedReason::Unavailable,
        }));
    }
    Ok((activity, java))
}

/// The Android providers: the launcher, the file dialogs, the message box,
/// the share sheet, the user's folders, the system information, the grants
/// and the quick actions; autostart, global shortcuts and the launcher entry
/// are refused, since an Android application has none of them.
pub(crate) fn providers() -> Providers {
    Providers {
        launcher: Provision::provided(|ctx: &ProviderContext<'_>| {
            let (activity, java) = host::<LauncherCapability>(ctx, Reach::OwnClasses)?;
            Ok::<_, Unsupported>(Launcher::new(
                super::launcher::AndroidLauncher::new(
                    activity,
                    java,
                    OffOwner::of(ctx),
                    ctx.completions().clone(),
                ),
                ctx,
            ))
        }),
        file_dialogs: Provision::provided(|ctx: &ProviderContext<'_>| {
            let (activity, java) = host::<FileDialogCapability>(ctx, Reach::FrameworkOnly)?;
            documents::provide(ctx, activity, std::rc::Rc::new(JavaPicker(java)))
        }),
        message_boxes: Provision::provided(|ctx: &ProviderContext<'_>| {
            let (activity, java) = host::<MessageBoxCapability>(ctx, Reach::OwnClasses)?;
            MessageBoxes::try_new(
                super::message_box::AndroidMessageBoxes::new(
                    activity,
                    java,
                    ctx.completions().clone(),
                ),
                ctx,
            )
        }),
        share: Provision::provided(|ctx: &ProviderContext<'_>| {
            let (activity, java) = host::<ShareCapability>(ctx, Reach::OwnClasses)?;
            Share::try_new(
                super::share::AndroidShare::new(
                    activity,
                    java,
                    OffOwner::of(ctx),
                    ctx.completions().clone(),
                ),
                ctx,
            )
        }),
        user_dirs: Provision::provided(|ctx: &ProviderContext<'_>| {
            let activity = ctx.activity().ok_or_else(|| {
                Unsupported::of::<UserDirCapability>(UnsupportedReason::NotYetOnThisHost)
            })?;
            Ok::<_, Unsupported>(UserDirs::new(
                super::user_dirs::AndroidUserDirs::new(activity),
                ctx,
            ))
        }),
        os: Provision::provided(|ctx: &ProviderContext<'_>| {
            Ok::<_, Unsupported>(Os::new(super::os::AndroidOs::read(), ctx))
        }),
        grants: Provision::provided(|ctx: &ProviderContext<'_>| {
            let (_activity, java) = host::<GrantCapability>(ctx, Reach::FrameworkOnly)?;
            Ok::<_, Unsupported>(Grants::new(
                super::grants::AndroidGrants::new(
                    std::rc::Rc::new(JavaReach(java)),
                    OffOwner::of(ctx),
                ),
                ctx,
            ))
        }),
        notifications: Provision::provided(|ctx: &ProviderContext<'_>| {
            let (activity, java) = host::<NotificationCapability>(ctx, Reach::FrameworkOnly)?;
            if notify::declares_the_permission(&activity) == Some(false) {
                return Err(Unsupported::of::<NotificationCapability>(
                    UnsupportedReason::NotDeclared {
                        what: notify::PERMISSION,
                    },
                ));
            }
            let centre = notify::AndroidCentre::new(java, &activity).ok_or(Unsupported::of::<
                NotificationCapability,
            >(
                UnsupportedReason::Unavailable,
            ))?;
            let lane = LaneNotifications::new(
                ctx,
                crate::notifications::lane::blocking(
                    OffOwner::clone(&OffOwner::of(ctx)),
                    move || centre.clone(),
                ),
            );
            Notifications::try_new(
                AndroidNotifications::new(ctx, lane, activity, notify::AndroidQuestion),
                ctx,
            )
        }),
        status_icons: Provision::Refused(flui_platform::UnsupportedReason::NotOnThisPlatform),
        secrets: Provision::provided(|ctx: &ProviderContext<'_>| {
            let (activity, java) = host::<SecretCapability>(ctx, Reach::FrameworkOnly)?;
            let folder = keystore::folder(&activity);
            Ok::<_, Unsupported>(Secrets::new(
                LaneSecrets::new(
                    ctx,
                    blocking(OffOwner::clone(&OffOwner::of(ctx)), move || {
                        let java = Arc::clone(&java);
                        let seal = keystore::KeystoreSeal {
                            java,
                            folder: folder.clone(),
                        };
                        SealedFiles::new(folder.clone(), seal)
                    }),
                ),
                ctx,
            ))
        }),
        spelling: Provision::provided(spelling::provide),
        sounds: Provision::provided(sounds::provide),
        autostart: Provision::Refused(UnsupportedReason::NotOnThisPlatform),
        global_shortcuts: Provision::Refused(UnsupportedReason::NotOnThisPlatform),
        taskbar: Provision::Refused(UnsupportedReason::NotOnThisPlatform),
        quick_actions: Provision::provided(|ctx: &ProviderContext<'_>| {
            let (activity, java) = host::<QuickActionCapability>(ctx, Reach::FrameworkOnly)?;
            let refusal = Unsupported::of::<QuickActionCapability>;
            let has_them = shortcuts::has_shortcuts(&activity)
                .ok_or(refusal(UnsupportedReason::Unavailable))?;
            if !has_them {
                return Err(refusal(UnsupportedReason::NotOnThisDevice));
            }
            let list = shortcuts::DynamicShortcuts::of(java, &activity)
                .ok_or(refusal(UnsupportedReason::Unavailable))?;
            QuickActions::try_new(
                LaneQuickActions::new(ctx, OffOwner::clone(&OffOwner::of(ctx)), move || {
                    list.clone()
                }),
                ctx,
            )
        }),
    }
}
