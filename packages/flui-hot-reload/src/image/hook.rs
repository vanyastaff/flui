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

use super::{ImageOf, MappedImage};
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
///   cannot be mapped is logged and reported as [`ReloadEvent::Unchanged`]: the tool restarts the
///   process with it.
/// - At a restart, [`DevReloadHook::run_entry`] runs the entry of the image mapped last.
/// - [`DevReloadHook::image_code`] lends the image built as a version, whose adopter table and
///   code ranges the build owner adopts elements by.
///
/// No image is ever unmapped (ADR-0111).
pub struct ImageReloadHook {
    manifest: PathBuf,
    /// Every image mapped, in order; the last is the one a restart runs.
    images: Vec<Arc<MappedImage>>,
    /// The manifest the last read found, so that reading it again unchanged maps nothing, and
    /// the stamp it had then.
    read: Option<BuildManifest>,
    read_stamp: Option<std::time::SystemTime>,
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

    /// Read the manifest and map the image it names when that is new: the version newly mapped.
    fn refresh(&mut self) -> Option<CodeVersion> {
        self.read_stamp = dynlib::file_revision(&self.manifest);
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
        if self.read.as_ref() == Some(&manifest) {
            return None;
        }
        let Some(version) = manifest.version() else {
            tracing::warn!(
                manifest = %self.manifest.display(),
                "hot reload: the image manifest names no version; start the app with `flui run`"
            );
            self.read = Some(manifest);
            return None;
        };
        let path = manifest.path().to_path_buf();
        self.read = Some(manifest);
        if self.images.iter().any(|image| image.version == version) {
            return None;
        }
        match MappedImage::map(&path, version) {
            Ok(image) => {
                tracing::info!(
                    image = %path.display(),
                    revision = version.revision.get(),
                    "hot reload: image mapped"
                );
                self.images.push(Arc::new(image));
                Some(version)
            }
            Err(error) => {
                tracing::error!(
                    image = %path.display(),
                    %error,
                    "hot reload: the image could not be mapped; `flui run` restarts the app with it"
                );
                None
            }
        }
    }
}

/// The stamp the watcher compares: the manifest's own revision, since `flui run` replaces it in
/// one rename once the image it names is staged.
fn manifest_stamp(path: &Path) -> (PathBuf, Option<std::time::SystemTime>) {
    (path.to_path_buf(), dynlib::file_revision(path))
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
        // The watcher wakes the host; the stamp read here is what decides, so a manifest
        // replaced while no watcher runs is read too.
        let flagged = self.changed.swap(false, Ordering::AcqRel);
        let mapped = if flagged || dynlib::file_revision(&self.manifest) != self.read_stamp {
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
        // The hand-over that runs this contains a panic of the entry, which is the image's code;
        // the image stays mapped, so its payload does too.
        if let Some(image) = self.images.last() {
            (image.entry)();
        }
    }

    fn image_code(&self, version: CodeVersion) -> Option<Rc<dyn ImageCode>> {
        let image = self
            .images
            .iter()
            .rev()
            .find(|image| image.version == version)?;
        Some(Rc::new(ImageOf {
            image: Arc::clone(image),
            mapped: self.images.clone(),
        }))
    }
}

impl Drop for ImageReloadHook {
    fn drop(&mut self) {
        self.detach();
    }
}
