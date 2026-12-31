use std::sync::mpsc;
use std::time::Instant;

use super::*;

/// An artifact path under a fresh scratch directory, which does not exist yet.
fn scratch_artifact(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "flui-hot-reload-hook-{}-{test}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir.join("artifact.json")
}

/// The stamp a watcher compares: the file's modification time.
fn file_stamp(path: &Path) -> (PathBuf, Option<std::time::SystemTime>) {
    let modified = std::fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok();
    (path.to_path_buf(), modified)
}

const FILE: ArtifactWatch = ArtifactWatch {
    stamp: file_stamp,
    what: "test artifact",
};

/// A wake that reports each call on a channel.
fn channel_wake() -> (ReloadWake, mpsc::Receiver<()>) {
    let (sender, receiver) = mpsc::channel();
    (
        ReloadWake::new(move || {
            let _ = sender.send(());
        }),
        receiver,
    )
}

#[test]
fn an_artifact_change_wakes_the_host() {
    let path = scratch_artifact("artifact-change");
    let changed = Arc::new(AtomicBool::new(false));
    let (wake, wakes) = channel_wake();
    let watcher = ArtifactWatcher::spawn(
        &path,
        Duration::from_millis(10),
        Arc::clone(&changed),
        wake,
        FILE,
    )
    .expect("the watcher starts");
    std::thread::sleep(Duration::from_millis(50));
    assert!(wakes.try_recv().is_err(), "no change, no wake");
    assert!(!changed.load(Ordering::Acquire), "no change is recorded");

    // The artifact appears after the watcher read its baseline, when no file was there.
    std::fs::write(&path, b"a rebuilt artifact").expect("write the artifact");
    // Timing-bounded: the watcher polls every 10 ms, the bound is generous.
    wakes
        .recv_timeout(Duration::from_secs(10))
        .expect("the watcher woke the host after the artifact appeared");
    assert!(
        changed.load(Ordering::Acquire),
        "the change is recorded by the time the host wakes"
    );

    drop(watcher);
    let _ = std::fs::remove_dir_all(path.parent().expect("scratch dir"));
}

#[test]
fn dropping_a_watcher_joins_its_thread() {
    let path = scratch_artifact("drop-joins");
    let token = Arc::new(());
    let held = Arc::clone(&token);
    let watcher = ArtifactWatcher::spawn(
        &path,
        Duration::from_millis(10),
        Arc::new(AtomicBool::new(false)),
        ReloadWake::new(move || {
            let _ = &held;
        }),
        FILE,
    )
    .expect("the watcher starts");
    assert!(Arc::strong_count(&token) > 1, "the watcher holds the wake");

    let started = Instant::now();
    drop(watcher);
    assert_eq!(
        Arc::strong_count(&token),
        1,
        "drop returned only after the watcher thread (and its wake) were gone"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the join is bounded"
    );
    let _ = std::fs::remove_dir_all(path.parent().expect("scratch dir"));
}

fn scene_frame_without_a_loaded_plugin_draws_nothing() {
    let path = scratch_artifact("no-scene").with_file_name(ScenePluginHook::LIBRARY_NAME);
    let mut hook = ScenePluginHook::new(&path);
    let mut renders = 0;
    // SAFETY: no image is loaded, and this callback retains no scene data.
    #[expect(unsafe_code, reason = "`scene_frame` is an `unsafe fn`")]
    let rendered = unsafe {
        hook.scene_frame(100.0, 100.0, &mut |_scene, _reset_fonts| {
            renders += 1;
            true
        })
    };
    assert!(!rendered);
    assert_eq!(renders, 0, "no plugin, nothing rendered");
    let _ = std::fs::remove_dir_all(path.parent().expect("scratch dir"));
}

#[test]
fn the_device_library_path_is_where_flui_run_scene_pushes_it() {
    assert_eq!(
        ScenePluginHook::device_library_path(Some(Path::new("/data/data/com.example/files"))),
        Path::new("/data/data/com.example/files/libflui_scene.so")
    );
    assert_eq!(
        ScenePluginHook::device_library_path(None),
        Path::new("/data/local/tmp/libflui_scene.so")
    );
}

fn first_render_and_replacement_reset_fonts() {
    let path = scratch_artifact("font-reset-generations");
    let mut hook = ScenePluginHook::new(&path);
    let scene = Scene::default();
    assert!(ScenePluginHook::render_loaded_scene(
        &mut hook.pending_font_reset,
        &scene,
        &mut |_, reset| {
            assert!(reset, "first image requires its own font namespace");
            true
        }
    ));
    hook.observe_image_update(false);
    assert!(ScenePluginHook::render_loaded_scene(
        &mut hook.pending_font_reset,
        &scene,
        &mut |_, reset| {
            assert!(!reset, "successful rendering acknowledged the reset");
            true
        }
    ));
    hook.observe_image_update(true);
    assert!(ScenePluginHook::render_loaded_scene(
        &mut hook.pending_font_reset,
        &scene,
        &mut |_, reset| {
            assert!(reset, "replacement image may reuse font identifiers");
            true
        }
    ));
    assert!(ScenePluginHook::render_loaded_scene(
        &mut hook.pending_font_reset,
        &scene,
        &mut |_, reset| {
            assert!(!reset, "replacement reset acknowledged exactly once");
            true
        }
    ));
    let _ = std::fs::remove_dir_all(path.parent().expect("scratch directory"));
}

fn failed_render_preserves_font_reset_for_retry() {
    let path = scratch_artifact("font-reset-refusal");
    let mut hook = ScenePluginHook::new(&path);
    let scene = Scene::default();
    assert!(!ScenePluginHook::render_loaded_scene(
        &mut hook.pending_font_reset,
        &scene,
        &mut |_, reset| {
            assert!(reset);
            false
        }
    ));
    hook.observe_image_update(false);
    assert!(ScenePluginHook::render_loaded_scene(
        &mut hook.pending_font_reset,
        &scene,
        &mut |_, reset| {
            assert!(reset, "unchanged image must still retry the failed reset");
            true
        }
    ));
    assert!(ScenePluginHook::render_loaded_scene(
        &mut hook.pending_font_reset,
        &scene,
        &mut |_, reset| {
            assert!(!reset);
            true
        }
    ));
    let _ = std::fs::remove_dir_all(path.parent().expect("scratch directory"));
}

fn panicking_render_preserves_font_reset_for_retry() {
    let path = scratch_artifact("font-reset-panic");
    let mut hook = ScenePluginHook::new(&path);
    let scene = Scene::default();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ScenePluginHook::render_loaded_scene(
            &mut hook.pending_font_reset,
            &scene,
            &mut |_, reset| {
                assert!(reset);
                panic!("render failure");
            },
        );
    }));
    assert!(outcome.is_err());
    hook.observe_image_update(false);
    assert!(ScenePluginHook::render_loaded_scene(
        &mut hook.pending_font_reset,
        &scene,
        &mut |_, reset| {
            assert!(
                reset,
                "unwinding render cannot acknowledge the namespace reset"
            );
            true
        }
    ));
    assert!(ScenePluginHook::render_loaded_scene(
        &mut hook.pending_font_reset,
        &scene,
        &mut |_, reset| {
            assert!(!reset);
            true
        }
    ));
    let _ = std::fs::remove_dir_all(path.parent().expect("scratch directory"));
}

#[test]
fn scene_frame_reset_recovery_matrix() {
    let cases: &[(&str, fn())] = &[
        (
            "no_plugin",
            scene_frame_without_a_loaded_plugin_draws_nothing,
        ),
        (
            "first_and_replacement",
            first_render_and_replacement_reset_fonts,
        ),
        (
            "render_refused",
            failed_render_preserves_font_reset_for_retry,
        ),
        (
            "render_panicked",
            panicking_render_preserves_font_reset_for_retry,
        ),
    ];
    let mut failures = Vec::new();
    for &(name, case) in cases {
        if std::panic::catch_unwind(case).is_err() {
            failures.push(name);
        }
    }
    assert!(failures.is_empty(), "failed cases: {failures:?}");
}

/// A watcher thread that died on a panic hands its payload to the join.
/// Fails when the join drops the payload outside containment: the payload's
/// destructor panics again, out of `Drop`.
#[test]
fn a_watcher_that_panicked_is_joined_with_its_payload_contained() {
    struct PanicsOnDrop;
    impl Drop for PanicsOnDrop {
        fn drop(&mut self) {
            panic!("the payload's destructor panicked");
        }
    }
    let watcher = ArtifactWatcher {
        stop: Arc::new(AtomicBool::new(false)),
        handle: Some(std::thread::spawn(|| std::panic::panic_any(PanicsOnDrop))),
    };
    let dropped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(watcher)));
    assert!(dropped.is_ok(), "dropping the watcher does not panic");
}

/// The end of a run is told to the watcher, which does not wait out its interval.
///
/// Red-check: join without waking the thread.
/// ```diff
/// src/hook.rs
/// -            handle.thread().unpark();
/// ```
#[test]
fn a_watcher_ends_within_its_interval() {
    let path = scratch_artifact("ends-within-its-interval");
    let (wake, wakes) = channel_wake();
    let watcher = ArtifactWatcher::spawn(
        &path,
        Duration::from_secs(40),
        Arc::new(AtomicBool::new(false)),
        wake,
        FILE,
    )
    .expect("the watcher starts");
    // One look, asked for ahead of its time, shows that the thread runs: it is in its wait again after it.
    std::fs::write(&path, b"a rebuilt artifact").expect("write the artifact");
    let thread = watcher.handle.as_ref().expect("the watcher has its thread");
    thread.thread().unpark();
    wakes
        .recv_timeout(Duration::from_secs(10))
        .expect("the watcher looked");
    let asked = Instant::now();
    drop(watcher);
    assert!(
        asked.elapsed() < Duration::from_secs(20),
        "it waited out its interval"
    );
    let _ = std::fs::remove_dir_all(path.parent().expect("scratch dir"));
}
