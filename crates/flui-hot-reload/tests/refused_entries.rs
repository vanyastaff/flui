//! A refused plugin library says why, and a plugin entry that answers with its
//! refusal value, as one does when the developer's code behind it panicked, is
//! a skipped frame on the host, through the public loaders
//! and real dynamic images.

use std::path::{Path, PathBuf};

use crate::fixture::compile_fixture;

/// A fixture directory unique to this process and test, removed on drop.
struct FixtureDirectory(PathBuf);

impl FixtureDirectory {
    fn new(tag: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("flui-refused-entries-{tag}-{}", std::process::id()));
        drop(std::fs::remove_dir_all(&path));
        std::fs::create_dir(&path).expect("create fixture directory");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for FixtureDirectory {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.0));
    }
}

/// Fails when the host treats a scene plugin's null answer as a contract
/// violation: the build then panics in the host instead of skipping the frame.
#[test]
fn a_scene_plugin_answering_null_skips_the_frame() {
    let directory = FixtureDirectory::new("scene");
    let library = compile_fixture(
        directory.path(),
        "null_scene",
        r#"
#[unsafe(no_mangle)]
pub extern "C" fn flui_scene_build(_width: f64, _height: f64) -> *mut std::ffi::c_void {
    std::ptr::null_mut()
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn flui_scene_drop(_ptr: *mut std::ffi::c_void) {}
#[unsafe(no_mangle)]
pub extern "C" fn flui_scene_abi_token() -> u64 { TOKEN }
"#,
    );
    let plugin = flui_hot_reload::ScenePlugin::load(&library).expect("the scene fixture loads");
    // SAFETY: nothing here clones a payload out of the scene.
    #[expect(unsafe_code, reason = "`build_scene` is an `unsafe fn`")]
    let scene = unsafe { plugin.build_scene(64.0, 64.0) };
    assert!(scene.is_none(), "a null answer is a skipped frame");
    drop(scene);
    plugin.unload();
}

/// `PluginScene::drop` hands the exact non-null pointer `flui_scene_build`
/// returned back to the plugin image's `flui_scene_drop`.
#[test]
fn dropping_a_plugin_scene_returns_the_pointer_to_the_plugin_drop_entry() {
    let directory = FixtureDirectory::new("drop_handoff");
    let marker = directory.path().join("dropped.bin");
    let library = compile_fixture(
        directory.path(),
        "drop_handoff",
        &r##"
use std::sync::atomic::{AtomicUsize, Ordering};

static ALLOCATED: AtomicUsize = AtomicUsize::new(0);

#[repr(align(64))]
struct StandIn([u8; 256]);

#[unsafe(no_mangle)]
pub extern "C" fn flui_scene_build(_width: f64, _height: f64) -> *mut std::ffi::c_void {
    let ptr = Box::into_raw(Box::new(StandIn([0; 256]))).cast::<std::ffi::c_void>();
    ALLOCATED.store(ptr as usize, Ordering::SeqCst);
    ptr
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn flui_scene_drop(ptr: *mut std::ffi::c_void) {
    let expected = ALLOCATED.swap(0, Ordering::SeqCst);
    assert_ne!(expected, 0, "build must precede drop");
    assert_eq!(ptr as usize, expected, "drop must receive the pointer build returned");
    unsafe {
        drop(Box::from_raw(ptr.cast::<StandIn>()));
    }
    std::fs::write(r#"MARKER"#, b"dropped").expect("record plugin-side drop");
}

#[unsafe(no_mangle)]
pub extern "C" fn flui_scene_abi_token() -> u64 { TOKEN }
"##
        .replace("MARKER", &marker.to_string_lossy()),
    );
    let plugin = flui_hot_reload::ScenePlugin::load(&library).expect("the drop fixture loads");
    // SAFETY: `scene` is never dereferenced as a `Scene` here, only dropped so
    // `PluginScene::drop` hands the opaque box back to `flui_scene_drop`.
    #[expect(unsafe_code, reason = "`build_scene` is an `unsafe fn`")]
    let scene = unsafe { plugin.build_scene(64.0, 64.0) }.expect("non-null stand-in scene");
    assert!(
        !marker.exists(),
        "the plugin box lives while `PluginScene` lives"
    );
    drop(scene);
    assert!(
        marker.exists(),
        "`PluginScene::drop` called `flui_scene_drop` in the plugin"
    );
    plugin.unload();
}

/// Each refusal names its reason, so a developer whose plugin does not load
/// learns why. Fails when the loader's own text is dropped, or a refusal is
/// reported under another reason.
#[test]
fn a_refused_library_says_why() {
    use flui_hot_reload::{LoadError, ScenePlugin};

    let directory = FixtureDirectory::new("reasons");
    let missing = directory.path().join("not_built_yet.so");
    assert!(matches!(
        ScenePlugin::load(&missing),
        Err(LoadError::Missing { path }) if path == missing
    ));

    let garbage = directory.path().join("garbage.so");
    std::fs::write(&garbage, b"not a library").expect("write a file that is no library");
    let Err(LoadError::Open { message, .. }) = ScenePlugin::load(&garbage) else {
        panic!("a file that is no library is refused by the platform loader");
    };
    // Every Unix loader's text names the file it refused.
    #[cfg(unix)]
    assert!(
        message.contains("garbage.so"),
        "the loader's own text is kept: {message}"
    );
    #[cfg(not(unix))]
    assert!(!message.is_empty(), "the loader's own text is kept");

    let unrelated = compile_fixture(
        directory.path(),
        "unrelated",
        "#[unsafe(no_mangle)] pub extern \"C\" fn unrelated() {}",
    );
    assert!(matches!(
        ScenePlugin::load(&unrelated),
        Err(LoadError::NotAPlugin { .. })
    ));

    let foreign = compile_fixture(
        directory.path(),
        "foreign",
        r#"
#[unsafe(no_mangle)]
pub extern "C" fn flui_scene_build(_width: f64, _height: f64) -> *mut std::ffi::c_void {
    std::ptr::null_mut()
}
#[unsafe(no_mangle)]
pub extern "C" fn flui_scene_abi_token() -> u64 { 1 }
"#,
    );
    assert!(matches!(
        ScenePlugin::load(&foreign),
        Err(LoadError::AbiMismatch { plugin: 1, .. })
    ));

    let undroppable = compile_fixture(
        directory.path(),
        "undroppable",
        r#"
#[unsafe(no_mangle)]
pub extern "C" fn flui_scene_build(_width: f64, _height: f64) -> *mut std::ffi::c_void {
    std::ptr::null_mut()
}
#[unsafe(no_mangle)]
pub extern "C" fn flui_scene_abi_token() -> u64 { TOKEN }
"#,
    );
    assert!(matches!(
        ScenePlugin::load(&undroppable),
        Err(LoadError::MissingSymbol { symbol, .. }) if symbol == "flui_scene_drop"
    ));

    let undroppable_app = compile_fixture(
        directory.path(),
        "undroppable_app",
        r#"
#[unsafe(no_mangle)]
pub extern "C" fn flui_app_build(_width: f64, _height: f64) -> *mut std::ffi::c_void {
    std::ptr::null_mut()
}
#[unsafe(no_mangle)]
pub extern "C" fn flui_app_abi_token() -> u64 { TOKEN }
#[unsafe(no_mangle)]
pub extern "C" fn flui_scene_build(_width: f64, _height: f64) -> *mut std::ffi::c_void {
    std::ptr::null_mut()
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn flui_scene_drop(_ptr: *mut std::ffi::c_void) {}
#[unsafe(no_mangle)]
pub extern "C" fn flui_scene_abi_token() -> u64 { TOKEN }
"#,
    );
    assert!(matches!(
        ScenePlugin::load(&undroppable_app),
        Err(LoadError::MissingSymbol { symbol, .. }) if symbol == "flui_app_drop"
    ));
}
