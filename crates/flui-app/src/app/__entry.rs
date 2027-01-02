//! What `#[flui::main]` expands to. Not application surface: the attribute is.
//!
//! The attribute reads the crate's `[package.metadata.flui.declares]` as it
//! compiles, and the function it marks starts with [`declare`]: the URL
//! schemes, web domains and file types the manifest registers with the operating system
//! are the ones a run that function starts opens, unless the application
//! gives its own with [`Application::declares`](crate::Application::declares).
//!
//! On Android the system loads the application's `cdylib` and calls the
//! `android_main` the attribute writes with the `AndroidApp` it starts the
//! application with. `android` hands that `AndroidApp` to the run on this
//! thread and calls the application's entry function, whose
//! [`Application::run`](crate::Application::run) takes it.
//!
//! Under `cfg(flui_dev_reload)`, which `flui run` passes to a development
//! build, on Linux, macOS and Windows,
//! the attribute also writes the two symbols a development loader resolves in
//! the application's image ([`image_exports!`](crate::__image_exports)): its
//! entry, which `image` runs inside a restart's hand-over, and its adopter
//! table (ADR-0394 §1). Their `#[allow(unsafe_code)]` is refused by a crate
//! that forbids `unsafe_code`.

/// The value the system starts an Android application with.
#[cfg(target_os = "android")]
pub use android_activity::AndroidApp;
/// What the application opens.
pub use flui_view::navigation::{FileTypeDeclaration, OpenDeclarations};

/// How many entries [`join`] gives for `parts`.
#[must_use]
pub const fn joined_len<T>(parts: &[&[T]]) -> usize {
    let mut len = 0;
    let mut part = 0;
    while part < parts.len() {
        len += parts[part].len();
        part += 1;
    }
    len
}

/// The entries of `parts` in order, in one array: the manifest's own list
/// followed by the lists of the features the crate is compiled with, which
/// the attribute chooses with `cfg!` and leaves empty otherwise. `fill` is
/// the value every entry starts as, overwritten by the joined ones.
///
/// # Panics
///
/// When `N` is not [`joined_len`] of `parts`, as the compilation of the
/// attribute's constant.
#[must_use]
pub const fn join<T: Copy, const N: usize>(parts: &[&[T]], fill: T) -> [T; N] {
    assert!(
        joined_len(parts) == N,
        "BUG: an array joins as many entries as its parts hold"
    );
    let mut joined = [fill; N];
    let mut at = 0;
    let mut part = 0;
    while part < parts.len() {
        let mut entry = 0;
        while entry < parts[part].len() {
            joined[at] = parts[part][entry];
            at += 1;
            entry += 1;
        }
        part += 1;
    }
    joined
}

/// Record `declarations` for the runs started on this thread until the
/// returned value drops, at the end of the entry function: a run reads them
/// as it starts when its `Application` declares nothing itself.
pub fn declare(declarations: OpenDeclarations) -> DeclarationRecord {
    let previous = match crate::app::runner::swap_entry_declarations(Some(declarations)) {
        Ok(previous) => Restore::Previous(previous),
        Err(_busy) => {
            tracing::warn!(
                "a `#[flui::main]` function was called from inside a run; \
                 its manifest's declarations are not recorded"
            );
            Restore::Nothing
        }
    };
    DeclarationRecord {
        previous,
        _owner_thread: std::marker::PhantomData,
    }
}

/// The record [`declare`] made, undone when it drops.
#[must_use = "the declarations last while this value lives"]
pub struct DeclarationRecord {
    /// What drop puts back.
    previous: Restore,
    /// The record lives on the thread that made it.
    _owner_thread: std::marker::PhantomData<std::rc::Rc<()>>,
}

/// What a [`DeclarationRecord`] puts back when it drops.
enum Restore {
    /// Nothing was recorded, so nothing is undone.
    Nothing,
    /// What was recorded before the entry started.
    Previous(Option<OpenDeclarations>),
}

impl std::fmt::Debug for DeclarationRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeclarationRecord").finish_non_exhaustive()
    }
}

impl Drop for DeclarationRecord {
    fn drop(&mut self) {
        if let Restore::Previous(previous) = std::mem::replace(&mut self.previous, Restore::Nothing)
            && crate::app::runner::swap_entry_declarations(previous).is_err()
        {
            tracing::warn!(
                "a `#[flui::main]` function returned inside a run; its declarations stay recorded"
            );
        }
    }
}

/// What an entry function may return: nothing, or a `Result` whose error is
/// logged, since `android_main` and a development image's entry have no
/// caller to return it to.
#[diagnostic::on_unimplemented(
    message = "a `#[flui::main]` function returns `()` or `Result<(), E>` with a displayable `E`, not `{Self}`",
    label = "returns `{Self}`"
)]
pub trait EntryOutcome {
    /// The failure this outcome carries, if any.
    fn failure(&self) -> Option<&dyn std::fmt::Display>;
}

impl EntryOutcome for () {
    fn failure(&self) -> Option<&dyn std::fmt::Display> {
        None
    }
}

impl<E: std::fmt::Display> EntryOutcome for Result<(), E> {
    fn failure(&self) -> Option<&dyn std::fmt::Display> {
        self.as_ref()
            .err()
            .map(|error| error as &dyn std::fmt::Display)
    }
}

/// The body of the `android_main` that `#[flui::main]` writes: `app` is kept
/// for the run `entry` starts on this thread, then `entry` runs and its
/// failure is logged. An `AndroidApp` the run did not take is dropped when
/// `entry` returns, so a later `android_main` starts clean.
#[cfg(target_os = "android")]
pub fn android<R: EntryOutcome>(app: AndroidApp, entry: fn() -> R) {
    // An instance that does not run FLUI forwards what it was opened with to
    // the one that does and finishes (ADR-0366): none of the application
    // starts for it, and its destruction, which waits for this function to
    // return, waits for nothing.
    if flui_native::android_hands_over(&app) {
        let _installation =
            crate::app::logging::init_managed_logging(&crate::app::AppConfig::default());
        tracing::info!(
            "this Activity instance forwards its intent to the one that runs FLUI; nothing starts \
             for it"
        );
        return;
    }
    crate::app::runner::hand_android_entry(app);
    let outcome = entry();
    // Whatever the run left: an entry that never ran one does not leak the
    // `AndroidApp` into the next start.
    drop(crate::app::runner::take_android_entry());
    if let Some(error) = outcome.failure() {
        // An entry that failed before its run started (a `?` on loading its
        // configuration) left no subscriber: install FLUI's default, which
        // keeps one the application installed itself, so the failure reaches
        // logcat instead of a subscriber-less `tracing` event.
        let _installation =
            crate::app::logging::init_managed_logging(&crate::app::AppConfig::default());
        tracing::error!(%error, "FLUI could not start");
    }
}

/// Compiles only for an entry function whose outcome is an [`EntryOutcome`];
/// `#[flui::main]` names it on every target.
pub fn check<R: EntryOutcome>(_entry: fn() -> R) {}

/// The body of the `flui_image_entry` a development image exports
/// ([`image_exports!`](crate::__image_exports)): a restart, or the launcher for
/// the first image, runs it with its hand-over open (ADR-0393 §4), so the
/// application's [`Application::run`](crate::Application::run) hands its
/// application over and returns. Called with no hand-over open, it runs
/// nothing, since `run` would start a second loop inside the loader.
///
/// A failure the entry returns is logged, unless it is the refusal of the
/// application it handed over, which the restart reports as its own failure.
#[cfg(all(
    any(flui_dev_reload, feature = "testing"),
    any(target_os = "linux", target_os = "macos", windows)
))]
pub fn image<R: EntryOutcome>(entry: fn() -> R) {
    use crate::app::hot_reload::hand_over;
    if !hand_over::is_open() {
        tracing::error!(
            "an image's entry was called with no restart's hand-over open; it runs nothing"
        );
        return;
    }
    let outcome = entry();
    if let Some(error) = outcome.failure()
        && !hand_over::is_refused()
    {
        tracing::error!(%error, "the application's entry failed during a restart");
    }
}

/// The adopter table of the image a macro expands in (ADR-0394 §2).
#[cfg(all(
    any(flui_dev_reload, feature = "testing"),
    any(target_os = "linux", target_os = "macos", windows)
))]
pub use flui_view::{__adopter_table as adopter_table, dev_reload::AdopterEntry};

/// The two symbols a development loader resolves in an application's image
/// (ADR-0394 §1): `flui_image_entry`, which runs the `#[flui::main]` function
/// `$entry` for a restart, and `flui_image_adopters`, the image's adopter
/// table. Written only by a build with `cfg(flui_dev_reload)` (or this
/// crate's `testing`), on the hosts that load images: a release image exports
/// neither.
#[cfg(all(
    any(flui_dev_reload, feature = "testing"),
    any(target_os = "linux", target_os = "macos", windows)
))]
#[doc(hidden)]
#[macro_export]
macro_rules! __image_symbols {
    ($entry:path) => {
        /// Run the application's entry for a development restart.
        #[allow(
            unsafe_code,
            reason = "ADR-0394 §1: a symbol the development loader resolves by name"
        )]
        #[unsafe(no_mangle)]
        pub extern "Rust" fn flui_image_entry() {
            $crate::__entry::image($entry);
        }

        /// The adopter table of this image.
        #[allow(
            unsafe_code,
            reason = "ADR-0394 §1: a symbol the development loader resolves by name"
        )]
        #[unsafe(no_mangle)]
        pub extern "Rust" fn flui_image_adopters() -> &'static [$crate::__entry::AdopterEntry] {
            $crate::__entry::adopter_table!()
        }

        $crate::__entry::__image_links!();
    };
}

/// In the build of an image (`cfg(flui_dev_image)`, which `flui run` gives
/// only the application's library when it links it as an image), link the
/// development dylib, so every dependency comes from the one copy the
/// launcher and every image share (ADR-0096 §3): rustc links no `--extern`
/// crate the source does not name. Written only by a build of `flui run`'s,
/// which declares the `cfg` for every crate it compiles.
#[cfg(all(
    flui_dev_reload,
    any(target_os = "linux", target_os = "macos", windows)
))]
#[doc(hidden)]
#[macro_export]
macro_rules! __image_links {
    () => {
        #[cfg(flui_dev_image)]
        extern crate flui_dev_dylib as _;
    };
}

/// A build `flui run` did not make links no dylib.
#[cfg(all(
    not(flui_dev_reload),
    feature = "testing",
    any(target_os = "linux", target_os = "macos", windows)
))]
#[doc(hidden)]
#[macro_export]
macro_rules! __image_links {
    () => {};
}

#[cfg(all(
    any(flui_dev_reload, feature = "testing"),
    any(target_os = "linux", target_os = "macos", windows)
))]
#[doc(hidden)]
pub use crate::__image_links;

/// The symbols of `#[flui::main]`'s function, in a build that `flui run` loads images of. A build with
/// `testing` alone has [`image_symbols!`](crate::__image_symbols) for a test to name, and the attribute
/// writes nothing there: an application's tests turn the feature on, and may link more than one entry.
#[cfg(all(
    flui_dev_reload,
    any(target_os = "linux", target_os = "macos", windows)
))]
#[doc(hidden)]
#[macro_export]
macro_rules! __image_exports {
    ($entry:path) => {
        $crate::__entry::image_symbols!($entry);
    };
}

/// A build that loads no image exports nothing.
#[cfg(not(all(
    flui_dev_reload,
    any(target_os = "linux", target_os = "macos", windows)
)))]
#[doc(hidden)]
#[macro_export]
macro_rules! __image_exports {
    ($entry:path) => {};
}

pub use crate::__image_exports as image_exports;
#[cfg(all(
    any(flui_dev_reload, feature = "testing"),
    any(target_os = "linux", target_os = "macos", windows)
))]
pub use crate::__image_symbols as image_symbols;

/// The `main` of a development launcher (ADR-0394 §1): run the entry of the
/// first image `hook` loaded through a restart's hand-over, and run the
/// application it hands over with `hook` as its reload hook, which loads each
/// later image.
///
/// # Errors
///
/// As [`Application::run`](crate::Application::run), and
/// [`LaunchError::NoApplication`](crate::LaunchError::NoApplication) when the
/// entry hands no application over. Each is logged.
#[cfg(all(
    any(flui_dev_reload, feature = "testing"),
    any(target_os = "linux", target_os = "macos", windows)
))]
pub fn launch(hook: impl flui_view::dev_reload::DevReloadHook) -> Result<(), crate::LaunchError> {
    use crate::app::{AppConfig, DiagnosticsProfile, LaunchError};
    // The launcher has no `AppConfig` before the first image's entry hands
    // one over, and that run logs (an image not mapped, an entry that panics
    // or is refused): the development subscriber goes into the empty slot
    // first, so the application's own installation finds it taken and keeps
    // it, without the application's identity.
    let _logging = crate::app::logging::init_managed_logging(
        &AppConfig::new().diagnostics_profile(DiagnosticsProfile::Development),
    );
    let run = crate::app::hot_reload::launcher::first_run(hook).inspect_err(|error| {
        tracing::error!(%error, "the development launcher has no application to run");
    })?;
    crate::app::runner::run_application(run).inspect_err(|error| {
        if let LaunchError::UnsupportedSystem(unsupported) = error {
            tracing::error!(%unsupported, "FLUI cannot run on this system");
        }
    })
}
