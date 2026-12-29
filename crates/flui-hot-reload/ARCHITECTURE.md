# Hot-reload plugin boundary

Hot reload is a development-only Rust payload ABI. Host and plugin builds must
agree on layout through the existing ABI-token handshake and keep the plugin
image mapped while plugin-backed values remain alive. This is not a stable C
representation of a scene.

## Mapping decisions

### Typed scene factories and explicit ownership transfer

The plugin macros export fixed C symbol families once per image. Factories return
the canonical `Scene`, which the package re-exports from `flui_sdk::hooks`. Macro
expansions resolve it through `$crate`, so application authors can invoke either
macro through `flui_hot_reload` or a renamed dependency. No consumer
layer dependency is necessary.

Every returned allocation has one ownership path:

- Keep the initialized `Scene` in its plugin-allocated `Box<Scene>`, read it
  in place through `PluginScene`'s `Deref<Target = Scene>`, and call that
  image's `flui_scene_drop` or `flui_app_drop` once when `PluginScene` drops.

Moving `Scene` into the host with `ptr::read` and freeing only the outer box in
the plugin is unsound across separate `cdylib` allocators: `Scene` owns
`SceneVersion` tables and `Arc<BoundaryContent>` buffers allocated in the
plugin image's heap, which a host-side `Drop` would deallocate through the
host's allocator. Running `flui_scene_drop` or `flui_app_drop` inside the
plugin image executes both `Scene`'s drop glue and every inner and outer
deallocation against the allocator that produced them, under panic containment
so a payload destructor panic cannot unwind across `extern "C"`. Null is a
no-op.

Keep the image loaded until both its allocation and every retained plugin-backed
payload have been destroyed. Destroying the allocation alone does not discharge
this obligation if a caller cloned an `Arc` payload out of the borrowed scene.

This follows Rust's ownership rules:
[`Box::from_raw`](https://doc.rust-lang.org/std/boxed/struct.Box.html#method.from_raw)
requires the original allocation layout and the allocator that produced it. The
[Rust Edition Guide on unsafe attributes](https://doc.rust-lang.org/edition-guide/rust-2024/unsafe-attributes.html)
explains why symbol uniqueness is an explicit plugin-image obligation.

External consumer tests (`tests/facade_consumer.rs`) reject an incorrectly typed
factory and each safe teardown call separately. `tests/scene_ownership.rs`
executes `flui_scene_drop` and `flui_app_drop` with counted and panicking
destructors and checks null handling, and
`examples/hot_reload_lifecycle_fixture` verifies zero host-allocator traffic
across a real `cdylib` scene build and drop. These tests do not establish
arbitrary cross-compiler layout compatibility or make unloading live
plugin-backed values safe.

### The host drives reload through a hook it does not name

`flui-app` has no edge to this crate (ADR-0311 §6). The crate implements
a hook of each kind in `flui_sdk::view::dev_reload`, which an application installs
with `AppConfig::dev_reload` or `AppConfig::dev_scene`. Both sit behind the `host-hook` feature, which
only compiles the hooks: `flui-sdk` is a normal dependency of every build (ADR-0311 §6), so
a scene plugin on the default features links the SDK but builds no hook. The
modules are also compiled under `cfg(test)`, so their unit tests run without
the feature:

- `ImageReloadHook` (`src/image/hook.rs`), a `DevReloadHook`, maps each image the `BuildManifest`
  (`src/manifest.rs`) names and reports `Loaded` with the version it names;
  its section below states the rest.
- `ScenePluginHook` (`src/hook.rs`), a `DevSceneHook`, owns the `HotReloadDriver`. `scene_frame` builds the frame's
  scene and lends it to the host's renderer; the scene borrows the driver and
  is dropped before the call returns. The unsafe `scene_frame` caller must
  additionally guarantee the renderer retains no cloned image-dependent
  payload; a borrowed scene alone cannot ensure this.

The host applies each version once to every UI runtime, not to whichever UI runtime
polled first. Pinned by `app/hot_reload/tests.rs` in `flui-app`, which drives the
version record this package reports into.

### The plugin image is a UI runtime of its own for text

`PluginPipeline::mount` takes the `TextContextHandle` its pipeline measures
through (ADR-0416 §3), and `app_plugin!` passes
`TextContextHandle::standalone()`: a context over the plugin image's own font
collection, holding the bundled faces. It does not take the host UI runtime's
context. The plugin is a `dlopen`ed image the host reaches only through
`flui_app_build(width, height)`, which has no parameter that could carry the
host's handle, and `abi_token` covers only `Scene`'s layout,
so nothing would check that the two images agree on `TextContext`'s layout if
one were passed.

The cost: a face the host app registers does not reach the plugin's text.
Carrying the font bytes across the FFI into the plugin's collection is a
follow-up; ADR-0394 §7 keeps the scene plugin.

Pinned by `a_plugin_pipeline_measures_through_the_context_it_is_given`
(`tests/plugin_pipeline_text.rs`, under `app-plugin`).

### The plugin root lays out at each frame's surface size

`PluginPipeline::draw_frame(size)` sets tight root constraints to the size the
host passes to that `flui_app_build` call before it runs the frame, as the host
UI runtime does at its window's size every frame. Constraints set once at mount
would keep the first size after the host's surface is resized. Pinned by
`a_plugin_pipeline_lays_out_at_the_size_of_each_frame`
(`tests/plugin_pipeline_layout.rs`, under `app-plugin`).

A size that is not finite or is negative crosses the ABI as two `f64`s, so
`draw_frame` refuses it with `PluginFrameError::InvalidSize` before anything is
built, and `flui_app_build` hands the host an empty scene with the reason
reported. Pinned by
`a_frame_at_an_invalid_size_is_refused_before_anything_is_built`
(`crates/flui-sdk/src/hooks/plugin_pipeline.rs`).

### Polling an image does not construct a scene

`HotReloadDriver::poll` returns whether an image was loaded or replaced. It
never calls a scene build entry point. Constructing a scene remains the
separate `build_scene` operation, which returns a `PluginScene<'_>` that
borrows the driver: `poll`, which may unload the image, does not compile while
a scene lives. What a borrow cannot hold is a clone of a scene payload
(`Arc<dyn Any>`, `Arc<dyn Fn>`) taken through it, so `build_scene` stays
`unsafe` with that one obligation, the same one `DevSceneHook::scene_frame`
states. The hook polls, builds once, lends the scene to the renderer and
retires it before returning; a reload builds no scene of its own. The driver
and host hook boundaries follow ADR-0108. The consumer test
`polling_an_unavailable_plugin_reports_no_change` pins the polling result type
and retries an unavailable image without constructing a scene.

Unix loading preserves native path bytes rather than requiring UTF-8. Symbol
names remain UTF-8 C strings, a separate API input. The Linux GNU consumer test `a_native_byte_library_path_can_be_loaded` opens
an already-loaded libc image through a non-UTF-8 symlink and resolves its
`malloc` symbol. It needs no compiled plugin fixture. Unix native-byte loading has not
been executed on the current Windows development host.

### Reload detection retains native timestamp precision

A loaded scene plugin and the idle artifact watcher compare the same native
`Option<SystemTime>` metadata revision. Whole-second truncation
would miss two replacements of the same artifact path within one second.
Missing metadata is a distinct unavailable revision; recreation changes it
again. Resolved paths still participate in the watcher's identity, so staged
content-addressed filenames remain distinguishable even with equal timestamps.
`dynlib::file_revision` reads that timestamp for the loader and the watcher alike.
`same_path_subsecond_revisions_and_recreation_are_detected` uses actual
`FileTimes` updates within one second, then deletion and recreation. The existing
`an_artifact_change_wakes_the_host` additionally pins watcher delivery.
The test reads the revision without loading an image; loader and watcher
share its native timestamp detector. It does not reconstruct the stamp predicate.

A driver that failed to load an artifact remembers it by that stamp
(`dynlib::LoadRefusal`) and opens the same unchanged file again only after
`LoadRefusal::RETRY`, one second, rather than on every 50 ms read: a broken
build is not reopened twenty times a second on the owner thread, and a failure
outside the bytes (a scanner holding the file, a descriptor limit) still clears
without a rebuild (`a_refused_artifact_is_reopened_once_it_changes_or_after_a_wait`).

### Plugin image font identities reset until rendering succeeds

A plugin image can issue the same font blob IDs as its predecessor for different
font bytes. `ScenePluginHook` requests a fresh renderer font namespace on its
first scene and after every successful image replacement. The request remains
pending until the callback returns true; false or unwind does not acknowledge
it, and an unchanged-image poll cannot erase it. Replacing the entire hook also
starts pending. The callback receives the request alongside its scene borrow.

`scene_frame_reset_recovery_matrix` pins first/replacement success, refusal,
panic and the next render. Its private seam invokes the production image-update
and callback-dispatch methods with a borrowed empty scene because installing a
real replacement DSO is not needed to test acknowledgement chronology. It
asserts callback flags and results, not internal fields or a copied predicate.

### An image of the application stays mapped, and knows its code's addresses

`ImageReloadHook` loads the images ADR-0394 §1 builds the application's library as. Each
`BuildManifest` the tool writes at the hook's manifest path maps one image (`image::MappedImage`):
the hook resolves the two symbols `#[flui::main]` exports in it (`image::ENTRY_SYMBOL`, run at
each restart, and `image::ADOPTERS_SYMBOL`, the image's adopter table), reads the executable
ranges the platform loader mapped for it (`image/code_range.rs`: an ELF object's through
`dl_iterate_phdr`, a Mach-O image's and a PE module's from the headers mapped with it, read while
the hook still holds the image open; another host maps no image, `LoadError::Unmapped`, so the tool
restarts the process instead) and then forgets the library, since an element, a closure or a
vtable an image made may run its code until the process exits (ADR-0111). The adopter table is
read only once the library can no longer close, so a panic in it unwinds through mapped code.

The hook stays on the thread of the loop that built it, so a mapped image is plain data behind an
`Rc`, and the `ImageCode` it lends a build owner (`image::LentImage`) holds that image and the
images mapped up to it: an address in that image is current, one in an earlier image is behind,
and one in no image it knows is current, both the development dylib's, which no reload replaces,
and an image mapped after it, whose code is newer. The watcher compares the image the manifest
names, which `flui run` names by its content, with the manifest's revision, so two builds staged
within one tick of the file system's clock still wake the host. Each poll reads the manifest
again when the watcher flagged it, when its revision changed since the last read, which finds a
manifest replaced while no watcher runs, or when the image it names is not mapped yet: a refused
image is tried again after a second (`LoadRefusal`). A launcher runs the first image's entry before
the loop attaches the hook (`flui_app::__entry::launch`), so `run_entry` with no image mapped maps
the one the manifest names first. Pinned by
`each_manifest_maps_an_image_whose_code_its_build_owner_tells_apart` and
`a_launchers_entry_maps_the_first_image_before_the_attach`.

### A panic in the developer's code stays in the plugin image

Every entry a plugin macro generates is `extern "C"`, and a panic cannot
unwind out of one: it aborts the process, the host's included. Each entry that
runs the developer's code (`flui_scene_build`, and `flui_app_build` with the
root view's construction, its mount and its frame) runs it through one guard,
`entry::contain`. The guard keeps the panic in the image, writes its text to
stderr or logcat (the host's subscriber is not reachable from the image), and
destroys the payload there, where its vtable lives. The entry answers null,
which the host treats as a skipped frame for both families. An `app_plugin!`
pipeline that a panic left unmounted mounts again on the next build.

A render object whose paint panics does not reach the guard: the pipeline fills
its box and presents the frame (ADR-0478). The frame `app_plugin!` draws takes
the pipeline's paint panics after each attempt and writes each to the same
stderr or logcat, once per failure streak
(`the_plugin_entry_frame_takes_its_paint_panics`).

`a_panicking_scene_function_answers_null_and_the_next_build_works` (an
in-process expansion), `a_panicking_app_root_skips_the_frame_and_the_next_build_mounts`
(the cargo-built fixture) and `a_scene_plugin_answering_null_skips_the_frame`
(a `rustc`-built fixture) pin it.

### A refused library says why, once per build

`DynLib::open` and `ScenePlugin::load` answer `Result<_, LoadError>`, as an
image the hook maps does. `LoadError::Open` carries the platform loader's own
text (`dlerror`, or the Windows error message), and the other variants name the
missing symbol, both ABI tokens, or a host that maps no image. The drivers load
through `LoadRefusal`, which logs a refusal once per artifact revision, a file
not built yet at `debug` and any other at `warn`, and stays quiet on the
retries of the same revision. Pinned by `a_refused_library_says_why` and
`a_refused_artifact_is_reopened_once_it_changes_or_after_a_wait`.
