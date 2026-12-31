//! A slot's cache serves an image only for the scene it shows, and only once per frame
//! renders a scene drawn twice.

use std::sync::Arc;

use flui_foundation::geometry::Matrix4;
use flui_painting::{
    scene3d::{Camera3d, Mesh3d, MeshInstance3d, PbrMaterial, Scene3d},
    styling::Color,
};

use super::{SceneImageCache, SceneImageKey};

fn device() -> wgpu::Device {
    crate::testing::noop_probe(Arc::new(crate::testing::FakeDisplay))
        .device
        .device
}

fn scene(color: Color) -> Arc<Scene3d> {
    Arc::new(
        Scene3d::new(Camera3d::default()).with_instance(MeshInstance3d::new(
            Mesh3d::quad(1.0, 1.0),
            PbrMaterial::from_color(color, 0.5),
            Matrix4::IDENTITY,
        )),
    )
}

/// One key for every scene, as two scenes whose content hashes collide share one.
fn shared_key() -> SceneImageKey {
    SceneImageKey {
        content: 7,
        logical: (16.0_f64.to_bits(), 16.0_f64.to_bits()),
        px: (16, 16),
        format: wgpu::TextureFormat::Rgba8Unorm,
        headroom: 1.0_f32.to_bits(),
    }
}

/// Two frames render `scene` under `key`, so the second admits it and commits.
fn keep(
    cache: &mut SceneImageCache,
    device: &wgpu::Device,
    key: SceneImageKey,
    scene: &Arc<Scene3d>,
) {
    assert!(
        cache.rendered(device, key, scene).is_none(),
        "the first render notes the key"
    );
    cache.commit();
    assert!(
        cache.rendered(device, key, scene).is_some(),
        "the second admits"
    );
    cache.commit();
}

/// A scene that shares a kept image's key but not its content misses: the look-up
/// compares the scenes, so a hash collision renders again rather than show another
/// scene's image.
///
/// Red-check: let `KeptImage::shows` answer every scene, and the other scene hits.
/// ```diff
/// src/replay/scene3d/kept.rs
/// -        std::ptr::eq(Arc::as_ptr(&self.scene), scene) || *self.scene == *scene
/// +        true
/// ```
#[test]
fn a_key_collision_misses() {
    let device = device();
    let (shown, other) = (scene(Color::RED), scene(Color::BLUE));
    let key = shared_key();
    let mut cache = SceneImageCache::default();
    keep(&mut cache, &device, key, &shown);
    assert!(cache.look_up(&key, &shown).is_some(), "the scene kept hits");
    assert!(
        cache.look_up(&key, &other).is_none(),
        "another scene under the same key misses"
    );
}

/// A scene drawn twice in one frame, as two draws or two passes of a partial frame,
/// renders once: the second draw finds the image the first admitted.
///
/// Red-check: drop the look-up of the open frame's admitted images, and the second draw
/// misses and renders again.
/// ```diff
/// src/replay/scene3d/kept.rs
/// -        self.admitted
/// -            .iter()
/// -            .find(|(admitted, image)| admitted == key && image.shows(scene))
/// -            .map(|(_, image)| image.view.clone())
/// +        None
/// ```
#[test]
fn a_scene_drawn_twice_in_a_frame_renders_once() {
    let device = device();
    let shown = scene(Color::RED);
    let key = shared_key();
    let mut cache = SceneImageCache::default();
    assert!(cache.rendered(&device, key, &shown).is_none());
    cache.commit();
    assert!(
        cache.look_up(&key, &shown).is_none(),
        "the first draw misses"
    );
    let admitted = cache
        .rendered(&device, key, &shown)
        .expect("the second frame admits");
    let again = cache
        .look_up(&key, &shown)
        .expect("the second draw of the frame finds the admitted image");
    assert_eq!(again, admitted, "the view of the one admitted image");
    assert!(
        cache.look_up(&key, &scene(Color::BLUE)).is_none(),
        "the admitted image shows its own scene only"
    );
}
