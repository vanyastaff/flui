//! [`ImageReloadHook`]: the development reload hook of an application whose code `flui run`
//! builds as images (ADR-0394 §1).

use std::{
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use flui_sdk::view::dev_reload::{CodeVersion, DevReloadHook, ImageCode, ReloadEvent, ReloadWake};

use super::{LentImage, MappedImage};
use crate::dynlib::LoadRefusal;
use crate::hook::{ArtifactWatch, ArtifactWatcher};
use crate::{BuildManifest, dynlib, timing};

/// Loads the images of an application's code that `flui run` builds, and lends a UI runtime's
/// build owner the image of its version (ADR-0394 §1, §2).
///
/// - **Attached**, it maps the image its manifest names, if it has none yet, and watches the
///   manifest on a background thread, waking the host when `flui run` replaces it.
/// - **Polled**, it maps the image a new manifest names and reports
///   [`ReloadEvent::Loaded`] with the manifest's version; the first poll after `attach` reports
///   the version already mapped, which the host composed its application from. An image that
///   cannot be mapped is logged, tried again after a second, and reported as
///   [`ReloadEvent::Unchanged`]: the tool, which hears no outcome for its version, restarts the
///   process with it (ADR-0394 §1).
/// - At a restart, [`DevReloadHook::run_entry`] runs the entry of the image mapped last; run
///   before any attach, by a launcher, it maps the image the manifest names first.
/// - [`DevReloadHook::image_code`] lends the image built as a version, whose adopter table and
///   code ranges the build owner adopts elements by.
///
/// No image is ever unmapped (ADR-0111).
pub struct ImageReloadHook {
    manifest: PathBuf,
    /// Every image mapped, in order; the last is the one a restart runs.
    images: Vec<Rc<MappedImage>>,
    /// The manifest the last read found, so that reading it again unchanged maps nothing, and
    /// the stamp it had then.
    read: Option<BuildManifest>,
    read_stamp: Option<(PathBuf, Option<std::time::SystemTime>)>,
    /// The image last refused, tried again after a while.
    refusal: LoadRefusal,
    watch_interval: Duration,
    /// The watcher saw the manifest change since the last poll.
    changed: Arc<AtomicBool>,
    watcher: Option<ArtifactWatcher>,
    /// The first poll after `attach` reports the version already mapped (ADR-0393 §3).
    report_loaded: bool,
}

impl std::fmt::Debug for ImageReloadHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageReloadHook")
            .field("manifest", &self.manifest)
            .field("images", &self.images.len())
            .field("attached", &self.watcher.is_some())
            .finish_non_exhaustive()
    }
}

impl ImageReloadHook {
    /// A hook for the images the manifest at `manifest` names. Nothing is mapped yet: the first
    /// image is mapped when the host attaches the hook.
    pub fn new(manifest: impl Into<PathBuf>) -> Self {
        Self {
            manifest: manifest.into(),
            images: Vec::new(),
            read: None,
            read_stamp: None,
            refusal: LoadRefusal::default(),
            watch_interval: timing::WATCHER_POLL,
            changed: Arc::new(AtomicBool::new(false)),
            watcher: None,
            report_loaded: false,
        }
    }

    /// The version of the image mapped last, the one a restart runs.
    #[must_use]
    pub fn loaded_version(&self) -> Option<CodeVersion> {
        self.images.last().map(|image| image.version)
    }

    /// Whether the manifest last read names an image not mapped yet, which a poll tries again.
    fn owes_a_map(&self) -> bool {
        self.read.as_ref().is_some_and(|read| {
            read.version()
                .is_some_and(|version| !self.images.iter().any(|image| image.version == version))
        })
    }

    /// Read the manifest and map the image it names when that is new: the version newly mapped.
    fn refresh(&mut self) -> Option<CodeVersion> {
        self.read_stamp = Some(manifest_stamp(&self.manifest));
        let manifest = match BuildManifest::read_file(&self.manifest) {
            Ok(Some(manifest)) => manifest,
            Ok(None) => return None,
            Err(error) => {
                tracing::warn!(
                    manifest = %self.manifest.display(),
                    %error,
                    "hot reload: the image manifest could not be read"
                );
                return None;
            }
        };
        let Some(version) = manifest.version() else {
            if self.read.as_ref() != Some(&manifest) {
                tracing::warn!(
                    manifest = %self.manifest.display(),
                    "hot reload: the image manifest names no version; start the app with `flui run`"
                );
            }
            self.read = Some(manifest);
            return None;
        };
        let path = manifest.path().to_path_buf();
        self.read = Some(manifest);
        if self.images.iter().any(|image| image.version == version) {
            return None;
        }
        // A refused image is tried again after a while, and logged once per revision of its file:
        // a map can fail for a reason outside its bytes (a scanner still holding the file).
        let image = self
            .refusal
            .load(&path, |path| MappedImage::map(path, version))?;
        tracing::info!(
            image = %path.display(),
            revision = version.revision.get(),
            "hot reload: image mapped"
        );
        self.images.push(Rc::new(image));
        Some(version)
    }
}

/// The stamp the watcher and the poll compare: the image the manifest names, by its path, and
/// the manifest's own revision. `flui run` names each image by its content, so two builds staged
/// within one tick of the file system's clock still differ in the path.
fn manifest_stamp(path: &Path) -> (PathBuf, Option<std::time::SystemTime>) {
    let named = BuildManifest::read_file(path).ok().flatten().map_or_else(
        || path.to_path_buf(),
        |manifest| manifest.path().to_path_buf(),
    );
    (named, dynlib::file_revision(path))
}

impl DevReloadHook for ImageReloadHook {
    fn attach(&mut self, wake: ReloadWake) {
        self.detach();
        let _first = self.refresh();
        // The watcher's baseline is read below, after this read: a manifest replaced between
        // the two is read by the first poll.
        self.changed.store(true, Ordering::Release);
        self.report_loaded = true;
        self.watcher = ArtifactWatcher::spawn(
            &self.manifest,
            self.watch_interval,
            Arc::clone(&self.changed),
            wake,
            ArtifactWatch {
                stamp: manifest_stamp,
                what: "image manifest",
            },
        );
    }

    fn detach(&mut self) {
        // Joins the thread (bounded by one watch interval).
        drop(self.watcher.take());
    }

    fn poll(&mut self) -> ReloadEvent {
        // The watcher wakes the host and flags a manifest that names another image, which a
        // revision of the same tick hides from the stamp read here. The revision read here finds
        // a manifest replaced while no watcher runs, and an image refused before is tried again.
        let flagged = self.changed.swap(false, Ordering::AcqRel);
        let replaced = || {
            let revision = dynlib::file_revision(&self.manifest);
            self.read_stamp
                .as_ref()
                .is_none_or(|(_, read)| *read != revision)
        };
        let mapped = if flagged || self.owes_a_map() || replaced() {
            self.refresh()
        } else {
            None
        };
        let first = std::mem::take(&mut self.report_loaded);
        match (mapped, self.loaded_version()) {
            (Some(version), _) => ReloadEvent::Loaded(version),
            (None, Some(version)) if first => ReloadEvent::Loaded(version),
            (None, _) => ReloadEvent::Unchanged,
        }
    }

    fn run_entry(&mut self) {
        // A launcher runs the first image's entry before the loop attaches the hook, so the image
        // its manifest names is mapped here; the attach then finds it mapped.
        if self.images.is_empty() {
            let _first = self.refresh();
        }
        // The hand-over that runs this contains a panic of the entry, which is the image's code;
        // the image stays mapped, so its payload does too.
        if let Some(image) = self.images.last() {
            (image.entry)();
        }
    }

    fn image_code(&self, version: CodeVersion) -> Option<Rc<dyn ImageCode>> {
        // A version is mapped once, so its image is the one at this index.
        let at = self
            .images
            .iter()
            .position(|image| image.version == version)?;
        // Flat sorted executable ranges of images mapped strictly before `at`: an address of an
        // image mapped after `at` is newer code, which reads as current, as the development
        // dylib's does.
        let mut prior_code: Vec<std::ops::Range<usize>> = self.images[..at]
            .iter()
            .flat_map(|image| image.code.iter().cloned())
            .collect();
        prior_code.sort_unstable_by_key(|range| range.start);
        Some(Rc::new(LentImage {
            image: Rc::clone(&self.images[at]),
            prior_code: prior_code.into_boxed_slice(),
        }))
    }
}

impl Drop for ImageReloadHook {
    fn drop(&mut self) {
        self.detach();
    }
}
