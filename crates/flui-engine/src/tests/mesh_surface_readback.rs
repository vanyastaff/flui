//! A mesh material's surface drawn from a layer subtree of the retained scene (ADR-0438).
//!
//! A `MeshSurfaceLayer` holds a child boundary that paints a red half and a green half; a
//! chunk after it draws a `Scene3d` whose quad names the surface. The quad shows the halves
//! where its UVs put them, and a repaint of the child alone, drawn as a partial frame of the
//! retained target, shows on the quad in the frame it lands in while the pixels outside the
//! scene's box keep the previous frame's; that frame compiles no pipeline.

use std::sync::Arc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Offset, Rect, Size};
use flui_layer::{
    BoundaryContent, Chunk, DamageRegion, EffectLayer, MeshSurfaceLayer, Placement, Scene,
    SceneNodeId, SceneOp, SceneOwner, SceneWriter, SurfaceKey,
};
use flui_painting::scene3d::{
    Camera3d, DirectionalLight3d, LayerSurface, Mesh3d, MeshInstance3d, MeshSurfaceId, PbrMaterial,
    Scene3d,
};
use flui_painting::styling::Color;
use flui_painting::{Canvas, paint::Paint};

use crate::frame::damage::FramePlan;
use crate::tests::retained_capture::RetainedCapture;

const SIDE: u32 = 128;
const SURFACE: SurfaceKey = SurfaceKey::new((SIDE, SIDE), flui_foundation::SurfaceGeneration::ZERO);
const GREEN: [u8; 4] = [0, 255, 0, 255];

/// The scene's box: the quad covers its middle three quarters.
const VIEW: Rect<f64> = Rect::from_ltrb(8.0, 8.0, 104.0, 104.0);
/// The surface's logical size, its child laid out over it.
const CHILD: Size = Size::new(80.0, 40.0);

/// A device pixel on the quad's left half and one on its right half.
const LEFT: (u32, u32) = (37, 56);
const RIGHT: (u32, u32) = (75, 56);

struct Retained {
    owner: SceneOwner,
    child: SceneNodeId,
}

/// The child's content: `left` over its left half, `right` over its right half.
fn publish_child(writer: &mut SceneWriter<'_>, node: SceneNodeId, left: Color, right: Color) {
    let version = writer.next_content_version().expect("a content version");
    let mut canvas = Canvas::new();
    let half = CHILD.width / 2.0;
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, half, CHILD.height),
        &Paint::fill(left),
    );
    canvas.draw_rect(
        Rect::from_xywh(half, 0.0, half, CHILD.height),
        &Paint::fill(right),
    );
    let mut content = BoundaryContent::builder();
    content.chunk(Arc::new(Chunk::new(
        RenderId::new(3),
        0,
        version,
        canvas.finish(),
    )));
    writer.push(SceneOp::Publish {
        node,
        content: Arc::new(content.finish()),
    });
}

/// A white quad seen face on through an orthographic camera, lit from the front, its base
/// colour texture the surface `id`.
fn scene(id: MeshSurfaceId) -> Scene3d {
    let camera =
        Camera3d::orthographic([0.0, 0.0, 2.5], [0.0, 0.0, 0.0], 1.0).with_clip_planes(0.1, 10.0);
    Scene3d::new(camera)
        .with_lights(vec![DirectionalLight3d::new(
            [0.0, 0.0, -1.0],
            [1.0, 1.0, 1.0],
            3.0,
        )])
        .with_instance(MeshInstance3d::new(
            Mesh3d::quad(1.5, 1.5),
            PbrMaterial::from_color(Color::WHITE, 0.9),
            Matrix4::IDENTITY,
        ))
        .with_layer_surface(0, LayerSurface::new(id, CHILD))
}

impl Retained {
    fn new() -> Self {
        let id = MeshSurfaceId::mint();
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let child = writer.mint_node();
        publish_child(&mut writer, child, Color::RED, Color::GREEN);
        let version = writer.next_content_version().expect("a content version");
        let mut view = Canvas::new();
        view.draw_scene3d(VIEW, scene(id));
        let mut content = BoundaryContent::builder();
        content.push_effect(
            EffectLayer::from(MeshSurfaceLayer::new(
                id,
                Rect::from_origin_size(VIEW.min, CHILD),
                VIEW,
            )),
            RenderId::new(2),
            0,
        );
        content.slot(child);
        content.pop_effect();
        content.chunk(Arc::new(Chunk::new(
            RenderId::new(2),
            0,
            version,
            view.finish(),
        )));
        writer.push(SceneOp::Place {
            node: child,
            placement: Placement::try_new(Offset::new(VIEW.left(), VIEW.top()))
                .expect("a finite offset"),
        });
        writer.push(SceneOp::Publish {
            node: root,
            content: Arc::new(content.finish()),
        });
        owner.apply(SURFACE).expect("the scene applies");
        Self { owner, child }
    }

    /// Repaints the child alone and answers the damage of the patch.
    fn repaint_child(&mut self, left: Color, right: Color) -> DamageRegion {
        let mut writer = self.owner.writer();
        publish_child(&mut writer, self.child, left, right);
        self.owner.apply(SURFACE).expect("a repaint applies");
        self.owner.patch_damage()
    }

    fn render(&self, capture: &mut RetainedCapture, damage: DamageRegion) -> Vec<u8> {
        capture.apply_damage(damage);
        capture
            .render_scene(&Scene::from_version(self.owner.current().clone()))
            .expect("the frame renders");
        capture.read_rgba().expect("readback")
    }
}

fn px(pixels: &[u8], (x, y): (u32, u32)) -> [u8; 4] {
    let i = ((y * SIDE + x) * 4) as usize;
    [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
}

/// Whether `pixel` is lit `channel` (0 red, 1 green, 2 blue): that channel bright, the other
/// two dark.
fn shows(pixel: [u8; 4], channel: usize) -> bool {
    (0..3).all(|c| {
        if c == channel {
            pixel[c] > 110
        } else {
            pixel[c] < 60
        }
    })
}

#[test]
fn a_mesh_shows_its_layer_surface_and_follows_a_repaint_of_the_child() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    let mut retained = Retained::new();
    let pixels = retained.render(
        &mut capture,
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
    );
    let (left, right) = (px(&pixels, LEFT), px(&pixels, RIGHT));
    assert!(
        shows(left, 0),
        "the child's red half on the quad's left: {left:?}"
    );
    assert!(
        shows(right, 1),
        "the child's green half on the quad's right: {right:?}"
    );
    // A one-pixel damage moves the capture onto its retained target, and a
    // second draws the first partial frame, which builds the pipeline a
    // partial frame clears its damage with.
    let warm = DamageRegion::Region(flui_layer::Region::new(
        flui_layer::DamageRect::try_covering(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0), SURFACE.size)
            .expect("a finite rect")
            .expect("a rect on the surface"),
    ));
    retained.render(&mut capture, warm);
    retained.render(&mut capture, warm);
    let sentinel = (112, 112, 8, 8);
    capture.paint_retained(sentinel, GREEN);

    let damage = retained.repaint_child(Color::BLUE, Color::GREEN);
    assert!(matches!(damage, DamageRegion::Region(_)), "{damage:?}");
    let pixels = retained.render(&mut capture, damage);
    assert!(
        matches!(capture.last_plan(), Some(FramePlan::RetainedPartial(_))),
        "{:?}",
        capture.last_plan()
    );
    assert_eq!(
        capture.counters().pipeline_builds,
        0,
        "a frame that records the surface again compiles no pipeline"
    );
    let (left, right) = (px(&pixels, LEFT), px(&pixels, RIGHT));
    assert!(
        shows(left, 2),
        "the repainted half is blue on the quad: {left:?}"
    );
    assert!(shows(right, 1), "the other half stays green: {right:?}");
    assert_eq!(
        px(&pixels, (116, 116)),
        GREEN,
        "outside the scene's box, the previous frame's pixels"
    );
}

/// A display list inside a `MeshSurfaceLayer`'s subtree that faults is left
/// out through the same `ChunkScope` as anywhere else: its draws rewind, its
/// sibling draws onto the surface, and the frame presents with
/// `chunks_left_out == 1` (ADR-0463).
#[test]
fn a_fault_inside_a_mesh_surface_is_left_out_and_its_sibling_draws() {
    use flui_foundation::LayerFault;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
    let id = MeshSurfaceId::mint();
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let child = writer.mint_node();
    let half = CHILD.width / 2.0;

    // Chunk 1 (left half): draws red then faults on an unrepresentable
    // gradient radius (`1e100`, past `f32::MAX`).
    let v1 = writer.next_content_version().expect("v1");
    let mut bad = Canvas::new();
    bad.draw_rect(
        Rect::from_xywh(0.0, 0.0, half, CHILD.height),
        &Paint::fill(Color::RED),
    );
    let mut fault_paint = Paint::fill(Color::WHITE);
    fault_paint.shader = Some(flui_painting::paint::Shader::radial_gradient(
        Offset::new(8.0, 8.0),
        1e100,
        [Color::RED, Color::BLUE],
        flui_painting::paint::TileMode::Clamp,
        None,
        None,
    ));
    bad.draw_rect(Rect::from_xywh(0.0, 0.0, half, CHILD.height), &fault_paint);

    // Chunk 2 (right half): healthy green sibling.
    let v2 = writer.next_content_version().expect("v2");
    let mut good = Canvas::new();
    good.draw_rect(
        Rect::from_xywh(half, 0.0, half, CHILD.height),
        &Paint::fill(Color::GREEN),
    );

    let mut child_content = BoundaryContent::builder();
    child_content.chunk(Arc::new(Chunk::new(RenderId::new(3), 0, v1, bad.finish())));
    child_content.chunk(Arc::new(Chunk::new(RenderId::new(4), 0, v2, good.finish())));
    writer.push(SceneOp::Publish {
        node: child,
        content: Arc::new(child_content.finish()),
    });

    let v_root = writer.next_content_version().expect("v_root");
    let mut view = Canvas::new();
    view.draw_scene3d(VIEW, scene(id));
    let mut root_content = BoundaryContent::builder();
    root_content.push_effect(
        EffectLayer::from(MeshSurfaceLayer::new(
            id,
            Rect::from_origin_size(VIEW.min, CHILD),
            VIEW,
        )),
        RenderId::new(2),
        0,
    );
    root_content.slot(child);
    root_content.pop_effect();
    root_content.chunk(Arc::new(Chunk::new(
        RenderId::new(2),
        0,
        v_root,
        view.finish(),
    )));
    writer.push(SceneOp::Place {
        node: child,
        placement: Placement::try_new(Offset::new(VIEW.left(), VIEW.top()))
            .expect("a finite offset"),
    });
    writer.push(SceneOp::Publish {
        node: root,
        content: Arc::new(root_content.finish()),
    });
    owner.apply(SURFACE).expect("scene applies");

    capture.apply_damage(DamageRegion::Full(flui_layer::FullReason::FirstFrame));
    capture
        .render_scene(&Scene::from_version(owner.current().clone()))
        .expect("frame presents despite fault inside mesh surface");

    let counters = capture.counters();
    assert_eq!(counters.chunks_left_out, 1);
    assert_eq!(
        counters.first_left_out.map(|left| left.kind),
        Some(LayerFault::Geometry)
    );
    let pixels = capture.read_rgba().expect("readback");
    let (left, right) = (px(&pixels, LEFT), px(&pixels, RIGHT));
    assert!(
        !shows(left, 0),
        "faulted chunk's red half was rewound: {left:?}"
    );
    assert!(
        shows(right, 1),
        "healthy sibling's green half still drew onto the surface: {right:?}"
    );
}

/// Two surfaces on two quads that cross at the middle of the view: each is seen on the side where
/// its quad is the nearer, which no order of flat pictures shows (ADR-0438 §4). The scene takes
/// each surface by its id, so exchanging the two exchanges the sides.
#[test]
fn two_surfaces_of_a_scene_cross_by_depth() {
    use std::f64::consts::FRAC_PI_4;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (red, green) = (MeshSurfaceId::mint(), MeshSurfaceId::mint());
    // A quad turned by a positive angle about Y has its left side towards the camera.
    for ((left_near, right_near), channels) in [((red, green), (0, 1)), ((green, red), (1, 0))] {
        let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let mut content = BoundaryContent::builder();
        for (index, (id, color)) in [(red, Color::RED), (green, Color::GREEN)]
            .into_iter()
            .enumerate()
        {
            let owner = RenderId::new(3 + index);
            let version = writer.next_content_version().expect("a content version");
            let mut child = Canvas::new();
            let bounds = Rect::from_origin_size(VIEW.min, CHILD);
            child.draw_rect(bounds, &Paint::fill(color));
            content.push_effect(
                EffectLayer::from(MeshSurfaceLayer::new(id, bounds, VIEW)),
                owner,
                0,
            );
            content.chunk(Arc::new(Chunk::new(owner, 0, version, child.finish())));
            content.pop_effect();
        }
        let quad = |turn: f64| {
            MeshInstance3d::new(
                Mesh3d::quad(1.5, 1.5),
                PbrMaterial::from_color(Color::WHITE, 0.9),
                Matrix4::rotation_y(turn),
            )
        };
        let crossed = Scene3d::new(
            Camera3d::orthographic([0.0, 0.0, 2.5], [0.0, 0.0, 0.0], 1.0)
                .with_clip_planes(0.1, 10.0),
        )
        .with_lights(vec![DirectionalLight3d::new(
            [0.0, 0.0, -1.0],
            [1.0, 1.0, 1.0],
            3.0,
        )])
        .with_instance(quad(FRAC_PI_4))
        .with_instance(quad(-FRAC_PI_4))
        .with_layer_surface(0, LayerSurface::new(left_near, CHILD))
        .with_layer_surface(1, LayerSurface::new(right_near, CHILD));
        let version = writer.next_content_version().expect("a content version");
        let mut view = Canvas::new();
        view.draw_scene3d(VIEW, crossed);
        content.chunk(Arc::new(Chunk::new(
            RenderId::new(2),
            0,
            version,
            view.finish(),
        )));
        writer.push(SceneOp::Publish {
            node: root,
            content: Arc::new(content.finish()),
        });
        owner.apply(SURFACE).expect("the scene applies");
        capture.apply_damage(DamageRegion::Full(flui_layer::FullReason::FirstFrame));
        capture
            .render_scene(&Scene::from_version(owner.current().clone()))
            .expect("the frame renders");
        let pixels = capture.read_rgba().expect("readback");
        let (left, right) = (px(&pixels, LEFT), px(&pixels, RIGHT));
        assert!(
            shows(left, channels.0) && shows(right, channels.1),
            "each side shows the nearer quad's surface: {left:?} and {right:?}, want {channels:?}"
        );
    }
}

/// A surface shown seven times as large as it is laid out keeps its edge, where one rasterised at
/// its own size has a texel of the edge over seven pixels (ADR-0568).
///
/// Red-check: leave the layer's zoom out of `begin_mesh_surface`.
/// ```diff
/// src/painter/mesh_surface.rs
/// -        let [zoom_x, zoom_y] = layer.zoom();
/// +        let [zoom_x, zoom_y] = [1.0; 2];
/// ```
#[test]
fn a_magnified_surface_keeps_its_edges() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let size = Size::new(10.0, 10.0);
    let id = MeshSurfaceId::mint();
    let shown = scene(id).with_layer_surface(0, LayerSurface::new(id, size));
    let zoom = shown.surface_zoom(0, size, VIEW.size());
    assert_eq!(zoom, [8.0, 8.0], "72 pixels over 10 units, in steps");
    // The pixels of a row that show neither half.
    let blurred = |zoom: [f64; 2]| {
        let mut capture = renderer.retained_capture((SIDE, SIDE)).expect("capture");
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let bounds = Rect::from_origin_size(VIEW.min, size);
        let mut child = Canvas::new();
        for (x, color) in [(0.0, Color::RED), (5.0, Color::GREEN)] {
            let half = Rect::from_xywh(bounds.left() + x, bounds.top(), 5.0, 10.0);
            child.draw_rect(half, &Paint::fill(color));
        }
        let mut view = Canvas::new();
        view.draw_scene3d(VIEW, shown.clone());
        let mut content = BoundaryContent::builder();
        let layer = MeshSurfaceLayer::new(id, bounds, VIEW).with_zoom(zoom);
        content.push_effect(EffectLayer::from(layer), RenderId::new(3), 0);
        for (at, canvas) in [(3, child), (2, view)] {
            let version = writer.next_content_version().expect("a content version");
            let chunk = Chunk::new(RenderId::new(at), 0, version, canvas.finish());
            content.chunk(Arc::new(chunk));
            if at == 3 {
                content.pop_effect();
            }
        }
        writer.push(SceneOp::Publish {
            node: root,
            content: Arc::new(content.finish()),
        });
        owner.apply(SURFACE).expect("the scene applies");
        capture.apply_damage(DamageRegion::Full(flui_layer::FullReason::FirstFrame));
        capture
            .render_scene(&Scene::from_version(owner.current().clone()))
            .expect("the frame renders");
        let pixels = capture.read_rgba().expect("readback");
        (LEFT.0..=RIGHT.0)
            .map(|x| px(&pixels, (x, LEFT.1)))
            .filter(|pixel| !shows(*pixel, 0) && !shows(*pixel, 1))
            .count()
    };
    let (sharp, soft) = (blurred(zoom), blurred([1.0; 2]));
    assert!(
        sharp <= 2 && soft >= 4,
        "{sharp} pixels between the halves, and {soft} at the surface's own size"
    );
}
