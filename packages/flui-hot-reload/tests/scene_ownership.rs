//! Exercise the actual generated allocation boundary without loading a DSO.
#![expect(
    unsafe_code,
    reason = "tests the documented raw scene ownership protocol"
)]

use flui_hot_reload::Scene;
use flui_layer::{AnnotatedRegionLayer, Layer, LayerTree};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Debug)]
struct Payload(Arc<AtomicUsize>);
impl Drop for Payload {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[derive(Debug)]
struct PanickingPayload(Arc<AtomicUsize>);
impl Drop for PanickingPayload {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
        panic!("the scene payload panicked on drop");
    }
}

/// What this thread's builds produce. Each test passes its own drop counter, so
/// concurrent `libtest` threads never share a mutable global counter.
#[derive(Clone)]
enum NextBuild {
    Payload(Arc<AtomicUsize>),
    PanickingDrop(Arc<AtomicUsize>),
    Empty,
    Panic,
}

thread_local! {
    static NEXT_BUILD: std::cell::RefCell<NextBuild> = const { std::cell::RefCell::new(NextBuild::Empty) };
}

fn build_scene(_: f64, _: f64) -> Scene {
    let next = NEXT_BUILD.with(|slot| slot.borrow().clone());
    match next {
        NextBuild::Payload(drops) => Scene::new(LayerTree::new(Layer::AnnotatedRegion(
            AnnotatedRegionLayer::sized_by_parent(Arc::new(Payload(drops))),
        ))),
        NextBuild::PanickingDrop(drops) => Scene::new(LayerTree::new(Layer::AnnotatedRegion(
            AnnotatedRegionLayer::sized_by_parent(Arc::new(PanickingPayload(drops))),
        ))),
        NextBuild::Empty => Scene::default(),
        NextBuild::Panic => {
            NEXT_BUILD.with(|slot| *slot.borrow_mut() = NextBuild::Empty);
            panic!("the scene function panicked");
        }
    }
}

flui_hot_reload::scene_plugin!(build_scene);

#[test]
fn scene_drop_destroys_the_payload_once_and_null_is_a_noop() {
    let drops = Arc::new(AtomicUsize::new(0));
    NEXT_BUILD.with(|slot| *slot.borrow_mut() = NextBuild::Payload(Arc::clone(&drops)));
    let original = flui_scene_build(10.0, 20.0);
    NEXT_BUILD.with(|slot| *slot.borrow_mut() = NextBuild::Empty);
    assert!(!original.is_null());
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    // SAFETY: shared read of the live plugin box before transferring ownership to drop.
    let entries = unsafe {
        let scene = &*original.cast::<Scene>();
        let version = scene.version();
        version
            .node(version.root())
            .expect("a version holds its root")
            .content()
            .entries()
            .len()
    };
    assert_eq!(entries, 1);
    // SAFETY: unique initialized allocation from this image, never moved or consumed.
    unsafe { flui_scene_drop(original) };
    assert_eq!(drops.load(Ordering::SeqCst), 1);

    // SAFETY: the drop entry accepts null without any allocation ownership.
    unsafe {
        flui_scene_drop(std::ptr::null_mut());
    }
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn polling_an_unavailable_plugin_reports_no_change() {
    let path = std::env::temp_dir().join(format!(
        "flui-missing-plugin-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("current time follows the epoch")
            .as_nanos(),
    ));
    let mut driver =
        flui_hot_reload::HotReloadDriver::new(path).with_poll_interval(std::time::Duration::ZERO);
    let changed: bool = driver.poll();
    assert!(!changed);
    assert!(!driver.is_loaded());
    assert!(!driver.poll());
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn a_native_byte_library_path_can_be_loaded() {
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::fs::symlink;

    let mut info = std::mem::MaybeUninit::<libc::Dl_info>::uninit();
    // SAFETY: malloc is mapped for this process; dladdr initializes info on
    // success, and its filename remains valid while that image is loaded.
    let found = unsafe { libc::dladdr((libc::malloc as *const ()).cast(), info.as_mut_ptr()) };
    assert_ne!(found, 0, "the linked libc image must be discoverable");
    // SAFETY: the successful dladdr call initialized info and its filename.
    let image = unsafe {
        let info = info.assume_init();
        std::ffi::CStr::from_ptr(info.dli_fname).to_bytes().to_vec()
    };
    let image = std::path::PathBuf::from(std::ffi::OsString::from_vec(image));
    let directory = std::env::temp_dir().join(format!(
        "flui-native-library-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("current time follows the epoch")
            .as_nanos(),
    ));
    std::fs::create_dir(&directory).expect("create temporary library directory");
    struct RemoveDirectory(std::path::PathBuf);
    impl Drop for RemoveDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let cleanup = RemoveDirectory(directory.clone());
    let path = directory.join(std::ffi::OsString::from_vec(b"library-\xff.so".to_vec()));
    symlink(image, &path).expect("link the already-loaded native image");
    let library =
        flui_hot_reload::DynLib::open(&path).expect("a native filename need not be UTF-8");
    // SAFETY: only check resolution; no function pointer is invoked.
    assert!(unsafe { library.symbol("malloc") }.is_some());
    drop(library);
    drop(cleanup);
}

/// A panic in the scene function cannot unwind out of the `extern "C"`
/// entry: it aborts the host's process. Fails, by aborting the test binary,
/// when the entry runs the scene function outside containment.
#[test]
fn a_panicking_scene_function_answers_null_and_the_next_build_works() {
    NEXT_BUILD.with(|slot| *slot.borrow_mut() = NextBuild::Panic);
    assert!(
        flui_scene_build(10.0, 20.0).is_null(),
        "a panicking scene function answers null"
    );
    let built = flui_scene_build(10.0, 20.0);
    assert!(!built.is_null(), "the next build works");
    // SAFETY: unique initialized allocation from this image, never moved or consumed.
    unsafe { flui_scene_drop(built) };
}

/// A panic in a scene payload's `Drop` during `flui_scene_drop` cannot unwind
/// out of the `extern "C"` entry: it aborts the host's process unless the drop
/// entry contains it inside the plugin image.
#[test]
fn a_panicking_payload_drop_stays_inside_the_plugin_entry() {
    let drops = Arc::new(AtomicUsize::new(0));
    NEXT_BUILD.with(|slot| *slot.borrow_mut() = NextBuild::PanickingDrop(Arc::clone(&drops)));
    let built = flui_scene_build(10.0, 20.0);
    NEXT_BUILD.with(|slot| *slot.borrow_mut() = NextBuild::Empty);
    assert!(!built.is_null());
    // SAFETY: unique initialized allocation from this image, never moved or consumed.
    unsafe { flui_scene_drop(built) };
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[cfg(feature = "app-plugin")]
mod app_drop_ownership {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use flui_hot_reload::Scene;
    use flui_layer::{AnnotatedRegionLayer, Layer, LayerTree};
    use flui_sdk::view::{
        BuildContext, ErrorView, IntoView, StatelessView, View, element::ElementKind,
    };

    use super::{PanickingPayload, Payload};

    #[derive(Clone)]
    struct MinimalRoot;

    impl StatelessView for MinimalRoot {
        fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
            ErrorView::new("app-drop ownership probe")
        }
    }

    impl View for MinimalRoot {
        fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
            ElementKind::stateless(self)
        }
    }

    flui_hot_reload::app_plugin!(MinimalRoot);

    #[test]
    fn app_drop_destroys_payloads_contains_panics_and_ignores_null() {
        let drops = Arc::new(AtomicUsize::new(0));
        let counted = Box::into_raw(Box::new(Scene::new(LayerTree::new(
            Layer::AnnotatedRegion(AnnotatedRegionLayer::sized_by_parent(Arc::new(Payload(
                Arc::clone(&drops),
            )))),
        ))))
        .cast::<std::ffi::c_void>();
        // SAFETY: uniquely owned `Box<Scene>` allocated in this image.
        unsafe { flui_app_drop(counted) };
        assert_eq!(
            drops.load(Ordering::SeqCst),
            1,
            "`flui_app_drop` runs `Scene`'s destructor rather than leaking"
        );

        // SAFETY: `flui_app_drop` explicitly accepts null as a no-op.
        unsafe { flui_app_drop(std::ptr::null_mut()) };
        assert_eq!(drops.load(Ordering::SeqCst), 1);

        let panicking = Box::into_raw(Box::new(Scene::new(LayerTree::new(
            Layer::AnnotatedRegion(AnnotatedRegionLayer::sized_by_parent(Arc::new(
                PanickingPayload(Arc::clone(&drops)),
            ))),
        ))))
        .cast::<std::ffi::c_void>();
        // SAFETY: uniquely owned `Box<Scene>` allocated in this image; its
        // payload panics on drop and must stay contained inside `flui_app_drop`.
        unsafe { flui_app_drop(panicking) };
        assert_eq!(
            drops.load(Ordering::SeqCst),
            2,
            "`flui_app_drop` ran and contained the panicking payload destructor"
        );
    }
}
