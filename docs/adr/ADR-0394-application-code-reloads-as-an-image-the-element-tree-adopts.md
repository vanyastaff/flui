# ADR-0394: Application code reloads as an image the element tree adopts

- **Status:** Accepted (2026-11-30)
- **Date:** 2026-11-23
- **Revised:** 2026-12-25: a build with `flui-app`'s `testing` feature alone no longer exports the image's symbols
  from `#[flui::main]` (§1), since an application's own tests turn that feature on
- **Supersedes:** [ADR-0311](ADR-0311-development-reload-is-a-hook-the-application-installs.md)
  §7's exit only: images replace the worker path, not a code patcher (§7)
- **Related:** [ADR-0393](ADR-0393-a-development-reload-applies-one-of-three-tiers-chosen-from-the-shape-of-the-edit.md)
  (the tiers, the version a hook reports and what a restart does);
  [ADR-0311](ADR-0311-development-reload-is-a-hook-the-application-installs.md) (the hook, and §7's
  exit of the worker path, which this record is);
  [ADR-0096](ADR-0096-dev-build-dynamic-linking.md) (the development dylib an image links);
  [ADR-0326](ADR-0326-one-entry-starts-an-application-on-every-platform.md) (the entry, which
  gains a second export in a development build);
  [ADR-0094](ADR-0094-hot-reload-through-subsecond.md) (the rejected patcher, option 2 here);
  [ADR-0111](ADR-0111-worker-image-lifetime.md) (an admitted image stays mapped);
  [ADR-0245](ADR-0245-a-view-handed-back-unchanged-is-not-built-again.md) (an element shares its
  view); [ADR-0097](ADR-0097-no-process-global-state-gate.md) (process-global state)
- **Sources:** `DioxusLabs/dioxus@cb27832398e8a3fa30a0fc8d6917c6d8a86fa71a`
  [packages/cli/src/build/patch.rs:1036-1046](https://github.com/DioxusLabs/dioxus/blob/cb27832398e8a3fa30a0fc8d6917c6d8a86fa71a/packages/cli/src/build/patch.rs#L1036-L1046)
  (the Windows x64 stub of option 2); `flutter/flutter@3.50.1` (`ae9b586f34`)
  `packages/flutter/lib/src/widgets/framework.dart:3772` (`Element.reassemble`)

## Context and problem statement

Without images, a reload that keeps `State` needs a project of three crates: a host that owns the
element tree, a worker `cdylib` that holds the `build` functions and a crate of the types both
name ([`docs/hot-reload.md`](../hot-reload.md)). ADR-0311 §7 names a code
patcher as the exit of that path and Subsecond as its candidate; ADR-0094 records why Subsecond is
declined. What bears on a replacement:

| Fact | Evidence |
|---|---|
| The worker links its own copy of the framework: 27 MB, 0.64 s of a 0.92–1.04 s rebuild | run of 2026-11-23, generated hot-reload project, Linux x86_64, 4 cores |
| Every user method is reached through an object the tree owns: an `Element<V, A, B>`, generic over the view type, boxed behind an `ElementBase` sub-trait in `ElementKind`. A render view's element holds a `RenderId`, and the boxed render object lives in the render tree | `crates/flui-view/src/element/typed_element.rs`, `crates/flui-view/src/element/kind.rs` |
| A view makes its element in `View::create_element(self: Rc<Self>) -> ElementKind`, which the `StatelessView` and `StatefulView` derives and the `impl_*_view!` macros write | `crates/flui-view/src/view/view.rs`, `crates/flui-macros/src/lib.rs` |
| `#[flui::main]` already writes a second entry where a platform needs one: Android's `android_main`, which hands its `AndroidApp` to the run the function starts | `crates/flui-macros/src/entry.rs`; `hand_android_entry` in `crates/flui-app/src/app/runner/mod.rs` |
| A route keeps the closure that builds its page, and an element handed the view it already holds is not updated | `page_builder` in `crates/flui-widgets/src/navigator/page_route.rs`; ADR-0245 |
| An element built by one build of a crate, handed to a second build of the same crate loaded beside it and coerced there to its trait object again, keeps its allocation and its state and runs the second build's methods; loading and the hand-over took 42 µs | run of 2026-11-23, rustc 1.100.0, Linux x86_64: two `cdylib` builds of one crate against a `dylib` holding the traits |
| In that run a closure that captures another type has another `TypeId`; an `async` block that keeps more across an `.await` keeps its `TypeId` and changes size | the same run |
| An exported function can be named from its type's path, `concat!("…", module_path!(), "::", stringify!(T))`, which equals a prefix and `std::any::type_name::<T>()` for a type declared in a module | run of 2026-11-23, rustc 1.100.0 |
| Subsecond's Windows x64 stub still clobbers RAX; its linker is part of the `dx` tool and is not published apart from it | Sources; ADR-0094 |

How does a one-crate application load new code into a running process and keep its `State`?

## Decision drivers

- A project from `flui create` reloads with `State` kept, as any Flutter project does; a project
  shape, a feature or a line of `main` is not the price.
- An author writes widgets as before, and the entry runs when Flutter's `main` runs.
- The memory of an element and its `State` is not copied, serialised or migrated.
- New code does not read a value an older build laid out differently (ADR-0393).
- Code that an edit replaced and that may still run is named: by the process where it can see it
  (an element), by the tool from the edit where it cannot (a closure and what it calls), and the
  case neither sees is stated as a limit.
- One copy of the framework and of every dependency serves every image (ADR-0096).
- The mechanism is stable Rust, cargo and the platform's loader: no assembly, no object-file
  rewriting, no tool the project does not build.
- A built application carries no loader (ADR-0311 §6).

## Considered options

1. Keep the three-crate worker.
2. Subsecond: a patch linked against the running binary's addresses, calls routed through a jump
   table.
3. The application's code is an image linked against the development dylib, and the tree adopts
   its elements into each new image.
4. Keep the process restart and carry `State` across it by serialising it.

## Decision

Chosen option: 3.

§1. **The application's code is an image, started by a launcher the tool writes.**

- The *reloadable crates* are the application's library crate and the workspace members it
  depends on by path. `flui run` builds the library target as a `cdylib`
  (`cargo rustc --lib --crate-type cdylib`) against the development dylib, in the tool's own
  build (ADR-0096 §3). That file is the *image*. Only the library's own compile takes
  `--cfg flui_dev_image`, `--extern flui_dev_dylib=<the dylib>` and `-C prefer-dynamic`, and
  `#[flui::main]` names the dylib under that `cfg` (`flui-app`'s `__image_links!`), since rustc
  links no `--extern` crate the source does not name; the build also searches one directory of
  links to the dylib's units, gathered in the run's staging directory each time the dylib is built,
  since cargo gives a build the directories of its own dependencies alone, and one search path per
  unit passes Windows' limit on a command line. The tool stages the image under a
  content-addressed name and writes beside it a manifest that names
  the staged file and the `CodeVersion` the tool gave the build (ADR-0393 §2), in one atomic
  replacement. The staging directory belongs to one process: the next process gets its own.
- Between two builds of the dylib, an edit of the library's sources builds the image without
  cargo, which would check the fingerprint of every unit of the image's graph (several hundred on
  the facade) and find each fresh before rustc starts. The image's build through cargo names
  `flui` its `RUSTC_WRAPPER`, which runs each compile cargo hands it and records the one that
  takes `--cfg flui_dev_image`: its program, its arguments (an argument file's in its place, since
  cargo deletes the file), its working directory and its environment, without cargo's jobserver.
  The edit runs that command again under the lock cargo takes on the same output directory and
  stages the file rustc reports. Every other build goes through cargo and records the next: the
  start, a restart, an edit outside the sources (which builds the dylib again, and the record goes
  with the dylib it was made against), and an edit whose recorded compile cannot run (the lock
  held, the program gone). A package with a build script, whose compile cargo gives `OUT_DIR`,
  and a project whose author names a rustc wrapper (`RUSTC_WRAPPER`, `build.rustc-wrapper`),
  which this one would replace, build every image through cargo.
- The process is the launcher of ADR-0096 §3. Its `main` passes the reload package's
  `ImageReloadHook`, reading the manifest its argument names, to `flui::app::__entry::launch`,
  which loads the first image, runs its entry, and starts the event loop with the hook
  installed. The application's manifest, its `main.rs` and its features do not change, and the
  application does not depend on the reload package.
- Under `cfg(flui_dev_reload)`, on the hosts that load images
  (Linux, macOS, Windows), `#[flui::main]` writes the image's two exports beside the author's
  function, as it writes `android_main` on Android, through `flui-app`'s `image_exports!`, so the
  cfg is evaluated in `flui-app` alone. `flui_image_entry` runs the author's function for the
  loader, and `flui_image_adopters` returns the image's adopter table (§2). The entry's
  `Application::run` hands the application to the loop's hand-over (ADR-0393 §4 step 2), which
  the launcher opens for the first image as a restart opens it; with no hand-over open the entry
  runs nothing, since `run` would start a second loop. A failure the author's function returns
  is logged, except the refusal of the application it handed over, which the restart reports as
  its own failure. The exports are `#[unsafe(no_mangle)]` under `#[allow(unsafe_code)]`, so
  under the cfg a crate that forbids `unsafe_code` refuses them, as it refuses §2's entries.
- The entry runs when the application is composed: at the start and at each restart (ADR-0393
  §4), where `DevReloadHook::run_entry` runs the entry of the image now loaded. It does not run
  on a reassemble.
- The hook reports `Loaded(version)` once the image named by a new manifest is mapped. An image
  the loader cannot map is logged and tried again after a second, and the hook reports
  `Unchanged`. A tool that watches the application's outcomes (an agent or the build overlay)
  hears none for its version and applies a process restart; one that watches none reports the
  reload as applied.

§2. **The tree adopts its elements into the image of its version.** One primitive in
`flui_view::reload`, compiled only under `cfg(flui_dev_reload)`, which the tool passes to every
crate its own build compiles for the target (ADR-0096 §3) and to no other, or with `flui-view`'s
`testing` feature, whose tests adopt within one image. The cfg is evaluated in `flui-view` alone: the
derives and macros write `adopt_element` through a macro of `flui-view` that expands to nothing
without it, so an application's crate names no cfg of its own:

```rust
/// Take an element an earlier image built and return it behind this image's vtable.
/// Monomorphized in the image that calls it, which is what moves the element.
pub fn adopt<E: Adoptable>(element: ElementKind) -> Adoption;

/// The element types the derives and the `impl_*_view!` macros mount, each with the `ElementKind`
/// variant its family is stored in. Sealed.
pub trait Adoptable: ElementBase + Sized + Sealed { /* fn into_kind(self: Box<Self>) -> ElementKind */ }

#[non_exhaustive]
pub enum Adoption {
    /// The same allocation, behind the calling image's vtable.
    Adopted(ElementKind),
    /// Not an `E`: handed back untouched.
    NotThis(ElementKind),
    /// An `E` by `TypeId` whose size or alignment differs: handed back untouched.
    Refused(ElementKind),
}

pub trait View {
    /// Adopt the element an earlier image built for this view type. The default hands it back
    /// as `NotThis`.
    fn adopt_element(&self, element: ElementKind) -> Adoption {
        Adoption::NotThis(element)
    }
}
```

New code reaches an element in two ways, and both end in `adopt`:

- **By the element's type.** For every concrete view type they implement, the derives and the
  `impl_*_view!` macros write, under that `cfg`, an entry in the image's *adopter table*: the
  view type's `type_name`, as the image states it, and `adopt` of the element it mounts. The
  entries are statics in one link section of the image (`flui_adopters`: ELF and Mach-O, and
  `.flui_ad$m` on Windows, between bounds of the image's own), which the image's entry reads
  through `__adopter_table!` and hands its loader; the loader resolves an element's view type
  name in the table of the UI runtime's version (`AdopterTable`). The name only finds the
  adopter: its own `TypeId` check decides. A name two entries state is refused rather than one
  picked, since `type_name` is not promised to be unique, and so raises a restart. The section is
  the image's alone, so two types of one name in two functions never collide at the link, and
  no symbol is exported per type. A derive on a generic type writes no entry, and a macro names
  one instance; the web and Android write and read nothing, and no build without the cfg carries
  the section.
- **By the view its parent hands it.** The same derives and macros write `adopt_element` beside
  `create_element`. It serves a generic view type, whose instances have no entry, and an
  element whose type the table does not name.

An element is *behind* when its code is not in the image of its UI runtime's version: each
element answers an address inside the code that implements it, and the loader knows each image's
address range. The *version of a UI runtime* is the one ADR-0393 §3's record holds for it, the
version it was composed from or last reassembled to, never merely the one the hook last loaded.
The loader lends the build owner both answers for one version through the hook:

```rust
pub trait DevReloadHook {
    /// The code of the image built as `version`, if this hook loaded it. The default is `None`.
    fn image_code(&self, version: CodeVersion) -> Option<Rc<dyn ImageCode>> { None }
}

/// What a loader lends the build owner of one UI runtime, for the image of its version.
pub trait ImageCode {
    /// Whether an element whose code is at `code` runs the code of this version: true for an
    /// address in this image and for one in no image the loader mapped (the development dylib's),
    /// false for one in an earlier image.
    fn is_current(&self, code: CodeAddress) -> bool;
    /// The adopter this image's table holds for the view type named `view`.
    fn adopter(&self, view: &'static str) -> Option<Adopter>;
}
```

The loop asks for the runtime's version at its reassemble, and the runtime's build owner keeps the
answer for the reassemble and for each frame of that runtime after it, until the next reassemble
to a version, so an element is only ever adopted into an image whose layout its
memory has (ADR-0393 §3: a reassemble keeps the layout). A reassemble to a version the hook lends
no image for keeps none, since the one kept is an earlier version's, and so adopts nothing and names
nothing behind; a presentation installed
later keeps the image the others keep (`ReassembleImage`: `Lent`, `Without`, or `Kept` for a
reassemble the UI runtime ran on its own command). The answer is a handle of its own rather
than a borrow of the hook, so the hook is not lent while the tree runs code it does not own: a
panic there would disable the hook. `CodeAddress`, `ImageCode` and `Adopter` are types of
`flui_view::dev_reload`, outside the cfg, so the signatures of the runtime and the host carry
none; an element answers its address, and the walk adopts, only under it. The reassemble returns
what it left (`Adoptions`: the view types still behind, and the first refused).

- In a reassemble the walk that marks every element dirty adopts each element that is behind, by
  its type, before any element rebuilds. An element still behind is adopted by its parent's view
  when the parent hands it one of the current image.
- After the pass the same two ways apply to any element found behind when it is updated or
  rebuilt: one a retained closure of an earlier image built, a kept-alive or lazily built child,
  a presentation that builds later.
- The adopt of a render view's element also adopts its render object: the box is taken out of
  its node of the render tree, coerced in the adopting image and put back, and so is a parent
  data box of an application's type.
- `Refused` raises the reassemble to a restart. The refused element is not updated, so until the
  restart each element runs code that matches its memory.
- The elements still behind when the frame ends are named by view type in the outcome.

This record extends ADR-0393 §3 as that record allows:

```rust
// ReloadOutcome::Reassembled gains
behind: &'a [&'static str],
// ReloadOutcome::Restarted gains
raised: Option<RaiseReason>,

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RaiseReason {
    /// The adopt of an element of this view type returned `Refused`.
    ElementRefused { view: &'static str },
}
```

The restart the loop owes carries one more field, the *owed raise*: the reason a reassemble
raised. A UI runtime that raises still records the revision it reassembled to, so it does not
reassemble again; the loop restarts to `loaded` at the end of that turn, as it restarts for a
changed layout, and carries the reason in `Restarted`. The owner turn takes the due restart whole,
its reason with it, so a raise while that restart waits for its install is the next restart's. A
version the hook reports before the restart runs replaces the target, not the reason. A host that
cannot restart in the process (iOS until its runner does) logs the refusal instead, and the
refused element runs the code that matches its memory until the application is restarted.

A hand-written `View` that takes neither a derive nor a macro keeps the default: its elements
stay behind and the report names the type. A framework crate's generic view that mounts a
family's element writes the `adopt_element` the macros write, since that element is compiled
in the image of its type arguments, and `BoxedView` adopts as the view it boxes.

§3. **What guards the adopted memory**, in order:

1. The loop reassembles only to a version whose `layout` equals the one its trees were composed
   from, the tool gives a build a new layout whenever a reloadable crate's shape changed
   (ADR-0393 §2 and §3), and an element is adopted only into the image of its UI runtime's
   version (§2). The loader compares nothing.
2. `adopt` refuses a different `TypeId`: another generic argument, and a closure whose captured
   types changed.
3. `adopt` refuses an element whose size or alignment, read through the vtable it arrives with,
   differs from the type's in the adopting image.

What they do not cover: a type that a macro invocation inside a body declares from tokens holding
no item keyword (ADR-0393 §2), when an edit changes its fields without changing its size. An
edit to an `async` body is in the shape, so a future held unboxed never meets new code that reads
its interior differently.

`adopt` is safe code: it compares the `TypeId` and the size and alignment through the vtable the
element arrives with, then moves the allocation with `Box<dyn Any>::downcast`. What could break
memory is the premise the guards above hold, that an allocation of an earlier image is an `E` of
this one, and that premise lives across two images `dlopen` mapped. Miri runs one image and maps
none, so it checks only std's downcast here. Across two images the live counter scenario reaches
it for a body edit, and the size guard for an edit that makes a type a body declares larger
("Confirmation").

§4. **What keeps running the code that made it, and how the report names it.**

- An element that could not be adopted is in `behind`, and the tool prints its view type and
  offers a restart. This is what the process observed, so it covers a hand-written `View`, a
  generic view a retained closure builds and a cached view of a generic type. The outcome is the
  application's: the loop's record (ADR-0393 §3), which knows every UI runtime, gathers what each
  one's frame left behind after it reassembled to the version and reports the version once, naming
  each view type once, when no UI runtime will add to it: every one that ran an earlier revision
  reported it, closed, or will reassemble to a later version instead. The process owns this
  rather than the tool, which would have to learn how many windows reassemble and when one closes.
  A window whose UI runtime gets no turn (its platform sends a hidden window no wake) holds the
  outcome until `flui run`'s deadline, which then restarts the process, as it would for that
  window alone. A UI runtime whose walk of what is behind panicked never reports its version, so
  that version is reported by no one, whether that UI runtime then reassembles again, closes or
  is built anew by a restart.
- A closure, listener, timer or future registered in `create_state` or `init_state` keeps the code
  of the image that made it, which stays mapped (ADR-0111), and so does the body of a closure a
  `State` retains, such as a route's page builder. Flutter gives such a closure the new code and,
  like this, does not run `initState` again. The process cannot see them, so the tool names them
  from the edit. It follows calls, and functions passed as values, by name from every closure,
  `async` block and function value written in a `create_state`, an `init_state` or the entry, and
  from every one a method hands to a field of `self`, through the reloadable crates:
  a path to every function of its name, a method call to every method of that name, a call it
  cannot resolve (through a function pointer or a trait object) to every changed body. A
  reassemble whose changed bodies include one it reached, or one of those functions themselves,
  says that the edit applies on a restart, names the bodies and offers the restart.
- A trait object of reloadable code that a kept value holds (an `Rc<dyn Model>` in a `State`)
  keeps the vtable of the image that made it. Neither the process nor the tool sees which, so it
  is the limit this mechanism states (Consequences).
- The tool counts the images a process has loaded and applies a process restart with the edit
  after the two hundredth, saying why.

§5. **Statics of a reloadable crate belong to an image.** A `static` or `thread_local!` of a
reloadable crate starts over in every image. The tool warns once, naming each, when a reloadable
crate declares one. Every other crate is in the development dylib, in one copy (ADR-0096 §3).

§6. **Hosts.** A host loads an image where the tool can build the dylib and the launcher for its
target and put each image where the process can map it: the desktops, and the iOS Simulator once
the tool copies images into the application's container. Android keeps the scene plugin and a
process restart for widget code, and the web has no loader. Which hosts do so is
`crates/flui-native/platform-parity.toml`, a row per host added by the change that builds it.

§7. **This mechanism is the exit ADR-0311 §7 names: it deletes the worker path.** The worker
template and its three-crate project, the `hot_reload_counter` example, `WorkerReloadDriver`,
`WorkerReloadHook`, `hot_reload_worker!` and the `WORKER_BUILDS` registry, `DevReloadHook`'s
`reassemble_requested`, which only a worker's rebuild request answered, the worker half of the
`hot_reload_lifecycle_fixture` example, `flui run`'s host/worker projects (`[hot_reload]` in
`flui.toml`), and the debt entries ADR-0311 §7 lists for them all go, and `docs/hot-reload.md`
teaches images. Nothing waits on another host for it: no host but the desktops ran the worker
path under `flui run`, which launches an application on the iOS Simulator once, without reload.
The scene plugin stays, with `app_plugin!`, the statics it emits and the
`hot_reload_lifecycle_fixture` example that loads it.

### Consequences

- Good, because `flui create` gives a project that reloads with `State` kept, with nothing in it
  that exists for reload.
- Good, because an adopted element's every method moves to the new code at once (`build`,
  `update`, `dispose`, `did_update_view`); a jump table reached 6 of 33 build calls in ADR-0094's
  spike.
- Good, because the entry runs when Flutter's `main` runs.
- Good, because the link of an image is small: nothing but the reloadable crates is in it.
- Good, because nothing here is outside stable Rust, cargo and `dlopen`/`LoadLibrary`.
- Bad, because code a kept value captured does not move: a closure made in `create_state`, in
  `init_state` or in a handler keeps its body until a restart, where Flutter replaces it. A jump
  table has the same limit for a call no hook wraps.
- Bad, because an element of a generic or hand-written view type that no current parent hands a
  view stays behind until a restart.
- Bad, because the case §3 names is unguarded.
- Bad, because a trait object of reloadable code a kept value holds keeps its old vtable and
  nothing names it, and because the tool's call-following also names bodies that run new code.
- Bad, because statements after `run` in the entry execute when the application is handed over,
  not when the loop ends.
- Bad, because each reload maps one more image, up to §4's bound.
- Bad, because it rests on ADR-0096, with its Windows export budget.
- Neutral, because the web gains nothing from it.

### Confirmation

Each decision and what holds it. A test of one image builds elements and asks the reassemble to
adopt them into the image the process already runs. Across two images, the live counter scenario
of the first row runs on the Linux, macOS and Windows legs. It reaches:
- adoption by type of a `build`;
- a render object of the application's own, adopted with its element;
- the size guard of §3, through a view a macro declares in a body (an edit placed among the
  bodies) whose state the edit makes larger;
- a restart.

Across two images it does not observe adoption by the parent's view after the pass (the outcome
names no view behind whether or not an element went that way), parent data reboxed, a render
object refused by its size, the inherited, animated, proxy and stateful-render families, a key's
retake, or an image `Kept` or `Without`: those are held within one image, by the rows that say so.

| Decision | Held by |
|---|---|
| A `flui create` project reloads with `State` kept, end to end | `flui-cli`: `an_edited_counter_keeps_its_count_across_two_images`, on the Linux, macOS and Windows legs of `nightly-platforms.yml` (a counter with a render object of its own, Increment pressed, two edits of its label saved: each built by the recorded compile and reported as a reassemble that names no view behind, and the new label shown with the count kept; an edit of the size its render object lays out at, reported as a reassemble that names no view behind, and the node shown at the new size with the count kept; an edit that doubles the state of a view a macro declares in a body, reported as a reassemble that names it behind, and the application restarted with the count at 0; then a field added to its state, reported as a restart, and the new label shown with the count at 0) |
| §2 a render object, across two images | `flui-cli`: `an_edited_counter_keeps_its_count_across_two_images` (the swatch's render object lays out at the size of the second image's code, with no view behind) |
| §1 the entry runs at the start and at a restart only, across two images | `flui-cli`: `an_edited_counter_keeps_its_count_across_two_images` (the three reassembles that name no view behind keep the count, so none ran the entry; each of the two restarts composes the application again with the count at 0) |
| §1 the image's exports, within one image | `flui-app`: `a_restart_runs_the_entry_the_image_exports`, `the_image_exports_its_own_adopter_table`, `an_images_entry_outside_a_hand_over_runs_nothing` |
| §1 the launcher runs the first image's entry through the hand-over | `flui-app`: `a_launch_composes_the_first_images_application_and_installs_its_hook`, `a_launch_whose_entry_hands_nothing_over_is_refused`; `flui-hot-reload`: `a_launchers_entry_maps_the_first_image_before_the_attach` |
| §1 the image is a `cdylib` of the reloadable crates that takes every other crate from the dylib | `flui-cli`: `the_image_exports_its_entry_and_imports_what_the_dylib_holds` |
| §1 `flui run` stages each image and names it in the manifest with the version its edit was placed at | `flui-cli`: `each_edit_stages_an_image_the_manifest_names_with_its_version`, `a_file_outside_the_library_sources_or_one_cargo_reads_is_a_dependency_change`, `a_file_the_image_read_is_a_read_change`, `a_clients_restart_restarts_in_the_process` |
| §1 an image runs in a process started on the dylib it was built against | `flui-cli`: `a_failed_dylib_build_is_built_again_by_the_next_edit`, `an_image_against_a_dylib_the_process_did_not_start_with_replaces_it` |
| §1 an edit of the library's sources runs the image's recorded compile, without cargo | `flui-cli`: `an_edited_counter_keeps_its_count_across_two_images` (each label edit's image reported as built without cargo, `run.image`), `an_edit_of_the_sources_runs_the_recorded_compile` (the edit stages what the recorded compile wrote and reads the files it read, its error is the edit's, a held lock builds through cargo, a restart in the process builds through cargo, a dylib built again drops the record), `a_file_outside_the_library_sources_or_one_cargo_reads_is_a_dependency_change` (a manifest in the library's root builds the dylib again, never the recorded compile), `the_rustc_wrapper_records_the_image_compile_alone` (the wrapper records the image's compile alone, and a failed compile fails the build), `the_image_compile_is_recorded_without_the_builds_own_variables`, `a_recorded_compile_runs_again_without_its_argument_file`, `an_edit_of_another_crate_builds_through_cargo` (an edit of a crate below the package, and a restart, build through cargo), `a_record_is_read_once` (written readable by its owner alone), `a_compile_that_is_not_unicode_is_not_recorded`, `the_compiles_messages_reach_the_terminal_and_its_errors_are_kept`, `the_rustc_wrapper_fails_without_a_compiler_to_run`, `an_authored_rustc_wrapper_is_read_as_cargo_reads_it`, `an_image_build_names_the_recorder_unless_the_author_names_a_wrapper` |
| §1 an image that cannot be mapped | `flui-hot-reload`: `each_manifest_maps_an_image_whose_code_its_build_owner_tells_apart` (a manifest that names a missing file reports `Unchanged` and keeps the version loaded); `flui-cli`: `a_build_without_an_outcome_restarts_the_process` |
| §2 `adopt` | `flui-view`: `an_adopted_element_keeps_its_state_and_its_allocation`, `an_element_of_another_type_is_handed_back` |
| §2 the reassemble adopts by type, within one image | `flui-view`: `a_reassemble_adopts_each_element_behind_by_its_type` |
| §2 the loop lends the reassemble the code of its version | `flui-app`: `a_reassemble_asks_the_hook_for_the_code_of_its_version` |
| §2 by view and by type after the pass, within one image | `flui-view`: `an_element_found_behind_after_the_pass_is_adopted_by_its_parents_view`, `a_root_mounted_after_a_reassemble_is_adopted_by_its_type`, `an_element_refused_at_an_update_is_not_updated`; `flui-runtime`: `a_presentation_installed_after_a_reassemble_keeps_its_image`; `flui-app`: `a_refusal_after_a_reassemble_raises_at_the_next_boundary` |
| §2 every way to implement `View` writes its adopt | `flui-view` table test `each_way_to_implement_view_adopts_its_own_element`, a row per derive and per `impl_*_view!` macro; the default is a row that expects `NotThis` |
| §2 the adopter table, within one image | `flui-view`: `the_images_adopter_table_names_each_concrete_view_type` (every derive and `impl_*_view!` macro writes its entry, a generic type writes none), `a_name_two_adopter_entries_state_refuses_its_elements` |
| §2 a render object and the parent data a view wrote, within one image | `flui-view`: `an_adopted_render_views_element_moves_its_render_object`, `an_adopted_parent_data_views_element_moves_the_parent_data_it_wrote` |
| §2 `behind` and the owed raise, within one image | `flui-app`: `a_refused_adopt_raises_the_reassemble_to_a_restart`, `a_reassemble_names_what_is_behind_when_its_frame_ends`, `a_raise_whose_turn_panics_keeps_the_restart_it_raised`, `an_outcome_whose_walk_panics_is_not_owed_again`, `a_desktop_window_draws_its_scene_plugins_frame_in_place_of_the_widget_frame` (a turn that draws a frame reports it); `flui-view`: `what_is_behind_is_read_from_the_tree_as_it_stands` |
| §2 a loaded build with a new layout adopts nothing before its restart | `flui-app`: `a_changed_layout_is_a_due_restart_and_nothing_reassembles` |
| §3 guards 1 and 2 | `flui-app`: `a_changed_layout_is_a_due_restart_and_nothing_reassembles`; `flui-view`: `an_element_of_another_type_is_handed_back` |
| §3 guard 3 | `flui-cli`: `an_edited_counter_keeps_its_count_across_two_images` (a view `padded!` declares in a body gets a state twice as large: the edit is reported as one of bodies and a reassemble that names that view behind, and the application restarts with the count at 0); its refusal raises as any other (`a_refused_adopt_raises_the_reassemble_to_a_restart`) |
| §4 the views behind reach the tool, which names them and offers the restart | `flui-protocol`: `the_views_a_reassemble_left_behind_are_named_up_to_their_bound` and the schema golden `protocol-0.38.json`; `flui-app`: `each_outcome_is_named_on_the_wire_with_its_version`, `the_outcome_of_a_version_names_what_every_window_left_behind`, `a_window_that_closes_is_not_waited_for`, `a_versions_outcome_settles_once_no_ui_runtime_adds_to_it`, `a_lost_walk_drops_its_versions_outcome`, `a_deferred_frame_holds_the_next_version_until_it_ends`, `a_restart_reports_the_outcome_a_deferred_frame_owed_first`, `a_later_version_settles_before_an_earlier_one_a_frame_still_owes`; `flui-cli`: `a_reassemble_is_reported_with_the_views_it_left_behind` (the app's outcome to what the reload came to), `the_views_left_behind_are_named_with_the_restart_offered` (the warning and the report). A session's pass of the one to the other is not pinned by a test |
| §4 the tool's part of the report | `flui-cli`: `a_changed_init_state_is_named_in_the_report`, `a_changed_helper_a_stored_closure_calls_is_named`, `values_handed_to_kept_state_are_followed`, `bodies_of_one_label_are_told_apart_by_file_and_place`, `the_kept_bodies_are_named_with_the_restart_offered`, `an_image_past_the_limit_restarts_the_process` |
| §5 | `flui-cli`: `a_static_in_a_reloadable_crate_is_warned_once`, `the_image_exports_its_entry_and_imports_what_the_dylib_holds` (the image imports a held crate's static and defines no copy of it) |
| Nothing of it outside the tool's build | the compiler: without `cfg(flui_dev_reload)` or `testing` `flui-view` has no `reload` module and `View` no `adopt_element`, and the workspace's lints name the `cfg` |

Runs owed on devices are rows of `crates/flui-native/platform-parity.toml`:
export names that contain `::` on Windows, the iOS Simulator.

## Pros and cons of the options

### 1. Keep the three-crate worker

- Good, because it works on desktop and the iOS Simulator today.
- Bad, because the author pays a project shape, and code that should reload must live in one
  crate and its state's types in another.
- Bad, because the worker carries a second copy of the framework and its statics.

### 2. Subsecond

- Good, because every dependency stays in one copy: the patch calls the running binary's code by
  address.
- Good, because it needs no dylib and patches a wasm target too.
- Good, because a function reached through its table is replaced wherever a kept value points at
  the table.
- Bad, because it cannot patch a FLUI application on Windows x64, and the fix is upstream's.
- Bad, because its linker ships only inside `dx`, so `flui run` would drive another tool or write
  that linker again, with assembly stubs for each platform.
- Bad, because a patch reaches only the calls a hook wraps, and patch addresses must be mapped
  back to the first build's.

### 3. An image the tree adopts (chosen)

- Good, because it is built from parts the repository already has: the loader, content-addressed
  staging, images that stay mapped, the reload hook, and an entry the attribute writes.
- Good, because the guard is the type system's downcast plus a version the tool owns.
- Good, because every dependency is in one copy, in the dylib.
- Bad, because it needs the development dylib first.
- Bad, because code a kept closure captured stays old, and only an element can be found behind.

### 4. Carry `State` across a process restart

- Good, because any edit could keep state, a type change included.
- Bad, because every `State` and everything it reaches would have to serialise, which changes how
  widgets are written, and closures, handles and futures cannot.
- Bad, because the restart still costs the window and the start.

## More information

- Accepted after a time-boxed Linux run of option 2 (`dioxus-cli` and `subsecond` 0.7.10, rustc
  1.100.0) beside this record's build of a `flui create` counter, on the four questions whose
  answers could block it. The runs were by hand except where a test is named:
  - `State` survives a body edit: both. The image keeps it through the reassemble
    (`an_edited_counter_keeps_its_count_across_two_images`). Subsecond applies an edit only to a
    function a `HotFn` enters, so FLUI would route every build and callback through one, and an
    edited helper whose callers are all unchanged still runs old code.
  - A `State` that holds an async runtime's handle still spawns after a body edit: both, and the
    spawned task runs the new code. An edit inside an `async` block is a shape edit here (§3) and
    restarts (`an_edit_is_placed_by_its_shape`'s async rows).
  - What `flui run` needs: the image needs `cargo` and `rustc`; Subsecond needs `dx` as its build
    driver and linker, whose patching lives only in that binary, at the `subsecond` crate's
    version.
  - Windows without an upstream release: the image's loader is the repository's to write.
    `dioxus-cli` 0.7.10 still writes the Windows x64 stub through RAX (`src/build/patch.rs`
    lines 1015-1025 of the published crate, read, not run), as the pinned source above does.
- Weighed inside option 3, where new code gets its way in. Running the entry again on every
  reload gives each image a typed root; it repeats whatever the entry does before `run` (a
  second log subscriber, a second runtime, a second bind) on every
  save, and Flutter runs `main` only on a hot restart. Adopters found by type need no root and
  also reach an element a retained closure built, at the price of an exported name per view type.
- Weighed as §3's first guard: salting the reloadable crate's `-C metadata` with its shape, so
  that every `TypeId` of a new shape differs and the downcast alone refuses. `cargo rustc` passes
  the flag to one crate, not to the workspace members beside it, and a new value starts that
  crate's incremental cache over. The version the tool stamps needs neither.
- Subsecond's idea of compiling the edited crate without cargo's graph check is §1's second
  bullet. On the Windows runner, in a build measured with rustc's time passes on, cargo spent 0.7
  to 0.8 s of an image's 3.0 s build before rustc started, with no unit to compile but the
  library. Against the static build of the same run, an edit's reload through cargo was 28 to 37%
  shorter and without it 42 to 52% shorter ([gaps](../gaps.md), the ADR-0096 entry).
- Revisit §3 when rustc offers a stable hash of a type's layout: the adopt would compare it and
  the unguarded case closes.
