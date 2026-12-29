//! Plugin-side API for FLUI hot-reload.
//!
//! Provides two macros:
//!
//! - `scene_plugin!` — wraps a raw `fn(f64, f64) -> Scene` function
//!   (low-level)
//! - `app_plugin!` — wraps a `View + StatelessView` widget in a
//!   self-contained pipeline that runs Build → Layout → Paint → Scene
//!   internally (high-level; requires `app-plugin` feature)

/// Generates the `extern "C"` FFI wrappers for a scene-building function.
///
/// The function must have the signature `fn(f64, f64) -> Scene` where the
/// two arguments are width and height in physical pixels.
///
/// Expand this macro once per plugin image, with no competing `flui_scene_*`
/// symbols. Keep the image loaded while any returned allocation or plugin-backed
/// scene payload remains alive. Pass each non-null pointer returned by
/// `flui_scene_build` to `flui_scene_drop` once, so both the outer `Box<Scene>`
/// and every internal buffer `Scene` owns are dropped and freed inside the
/// plugin image's own allocator.
///
/// # Generated Symbols
///
/// - `flui_scene_build(width, height) -> *mut c_void`: builds a `Scene` and
///   returns an owned pointer
/// - `flui_scene_drop(ptr)`: drops and frees a `Scene` previously returned by
///   `flui_scene_build`, containing any payload destructor panic inside the
///   plugin image
/// - `flui_scene_abi_token() -> u64`: the plugin-side
///   [`abi_token`](crate::abi_token); the host refuses to load on mismatch
///
/// # Example
///
/// ```rust,ignore
/// use flui_hot_reload::{Scene, scene_plugin};
///
/// fn my_scene(_width: f64, _height: f64) -> Scene {
///     Scene::default()
/// }
///
/// scene_plugin!(my_scene);
/// ```
#[macro_export]
macro_rules! scene_plugin {
    ($build_fn:ident) => {
        /// Build a scene and return an opaque pointer to `Box<Scene>`, or null
        /// when the scene function panicked: the panic is reported and
        /// destroyed in this image, and the host skips the frame.
        ///
        /// # Safety
        ///
        /// Keep this plugin image loaded until the allocation and every plugin-backed
        /// payload have been destroyed. Consume a non-null pointer once by passing it
        /// to `flui_scene_drop`. Never move the `Scene` into the host or deallocate
        /// the allocation in the host: `Scene` owns internal heap buffers allocated by
        /// this image's allocator. Null owns nothing and `flui_scene_drop` accepts it
        /// as a no-op.
        // SAFETY: the plugin contract permits one definition of this symbol family per image.
        #[unsafe(no_mangle)]
        pub extern "C" fn flui_scene_build(width: f64, height: f64) -> *mut ::std::ffi::c_void {
            let built = $crate::__private_contain_entry("flui_scene_build", || -> $crate::Scene {
                $build_fn(width, height)
            });
            let ::std::option::Option::Some(scene) = built else {
                return ::std::ptr::null_mut();
            };
            ::std::boxed::Box::into_raw(::std::boxed::Box::new(scene)).cast::<::std::ffi::c_void>()
        }

        /// Drop a `Scene` previously returned by `flui_scene_build`.
        ///
        /// Any panic inside a scene payload's `Drop` is contained, reported, and
        /// destroyed inside this image rather than unwinding across `extern "C"`.
        ///
        /// # Safety
        ///
        /// A non-null `ptr` must be the uniquely owned, live allocation returned by
        /// this image's `flui_scene_build`, with its original initialized scene
        /// still inside. It must not have been moved out, freed, or dropped.
        /// Keep the image loaded through this call and until any retained
        /// plugin-backed payloads are destroyed. Null is a no-op.
        // SAFETY: the plugin contract permits one definition of this symbol family per image.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn flui_scene_drop(ptr: *mut ::std::ffi::c_void) {
            if !ptr.is_null() {
                let _ = $crate::__private_contain_entry("flui_scene_drop", || {
                    #[expect(unsafe_code, reason = "drops a box this image allocated; the SAFETY comment below states the ownership invariant")]
                    // SAFETY: the caller guarantees this image allocated the still-live box
                    // and transfers its unique ownership here; the null case was excluded.
                    unsafe {
                        drop(::std::boxed::Box::from_raw(ptr.cast::<$crate::Scene>()));
                    }
                });
            }
        }

        /// Plugin-side ABI-compatibility token; the host refuses to load this
        /// library unless it equals the host's own token.
        // SAFETY: the plugin contract permits one definition of this symbol family per image.
        #[unsafe(no_mangle)]
        pub extern "C" fn flui_scene_abi_token() -> u64 {
            $crate::abi_token()
        }
    };
}

/// Generates `extern "C"` FFI wrappers for a widget-based hot-reload plugin.
///
/// Unlike `scene_plugin!` which wraps a raw scene-building function, this
/// macro wraps a `View + StatelessView` widget in a self-contained rendering
/// pipeline ([`crate::PluginPipeline`]) that runs the full Build → Layout → Paint →
/// Scene cycle.
///
/// The widget tree is mounted on the first call and rebuilt on subsequent
/// calls. On hot-reload (new `.so` loaded), the plugin's statics are fresh —
/// the pipeline re-mounts from scratch, giving "hot restart" semantics (code
/// updated, state lost).
///
/// Expand this macro once per plugin image, with no competing `flui_app_*`
/// symbols. Keep the image loaded until all returned allocations and retained
/// plugin-backed payloads are destroyed. Teardown consumes each non-null pointer
/// with `flui_app_drop`, running both `Scene` drop glue and deallocation inside
/// the plugin image.
///
/// # Thread affinity
///
/// The generated pipeline is confined to a single OS thread: whichever thread
/// makes the *first* `flui_app_build` call pins it for the lifetime of the
/// loaded image, and the host must keep driving the plugin from that same
/// thread afterward (in practice, its own UI thread, as the plugin is never
/// meant to be called concurrently from more than one). Nothing about the raw
/// C ABI stops a host from calling a second thread, so this is enforced at
/// runtime: a call from any thread other than the pinned one is refused,
/// logged via `tracing::error!` and answered with a null pointer, rather
/// than silently building a second, independent widget tree behind the same
/// opaque symbol. A null return from `flui_app_build` carries no ownership;
/// `flui_app_drop` accepts it as a no-op.
///
/// # Unload semantics
///
/// The mounted `PluginPipeline` is **leaked, never dropped** — on thread
/// exit, on hot-reload, and on process exit alike, which is the "hot restart:
/// state lost" contract above. The pipeline lives in a `thread_local!`, and a
/// thread-local wrapping a type that needs dropping registers a TLS
/// destructor that lives in this plugin's own image. `dlclose`-ing a DSO with
/// a live TLS destructor registration is unsafe to varying degrees across
/// runtimes (a deferred-unmap runtime can silently keep serving the OLD code
/// on a same-path reload; a non-deferring one can run the destructor after
/// the image is already unmapped). The pipeline is therefore stored as
/// `ManuallyDrop<PluginPipeline>`, which is unconditionally drop-glue-free,
/// so no TLS destructor is ever registered for it: `PluginPipeline::drop`
/// never runs, and the image's unload never waits on a pending TLS
/// destructor. Thread affinity is identified by a drop-free, per-thread
/// monotonic token in the same TLS payload. Calling `std::thread::current`
/// from the cdylib is deliberately avoided: Rust's private std copy can
/// otherwise register a pthread-key destructor whose callback also lives in
/// the unloadable image.
///
/// # Generated Symbols
///
/// - `flui_app_build(width, height) -> *mut c_void`: runs pipeline, returns
///   owned `Scene` pointer, or null on a wrong-thread call (see
///   [Thread affinity](#thread-affinity))
/// - `flui_app_drop(ptr)`: drops and frees a `Scene` previously returned by
///   `flui_app_build`, containing any payload destructor panic inside the
///   plugin image
/// - `flui_app_abi_token() -> u64`: plugin-side
///   [`abi_token`](crate::abi_token); the host refuses to load on mismatch
///
/// # Example
///
/// ```rust,ignore
/// use flui_hot_reload::app_plugin;
/// use flui_sdk::view::prelude::*;
///
/// #[derive(Clone)]
/// struct MyApp;
///
/// impl StatelessView for MyApp {
///     fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
///         Center::new().child(Text::new("Hello from hot-reload!"))
///     }
/// }
///
/// impl View for MyApp {
///     fn create_element(self: std::rc::Rc<Self>) -> flui_sdk::view::element::ElementKind {
///         flui_sdk::view::element::ElementKind::stateless(self)
///     }
/// }
///
/// app_plugin!(MyApp);
/// ```
///
/// Requires the `app-plugin` feature on `flui-hot-reload`.
#[cfg(feature = "app-plugin")]
#[macro_export]
macro_rules! app_plugin {
    ($root_view:expr) => {
        /// Monotonic identity of the TLS lane that won the first build call.
        /// This deliberately does not use `std::thread::current`: a Rust
        /// cdylib's private std copy registers a pthread-key destructor in
        /// its own image when that API is first touched, leaving an invalid
        /// callback after `dlclose` on runtimes that unmap immediately.
        static __FLUI_APP_PINNED_THREAD: ::std::sync::OnceLock<u64> = ::std::sync::OnceLock::new();

        /// Per-image source for never-reused TLS lane identities. Zero stays
        /// reserved for an uninitialized lane.
        static __FLUI_APP_NEXT_THREAD_TOKEN: ::std::sync::atomic::AtomicU64 =
            ::std::sync::atomic::AtomicU64::new(1);

        /// The inner pipeline slot type. The compile-time assertion below is
        /// intentionally over the complete `__FluiAppThreadState`, so adding
        /// any future droppable field to the actual TLS payload fails closed.
        type __FluiAppPipelineSlot =
            ::std::option::Option<::std::mem::ManuallyDrop<$crate::PluginPipeline>>;

        /// The complete TLS payload. Both fields are drop-glue-free: the
        /// token is plain data and the pipeline is explicitly leaked on image
        /// unload, matching the macro's documented lifecycle contract.
        struct __FluiAppThreadState {
            token: ::std::cell::Cell<u64>,
            pipeline: ::std::cell::RefCell<__FluiAppPipelineSlot>,
        }

        ::std::thread_local! {
            /// Thread-confined pipeline storage. `PluginPipeline` bundles a
            /// `WidgetsBinding`/`PipelineOwner` pair that the reference
            /// architecture keeps single-threaded; `thread_local!` makes that
            /// the storage's actual shape instead of layering a lock
            /// discipline over a type that never needed to be `Send`. Only
            /// the pinned thread (enforced in `flui_app_build` below) ever
            /// populates this.
            ///
            /// Wrapped in `ManuallyDrop` deliberately: this code is compiled
            /// INTO the plugin image, and a thread-local with real drop glue
            /// registers a TLS destructor tied to that image. `dlclose` on a
            /// DSO with a live TLS destructor registration is exactly the
            /// unload hazard this exists to dodge — glibc defers the actual
            /// unmap until every thread that ever touched the slot has
            /// exited (so a same-path reload can silently keep serving the
            /// OLD mapped code instead of the rebuilt one — this crate's
            /// whole reason to exist), and a runtime that does NOT defer can
            /// instead run the destructor after the image is already
            /// unmapped (use-after-free). `ManuallyDrop` makes
            /// `mem::needs_drop` false for this slot unconditionally (see the
            /// `const` assertion right below), so the standard library never
            /// registers a destructor for it at all — no deferred unload, no
            /// UAF, on any runtime. The leaked pipeline is the macro's "hot
            /// restart: state lost" contract (see "Unload semantics" above).
            static __FLUI_APP_STATE: __FluiAppThreadState = const {
                __FluiAppThreadState {
                    token: ::std::cell::Cell::new(0),
                    pipeline: ::std::cell::RefCell::new(::std::option::Option::None),
                }
            };
        }

        // Compile-time proof the thread-local above truly carries no drop
        // glue — the property the "no TLS destructor in the plugin image"
        // claim above depends on. If a future edit swaps `ManuallyDrop` for
        // something that needs dropping, this fails to compile instead of
        // silently reintroducing the dlclose hazard.
        const _: () = assert!(
            !::std::mem::needs_drop::<__FluiAppThreadState>(),
            "app_plugin!'s complete thread-local state must stay drop-glue-free \
             (wrapped in ManuallyDrop) — a droppable thread-local registers a \
             TLS destructor tied to the plugin image, which dlclose cannot \
             safely unwind past on every runtime"
        );

        /// Build a scene by running the full widget pipeline and return an opaque
        /// pointer to `Box<Scene>`.
        ///
        /// On the first call, mounts the root widget and pins the calling
        /// thread. Subsequent calls from that same thread rebuild dirty
        /// elements and re-layout/repaint as needed. A call from any other
        /// thread is refused — see `app_plugin!`'s "Thread affinity" docs —
        /// and returns null instead of a Scene pointer.
        ///
        /// # Safety
        ///
        /// Keep this plugin image loaded until the allocation and every plugin-backed
        /// payload have been destroyed. Consume a non-null pointer once by passing it
        /// to `flui_app_drop`. Never move the `Scene` into the host or deallocate the
        /// allocation in the host: `Scene` owns internal heap buffers allocated by
        /// this image's allocator. Null owns nothing and `flui_app_drop` accepts it as
        /// a no-op.
        // SAFETY: the plugin contract permits one definition of this symbol family per image.
        #[unsafe(no_mangle)]
        pub extern "C" fn flui_app_build(width: f64, height: f64) -> *mut ::std::ffi::c_void {
            // Every branch, including the `tracing` diagnostics for thread
            // affinity and token exhaustion (a subscriber is user code), runs
            // inside containment so no panic can unwind across `extern "C"`.
            let built = $crate::__private_contain_entry(
                "flui_app_build",
                || -> ::std::option::Option<$crate::Scene> {
                    __FLUI_APP_STATE.with(|state| {
                        let caller = match state.token.get() {
                            0 => {
                                let token = __FLUI_APP_NEXT_THREAD_TOKEN.try_update(
                                    ::std::sync::atomic::Ordering::Relaxed,
                                    ::std::sync::atomic::Ordering::Relaxed,
                                    |next| next.checked_add(1),
                                );
                                let Ok(token) = token else {
                                    $crate::__private_tracing::error!(
                                        "app_plugin! exhausted its per-image thread-token space; \
                                         refusing to build a Scene"
                                    );
                                    return ::std::option::Option::None;
                                };
                                state.token.set(token);
                                token
                            }
                            token => token,
                        };
                        let pinned = *__FLUI_APP_PINNED_THREAD.get_or_init(|| caller);
                        if pinned != caller {
                            $crate::__private_tracing::error!(
                                pinned,
                                caller,
                                "flui_app_build called from a thread other than the one \
                                 that first built this plugin; app_plugin!'s ABI pins to \
                                 the first caller; refusing to build a Scene from a \
                                 foreign thread"
                            );
                            return ::std::option::Option::None;
                        }

                        // The root view's construction, its mount and the frame are
                        // the developer's code; a panic in any of them is contained
                        // here and answered with null. A pipeline the panic left
                        // unmounted mounts again on the next call.
                        let mut slot = state.pipeline.borrow_mut();
                        if slot.is_none() {
                            match $crate::PluginPipeline::mount(
                                $root_view,
                                // The plugin image is a ui_runtime of its own for text: the
                                // host's context cannot cross the dlopen boundary.
                                $crate::__private_text::TextContextHandle::standalone(),
                            ) {
                                ::std::result::Result::Ok(pipeline) => {
                                    *slot = ::std::option::Option::Some(
                                        ::std::mem::ManuallyDrop::new(pipeline),
                                    );
                                }
                                // No seal for the plugin's render owner: the frame is
                                // skipped, and the next build mounts again (ADR-0565 §3). The
                                // slot is let go first: a subscriber of the event is user code.
                                ::std::result::Result::Err(refusal) => {
                                    ::std::mem::drop(slot);
                                    $crate::__private_tracing::error!(
                                        %refusal,
                                        "app_plugin! mounted no pipeline; this frame is \
                                         skipped and the next build mounts again"
                                    );
                                    return ::std::option::Option::None;
                                }
                            }
                        }
                        let pipeline = slot
                            .as_mut()
                            .expect("BUG: the plugin's pipeline slot was filled above");
                        // A frame that produced no scene, a size the host sent
                        // that is not finite or is negative included, still hands
                        // the host a valid pointer: an empty scene, with the
                        // reason reported.
                        ::std::option::Option::Some($crate::__private_draw_frame(
                            pipeline, width, height,
                        ))
                    })
                },
            );
            let ::std::option::Option::Some(::std::option::Option::Some(scene)) = built else {
                return ::std::ptr::null_mut();
            };
            ::std::boxed::Box::into_raw(::std::boxed::Box::new(scene))
                .cast::<::std::ffi::c_void>()
        }

        /// Drop a `Scene` previously returned by `flui_app_build`.
        ///
        /// Any panic inside a scene payload's `Drop` is contained, reported, and
        /// destroyed inside this image rather than unwinding across `extern "C"`.
        ///
        /// # Safety
        ///
        /// A non-null `ptr` must be the uniquely owned, live allocation returned by
        /// this image's `flui_app_build`, with its original initialized scene
        /// still inside. It must not have been moved out, freed, or dropped.
        /// Keep the image loaded through this call and until any retained
        /// plugin-backed payloads are destroyed. Null is a no-op.
        // SAFETY: the plugin contract permits one definition of this symbol family per image.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn flui_app_drop(ptr: *mut ::std::ffi::c_void) {
            if !ptr.is_null() {
                let _ = $crate::__private_contain_entry("flui_app_drop", || {
                    #[expect(unsafe_code, reason = "drops a box this image allocated; the SAFETY comment below states the ownership invariant")]
                    // SAFETY: the caller guarantees this image allocated the still-live box
                    // and transfers its unique ownership here; the null case was excluded.
                    unsafe {
                        drop(::std::boxed::Box::from_raw(ptr.cast::<$crate::Scene>()));
                    }
                });
            }
        }

        /// Plugin-side ABI-compatibility token; the host refuses to load this
        /// library unless it equals the host's own token.
        // SAFETY: the plugin contract permits one definition of this symbol family per image.
        #[unsafe(no_mangle)]
        pub extern "C" fn flui_app_abi_token() -> u64 {
            $crate::abi_token()
        }
    };
}

/// Exercises `app_plugin!`'s generated `flui_app_build` in-process, proving
/// the wrong-thread call takes the guarded branch instead of silently
/// mounting a second, independent pipeline behind the same symbol.
///
/// This expands the real macro once (feature-gated the same way production
/// consumers are), so the `extern "C" fn`s under test are the actual
/// generated ABI, not a hand-written stand-in.
#[cfg(all(test, feature = "app-plugin"))]
mod thread_affinity_tests {
    // The generated `#[unsafe(no_mangle)]` extern "C" fns trip the crate's
    // `unsafe_code` warn-by-default lint the moment the macro is expanded
    // in-crate (as opposed to in a downstream cdylib, where these symbols
    // normally live) — same allowance the macro's own `unsafe {}` bodies
    // already carry elsewhere in this file.
    #![expect(
        unsafe_code,
        reason = "expanding `app_plugin!` in-crate generates `#[unsafe(no_mangle)]` extern fns and `unsafe` blocks"
    )]

    #[derive(Clone)]
    struct ThreadAffinityProbeRoot;

    impl flui_sdk::view::StatelessView for ThreadAffinityProbeRoot {
        fn build(&self, _ctx: &dyn flui_sdk::view::BuildContext) -> impl flui_sdk::view::IntoView {
            flui_sdk::view::ErrorView::new("thread-affinity probe")
        }
    }

    impl flui_sdk::view::View for ThreadAffinityProbeRoot {
        fn create_element(self: std::rc::Rc<Self>) -> flui_sdk::view::element::ElementKind {
            flui_sdk::view::element::ElementKind::stateless(self)
        }
    }

    crate::app_plugin!(ThreadAffinityProbeRoot);

    struct PanicsOnEvent;

    impl tracing::Subscriber for PanicsOnEvent {
        fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}
        fn event(&self, _event: &tracing::Event<'_>) {
            panic!("subscriber panicked on wrong-thread refusal");
        }
        fn enter(&self, _span: &tracing::span::Id) {}
        fn exit(&self, _span: &tracing::span::Id) {}
    }

    #[test]
    fn wrong_thread_call_is_refused_not_silently_mounted() {
        // The first call, from this test's own thread, pins the plugin to
        // it and mounts the pipeline.
        let first = flui_app_build(64.0, 64.0);
        assert!(
            !first.is_null(),
            "the pinning thread's own first call must succeed"
        );
        // SAFETY: this live scene came from this image and has not been moved or consumed.
        unsafe { flui_app_drop(first) };

        // A call from a *different* OS thread must be refused: null, never a
        // second, independently-mounted Scene. (nextest gives this test its
        // own process, so `__FLUI_APP_PINNED_THREAD` starts unset here.)
        let refused = std::thread::spawn(|| flui_app_build(64.0, 64.0).is_null())
            .join()
            .expect("BUG: spawned probe thread must not panic");
        assert!(
            refused,
            "a call from a thread other than the pinning one must return \
             null instead of silently building a second pipeline behind the \
             same symbol"
        );

        // Even when the foreign thread has a panicking `tracing` subscriber
        // installed, the wrong-thread diagnostic stays contained inside the
        // `extern "C"` entry and answers null instead of aborting.
        let contained = std::thread::spawn(|| {
            tracing::subscriber::with_default(PanicsOnEvent, || {
                flui_app_build(64.0, 64.0).is_null()
            })
        })
        .join()
        .expect("BUG: wrong-thread subscriber panic must be contained inside flui_app_build");
        assert!(
            contained,
            "a panicking subscriber on a foreign-thread refusal still answers null"
        );

        // The pinned thread keeps working after a foreign-thread call was
        // refused — the guard doesn't wedge the legitimate caller.
        let second = flui_app_build(64.0, 64.0);
        assert!(
            !second.is_null(),
            "the pinning thread must keep working after a foreign-thread \
             call was refused"
        );
        // SAFETY: this live scene came from this image and has not been moved or consumed.
        unsafe { flui_app_drop(second) };
    }
}
