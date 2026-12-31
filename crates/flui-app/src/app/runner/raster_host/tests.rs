//! The raster host over the engine's scripted slots: what a window's frames,
//! surface changes and lent scenes ask of its slot (ADR-0305).

use std::sync::Arc;

use flui_engine::{
    Error as EngineError, RasterPlacement,
    device::DeviceHealth,
    surface::SurfaceState,
    testing::{FakeWindow, ScriptedAnswer, ScriptedSlots, SlotCall},
};
use flui_foundation::{
    PresentationAddress, PresentationId, UiRuntimeId,
    geometry::{Offset, Rect},
};
use flui_layer::{DamageMode, DamageRegion, ScenePublication};
use flui_runtime::sink::{FrameSettlement, SubmitVerdict};

use super::{
    RasterFactory, RasterHost, RasterSlot, RestorePace, SharedRasterHost, damage_mode_from,
    raster_slot::ThreadSettled, slot_surface::SurfaceWants,
};

pub(super) const SIZE: (u32, u32) = (640, 480);

pub(super) fn address() -> PresentationAddress {
    PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(1),
        presentation_id: PresentationId::new(1),
    }
}

/// A host over scripted slots with one window attached, unsized.
fn host() -> (RasterHost, ScriptedSlots) {
    let slots = ScriptedSlots::new();
    let mut host = RasterHost::new(
        RasterFactory::Scripted(slots.clone()),
        RasterPlacement::Inline,
    );
    host.attach_target(
        Arc::new(FakeWindow::new(1)),
        None,
        address(),
        &crate::app::AppConfig::default(),
        None,
        None,
    )
    .expect("the scripted backend attaches any window");
    (host, slots)
}

/// The record's surface state of the window's slot.
fn hold(host: &RasterHost) -> SurfaceState {
    let placed = host.placed.as_ref().expect("placed");
    let slot = placed.slots.get(&address()).expect("attached");
    placed
        .sender
        .slot_status(slot.slot)
        .expect("held")
        .surface
        .state
}

fn restores(slots: &ScriptedSlots) -> usize {
    slots
        .calls()
        .iter()
        .filter(|call| matches!(call, SlotCall::Restore(_)))
        .count()
}

fn renders(slots: &ScriptedSlots) -> Vec<DamageRegion> {
    slots
        .renders()
        .into_iter()
        .map(|(_, damage)| damage)
        .collect()
}

fn ten_by_ten_chunk(
    owner_id: usize,
    version: flui_layer::ContentVersion,
) -> Arc<flui_layer::Chunk> {
    let mut canvas = flui_painting::Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 10.0, 10.0),
        &flui_painting::paint::Paint::fill(flui_painting::styling::Color::RED),
    );
    Arc::new(flui_layer::Chunk::new(
        flui_foundation::RenderId::new(owner_id),
        0,
        version,
        canvas.finish(),
    ))
}

/// A retained scene: a root slotting one 10x10 boundary placed at `at`.
pub(super) struct TestScene {
    owner: flui_layer::SceneOwner,
    child: flui_layer::SceneNodeId,
    /// The epoch of the frame last submitted, as the UI runtime mints it.
    epoch: flui_foundation::FrameEpoch,
}

const PRODUCER_SURFACE: flui_layer::SurfaceKey =
    flui_layer::SurfaceKey::new(SIZE, flui_foundation::SurfaceGeneration::ZERO);

impl TestScene {
    pub(super) fn new(at: Offset<f64>) -> Self {
        use flui_layer::{BoundaryContent, SceneOp};
        let mut owner = flui_layer::SceneOwner::new();
        let child;
        {
            let mut writer = owner.writer();
            let root = writer.current().root();
            child = writer.mint_node();
            let version = writer.next_content_version().expect("a version");
            let mut leaf = BoundaryContent::builder();
            leaf.chunk(ten_by_ten_chunk(2, version));
            writer.push(SceneOp::Publish {
                node: child,
                content: Arc::new(leaf.finish()),
            });
            let mut top = BoundaryContent::builder();
            top.slot(child);
            writer.push(SceneOp::Publish {
                node: root,
                content: Arc::new(top.finish()),
            });
            writer.push(SceneOp::Place {
                node: child,
                placement: flui_layer::Placement::try_new(at).expect("finite"),
            });
        }
        owner.apply(PRODUCER_SURFACE).expect("the first version");
        Self {
            owner,
            child,
            epoch: flui_foundation::FrameEpoch::ZERO,
        }
    }

    fn publication(&self) -> ScenePublication {
        self.owner.publication()
    }

    fn acknowledge(&mut self, id: flui_layer::SceneVersionId) {
        drop(self.owner.completed(Some(id)));
    }

    /// Republishes the child with fresh content at `at`.
    fn republish_child(&mut self, at: Offset<f64>, owner_id: usize) {
        use flui_layer::{BoundaryContent, SceneOp};
        {
            let mut writer = self.owner.writer();
            let version = writer.next_content_version().expect("a version");
            let mut leaf = BoundaryContent::builder();
            leaf.chunk(ten_by_ten_chunk(owner_id, version));
            writer.push(SceneOp::Publish {
                node: self.child,
                content: Arc::new(leaf.finish()),
            });
            writer.push(SceneOp::Place {
                node: self.child,
                placement: flui_layer::Placement::try_new(at).expect("finite"),
            });
        }
        self.owner.apply(PRODUCER_SURFACE).expect("a patch");
    }

    fn apply_empty_patch(&mut self) {
        let _ = self.owner.writer();
        self.owner.apply(PRODUCER_SURFACE).expect("an empty patch");
    }

    /// The epoch of the next frame submitted.
    fn next_epoch(&mut self) -> flui_foundation::FrameEpoch {
        self.epoch = self.epoch.next();
        self.epoch
    }

    /// Submit the newest version and acknowledge it once shown.
    pub(super) fn submit(&mut self, host: &mut RasterHost) -> SubmitVerdict {
        let publication = self.publication();
        let id = publication.scene.id();
        let verdict = host.submit(address(), SIZE, self.next_epoch(), publication);
        if matches!(verdict, SubmitVerdict::Presented | SubmitVerdict::NoPresent) {
            self.acknowledge(id);
        }
        verdict
    }
}

pub(super) const AT: Offset<f64> = Offset::new(100.0, 50.0);

/// A boundary that changed reaches the executor as the rectangle it covers;
/// only the window's first frame is full.
fn a_changed_boundary_reaches_the_backend_as_a_dirty_rect() {
    let (mut host, slots) = host();
    let mut scene = TestScene::new(AT);
    assert_eq!(scene.submit(&mut host), SubmitVerdict::Presented);
    scene.republish_child(AT, 3);
    assert_eq!(scene.submit(&mut host), SubmitVerdict::Presented);
    let expected =
        flui_layer::DamageRect::try_covering(Rect::from_xywh(100.0, 50.0, 10.0, 10.0), SIZE)
            .expect("finite")
            .expect("on the surface");
    let renders = renders(&slots);
    assert!(matches!(renders[0], DamageRegion::Full(_)), "{renders:?}");
    assert!(
        matches!(renders[1], DamageRegion::Region(region) if region.bounds() == expected),
        "{renders:?}"
    );
}

/// A version with nothing changed since the one shown reaches the executor
/// as unchanged, for the backend to skip.
fn an_unchanged_scene_reaches_the_backend_unchanged() {
    let (mut host, slots) = host();
    let mut scene = TestScene::new(AT);
    assert_eq!(scene.submit(&mut host), SubmitVerdict::Presented);
    scene.apply_empty_patch();
    assert!(matches!(
        scene.publication().damage,
        DamageRegion::Unchanged
    ));
    let _ = scene.submit(&mut host);
    assert_eq!(renders(&slots)[1], DamageRegion::Unchanged);
}

/// `FLUI_DAMAGE` turns damage off with `off`, in any case and with spaces
/// around it, and nothing else does, a typo included.
fn the_damage_variable_selects_the_mode() {
    for off in ["off", "OFF", " Off "] {
        assert_eq!(damage_mode_from(Some(off)), DamageMode::Off, "{off:?}");
    }
    for on in [
        None,
        Some(""),
        Some("on"),
        Some("ON"),
        Some("of"),
        Some("0"),
    ] {
        assert_eq!(damage_mode_from(on), DamageMode::default(), "{on:?}");
    }
}

/// With damage off every frame reaches the executor full.
fn damage_off_sends_every_frame_full_and_retains_nothing() {
    let (mut host, slots) = host();
    host.placed
        .as_mut()
        .expect("placed")
        .slots
        .get_mut(&address())
        .expect("attached")
        .base
        .set_mode(DamageMode::Off);
    let mut scene = TestScene::new(AT);
    for frame in 0..3_usize {
        assert_eq!(scene.submit(&mut host), SubmitVerdict::Presented);
        scene.republish_child(AT, frame + 10);
    }
    let renders = renders(&slots);
    assert_eq!(renders.len(), 3);
    assert!(
        renders
            .iter()
            .all(|damage| matches!(damage, DamageRegion::Full(_))),
        "{renders:?}"
    );
}

/// A publication whose base the window never showed cannot apply its
/// damage: it draws full.
fn a_base_mismatch_renders_full() {
    let (mut host, slots) = host();
    // The window shows a version of another lineage.
    let mut other = TestScene::new(AT);
    assert_eq!(other.submit(&mut host), SubmitVerdict::Presented);

    // The owner acknowledges a version the window never drew, then
    // publishes a patch against it.
    let mut scene = TestScene::new(AT);
    let first = scene.publication().scene.id();
    scene.acknowledge(first);
    scene.republish_child(AT, 20);
    let publication = scene.publication();
    assert_eq!(publication.base, Some(first));
    assert!(
        matches!(publication.damage, DamageRegion::Region(_)),
        "the owner's damage is a patch"
    );
    assert_eq!(
        host.submit(address(), SIZE, scene.next_epoch(), publication),
        SubmitVerdict::Presented
    );
    let renders = renders(&slots);
    assert!(
        matches!(renders[1], DamageRegion::Full(_)),
        "the mismatched base draws full, not {renders:?}"
    );
}

/// A retained scene of a root slotting `user`, a boundary whose one chunk
/// draws a texture over `size` at `at`, and `plain`, the 10x10 box of
/// [`ten_by_ten_chunk`] at (300, 200).
struct TextureScene {
    owner: flui_layer::SceneOwner,
    plain: flui_layer::SceneNodeId,
    epoch: flui_foundation::FrameEpoch,
}

impl TextureScene {
    fn new(
        texture: flui_painting::paint::TextureId,
        at: Offset<f64>,
        size: flui_foundation::geometry::Size<f64>,
    ) -> Self {
        use flui_layer::{BoundaryContent, Placement, SceneOp};
        let mut owner = flui_layer::SceneOwner::new();
        let plain;
        {
            let mut writer = owner.writer();
            let root = writer.current().root();
            let user = writer.mint_node();
            plain = writer.mint_node();
            let version = writer.next_content_version().expect("a version");
            let mut canvas = flui_painting::Canvas::new();
            canvas.draw_texture(
                texture,
                Rect::from_xywh(0.0, 0.0, size.width, size.height),
                None,
                flui_painting::paint::FilterQuality::None,
                1.0,
            );
            let mut leaf = BoundaryContent::builder();
            leaf.chunk(Arc::new(flui_layer::Chunk::new(
                flui_foundation::RenderId::new(2),
                0,
                version,
                canvas.finish(),
            )));
            writer.push(SceneOp::Publish {
                node: user,
                content: Arc::new(leaf.finish()),
            });
            let version = writer.next_content_version().expect("a version");
            let mut leaf = BoundaryContent::builder();
            leaf.chunk(ten_by_ten_chunk(3, version));
            writer.push(SceneOp::Publish {
                node: plain,
                content: Arc::new(leaf.finish()),
            });
            let mut top = BoundaryContent::builder();
            top.slot(user);
            top.slot(plain);
            writer.push(SceneOp::Publish {
                node: root,
                content: Arc::new(top.finish()),
            });
            for (node, at) in [(user, at), (plain, Offset::new(300.0, 200.0))] {
                writer.push(SceneOp::Place {
                    node,
                    placement: Placement::try_new(at).expect("finite"),
                });
            }
        }
        owner.apply(PRODUCER_SURFACE).expect("the first version");
        Self {
            owner,
            plain,
            epoch: flui_foundation::FrameEpoch::ZERO,
        }
    }

    /// Republishes the plain box with fresh content.
    fn republish_plain(&mut self, owner_id: usize) {
        use flui_layer::{BoundaryContent, SceneOp};
        {
            let mut writer = self.owner.writer();
            let version = writer.next_content_version().expect("a version");
            let mut leaf = BoundaryContent::builder();
            leaf.chunk(ten_by_ten_chunk(owner_id, version));
            writer.push(SceneOp::Publish {
                node: self.plain,
                content: Arc::new(leaf.finish()),
            });
        }
        self.owner.apply(PRODUCER_SURFACE).expect("a patch");
    }

    fn apply_empty_patch(&mut self) {
        let _ = self.owner.writer();
        self.owner.apply(PRODUCER_SURFACE).expect("an empty patch");
    }

    /// Submits the newest version to an inline host, expects it presented,
    /// acknowledges it and answers the damage the backend drew it with.
    fn present(&mut self, host: &mut RasterHost, slots: &ScriptedSlots) -> DamageRegion {
        let publication = self.owner.publication();
        let id = publication.scene.id();
        self.epoch = self.epoch.next();
        assert_eq!(
            host.submit(address(), SIZE, self.epoch, publication),
            SubmitVerdict::Presented
        );
        drop(self.owner.completed(Some(id)));
        renders(slots).last().copied().expect("a render")
    }

    /// Submits the newest version through a threaded host and answers its
    /// epoch and verdict.
    fn send(&mut self, shared: &SharedRasterHost) -> (flui_foundation::FrameEpoch, SubmitVerdict) {
        let publication = self.owner.publication();
        self.epoch = self.epoch.next();
        let epoch = self.epoch;
        let verdict = shared
            .try_with(|host| host.submit(address(), SIZE, epoch, publication))
            .expect("the host is idle");
        (epoch, verdict)
    }
}

/// An inline host over scripted slots with one window attached that draws
/// the textures of `registry`.
fn texture_host(registry: flui_layer::TextureRegistry) -> (RasterHost, ScriptedSlots) {
    let slots = ScriptedSlots::new();
    let mut host = RasterHost::new(
        RasterFactory::Scripted(slots.clone()),
        RasterPlacement::Inline,
    );
    host.attach_target(
        Arc::new(FakeWindow::new(1)),
        None,
        address(),
        &crate::app::AppConfig::default(),
        Some(registry),
        None,
    )
    .expect("the scripted backend attaches any window");
    (host, slots)
}

fn pixel() -> flui_painting::paint::Image {
    flui_painting::paint::Image::from_rgba8(1, 1, vec![255, 0, 0, 255])
}

fn covering_on_surface(x: f64, y: f64, width: f64, height: f64) -> flui_layer::DamageRect {
    flui_layer::DamageRect::try_covering(Rect::from_xywh(x, y, width, height), SIZE)
        .expect("finite")
        .expect("on the surface")
}

fn region_rects(damage: DamageRegion) -> Vec<flui_layer::DamageRect> {
    match damage {
        DamageRegion::Region(region) => region.rects().to_vec(),
        other @ (DamageRegion::Unchanged | DamageRegion::Full(_)) => {
            panic!("a partial frame, not {other:?}")
        }
    }
}

const TEN: flui_foundation::geometry::Size<f64> = flui_foundation::geometry::Size::new(10.0, 10.0);

/// A texture frame drained with a publication damages the device footprint
/// of the chunks that draw that texture and nothing else, whatever the
/// patch damaged: with an empty patch the frame redraws the texture's user
/// alone, with a patch elsewhere it redraws both, a retirement damages the
/// user as a frame does, and a texture no chunk draws damages nothing.
///
/// Red-check: hand `RasterBase::damage_for` no texture in `RasterHost::submit` and the
/// empty patch reaches the backend `Unchanged`, so the new image is never
/// drawn.
/// ```diff
/// src/app/runner/raster_host/frame_submit.rs
/// -            updates.changed(),
/// +            std::iter::empty(),
/// ```
fn a_texture_frame_damages_only_its_users() {
    let registry = flui_layer::TextureRegistry::new(Arc::new(|| {}));
    let shown = registry.register().expect("a texture id");
    let unused = registry.register().expect("a texture id");
    let (mut host, slots) = texture_host(registry);
    let mut scene = TextureScene::new(shown.id(), AT, TEN);
    assert!(matches!(
        scene.present(&mut host, &slots),
        DamageRegion::Full(_)
    ));

    shown.submit_frame(pixel());
    unused.submit_frame(pixel());
    scene.apply_empty_patch();
    assert_eq!(
        region_rects(scene.present(&mut host, &slots)),
        vec![covering_on_surface(100.0, 50.0, 10.0, 10.0)],
        "a frame with nothing republished redraws the texture's user alone"
    );

    shown.submit_frame(pixel());
    scene.republish_plain(4);
    let mut both = region_rects(scene.present(&mut host, &slots));
    both.sort_by_key(|rect| rect.left());
    assert_eq!(
        both,
        vec![
            covering_on_surface(100.0, 50.0, 10.0, 10.0),
            covering_on_surface(300.0, 200.0, 10.0, 10.0)
        ],
        "the patch's rect and the texture's user"
    );

    unused.submit_frame(pixel());
    scene.apply_empty_patch();
    assert_eq!(
        scene.present(&mut host, &slots),
        DamageRegion::Unchanged,
        "a texture no chunk draws damages nothing"
    );

    drop(shown);
    scene.apply_empty_patch();
    assert_eq!(
        region_rects(scene.present(&mut host, &slots)),
        vec![covering_on_surface(100.0, 50.0, 10.0, 10.0)],
        "a retired texture's user draws without it"
    );
}

/// The threshold holds for the damage a texture frame adds: a texture user
/// that covers half the surface draws partially on its own, and with a
/// small patch beside it the frame draws in full, as a patch of that size
/// would.
///
/// Red-check: union the texture damage without asking
/// `DamageMode::thresholded` again in `RasterBase::damage_for` and the frame reaches the backend as a
/// region over more than half the surface.
/// ```diff
/// /crates/flui-layer/src/damage/base.rs
/// -            users => self.mode.thresholded(own.union(users), surface.size),
/// +            users => own.union(users),
/// ```
fn a_texture_frame_over_most_of_the_surface_draws_in_full() {
    let registry = flui_layer::TextureRegistry::new(Arc::new(|| {}));
    let texture = registry.register().expect("a texture id");
    let (mut host, slots) = texture_host(registry);
    // Its covering rect, a pixel of margin included, is (0, 240)-(640, 480):
    // exactly half of the 640x480 surface, which is not above the threshold.
    let mut scene = TextureScene::new(
        texture.id(),
        Offset::new(0.0, 241.0),
        flui_foundation::geometry::Size::new(640.0, 239.0),
    );
    assert!(matches!(
        scene.present(&mut host, &slots),
        DamageRegion::Full(_)
    ));

    texture.submit_frame(pixel());
    scene.apply_empty_patch();
    let half = scene.present(&mut host, &slots);
    assert_eq!(
        region_rects(half),
        vec![covering_on_surface(0.0, 241.0, 640.0, 239.0)],
        "the user alone is half the surface"
    );

    texture.submit_frame(pixel());
    scene.republish_plain(4);
    assert_eq!(
        scene.present(&mut host, &slots),
        DamageRegion::Full(flui_layer::FullReason::AboveThreshold),
        "the user and the patch beside it are more than half"
    );
}

/// A frame whose damage is already full draws everything, so the texture
/// frame it carries adds nothing and its users are never read: the reason
/// stays the frame's own and the host's scratch stays untouched.
///
/// Red-check: drop the `Full` test before the texture union in
/// `RasterBase::damage_for` and the scratch holds the user's footprint.
/// ```diff
/// /crates/flui-layer/src/damage/base.rs
/// -        if let DamageRegion::Full(_) = own {
/// -            return own;
/// -        }
/// ```
fn a_full_frame_reads_no_texture_users() {
    let registry = flui_layer::TextureRegistry::new(Arc::new(|| {}));
    let texture = registry.register().expect("a texture id");
    let (mut host, slots) = texture_host(registry);
    let mut scene = TextureScene::new(texture.id(), AT, TEN);
    texture.submit_frame(pixel());
    assert_eq!(
        scene.present(&mut host, &slots),
        DamageRegion::Full(flui_layer::FullReason::FirstFrame),
        "the window's first frame draws in full for its own reason"
    );
    let scratch = &host.placed.as_ref().expect("placed").texture_damage;
    assert_eq!(
        format!("{scratch:?}"),
        format!("{:?}", flui_layer::RedrawScratch::default()),
        "no texture user was read"
    );
}

/// On a raster thread a frame waiting behind a render is replaced by the
/// next, and the texture frame the replaced one carried still damages its
/// users: the survivor reaches the backend with the replaced frame's
/// damage, the texture's user included, though its own patch damaged only
/// the plain box and it carries no texture frame of its own.
///
/// Red-check: drop the damage fold from the slot inbox's replacement
/// (`executor/sender.rs`) and the survivor reaches the backend as
/// the plain box alone.
/// ```diff
/// /crates/flui-engine/src/executor/sender.rs
/// -                snapshot.damage = snapshot.damage.union(pending.damage);
/// ```
fn a_replaced_texture_frame_still_damages_its_users() {
    let registry = flui_layer::TextureRegistry::new(Arc::new(|| {}));
    let texture = registry.register().expect("a texture id");
    let texture_id = texture.id();
    let (shared, slots, _wakes) = threaded_host_at(address(), Some(registry));
    let mut scene = TextureScene::new(texture_id, AT, TEN);
    let first = scene.owner.publication().scene.id();
    assert_eq!(scene.send(&shared).1, SubmitVerdict::Queued);
    assert_eq!(
        settle_threaded(&shared, 1).len(),
        1,
        "the first frame settles"
    );
    drop(scene.owner.completed(Some(first)));

    let held = slots.hold_next_render();
    scene.republish_plain(4);
    assert_eq!(scene.send(&shared).1, SubmitVerdict::Queued);
    assert!(
        held.has_begun_within(THREAD_WAIT),
        "the thread renders the second frame"
    );
    texture.submit_frame(pixel());
    scene.apply_empty_patch();
    let (replaced, verdict) = scene.send(&shared);
    assert_eq!(verdict, SubmitVerdict::Queued, "the texture frame waits");
    scene.apply_empty_patch();
    let (_, verdict) = scene.send(&shared);
    assert_eq!(verdict, SubmitVerdict::QueuedReplacing(replaced));
    held.release();
    assert_eq!(settle_threaded(&shared, 2).len(), 2);

    let mut survivor = region_rects(renders(&slots).last().copied().expect("a render"));
    survivor.sort_by_key(|rect| rect.left());
    assert_eq!(
        survivor,
        vec![
            covering_on_surface(100.0, 50.0, 10.0, 10.0),
            covering_on_surface(300.0, 200.0, 10.0, 10.0)
        ],
        "the plain box the patches damaged and the replaced frame's texture user"
    );
}

#[test]
fn raster_host_damage_matrix() {
    crate::table_test::run_table(
        "raster_host_damage_matrix",
        &[
            (
                "a_changed_boundary_reaches_the_backend_as_a_dirty_rect",
                a_changed_boundary_reaches_the_backend_as_a_dirty_rect as fn(),
            ),
            (
                "an_unchanged_scene_reaches_the_backend_unchanged",
                an_unchanged_scene_reaches_the_backend_unchanged as fn(),
            ),
            (
                "the_damage_variable_selects_the_mode",
                the_damage_variable_selects_the_mode as fn(),
            ),
            (
                "damage_off_sends_every_frame_full_and_retains_nothing",
                damage_off_sends_every_frame_full_and_retains_nothing as fn(),
            ),
            (
                "a_base_mismatch_renders_full",
                a_base_mismatch_renders_full as fn(),
            ),
            (
                "a_texture_frame_damages_only_its_users",
                a_texture_frame_damages_only_its_users as fn(),
            ),
            (
                "a_texture_frame_over_most_of_the_surface_draws_in_full",
                a_texture_frame_over_most_of_the_surface_draws_in_full as fn(),
            ),
            (
                "a_full_frame_reads_no_texture_users",
                a_full_frame_reads_no_texture_users as fn(),
            ),
            (
                "a_replaced_texture_frame_still_damages_its_users",
                a_replaced_texture_frame_still_damages_its_users as fn(),
            ),
        ],
    );
}

/// The epochs of the settlements the host's last frame drained.
fn settled_epochs(host: &RasterHost) -> Vec<flui_foundation::FrameEpoch> {
    host.placed
        .as_ref()
        .expect("the executor is placed")
        .settlements
        .iter()
        .map(|settlement| settlement.epoch)
        .collect()
}

/// A frame is stamped with the epoch its UI runtime gave it, however its
/// runtime numbered the frames before: one that starts past the slot's first
/// frame, or skips frames the host never saw, settles by that epoch.
#[test]
fn a_frame_settles_by_the_epoch_its_ui_runtime_gave_it() {
    let (mut host, _slots) = host();
    let mut scene = TestScene::new(AT);
    // The runtime submitted four frames to another sink before this one.
    for _ in 0..4 {
        let _ = scene.next_epoch();
    }
    assert_eq!(scene.submit(&mut host), SubmitVerdict::Presented);
    let fifth = scene.epoch;
    assert_eq!(settled_epochs(&host), vec![fifth]);
    // Two frames the host never saw (refused before they reached it).
    let _ = scene.next_epoch();
    let _ = scene.next_epoch();
    scene.republish_child(AT, 4);
    assert_eq!(scene.submit(&mut host), SubmitVerdict::Presented);
    assert_eq!(
        settled_epochs(&host),
        vec![fifth.next().next().next()],
        "the frame settles by the epoch it was given, not by a count of the slot's frames"
    );
}

/// A surface the platform takes away is released before the call returns,
/// and the window's frames draw nothing and make no surface of their own
/// until the platform gives it back, when one is made at once.
///
/// Red-check: let a frame restore a released surface (drop the `available` gate of
/// `HostSlot::needs_surface`) and the frame after the release makes one over a window the
/// platform has taken away.
/// ```diff
/// src/app/runner/raster_host.rs
/// -        self.available
/// -            && matches!(
/// +        matches!(
/// ```
#[test]
fn a_released_surface_waits_for_the_platform_and_comes_back_when_it_does() {
    let (mut host, slots) = host();
    let mut scene = TestScene::new(AT);
    assert_eq!(scene.submit(&mut host), SubmitVerdict::Presented);

    assert!(!host.set_surface(address(), false));
    assert_eq!(hold(&host), SurfaceState::Released);
    assert!(
        slots
            .calls()
            .iter()
            .any(|call| matches!(call, SlotCall::Release(_))),
        "the release reached the backend before the call returned"
    );
    scene.republish_child(AT, 4);
    assert_eq!(scene.submit(&mut host), SubmitVerdict::NotShown);
    assert_eq!(
        restores(&slots),
        0,
        "no surface while the platform has none"
    );
    assert_eq!(renders(&slots).len(), 1, "nothing is drawn while released");

    assert!(
        host.set_surface(address(), true),
        "a surface given back is on its way"
    );
    assert_eq!(restores(&slots), 1);
    assert_eq!(hold(&host), SurfaceState::Attached);
    scene.republish_child(AT, 5);
    assert_eq!(scene.submit(&mut host), SubmitVerdict::Presented);
}

/// A window whose native surface is not there yet (an Android `Resume`
/// before its `InitWindow`) is taken as released by the platform: its
/// frames do not ask the window for a surface until the platform reports
/// one.
///
/// Red-check: keep the window available after `SurfaceTargetUnavailable`
/// and every frame asks the window for its surface again.
/// ```diff
/// src/app/runner/raster_host/slot_surface.rs
/// -                slot.available = false;
/// ```
#[test]
fn a_window_with_no_native_surface_waits_for_the_platform() {
    let (mut host, slots) = host();
    let mut scene = TestScene::new(AT);
    assert_eq!(scene.submit(&mut host), SubmitVerdict::Presented);
    let _ = host.set_surface(address(), false);
    let target = Arc::new(CountingNoSurface::default());
    host.placed
        .as_mut()
        .expect("placed")
        .slots
        .get_mut(&address())
        .expect("attached")
        .surface_target = Arc::clone(&target) as Arc<dyn flui_platform::SurfaceTarget>;
    assert!(!host.set_surface(address(), true));
    let asked = target.asked();
    assert!(asked > 0, "the platform's report asks the window once");
    for epoch in 0..3 {
        // A pace that has run out does not bring the attempt back either.
        *surface_pace(&mut host) = RestorePace::default();
        scene.republish_child(AT, 6 + epoch);
        assert_eq!(scene.submit(&mut host), SubmitVerdict::NotShown);
    }
    assert_eq!(target.asked(), asked, "frames do not ask the window again");
    assert_eq!(restores(&slots), 0);
    assert_eq!(hold(&host), SurfaceState::Released);
    assert_eq!(owed_surface(&host), None, "nothing to wake for");
}

/// A surface the backend refuses is asked for again at the window's pace,
/// not on every frame, and the pace is a wake deadline.
///
/// Red-check: drop the `due` check from `restore_surface` and the frame
/// right after the refusal sends another surface.
/// ```diff
/// src/app/runner/raster_host/slot_surface.rs
/// -        if !slot.restore.due(now) {
/// +        if !slot.restore.due(now) && false {
/// ```
#[test]
fn a_refused_surface_is_asked_again_at_its_pace() {
    let (mut host, slots) = host();
    let mut scene = TestScene::new(AT);
    assert_eq!(scene.submit(&mut host), SubmitVerdict::Presented);
    let _ = host.set_surface(address(), false);
    slots.script_restore(ScriptedAnswer::Fail(EngineError::IncompatibleSurface));
    let refused_at = web_time::Instant::now();
    assert!(!host.set_surface(address(), true));
    assert_eq!(hold(&host), SurfaceState::Rejected);
    assert_eq!(restores(&slots), 1);
    assert!(owed_surface(&host).expect("the pace is a wake deadline") > refused_at);
    hold_surface_pace(&mut host);

    scene.republish_child(AT, 7);
    assert_ne!(scene.submit(&mut host), SubmitVerdict::Presented);
    assert_eq!(restores(&slots), 1, "the next attempt waits out its pace");

    // The pace has run out.
    *surface_pace(&mut host) = RestorePace::default();
    scene.republish_child(AT, 8);
    let _ = scene.submit(&mut host);
    assert_eq!(restores(&slots), 2);
    assert_eq!(hold(&host), SurfaceState::Attached);
}

/// Give the scripted device up: lost, with a backend that cannot rebuild
/// where the executor runs.
fn give_device_up(host: &mut RasterHost, slots: &ScriptedSlots) {
    slots.disallow_device_requests();
    slots.lose_device();
    host.service(address());
    let placed = host.placed.as_ref().expect("placed");
    assert!(matches!(
        placed.sender.device().health,
        DeviceHealth::GivenUp { .. }
    ));
    assert!(placed.sender.take_device_failure().is_some());
}

/// A window given back over a device the executor gave up on gets a device
/// probed in fresh instances, which the executor adopts before the window's
/// surface is made: a restore configured on the given-up device would be
/// refused, and the surface is made with the factory of the new device's
/// instance (ADR-0305 §8). The device is not rebuilt in place.
///
/// Red-check: send the restore before the turn that serves `RetryDevice`
/// and the backend sees the restore first; drop the retry from
/// `set_surface` and nothing adopts a device.
/// ```diff
/// src/app/runner/raster_host/slot_surface.rs
/// -            let retry = device_retry::retry_given_up(&self.factory, placed, |placed, command| {
/// +            let restored = Self::restore_surface(placed, address, crate::app::runner::run_now());
/// +            let _turned = caught.contain(|| Self::turn_for(placed, address));
/// +            let retry = device_retry::retry_given_up(&self.factory, placed, |placed, command| {
/// @@
/// -            Self::restore_surface(placed, address, crate::app::runner::run_now())
/// +            restored
/// ```
/// ```diff
/// src/app/runner/raster_host/slot_surface.rs
/// -            let retry = device_retry::retry_given_up(&self.factory, placed, |placed, command| {
/// -                Self::send_with_room(placed, address, command, caught)
/// -            });
/// +            let retry = device_retry::Retry::NotGivenUp;
/// ```
#[test]
fn a_window_given_back_adopts_a_probed_device_before_its_surface() {
    let (mut host, slots) = host();
    let mut scene = TestScene::new(AT);
    assert_eq!(scene.submit(&mut host), SubmitVerdict::Presented);
    give_device_up(&mut host, &slots);
    let _ = host.set_surface(address(), false);
    host.service(address());
    let rebuilds = |calls: &[SlotCall]| {
        calls
            .iter()
            .filter(|call| matches!(call, SlotCall::RebuildDevice))
            .count()
    };
    let rebuilt_before = rebuilds(&slots.calls());

    assert!(host.set_surface(address(), true));
    let calls = slots.calls();
    let adopted = calls
        .iter()
        .rposition(|call| matches!(call, SlotCall::AdoptDevice))
        .expect("the window's return adopted a probed device");
    let restored = calls
        .iter()
        .rposition(|call| matches!(call, SlotCall::Restore(_)))
        .expect("the window's return made its surface");
    assert!(adopted < restored, "{calls:?}");
    assert_eq!(rebuilds(&calls), rebuilt_before, "nothing rebuilt in place");
    assert_eq!(hold(&host), SurfaceState::Attached);
    assert_eq!(
        host.placed.as_ref().expect("placed").sender.device().health,
        DeviceHealth::Healthy
    );
}

/// The application's retry probes only for a device the executor gave up
/// on: one that renders is left alone, and a given-up one is replaced by
/// the probe's device, whose adoption asks the window for a new surface.
///
/// Red-check: drop the probe from `retry_device` and the given-up device
/// is never replaced; drop the factory swap from `retry_given_up` and the
/// windows' surfaces stay on the old instance.
/// ```diff
/// src/app/runner/raster_host/executor_turn.rs
/// -        let retry = device_retry::retry_given_up(&self.factory, placed, |placed, command| {
/// -            Self::send_with_room(placed, address, command, &mut caught)
/// -        });
/// +        let retry = device_retry::Retry::NotGivenUp;
/// ```
/// ```diff
/// src/app/runner/raster_host/device_retry.rs
/// -            placed.surfaces = surfaces;
/// +            let _ = surfaces;
/// ```
#[test]
fn a_device_retry_replaces_only_a_given_up_device() {
    let (mut host, slots) = host();
    let mut scene = TestScene::new(AT);
    assert_eq!(scene.submit(&mut host), SubmitVerdict::Presented);
    let adoptions = || {
        slots
            .calls()
            .iter()
            .filter(|call| matches!(call, SlotCall::AdoptDevice))
            .count()
    };
    let _retry = host.retry_device(address());
    host.service(address());
    assert_eq!(adoptions(), 0, "a device that renders is not replaced");

    let factory_before = host.placed.as_ref().expect("placed").surfaces.clone();
    give_device_up(&mut host, &slots);
    let _retry = host.retry_device(address());
    host.service(address());
    assert_eq!(adoptions(), 1);
    assert!(
        !host
            .placed
            .as_ref()
            .expect("placed")
            .surfaces
            .is_clone_of(&factory_before),
        "the windows' next surfaces are made on the probe's instance"
    );
    assert_eq!(
        host.placed.as_ref().expect("placed").sender.device().health,
        DeviceHealth::Healthy
    );
    assert_eq!(
        hold(&host),
        SurfaceState::NeedsRestore,
        "the old instance's surface went with the old device"
    );
}

/// A retry asked again before the executor served the last one waits for
/// it: the owner probes no second device while one it sent is unserved, and
/// the executor adopts only the one.
///
/// Red-check: drop the `InFlight` answer from `retry_given_up` and the
/// second retry probes and sends a second device.
/// ```diff
/// src/app/runner/raster_host/device_retry.rs
/// -    if placed.retries_sent > retries.served {
/// +    if placed.retries_sent > retries.served && false {
/// ```
#[test]
fn a_retry_asked_again_waits_for_the_device_already_sent() {
    let (mut host, slots) = host();
    let mut scene = TestScene::new(AT);
    assert_eq!(scene.submit(&mut host), SubmitVerdict::Presented);
    give_device_up(&mut host, &slots);
    assert_eq!(
        host.retry_device(address()),
        super::device_retry::Retry::Sent
    );
    assert_eq!(
        host.retry_device(address()),
        super::device_retry::Retry::InFlight
    );
    assert_eq!(slots.probes(), 1);
    host.service(address());
    let adoptions = slots
        .calls()
        .iter()
        .filter(|call| matches!(call, SlotCall::AdoptDevice))
        .count();
    assert_eq!(adoptions, 1);
}

/// A window drawn through a slot of an inline host over scripted slots,
/// whose device the executor gave up on and whose application was told so.
fn window_over_a_given_up_device() -> (crate::app::ui_runtime::UiRuntime, RasterSlot, ScriptedSlots)
{
    let (mut ui_runtime, mut slot, slots) = window_shown();
    // The executor gives the device up at once where it cannot rebuild; the
    // backend then answers that it could, so the give-up is the
    // application's to retry rather than the owner's to replace.
    slots.disallow_device_requests();
    slots.lose_device();
    let _ = window_frame(&mut slot, &mut ui_runtime);
    slots.allow_device_requests();
    let _ = window_frame(&mut slot, &mut ui_runtime);
    assert!(matches!(slot.device, DeviceHealth::GivenUp { .. }));
    assert!(
        ui_runtime
            .primary_device_recovery()
            .is_some_and(flui_runtime::frame_failure::DeviceRecovery::is_abandoned)
    );
    (ui_runtime, slot, slots)
}

/// The scene version `ui_runtime`'s window holds.
fn held_version(ui_runtime: &crate::app::ui_runtime::UiRuntime) -> flui_layer::SceneVersionId {
    ui_runtime
        .presentation_scene_totals_for_test(ui_runtime.active_presentation_for_test())
        .expect("no frame holds the scene")
        .version
}

/// A window whose frame its surface withheld, and the version it holds for the retry, which
/// the window's next frame draws without any repaint asked for.
fn window_with_a_withheld_frame() -> (
    crate::app::ui_runtime::UiRuntime,
    RasterSlot,
    ScriptedSlots,
    flui_layer::SceneVersionId,
) {
    let (mut ui_runtime, mut slot, slots) = window_shown();
    slots.script_render(ScriptedAnswer::Answer(
        flui_engine::executor::PresentOutcome::NotShown,
    ));
    assert!(
        !window_frame(&mut slot, &mut ui_runtime),
        "the surface withholds the frame"
    );
    let withheld = held_version(&ui_runtime);
    (ui_runtime, slot, slots, withheld)
}

/// The retry of a withheld frame republishes the version it holds, unless the executor let the
/// painter go in between (ADR-0305 §7, §8): a device rebuilt within one turn, which leaves the
/// device's health as the window last saw it, or the render of a sibling window that panicked.
/// Either repaints the window and publishes a new version, drawn in full (ADR-0304 §7).
///
/// Red-check: drop `follow_painter` from `RasterHost::before_frame`, or either count in the
/// executor (`after_rebuild`, the panicked render in its `draw`), and the retry over the reset
/// painter republishes the withheld version.
/// ```diff
/// src/app/runner/raster_host/slot_surface.rs
/// -        let painter_reset = self.follow_painter(address);
/// +        let painter_reset = false;
/// ```
/// ```diff
/// /crates/flui-engine/src/executor.rs
/// -        self.shared.note_painter_reset();
/// ```
/// ```diff
/// /crates/flui-engine/src/executor/draw.rs
///              Some(payload) => {
/// -                shared.note_painter_reset();
/// ```
#[test]
fn a_withheld_frame_retried_over_a_reset_painter_paints_a_new_version() {
    #[derive(Debug, Clone, Copy)]
    enum Between {
        Nothing,
        DeviceRebuilt,
        SiblingPanicked,
    }
    for between in [
        Between::Nothing,
        Between::DeviceRebuilt,
        Between::SiblingPanicked,
    ] {
        let (mut ui_runtime, mut slot, slots, withheld) = window_with_a_withheld_frame();
        match between {
            Between::Nothing => {}
            // Lost and rebuilt by the turn before the retry's frame.
            Between::DeviceRebuilt => slots.lose_device(),
            Between::SiblingPanicked => {
                let sibling = address();
                slot.host
                    .try_with(|host| {
                        host.attach_target(
                            Arc::new(FakeWindow::new(2)),
                            None,
                            sibling,
                            &crate::app::AppConfig::default(),
                            None,
                            None,
                        )
                    })
                    .expect("the host is idle")
                    .expect("the scripted backend attaches any window");
                slots.script_render(ScriptedAnswer::Panic);
                let mut scene = TestScene::new(AT);
                let verdict = slot
                    .host
                    .try_with(|host| scene.submit(host))
                    .expect("the host is idle");
                assert_eq!(
                    verdict,
                    SubmitVerdict::Refused,
                    "the sibling's render panics"
                );
                let [panic, left_out] = slot
                    .host
                    .try_with(|host| host.take_frame_panics(sibling))
                    .expect("the host is idle");
                assert!(left_out.is_none(), "the backend left nothing out");
                let panic = panic.expect("the sibling holds its frame's panic");
                drop(panic);
            }
        }
        let retried = slot.pump(&mut ui_runtime, web_time::Instant::now(), None);
        assert!(retried, "{between:?}: the retry presents");
        assert_eq!(slot.device, DeviceHealth::Healthy, "{between:?}");
        assert_eq!(
            held_version(&ui_runtime) == withheld,
            matches!(between, Between::Nothing),
            "{between:?}: the retry republishes only over the painter it was drawn with"
        );
        assert!(
            matches!(renders(&slots).last(), Some(DamageRegion::Full(_))),
            "{between:?}: the retry draws in full: {:?}",
            renders(&slots)
        );
    }
}

/// A frame drawn without a list whose recording panicked settles by what became of that draw: one
/// the window withheld is retried and presents, where a frame that failed for a panic waits for the
/// window's next change. The panic is reported once, as contained, whichever it was
/// (ADR-0540 §5).
///
/// Red-check: end a draw that left a list out as a panicked one in the executor and the withheld
/// frame is refused, with nothing retried.
/// ```diff
/// /crates/flui-engine/src/executor/draw.rs
/// -        let extra = slot.inbox.lock().left_out.hold(caught);
/// -        drop(extra);
/// +        return (Drawn::Panicked { payload: caught, verdict: FrameStatus::Retry, fault: None }, after.into_caught());
/// ```
#[test]
fn a_retry_beside_a_contained_panic_is_retried() {
    use std::cell::RefCell;

    use flui_runtime::frame_failure::{FailureDisposition, FrameFailureHandler, FrameFailureKind};

    for withheld in [false, true] {
        let (mut ui_runtime, mut slot, slots) = window_shown();
        let reports = std::rc::Rc::new(RefCell::new(Vec::new()));
        let seen = std::rc::Rc::clone(&reports);
        ui_runtime.set_frame_failure_handler(Some(FrameFailureHandler::new(move |report| {
            let is_a_panic = matches!(report.kind, FrameFailureKind::CallbackPanic { .. });
            seen.borrow_mut().push((is_a_panic, report.disposition));
        })));
        slots.leave_an_entry_out("a list panicked");
        if withheld {
            slots.script_render(ScriptedAnswer::Answer(
                flui_engine::executor::PresentOutcome::NotShown,
            ));
        }
        let presented = window_frame(&mut slot, &mut ui_runtime);
        assert_eq!(presented, !withheld);
        for _ in 0..2 {
            slot.report_frame_panic(&ui_runtime);
        }
        let told = [(true, FailureDisposition::Contained)];
        assert_eq!(*reports.borrow(), told, "withheld: {withheld}");
        if withheld {
            let retried = slot.pump(&mut ui_runtime, web_time::Instant::now(), None);
            assert!(retried, "the retry presents");
        }
    }
}

/// A window that closes before it reported the panic its shown frame left a list out for says so
/// in the log, as for the panic of a failed frame: nothing else is left to tell it.
///
/// Red-check: take only the failed frame's panic in `RasterHost::detach_held`.
/// ```diff
/// src/app/runner/raster_host/slot_lifecycle.rs
/// -        let unreported = self.take_frame_panics(address);
/// +        let [failed, _] = self.take_frame_panics(address);
/// +        let unreported = [failed];
/// ```
#[test]
fn a_closing_window_logs_the_panic_a_shown_frame_was_drawn_without() {
    let (mut host, slots) = host();
    slots.leave_an_entry_out("a list panicked");
    let submitted = TestScene::new(AT).submit(&mut host);
    assert_eq!(submitted, SubmitVerdict::Presented);
    flui_testing::log_capture::disarm_interest_cache();
    let ((), log) = flui_testing::log_capture::capture(|| host.detach(address()));
    assert_eq!(log.count_containing("a list panicked"), 1, "{log}");
}

/// A window drawn through a slot of an inline host over scripted slots, its
/// first frame presented.
pub(in crate::app::runner) fn window_shown()
-> (crate::app::ui_runtime::UiRuntime, RasterSlot, ScriptedSlots) {
    window_showing(&flui_widgets::SizedBox::new(20.0, 20.0))
}

/// [`window_shown`] with `root` in the window.
pub(super) fn window_showing(
    root: &(impl flui_view::View + Clone + 'static),
) -> (crate::app::ui_runtime::UiRuntime, RasterSlot, ScriptedSlots) {
    let (mut ui_runtime, mut slot, slots) = window_placed(root, RasterPlacement::Inline);
    assert!(
        window_frame(&mut slot, &mut ui_runtime),
        "the first frame presents"
    );
    (ui_runtime, slot, slots)
}

/// A window of `root` over scripted slots whose executor is placed on `placement`, before its
/// first frame.
pub(super) fn window_placed(
    root: &(impl flui_view::View + Clone + 'static),
    placement: RasterPlacement,
) -> (crate::app::ui_runtime::UiRuntime, RasterSlot, ScriptedSlots) {
    let ui_runtime = crate::app::ui_runtime::UiRuntime::for_test();
    ui_runtime
        .attach_root_widget(root)
        .expect("the root attaches");
    let slots = ScriptedSlots::new();
    let shared = SharedRasterHost::new(RasterFactory::Scripted(slots.clone()), placement);
    let slot = slot_of(&ui_runtime, shared);
    (ui_runtime, slot, slots)
}

/// Give the window at `at` a slot on `shared`'s executor.
pub(super) fn attach_window(shared: &SharedRasterHost, at: PresentationAddress) {
    shared
        .try_with(|host| {
            host.attach_target(
                Arc::new(FakeWindow::new(1)),
                None,
                at,
                &crate::app::AppConfig::default(),
                None,
                None,
            )
        })
        .expect("the host is idle")
        .expect("the scripted backend attaches any window");
}

/// The first slot of `shared`, for `ui_runtime`'s window.
pub(super) fn slot_of(
    ui_runtime: &crate::app::ui_runtime::UiRuntime,
    shared: SharedRasterHost,
) -> RasterSlot {
    let at = PresentationAddress {
        ui_runtime_id: ui_runtime.id(),
        presentation_id: ui_runtime.active_presentation_for_test(),
    };
    attach_window(&shared, at);
    RasterSlot {
        host: shared,
        address: at,
        size: SIZE,
        device: DeviceHealth::Healthy,
        renderer_dead: false,
    }
}

/// One frame of `slot`'s window, in full; a panic it resumes (a scripted
/// one) is dropped. Answers whether it presented.
pub(in crate::app::runner) fn window_frame(
    slot: &mut RasterSlot,
    ui_runtime: &mut crate::app::ui_runtime::UiRuntime,
) -> bool {
    let mut caught = flui_foundation::panic::FirstPanic::new();
    let presented = caught.contain(|| {
        ui_runtime.mark_primary_needs_full_repaint();
        slot.pump(ui_runtime, web_time::Instant::now(), None)
    });
    if let Some(payload) = caught.into_payload() {
        flui_foundation::panic::discard_payload(payload);
    }
    presented == Some(true)
}

/// A window that draws a 10-px texture at [`AT`] over a background through a
/// slot of an inline host over scripted slots, its first frames run, and
/// the texture's registration.
fn window_with_a_texture() -> (
    crate::app::ui_runtime::UiRuntime,
    RasterSlot,
    ScriptedSlots,
    flui_layer::TextureRegistration,
) {
    use flui_widgets::{Align, ColoredBox, Padding, SizedBox, Texture};

    let mut ui_runtime = crate::app::ui_runtime::UiRuntime::for_test();
    let presentation = ui_runtime.active_presentation_for_test();
    let registry = ui_runtime
        .texture_registry(presentation)
        .expect("the window's registry");
    let texture = registry.register().expect("a texture id");
    ui_runtime
        .attach_root_widget(
            &ColoredBox::new(flui_painting::styling::Color::BLUE).child(
                Align::new(flui_painting::Alignment::TOP_LEFT).child(
                    Padding::only(AT.dx, AT.dy, 0.0, 0.0).child(
                        SizedBox::new(TEN.width, TEN.height).child(Texture::new(texture.id())),
                    ),
                ),
            ),
        )
        .expect("the root attaches");
    let at = PresentationAddress {
        ui_runtime_id: ui_runtime.id(),
        presentation_id: presentation,
    };
    let slots = ScriptedSlots::new();
    let shared = SharedRasterHost::new(
        RasterFactory::Scripted(slots.clone()),
        RasterPlacement::Inline,
    );
    shared
        .try_with(|host| {
            host.attach_target(
                Arc::new(FakeWindow::new(1)),
                None,
                at,
                &crate::app::AppConfig::default(),
                Some(registry),
                None,
            )
        })
        .expect("the host is idle")
        .expect("the scripted backend attaches any window");
    let mut slot = RasterSlot {
        host: shared,
        address: at,
        size: SIZE,
        device: DeviceHealth::Healthy,
        renderer_dead: false,
    };
    for _ in 0..3 {
        let _ = slot.pump(&mut ui_runtime, web_time::Instant::now(), None);
    }
    assert!(!renders(&slots).is_empty(), "the first frame draws");
    (ui_runtime, slot, slots, texture)
}

/// A texture frame fed to a window whose tree changes nothing reaches its
/// slot as the damage of the texture's user alone: the UI runtime publishes
/// the version it holds with no scene damage (ADR-0304 §8), and the host
/// takes the frame from the window's registry with it and adds the user's
/// footprint (§9). The frame after asks nothing of the slot.
///
/// Red-check: let a frame that painted nothing publish nothing whatever the
/// registry holds (`draw_prepared_frame_for_presentation` in flui-runtime),
/// and the texture frame never reaches the slot.
/// ```diff
/// /crates/flui-runtime/src/ui_runtime/frame.rs
/// -                && !textures_republish
/// ```
#[test]
fn a_texture_frame_reaches_the_slot_as_its_users_damage() {
    let (mut ui_runtime, mut slot, slots, texture) = window_with_a_texture();
    let mut frame = |ui_runtime: &mut crate::app::ui_runtime::UiRuntime| {
        slot.pump(ui_runtime, web_time::Instant::now(), None)
    };
    let drawn = renders(&slots).len();

    texture.submit_frame(pixel());
    assert!(frame(&mut ui_runtime), "the texture frame presents");
    let _ = frame(&mut ui_runtime);
    let renders = renders(&slots);
    assert_eq!(
        renders.len(),
        drawn + 1,
        "one frame for the texture: {renders:?}"
    );
    assert_eq!(
        region_rects(renders[drawn]),
        vec![covering_on_surface(AT.dx, AT.dy, TEN.width, TEN.height)],
        "the texture's user alone is redrawn"
    );
}

/// A window whose version the host refused costs no frame per texture frame
/// (ADR-0334 §4), whether its size is one the device refused or its render
/// panicked: the refused version is not drawn again, the frames a producer
/// feeds wait in the registry, no frame stays owed for them, and the
/// window's next change presents and takes the newest.
///
/// Red-check: drop the refusal the settlement records (`SceneSlot::refuse`
/// in flui-runtime), and each texture frame republishes the refused version
/// (a render after the panic; at the refused size, frame work left owed,
/// which the runner's gate spins on).
/// ```diff
/// /crates/flui-runtime/src/presentation_scene.rs
/// -        self.refused = Some(version);
/// +        let _ = version;
/// ```
#[test]
fn a_refused_window_costs_no_texture_frame() {
    #[derive(Debug, Clone, Copy)]
    enum Refusal {
        SizeRefused,
        RenderPanicked,
    }
    for refusal in [Refusal::SizeRefused, Refusal::RenderPanicked] {
        let (mut ui_runtime, mut slot, slots, texture) = window_with_a_texture();
        let refused = match refusal {
            Refusal::SizeRefused => {
                let over = (800_u32, 600_u32);
                slots.script_resize(ScriptedAnswer::Fail(EngineError::InvalidTargetSize {
                    width: over.0,
                    height: over.1,
                }));
                // The window resizes past the device's limit, which asks for a frame.
                slot.size = over;
                ui_runtime.mark_primary_needs_full_repaint();
                assert!(
                    !slot.pump(&mut ui_runtime, web_time::Instant::now(), None),
                    "{refusal:?}: the size is refused"
                );
                held_version(&ui_runtime)
            }
            Refusal::RenderPanicked => {
                slots.script_render(ScriptedAnswer::Panic);
                texture.submit_frame(pixel());
                let mut caught = flui_foundation::panic::FirstPanic::new();
                let presented =
                    caught.contain(|| slot.pump(&mut ui_runtime, web_time::Instant::now(), None));
                if let Some(payload) = caught.into_payload() {
                    flui_foundation::panic::discard_payload(payload);
                }
                assert_ne!(presented, Some(true), "{refusal:?}: the render panicked");
                held_version(&ui_runtime)
            }
        };
        let drawn = renders(&slots).len();
        for _ in 0..3 {
            texture.submit_frame(pixel());
            let _ = slot.pump(&mut ui_runtime, web_time::Instant::now(), None);
            assert!(
                !ui_runtime.has_pending_tree_work(),
                "{refusal:?}: a texture frame leaves no frame owed"
            );
        }
        assert_eq!(
            renders(&slots).len(),
            drawn,
            "{refusal:?}: the refused version is not drawn again"
        );
        assert_eq!(held_version(&ui_runtime), refused, "{refusal:?}");
        // The window's next change asks for a frame: a size the device
        // takes, or a rebuild of the tree.
        slot.size = SIZE;
        ui_runtime.mark_primary_needs_full_repaint();
        assert!(
            slot.pump(&mut ui_runtime, web_time::Instant::now(), None),
            "{refusal:?}: the window's next change presents"
        );
        assert_ne!(held_version(&ui_runtime), refused, "{refusal:?}");
        assert!(
            ui_runtime
                .texture_registry(ui_runtime.active_presentation_for_test())
                .expect("the window's registry")
                .take_updates()
                .is_empty(),
            "{refusal:?}: and takes the waiting texture frame"
        );
    }
}

/// A retry whose probe answers no device, or whose device's adoption
/// panics, tells the application the device is given up again, and the
/// window's next frames probe nothing until the application asks once
/// more; a probe that answers then is adopted.
///
/// Red-check: drop the re-noted `Abandoned` from `RasterSlot::pump`, or the
/// unadopted answer from `retry_given_up`, and every frame probes again.
/// ```diff
/// src/app/runner/raster_host/raster_slot.rs
/// -            ui_runtime.note_primary_device_recovery(Some(
/// -                flui_runtime::frame_failure::DeviceRecovery::Abandoned { attempts },
/// -            ));
/// +            let _ = attempts;
/// ```
/// ```diff
/// src/app/runner/raster_host/device_retry.rs
/// -    if unadopted {
/// +    if unadopted && false {
/// ```
#[test]
fn a_retry_that_brings_no_device_gives_the_device_up_again() {
    for adoption_panics in [false, true] {
        let (mut ui_runtime, mut slot, slots) = window_over_a_given_up_device();
        assert!(ui_runtime.retry_render_device());
        if adoption_panics {
            slots.script_rebuild(ScriptedAnswer::Panic);
        } else {
            slots.refuse_next_probe();
        }
        // A refused probe is answered by the frame that probes; a panicked
        // adoption by the next, which reads the retry served unadopted.
        let _ = window_frame(&mut slot, &mut ui_runtime);
        let _ = window_frame(&mut slot, &mut ui_runtime);
        assert_eq!(slots.probes(), 1, "adoption panics: {adoption_panics}");
        assert!(
            ui_runtime
                .primary_device_recovery()
                .is_some_and(flui_runtime::frame_failure::DeviceRecovery::is_abandoned),
            "the application is told the device is given up again \
             (adoption panics: {adoption_panics})"
        );
        let _ = window_frame(&mut slot, &mut ui_runtime);
        assert_eq!(
            slots.probes(),
            1,
            "no frame probes until the application asks (adoption panics: {adoption_panics})"
        );

        assert!(ui_runtime.retry_render_device());
        let _ = window_frame(&mut slot, &mut ui_runtime);
        assert_eq!(slots.probes(), 2);
        assert_eq!(slot.device, DeviceHealth::Healthy);
    }
}
/// A surface owed to a window whose pace has run out is made by the wake
/// the pace's deadline schedules, with no frame to draw: the attempt moves
/// the deadline on, so a refusing backend never hands the loop a deadline
/// already past.
///
/// Red-check: drop `restore_due` from `RasterHost::before_frame`, the step
/// `RasterSlot::pump` runs before each frame, and the deadline stays past.
/// ```diff
/// src/app/runner/raster_host/slot_surface.rs
/// -        let restored = self.restore_due(address, now);
/// +        let restored = false;
/// ```
#[test]
fn a_due_surface_is_made_by_its_wake_without_a_frame() {
    let (mut host, slots) = host();
    let mut scene = TestScene::new(AT);
    assert_eq!(scene.submit(&mut host), SubmitVerdict::Presented);
    let _ = host.set_surface(address(), false);
    slots.script_restore(ScriptedAnswer::Fail(EngineError::IncompatibleSurface));
    slots.script_restore(ScriptedAnswer::Fail(EngineError::IncompatibleSurface));
    assert!(!host.set_surface(address(), true));
    let first = owed_surface(&host).expect("a paced deadline");

    // The wake at the deadline: refused again, the deadline moves on.
    let wake = first + std::time::Duration::from_millis(1);
    assert!(
        !host
            .before_frame(address(), wake, SurfaceWants::default(), false)
            .repaint
    );
    assert_eq!(restores(&slots), 2);
    let second = owed_surface(&host).expect("a later deadline");
    assert!(second > wake, "the deadline is never left in the past");

    // The next wake: the backend makes it.
    let wake = second + std::time::Duration::from_millis(1);
    assert!(
        host.before_frame(address(), wake, SurfaceWants::default(), false)
            .repaint
    );
    assert_eq!(restores(&slots), 3);
    assert_eq!(hold(&host), SurfaceState::Attached);
    assert_eq!(owed_surface(&host), None);
}

/// A lent scene draws at the window's size outside its frames, and the
/// window's next frame draws in full: the screen shows a scene no
/// publication described.
///
/// Red-check: answer `false` from `render_immediate` before it lends the scene
/// and no lent draw reaches the backend.
/// ```diff
/// src/app/runner/raster_host/slot_surface.rs
/// -        if Self::configure(placed, address, size).is_none() {
/// +        if Self::configure(placed, address, size).is_none() || true {
/// ```
///
/// The full repaint after it is the executor's, which flui-engine's
/// `a_lent_scene_draws_once_and_the_next_frame_draws_in_full` holds.
#[test]
fn a_lent_scene_draws_and_the_next_frame_draws_in_full() {
    let (mut host, slots) = host();
    let mut scene = TestScene::new(AT);
    assert_eq!(scene.submit(&mut host), SubmitVerdict::Presented);
    let lent = flui_layer::Scene::from_version(scene.publication().scene);
    assert!(host.render_immediate(
        address(),
        SIZE,
        &lent,
        flui_engine::executor::FontReset::Reset
    ));
    assert!(slots.calls().contains(&SlotCall::Immediate(
        host.placed.as_ref().expect("placed").slots[&address()].slot,
        flui_engine::executor::FontReset::Reset
    )));
    scene.republish_child(AT, 9);
    assert_eq!(scene.submit(&mut host), SubmitVerdict::Presented);
    let renders = renders(&slots);
    assert!(
        matches!(renders.last(), Some(DamageRegion::Full(_))),
        "{renders:?}"
    );
}

/// A window whose native surface does not exist, counting the times it is
/// asked for one.
#[derive(Default)]
struct CountingNoSurface(std::sync::atomic::AtomicUsize);

impl raw_window_handle::HasWindowHandle for CountingNoSurface {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Err(raw_window_handle::HandleError::Unavailable)
    }
}

impl raw_window_handle::HasDisplayHandle for CountingNoSurface {
    fn display_handle(
        &self,
    ) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Err(raw_window_handle::HandleError::Unavailable)
    }
}

impl flui_platform::SurfaceTarget for CountingNoSurface {
    fn pre_present_notify(
        &self,
        _: Option<flui_foundation::FrameStamp>,
        _: flui_platform::SwapChainStatistics,
    ) {
    }

    fn keep_past_close(&self) {}
}

impl CountingNoSurface {
    fn asked(&self) -> usize {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// A window at the size the device refused waits for its next size, not a
/// timer; one whose frames have since asked for another size is owed a
/// surface on its pace again, and a hidden window on none until it is
/// shown, since no frame of its would serve the deadline.
///
/// Red-check: let `surface_on_pace` exclude any refused size (not only
/// the one the window wants) and the window at its new size gets no
/// deadline; drop its visibility check and the hidden window reports one.
/// Drop the pace reset on `Shown` and the frame after it, stamped before the
/// refusal armed the pace, makes no surface.
/// ```diff
/// src/app/runner/raster_host.rs
/// -            matches!(surface.size, SlotSize::Refused(refused) if Some(refused) == self.wanted);
/// +            matches!(surface.size, SlotSize::Refused(_));
/// ```
/// ```diff
/// src/app/runner/raster_host.rs
/// -            && self.visibility == SlotVisibility::Shown
/// ```
/// ```diff
/// src/app/runner/raster_host/slot_surface.rs
/// -        if visibility == SlotVisibility::Shown {
/// +        if visibility == SlotVisibility::Shown && false {
/// ```
#[test]
fn a_surface_is_paced_only_for_a_shown_window_at_a_size_the_device_takes() {
    let (mut host, slots) = host();
    let mut scene = TestScene::new(AT);
    assert_eq!(scene.submit(&mut host), SubmitVerdict::Presented);
    // A size past the device's limit.
    let over = (800_u32, 600_u32);
    slots.script_resize(ScriptedAnswer::Fail(EngineError::InvalidTargetSize {
        width: over.0,
        height: over.1,
    }));
    scene.republish_child(AT, 11);
    let _ = host.submit(address(), over, scene.next_epoch(), scene.publication());
    let _ = host.set_surface(address(), false);
    slots.script_restore(ScriptedAnswer::Fail(EngineError::IncompatibleSurface));
    // The frame that follows is stamped with the instant before the refusal,
    // so its pace, armed at the refusal, is not due by the clock alone.
    let before_refusal = web_time::Instant::now();
    assert!(!host.set_surface(address(), true));
    assert_eq!(hold(&host), SurfaceState::Rejected);
    hold_surface_pace(&mut host);
    assert_eq!(
        owed_surface(&host),
        None,
        "the window's own size is refused: it waits for another"
    );

    // The window's frames ask for a size the device takes.
    scene.republish_child(AT, 12);
    let _ = host.submit(address(), SIZE, scene.next_epoch(), scene.publication());
    assert!(
        owed_surface(&host).is_some(),
        "a surface at the new size is owed on the window's pace"
    );

    host.set_visibility(address(), flui_engine::executor::SlotVisibility::Hidden);
    assert_eq!(owed_surface(&host), None, "no frame would serve it");
    host.set_visibility(address(), flui_engine::executor::SlotVisibility::Shown);
    // Shown again, the window tries at once, at an instant its old pace
    // would not admit: its first frame makes it.
    let tried = restores(&slots);
    assert!(
        host.before_frame(address(), before_refusal, SurfaceWants::default(), false)
            .repaint
    );
    assert_eq!(restores(&slots), tried + 1);
    assert_eq!(hold(&host), SurfaceState::Attached);
}

/// Fill the executor's lifecycle queue with releases of a second window's
/// slot, which the window under test does not see.
fn fill_the_lifecycle_queue(host: &mut RasterHost) {
    let other = PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(1),
        presentation_id: PresentationId::new(2),
    };
    host.attach_target(
        Arc::new(FakeWindow::new(2)),
        None,
        other,
        &crate::app::AppConfig::default(),
        None,
        None,
    )
    .expect("the scripted backend attaches any window");
    let placed = host.placed.as_ref().expect("placed");
    let slot = placed.slots[&other].slot;
    let mut sent = 0_usize;
    while placed
        .sender
        .send(flui_engine::executor::RasterCommand::Release { slot })
        .is_ok()
    {
        sent += 1;
        assert!(sent <= 1024, "the lifecycle queue is bounded");
    }
}

/// What the owner changes and the full lifecycle queue refuses is sent
/// again once a turn has made room, since nothing asks for it again: a
/// release before the native window goes, and a device retry when the
/// window comes back.
///
/// Red-check: send each once (`send_with_room` answering the first
/// refusal) and the slot keeps its surface, and the given-up device is not
/// tried.
/// ```diff
/// src/app/runner/raster_host/executor_turn.rs
/// -            Err(RasterSendError::Full(command)) => {
/// -                let _turned = caught.contain(|| Self::turn_for(placed, address));
/// -                placed.sender.send(*command)
/// -            }
/// ```
#[test]
fn what_the_full_queue_refused_is_sent_again() {
    // A release.
    let (mut host, _slots) = self::host();
    let mut scene = TestScene::new(AT);
    assert_eq!(scene.submit(&mut host), SubmitVerdict::Presented);
    fill_the_lifecycle_queue(&mut host);
    assert!(!host.set_surface(address(), false));
    assert_eq!(hold(&host), SurfaceState::Released);

    // A device retry when the window comes back.
    let (mut host, slots) = self::host();
    let mut scene = TestScene::new(AT);
    assert_eq!(scene.submit(&mut host), SubmitVerdict::Presented);
    slots.disallow_device_requests();
    slots.lose_device();
    host.service(address());
    let _ = host.set_surface(address(), false);
    let _ = host
        .placed
        .as_ref()
        .expect("placed")
        .sender
        .take_device_failure();
    slots.allow_device_requests();
    fill_the_lifecycle_queue(&mut host);
    let _ = host.set_surface(address(), true);
    assert_eq!(
        host.placed.as_ref().expect("placed").sender.device().health,
        DeviceHealth::Healthy,
        "the device retry reached the executor"
    );
}

/// A surface deadline is its own window's: another window's frame gate does
/// not count it, and the loop wakes for it only while its own window's frames
/// run, so a window whose frames are off, or that the platform stopped
/// sending frames to, cannot make the loop wake and every other window render
/// for an instant only its own frame moves.
///
/// Red-check: answer `RasterHost::window_deadline` or
/// `RasterSlot::frame_deadline` from every window's surface and
/// the other window reports the deadline too.
/// ```diff
/// src/app/runner/raster_host/slot_surface.rs
/// -                self.surface_retry_at_for(address),
/// +                self.placed.as_ref().and_then(|placed| placed.slots.keys().filter_map(|&of| self.surface_retry_at_for(of)).min()),
/// ```
/// ```diff
/// src/app/runner/raster_host/raster_slot.rs
/// -            .try_read(|host| host.window_deadline(address))
/// +            .try_read(|host| host.wake_deadline(|_, at| Some(at)))
/// ```
#[test]
fn a_surface_deadline_is_only_its_own_windows() {
    let slots = ScriptedSlots::new();
    let shared = SharedRasterHost::new(
        RasterFactory::Scripted(slots.clone()),
        RasterPlacement::Inline,
    );
    let other = PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(1),
        presentation_id: PresentationId::new(2),
    };
    for (window, at) in [(1, address()), (2, other)] {
        shared
            .try_with(|host| {
                host.attach_target(
                    Arc::new(FakeWindow::new(window)),
                    None,
                    at,
                    &crate::app::AppConfig::default(),
                    None,
                    None,
                )
            })
            .expect("the host is idle")
            .expect("the scripted backend attaches any window");
    }
    let slot = |at| RasterSlot {
        host: shared.clone(),
        address: at,
        size: SIZE,
        device: DeviceHealth::Healthy,
        renderer_dead: false,
    };
    let (own, others) = (slot(address()), slot(other));
    let mut scene = TestScene::new(AT);
    shared
        .try_with(|host| assert_eq!(scene.submit(host), SubmitVerdict::Presented))
        .expect("the host is idle");
    shared
        .try_with(|host| {
            let _ = host.set_surface(address(), false);
            slots.script_restore(ScriptedAnswer::Fail(EngineError::IncompatibleSurface));
            assert!(!host.set_surface(address(), true));
        })
        .expect("the host is idle");

    assert!(own.frame_deadline().is_some(), "its own frame serves it");
    assert_eq!(others.frame_deadline(), None, "no frame of this one does");
    shared
        .try_read(|host| {
            assert_eq!(host.window_deadline(other), None);
            assert_eq!(
                host.wake_deadline(|address, at| (address == other).then_some(at)),
                None,
                "the loop does not wake for it while only the other window's frames run"
            );
            assert!(
                host.wake_deadline(|address, at| (address != other).then_some(at))
                    .is_some()
            );
        })
        .expect("the host is idle");
}

/// Attach `at`'s window to `shared` and give it a frame, then have the
/// backend refuse the surface the platform gives back: the window is owed a
/// surface on its pace. Answers that pace's deadline. For the frame drivers'
/// wake tests, which read it through the loop's wake (`AppRuntime::next_wake`).
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(in crate::app::runner) fn owe_a_surface(
    shared: &SharedRasterHost,
    slots: &ScriptedSlots,
    at: PresentationAddress,
    window: std::ffi::c_ulong,
) -> web_time::Instant {
    shared
        .try_with(|host| {
            host.attach_target(
                Arc::new(FakeWindow::new(window)),
                None,
                at,
                &crate::app::AppConfig::default(),
                None,
                None,
            )
            .expect("the scripted backend attaches any window");
            let mut scene = TestScene::new(AT);
            let _ = host.submit(at, SIZE, scene.next_epoch(), scene.publication());
            let _ = host.set_surface(at, false);
            slots.script_restore(ScriptedAnswer::Fail(EngineError::IncompatibleSurface));
            assert!(!host.set_surface(at, true));
            host.window_deadline(at)
                .expect("a refused surface is owed on its pace")
        })
        .expect("the host is idle")
}

/// Attach `at`'s window to `shared`, as the loop does when it opens one; the
/// window answers what its host was told.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(in crate::app::runner) fn attach_a_window(
    shared: &SharedRasterHost,
    at: PresentationAddress,
    window: std::ffi::c_ulong,
) -> Arc<FakeWindow> {
    let window = Arc::new(FakeWindow::new(window));
    let target: Arc<dyn flui_platform::SurfaceTarget> = Arc::clone(&window) as _;
    shared
        .try_with(|host| {
            host.attach_target(
                target,
                None,
                at,
                &crate::app::AppConfig::default(),
                None,
                None,
            )
        })
        .expect("the host is idle")
        .expect("the scripted backend attaches any window");
    window
}

/// The pace of the attempts at a surface for the window under test.
fn surface_pace(host: &mut RasterHost) -> &mut RestorePace {
    let placed = host.placed.as_mut().expect("placed");
    &mut placed.slots.get_mut(&address()).expect("attached").restore
}

/// Puts the next attempt out of the reach of a test: the first pace is 16 ms, which a loaded
/// machine spends between two lines of one.
fn hold_surface_pace(host: &mut RasterHost) {
    let next = web_time::Instant::now() + std::time::Duration::from_secs(3600);
    surface_pace(host).next = Some(next);
}

/// What the loop would wake for if every window's frames ran.
fn owed_surface(host: &RasterHost) -> Option<web_time::Instant> {
    host.wake_deadline(|_, at| Some(at))
}

/// Each verdict the executor settles a frame with reaches the UI runtime as
/// its own submit verdict, and the base keeps the shown image only when the
/// frame reached the screen or left it as it was: a stale surface or a lost
/// device takes the image with it, so the next frame draws in full.
#[test]
fn every_settled_verdict_maps_to_its_submit_verdict() {
    use flui_engine::executor::FrameStatus;
    let earlier = TestScene::new(AT).publication().scene.id();
    let version = TestScene::new(AT).publication().scene.id();
    let rows = [
        (
            FrameStatus::Presented,
            SubmitVerdict::Presented,
            Some(version),
        ),
        (
            FrameStatus::NoPresent,
            SubmitVerdict::NoPresent,
            Some(version),
        ),
        (
            FrameStatus::NotShown,
            SubmitVerdict::NotShown,
            Some(earlier),
        ),
        (FrameStatus::Retry, SubmitVerdict::Retry, Some(earlier)),
        (FrameStatus::SurfaceStale, SubmitVerdict::SurfaceStale, None),
        (FrameStatus::DeviceLost, SubmitVerdict::DeviceLost, None),
        (FrameStatus::Failed, SubmitVerdict::Failed, Some(earlier)),
    ];
    for (settled, submitted, kept) in rows {
        let mut base = flui_layer::RasterBase::new(DamageMode::Off);
        base.shown(earlier, PRODUCER_SURFACE);
        assert_eq!(
            RasterHost::verdict(&mut base, settled, version, PRODUCER_SURFACE),
            submitted,
            "{settled:?}"
        );
        assert_eq!(base.shown_version(), kept, "{settled:?}");
    }
}

/// An executor its owner retires (the web, replacing a lost context) hands
/// each window the texture images its slot kept, so the slot attached for
/// the window next draws them although the registry handed each frame over
/// once; that slot draws its first frame in full, and a window that closes
/// before it is attached again leaves nothing behind.
///
/// Red-check: drop the `kept_textures` read from
/// `RasterHost::retire_executor` and the new slot is given no texture.
/// ```diff
/// src/app/runner/raster_host/slot_lifecycle.rs
/// -                        executor.backend().kept_textures(slot.slot)
/// +                        flui_layer::TextureUpdates::default()
/// ```
#[test]
fn a_retired_executor_hands_its_windows_textures_to_their_next_slots() {
    let slots = ScriptedSlots::new();
    let mut host = RasterHost::new(
        RasterFactory::Scripted(slots.clone()),
        RasterPlacement::Inline,
    );
    let registry = flui_layer::TextureRegistry::new(Arc::new(|| {}));
    let texture = registry.register().expect("a texture id");
    texture.submit_frame(flui_painting::paint::Image::from_rgba8(
        1,
        1,
        vec![255, 0, 0, 255],
    ));
    let attach = |host: &mut RasterHost| {
        host.attach_target(
            Arc::new(FakeWindow::new(1)),
            None,
            address(),
            &crate::app::AppConfig::default(),
            Some(registry.clone()),
            None,
        )
        .expect("the scripted backend attaches any window");
    };
    attach(&mut host);
    let mut scene = TestScene::new(AT);
    assert_eq!(scene.submit(&mut host), SubmitVerdict::Presented);
    assert_eq!(slots.textures().len(), 1, "the frame took the texture");

    host.retire_executor();
    assert!(host.placed.is_none(), "the executor is gone");
    assert!(!host.has_slot(address()));
    attach(&mut host);
    scene.republish_child(AT, 20);
    assert_eq!(scene.submit(&mut host), SubmitVerdict::Presented);
    let applied = slots.textures();
    assert_eq!(applied.len(), 2, "{applied:?}");
    assert_eq!(
        applied[1].frames,
        vec![texture.id()],
        "the kept image came along"
    );
    assert!(
        matches!(renders(&slots).last(), Some(DamageRegion::Full(_))),
        "a new slot holds no image to patch"
    );

    // A window closed between the retire and its next slot.
    host.retire_executor();
    host.detach(address());
    attach(&mut host);
    scene.republish_child(AT, 30);
    assert_eq!(scene.submit(&mut host), SubmitVerdict::Presented);
    assert_eq!(
        slots.textures().len(),
        2,
        "the closed window's images went with it"
    );
}

/// A backend that cannot rebuild where the executor runs is replaced by its
/// owner: the host reports its device lost as soon as the backend says so,
/// before any turn, and the executor's give-up as the rebuild the owner owes,
/// so the application is never told the device was abandoned.
///
/// Red-check: answer the sender's health alone from
/// `RasterHost::device_health` and it reads healthy before the turn and given
/// up after it.
/// ```diff
/// src/app/runner/raster_host/executor_turn.rs
/// -        if backend.device_request_refusal().is_none()
/// +        if true || backend.device_request_refusal().is_none()
/// ```
#[test]
fn an_owner_replaced_device_is_never_given_up_to_the_application() {
    let (mut host, slots) = host();
    let mut scene = TestScene::new(AT);
    assert_eq!(scene.submit(&mut host), SubmitVerdict::Presented);
    slots.disallow_device_requests();
    slots.lose_device();
    assert_eq!(
        host.device_health(),
        DeviceHealth::Rebuilding { attempts: 0 },
        "lost before a turn has seen it"
    );
    host.service(address());
    assert!(matches!(
        host.placed.as_ref().expect("placed").sender.device().health,
        DeviceHealth::GivenUp { .. }
    ));
    assert_eq!(
        host.device_health(),
        DeviceHealth::Rebuilding { attempts: 0 }
    );
}

/// A host whose executor turns on its own raster thread over scripted slots,
/// with one window attached whose redraw requests are counted.
pub(super) fn threaded_host() -> (
    SharedRasterHost,
    ScriptedSlots,
    Arc<std::sync::atomic::AtomicUsize>,
) {
    threaded_host_at(address(), None)
}

/// [`threaded_host`] with its window at `at`, drawing `textures`.
pub(super) fn threaded_host_at(
    at: PresentationAddress,
    textures: Option<flui_layer::TextureRegistry>,
) -> (
    SharedRasterHost,
    ScriptedSlots,
    Arc<std::sync::atomic::AtomicUsize>,
) {
    threaded_host_over(Arc::new(FakeWindow::new(1)), at, textures)
}

/// [`threaded_host_at`] with the window's surfaces made over `surface_target`.
fn threaded_host_over(
    surface_target: Arc<dyn flui_platform::SurfaceTarget>,
    at: PresentationAddress,
    textures: Option<flui_layer::TextureRegistry>,
) -> (
    SharedRasterHost,
    ScriptedSlots,
    Arc<std::sync::atomic::AtomicUsize>,
) {
    let slots = ScriptedSlots::new();
    let shared = SharedRasterHost::new(
        RasterFactory::Scripted(slots.clone()),
        RasterPlacement::Threaded,
    );
    let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = Arc::clone(&wakes);
    let redraw: Arc<dyn flui_platform::RedrawRequester> = Arc::new(move || {
        counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
    shared
        .try_with(|host| {
            host.attach_target(
                surface_target,
                Some(redraw),
                at,
                &crate::app::AppConfig::default(),
                textures,
                None,
            )
        })
        .expect("the host is idle")
        .expect("the scripted backend attaches any window");
    (shared, slots, wakes)
}

pub(in crate::app::runner) const THREAD_WAIT: std::time::Duration =
    std::time::Duration::from_secs(5);

/// Submit `scene`'s newest version through the shared host and answer its
/// epoch and verdict.
pub(super) fn submit_threaded(
    shared: &SharedRasterHost,
    scene: &mut TestScene,
) -> (flui_foundation::FrameEpoch, SubmitVerdict) {
    let publication = scene.publication();
    let epoch = scene.next_epoch();
    let verdict = shared
        .try_with(|host| host.submit(address(), SIZE, epoch, publication))
        .expect("the host is idle");
    (epoch, verdict)
}

/// Drain the window's settlements until `count` arrived, or the wait ends.
pub(super) fn settle_threaded(shared: &SharedRasterHost, count: usize) -> Vec<FrameSettlement> {
    let started = std::time::Instant::now();
    let mut settled = Vec::new();
    while settled.len() < count && started.elapsed() < THREAD_WAIT {
        shared
            .try_with(|host| host.drain_settled(address(), &mut settled))
            .expect("the host is idle");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    settled
}

/// Whether `wakes` counted a redraw request within the wait.
fn woken(wakes: &std::sync::atomic::AtomicUsize) -> bool {
    let started = std::time::Instant::now();
    while started.elapsed() < THREAD_WAIT {
        if wakes.load(std::sync::atomic::Ordering::SeqCst) > 0 {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    false
}

/// On a raster thread, a frame is answered `Queued` and settles later, by
/// its epoch, through the window's own drain; the settlement asks the window
/// for a wake, and its sink lets two frames be in flight.
///
/// Red-check: answer the frame's receipt as an inline turn would (drop the
/// `queue` branch of `RasterHost::submit`) and the frame is answered
/// `Failed`, with nothing settled.
/// ```diff
/// src/app/runner/raster_host/frame_submit.rs
/// -            return Self::queue(placed, address, frame, receipt);
/// +            let _ = receipt;
/// ```
#[test]
fn a_threaded_frame_is_queued_and_settles_through_the_windows_drain() {
    let (shared, slots, wakes) = threaded_host();
    let mut scene = TestScene::new(AT);
    let (epoch, verdict) = submit_threaded(&shared, &mut scene);
    assert_eq!(verdict, SubmitVerdict::Queued);
    let settled = settle_threaded(&shared, 1);
    assert_eq!(
        settled,
        vec![FrameSettlement::new(
            address(),
            epoch,
            SubmitVerdict::Presented
        )]
    );
    assert!(woken(&wakes), "the settlement asks the window for a wake");
    assert!(
        !shared
            .try_read(|host| host.has_pending(address()))
            .expect("the host is idle"),
        "the settled frame is no longer held"
    );
    assert_eq!(renders(&slots).len(), 1);
    let mut frame = super::SlotFrame::new(shared.clone(), address(), SIZE);
    assert_eq!(
        flui_runtime::sink::FrameSink::in_flight_limit(&mut frame).get(),
        2
    );
}

/// A frame the raster thread refuses was told of as sent, and is over with its
/// wake: the window's host hears that no frame is on its way.
///
/// Red-check: leave a refused frame among the pending, and its host counts a
/// frame on its way for good.
/// ```diff
/// src/app/runner/raster_host/frame_submit.rs
///                      slot.carried = snapshot.textures;
///                  }
/// +                slot.pending.push(PendingFrame { epoch, shown, key, tainted: false });
///                  return SubmitVerdict::Failed;
/// ```
#[test]
fn a_frame_the_raster_thread_refuses_is_over_with_its_wake() {
    let window = Arc::new(FakeWindow::new(1));
    let (shared, _slots, _wakes) = threaded_host_over(Arc::clone(&window) as _, address(), None);
    let mut scene = TestScene::new(AT);
    submit_threaded(&shared, &mut scene);
    assert_eq!(settle_threaded(&shared, 1).len(), 1);
    shared
        .try_with(|host| {
            let placed = host.placed.as_mut().expect("an executor");
            let slot = placed.slots[&address()].slot;
            placed
                .sender
                .send(flui_engine::executor::RasterCommand::Detach { slot })
        })
        .expect("the host is idle")
        .expect("the slot is attached");

    scene.republish_child(AT, 3);
    let (_, verdict) = submit_threaded(&shared, &mut scene);
    assert_eq!(verdict, SubmitVerdict::Failed);
    assert_eq!(window.frames_sent().len(), 2, "each was told as sent");
    let slot = RasterSlot {
        host: shared,
        address: address(),
        size: SIZE,
        device: DeviceHealth::Healthy,
        renderer_dead: false,
    };
    slot.notify_if_settled();
    assert_eq!(
        window.frames_settled().last(),
        Some(&flui_platform::SettledFrames::All)
    );
}

/// A frame waiting in the slot's inbox behind one the thread renders is
/// taken over by the next: answered `QueuedReplacing` with the epoch it
/// replaced, which never settles, while the other two do. The window's host is
/// told of each as it goes to the thread, and that the one replaced ended.
///
/// Red-check: answer every accepted frame `Queued` and the third frame
/// claims a place the replaced one still holds; tell the host nothing of the
/// replaced one and it counts a frame on its way for good.
/// ```diff
/// src/app/runner/raster_host/frame_submit.rs
/// -                SubmitVerdict::QueuedReplacing(replaced)
/// +                SubmitVerdict::Queued
/// ```
/// ```diff
/// src/app/runner/raster_host/frame_submit.rs
/// -                    slot.surface_target.frames_settled_notify(ended);
/// +                    let _ = ended;
/// ```
#[test]
fn a_threaded_frame_replaces_the_one_waiting_behind_a_render() {
    let window = Arc::new(FakeWindow::new(1));
    let (shared, slots, _wakes) = threaded_host_over(Arc::clone(&window) as _, address(), None);
    let held = slots.hold_next_render();
    let mut scene = TestScene::new(AT);
    let (first, verdict) = submit_threaded(&shared, &mut scene);
    assert_eq!(verdict, SubmitVerdict::Queued);
    assert!(
        held.has_begun_within(THREAD_WAIT),
        "the thread renders the first frame"
    );
    scene.republish_child(AT, 3);
    let (second, verdict) = submit_threaded(&shared, &mut scene);
    assert_eq!(verdict, SubmitVerdict::Queued);
    scene.republish_child(AT, 4);
    let (third, verdict) = submit_threaded(&shared, &mut scene);
    assert_eq!(verdict, SubmitVerdict::QueuedReplacing(second));
    let sent: Vec<_> = window
        .frames_sent()
        .iter()
        .map(|sent| (sent.address, sent.epoch))
        .collect();
    assert_eq!(sent, [first, second, third].map(|epoch| (address(), epoch)));
    let ended = window.frames_sent()[1];
    assert_eq!(
        window.frames_settled(),
        [flui_platform::SettledFrames::Undrawn(ended)]
    );
    held.release();
    let epochs: Vec<_> = settle_threaded(&shared, 2)
        .into_iter()
        .map(|settlement| (settlement.epoch, settlement.verdict))
        .collect();
    assert_eq!(
        epochs,
        vec![
            (first, SubmitVerdict::Presented),
            (third, SubmitVerdict::Presented)
        ]
    );
}

/// A window's detach on a raster thread returns only once the thread took
/// its slot down, so the window's surface is never given back under a slot
/// that still draws on it: whether the host is free, or busy with a call
/// the window closed from.
///
/// Red-check: drop the shared host's wait for the thread's detaches (or the
/// busy detach's wait through the link) and the detach returns while the
/// thread is still rendering, before the release.
/// ```diff
/// src/app/runner/raster_host/shared_host.rs
/// -                wedged |= !wait.wait(&mut caught);
/// +                drop(wait);
/// ```
/// ```diff
/// src/app/runner/raster_host/shared_host.rs
/// -            if self.wait_while_busy(address, Leaving::Slot)
/// +            if false && self.wait_while_busy(address, Leaving::Slot)
/// ```
#[test]
fn a_threaded_windows_detach_returns_once_its_slot_is_down() {
    for busy in [false, true] {
        let (shared, slots, _wakes) = threaded_host();
        let mut scene = TestScene::new(AT);
        let held = slots.hold_next_render();
        let (_, verdict) = submit_threaded(&shared, &mut scene);
        assert_eq!(verdict, SubmitVerdict::Queued);
        assert!(held.has_begun_within(THREAD_WAIT), "the thread renders");
        let released = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let releaser = {
            let released = Arc::clone(&released);
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(50));
                released.store(true, std::sync::atomic::Ordering::SeqCst);
                held.release();
            })
        };
        if busy {
            shared
                .try_with(|_| {
                    shared.detach(address());
                    // Before the busy call ends: the window goes when the
                    // detach returns, not when the host is free again.
                    assert!(
                        released.load(std::sync::atomic::Ordering::SeqCst),
                        "the busy detach waited for the thread"
                    );
                })
                .expect("the host is idle");
        } else {
            shared.detach(address());
        }
        assert!(
            released.load(std::sync::atomic::Ordering::SeqCst),
            "busy {busy}: the detach waited for the thread"
        );
        assert!(
            slots
                .calls()
                .iter()
                .any(|call| matches!(call, SlotCall::Detach(_))),
            "busy {busy}: {:?}",
            slots.calls()
        );
        releaser.join().expect("the releaser ends");
    }
}

/// A window the raster thread refuses is refused at its attach, as inline:
/// the owner waits for the thread's answer.
///
/// Red-check: accept the slot while the thread has not answered and the
/// attach succeeds.
/// ```diff
/// src/app/runner/raster_host/slot_lifecycle.rs
/// -            _ if unanswered => None,
/// +            _ if unanswered || true => None,
/// ```
#[test]
fn a_window_the_raster_thread_refuses_is_refused_at_attach() {
    let slots = ScriptedSlots::new();
    slots.script_attach(ScriptedAnswer::Fail(EngineError::surface_creation(
        std::io::Error::other("scripted refusal"),
    )));
    let shared = SharedRasterHost::new(RasterFactory::Scripted(slots), RasterPlacement::Threaded);
    let attached = shared
        .try_with(|host| {
            host.attach_target(
                Arc::new(FakeWindow::new(1)),
                None,
                address(),
                &crate::app::AppConfig::default(),
                None,
                None,
            )
        })
        .expect("the host is idle");
    assert!(attached.is_err(), "the refusal reaches the window's attach");
}

/// A window whose attach the raster thread does not answer within the
/// deadline is kept, not refused: the executor is dead, but the thread may
/// still hold the window's surface, so the native window outlives it as a
/// dead executor's windows do. Its frames draw nothing and commit
/// (`NoPresent`), so its UI runtime keeps taking input, and take its
/// texture frames into the slot's carry, so none stays owed to a frame.
///
/// Red-check: decide from the slot's record after the deadline and the
/// window is refused (`did not attach the slot`) while its surface is in
/// the thread's hands; leave an unanswered attach out of `try_with`'s
/// `wedged` and the window is not kept past its close; leave the texture
/// frames in the registry at the death and one stays owed.
/// ```diff
/// src/app/runner/raster_host/slot_lifecycle.rs
/// -            _ if unanswered => None,
/// +            _ if unanswered && false => None,
/// ```
/// ```diff
/// src/app/runner/raster_host/shared_host.rs
/// -            let mut wedged = death_wake.is_some();
/// +            let mut wedged = false;
/// ```
/// ```diff
/// src/app/runner/raster_host/frame_submit.rs
/// -                textures.take_updates_into(&mut slot.carried);
/// +                let _ = textures;
/// ```
#[test]
fn a_window_whose_attach_the_raster_thread_does_not_answer_is_kept() {
    let (shared, slots, wakes) = threaded_host();
    let render = slots.hold_next_render();
    let mut scene = TestScene::new(AT);
    let (_epoch, verdict) = submit_threaded(&shared, &mut scene);
    assert_eq!(verdict, SubmitVerdict::Queued);
    assert!(render.has_begun_within(THREAD_WAIT), "the thread renders");
    let other = PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(1),
        presentation_id: PresentationId::new(2),
    };
    let late = Arc::new(FakeWindow::new(2));
    let registry = flui_layer::TextureRegistry::new(Arc::new(|| {}));
    let texture = registry.register().expect("a texture id");
    let woken = wakes.load(std::sync::atomic::Ordering::SeqCst);
    let attached = shared
        .try_with(|host| {
            host.attach_target(
                Arc::clone(&late) as Arc<dyn flui_platform::SurfaceTarget>,
                None,
                other,
                &crate::app::AppConfig::default(),
                Some(registry.clone()),
                None,
            )
        })
        .expect("the host is idle");
    assert!(attached.is_ok(), "the window is kept: {:?}", attached.err());
    assert!(
        wakes.load(std::sync::atomic::Ordering::SeqCst) > woken,
        "the death the attach found asks the open window for a frame"
    );
    assert_eq!(
        late.kept_past_close(),
        1,
        "the window the thread did not attach is kept past its close"
    );
    let mut other_scene = TestScene::new(AT);
    texture.submit_frame(pixel());
    let publication = other_scene.publication();
    let epoch = other_scene.next_epoch();
    let verdict = shared
        .try_with(|host| host.submit(other, SIZE, epoch, publication))
        .expect("the host is idle");
    assert!(
        verdict == SubmitVerdict::NoPresent,
        "a dead executor draws nothing and the frame commits: {verdict:?}"
    );
    assert!(
        !registry.has_updates_for(|_| true),
        "the dead executor's window takes its texture frame into its carry, so none stays owed"
    );
    render.release();
}

/// A frame held when the owner took a panic of its slot settles with its
/// base forgotten, since its settlement may have lost the mark that pairs it
/// with the panic: the window's next frame draws in full. A frame that
/// replaces a tainted one inherits the taint, at any size, as it inherits
/// its damage.
///
/// Red-check: move the base for a tainted frame, or drop the taint with the
/// replaced frame, and the base shows the last frame.
/// ```diff
/// src/app/runner/raster_host/frame_submit.rs
/// -            let forget = frame.tainted || torn;
/// +            let forget = torn;
/// ```
/// ```diff
/// src/app/runner/raster_host/frame_submit.rs
/// -                    frame.tainted |= held.tainted;
/// ```
#[test]
fn a_frame_held_when_its_slots_panic_was_taken_does_not_move_the_base() {
    // (the size the replacing frame is measured at, if one replaces)
    for replaced in [None, Some(SIZE), Some((320, 240))] {
        let (shared, slots, _wakes) = threaded_host();
        let render = slots.hold_next_render();
        let mut scene = TestScene::new(AT);
        let (_first, verdict) = submit_threaded(&shared, &mut scene);
        assert_eq!(verdict, SubmitVerdict::Queued);
        assert!(render.has_begun_within(THREAD_WAIT), "the thread renders");
        let taint = |shared: &SharedRasterHost| {
            shared
                .try_with(|host| {
                    for held in &mut host
                        .placed
                        .as_mut()
                        .expect("placed")
                        .slots
                        .get_mut(&address())
                        .expect("attached")
                        .pending
                    {
                        held.tainted = true;
                    }
                })
                .expect("the host is idle");
        };
        let expected = if let Some(size) = replaced {
            // The second waits behind the held render and is tainted; the
            // third takes its place untainted by the owner.
            let (_second, verdict) = submit_threaded(&shared, &mut scene);
            assert_eq!(verdict, SubmitVerdict::Queued);
            taint(&shared);
            let publication = scene.publication();
            let epoch = scene.next_epoch();
            let verdict = shared
                .try_with(|host| host.submit(address(), size, epoch, publication))
                .expect("the host is idle");
            assert!(
                matches!(verdict, SubmitVerdict::QueuedReplacing(_)),
                "{verdict:?}"
            );
            let carried = shared
                .try_read(|host| {
                    host.placed
                        .as_ref()
                        .and_then(|placed| placed.slots.get(&address()))
                        .and_then(|slot| slot.pending.last())
                        .is_some_and(|held| held.tainted)
                })
                .expect("the host is idle");
            assert!(carried, "{size:?}: the replacement inherits the taint");
            2
        } else {
            taint(&shared);
            1
        };
        render.release();
        let settled = settle_threaded(&shared, expected);
        assert_eq!(
            settled.len(),
            expected,
            "replaced {replaced:?}: {settled:?}"
        );
        let shown = shared
            .try_read(|host| {
                host.placed
                    .as_ref()
                    .and_then(|placed| placed.slots.get(&address()))
                    .and_then(|slot| slot.base.shown_version())
            })
            .expect("the host is idle");
        assert_eq!(shown, None, "replaced {replaced:?}: the base is forgotten");
    }
}

/// A frame the raster thread draws after one whose texture upload panicked
/// is drawn over an image that misses the upload: settled in the same drain
/// as the panicked one, it does not move the base either.
///
/// Red-check: drop `torn` from `RasterHost::drain_settled` and the base
/// shows the second frame.
/// ```diff
/// src/app/runner/raster_host/frame_submit.rs
/// -            let forget = frame.tainted || torn;
/// +            let forget = frame.tainted;
/// @@
/// -        if panicked && let Some(slot) = placed.slots.get_mut(&address) {
/// -            slot.base.forget();
/// -        }
/// ```
#[test]
fn a_frame_drawn_after_a_panicked_upload_does_not_move_the_base() {
    let registry = flui_layer::TextureRegistry::new(Arc::new(|| {}));
    let texture = registry.register().expect("a texture id");
    texture.submit_frame(flui_painting::paint::Image::from_rgba8(
        1,
        1,
        vec![255, 0, 0, 255],
    ));
    let (shared, slots, _wakes) = threaded_host_at(address(), Some(registry));
    slots.script_textures(ScriptedAnswer::Panic);
    let render = slots.hold_next_render();
    let mut scene = TestScene::new(AT);
    let (_first, verdict) = submit_threaded(&shared, &mut scene);
    assert_eq!(verdict, SubmitVerdict::Queued);
    assert!(render.has_begun_within(THREAD_WAIT), "the thread renders");
    let (_second, verdict) = submit_threaded(&shared, &mut scene);
    assert_eq!(verdict, SubmitVerdict::Queued);
    render.release();
    // Both settle before the window drains, so one drain holds both.
    let undrained = || {
        shared
            .try_read(|host| {
                let placed = host.placed.as_ref().expect("placed");
                let slot = placed.slots.get(&address()).expect("attached").slot;
                placed
                    .sender
                    .slot_status(slot)
                    .map_or(0, |record| record.undrained)
            })
            .expect("the host is idle")
    };
    let started = std::time::Instant::now();
    while undrained() < 2 && started.elapsed() < THREAD_WAIT {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let mut settled = Vec::new();
    shared
        .try_with(|host| host.drain_settled(address(), &mut settled))
        .expect("the host is idle");
    assert_eq!(settled.len(), 2, "{settled:?}");
    let shown = shared
        .try_read(|host| {
            host.placed
                .as_ref()
                .and_then(|placed| placed.slots.get(&address()))
                .and_then(|slot| slot.base.shown_version())
        })
        .expect("the host is idle");
    assert_eq!(shown, None, "the base is forgotten");
}

/// The desktop loop turns its executor on a raster thread on the Wayland, X11 and
/// Win32 hosts, and inline on the AppKit and headless hosts (ADR-0305 §10).
/// It turns inline on every one of them for an application whose development hook
/// draws scenes, which are lent for one call (ADR-0391 §2).
#[test]
fn the_host_places_the_desktop_executor() {
    use flui_native::CurrentHost;
    #[cfg_attr(
        not(any(target_os = "linux", windows, target_os = "macos")),
        expect(unused_mut, reason = "only a desktop target adds its own hosts")
    )]
    let mut hosts = vec![(CurrentHost::Headless, RasterPlacement::Inline)];
    #[cfg(target_os = "linux")]
    hosts.extend([
        (CurrentHost::Wayland, RasterPlacement::Threaded),
        (CurrentHost::X11, RasterPlacement::Threaded),
    ]);
    #[cfg(windows)]
    hosts.push((CurrentHost::Windows, RasterPlacement::Threaded));
    #[cfg(target_os = "macos")]
    hosts.push((CurrentHost::MacOs, RasterPlacement::Inline));
    for (host, placement) in hosts {
        assert_eq!(super::desktop_placement(host, false), placement, "{host:?}");
        assert_eq!(
            super::desktop_placement(host, true),
            RasterPlacement::Inline,
            "{host:?}, lent scenes"
        );
    }
}

/// A window's wake hands what the raster thread settled to its UI runtime,
/// which frees the frame's place: with two frames held the runtime produces
/// no third, and once the wake settled them it does. The wake answers that a
/// frame presented only for a frame the runtime held.
///
/// Red-check: return before the drain in `RasterSlot::settle` and the third
/// frame never comes.
/// ```diff
/// src/app/runner/raster_host/raster_slot.rs
/// -            .try_with(|host| host.drain_settled(address, &mut drained));
/// +            .try_with(|_| ());
/// ```
#[test]
fn a_window_wake_settles_what_the_raster_thread_finished() {
    let mut ui_runtime = crate::app::ui_runtime::UiRuntime::for_test();
    ui_runtime
        .attach_root_widget(&flui_widgets::SizedBox::new(20.0, 20.0))
        .expect("the root attaches");
    let at = PresentationAddress {
        ui_runtime_id: ui_runtime.id(),
        presentation_id: ui_runtime.active_presentation_for_test(),
    };
    let (shared, slots, _wakes) = threaded_host_at(at, None);
    // The first frame's render is held, so the second queues behind it
    // instead of taking the place of a frame the thread has not begun.
    let render = slots.hold_next_render();
    let mut slot = RasterSlot {
        host: shared.clone(),
        address: at,
        size: SIZE,
        device: DeviceHealth::Healthy,
        renderer_dead: false,
    };
    let held = |shared: &SharedRasterHost| {
        shared
            .try_read(|host| {
                host.placed
                    .as_ref()
                    .and_then(|placed| placed.slots.get(&at))
                    .map_or(0, |slot| slot.pending.len())
            })
            .expect("the host is idle")
    };
    let frame = |slot: &mut RasterSlot, ui_runtime: &mut crate::app::ui_runtime::UiRuntime| {
        ui_runtime.mark_primary_needs_full_repaint();
        let presented = slot.pump(ui_runtime, web_time::Instant::now(), None);
        assert!(!presented, "a queued frame has not presented yet");
    };
    frame(&mut slot, &mut ui_runtime);
    assert!(
        render.has_begun_within(THREAD_WAIT),
        "the thread renders the first frame"
    );
    frame(&mut slot, &mut ui_runtime);
    assert_eq!(held(&shared), 2, "two frames in flight");
    frame(&mut slot, &mut ui_runtime);
    assert_eq!(held(&shared), 2, "the runtime holds the third");
    render.release();
    let started = std::time::Instant::now();
    let mut presented = false;
    while held(&shared) > 0 && started.elapsed() < THREAD_WAIT {
        let (settled, caught) = slot.settle(&mut ui_runtime);
        assert!(
            caught.into_payload().is_none(),
            "nothing the settlements ran panicked"
        );
        presented |= settled == ThreadSettled::Presented;
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(presented, "the wake saw a frame the runtime held present");
    frame(&mut slot, &mut ui_runtime);
    assert_eq!(held(&shared), 1, "a settled place takes the next frame");
    // A settlement the runtime holds no frame for is not this window's present.
    let foreign = flui_runtime::sink::FrameSettlement::new(
        at,
        flui_foundation::FrameEpoch::ZERO,
        SubmitVerdict::Presented,
    );
    assert_eq!(
        ui_runtime.settle_frame(foreign),
        flui_runtime::sink::Settled::Stale
    );
}

/// A window whose frame the raster thread has settled owes the loop no
/// in-flight floor, beside a window whose frame the thread still renders:
/// the settled window was asked for the frame whose wake drains it, which
/// its host delivers once the window can take one, and its floor would only
/// wake the loop to ask the other window for frames it does not owe
/// (ADR-0305 §5). The window whose frame the thread holds keeps its floor,
/// and the settled window's wake still settles its frame. While the raster
/// host is turning, its rule cannot read the host and owes every floor.
///
/// Both runtimes are built as every runner builds one
/// (`host::build_ui_runtime`, over `build_lending_ui_runtime`), over the
/// loop's raster host, so the rule their wakes read is the one the builder
/// installs. Red-check: leave `with_floor_owed` out of
/// `build_lending_ui_runtime`, answer `true` from `RasterHost::floor_owed`,
/// or answer `false` from `SharedRasterHost::floor_owed` while the host is
/// turning, and the test fails.
/// ```diff
/// src/app/runner/host.rs
/// -            .with_floor_owed(move |address| raster_host.floor_owed(address))
/// ```
/// ```diff
/// src/app/runner/raster_host/frame_submit.rs
/// -        slot.pending.is_empty() || placed.sender.announced_outcomes(slot.slot) < slot.pending.len()
/// +        true
/// ```
/// ```diff
/// src/app/runner/raster_host/shared_host.rs
/// -            .unwrap_or(true)
/// +            .unwrap_or(false)
/// ```
#[cfg(not(target_os = "android"))]
#[test]
fn a_window_the_raster_thread_settled_owes_no_floor_beside_one_it_renders() {
    let (shared, slots) = unattached_threaded_host();
    let _loop_host = LoopRasterHost::swap_in(&shared);
    let runtime = || {
        let ui_runtime = crate::app::runner::host::build_ui_runtime(
            crate::app::window_test_support::headless_test_window(),
            1.0,
        )
        .expect("the runner builds a runtime");
        ui_runtime
            .attach_root_widget(&flui_widgets::SizedBox::new(20.0, 20.0))
            .expect("the root attaches");
        let at = PresentationAddress {
            ui_runtime_id: ui_runtime.id(),
            presentation_id: ui_runtime.active_presentation_for_test(),
        };
        (ui_runtime, at)
    };
    let (mut drawn, drawn_at) = runtime();
    let (mut settled, settled_at) = runtime();
    let wakes = attach_two(&shared, settled_at, drawn_at);
    let slot = |address| RasterSlot {
        host: shared.clone(),
        address,
        size: SIZE,
        device: DeviceHealth::Healthy,
        renderer_dead: false,
    };
    let (mut settled_slot, mut drawn_slot) = (slot(settled_at), slot(drawn_at));
    let frame = |slot: &mut RasterSlot, ui_runtime: &mut crate::app::ui_runtime::UiRuntime| {
        ui_runtime.mark_primary_needs_full_repaint();
        let presented = slot.pump(ui_runtime, web_time::Instant::now(), None);
        assert!(!presented, "a queued frame has not presented yet");
    };
    // The first window's frame settles on the thread, whose wake asks the
    // window for the frame that drains it.
    frame(&mut settled_slot, &mut settled);
    let started = std::time::Instant::now();
    while wakes.load(std::sync::atomic::Ordering::SeqCst) == 0 && started.elapsed() < THREAD_WAIT {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(
        wakes.load(std::sync::atomic::Ordering::SeqCst) > 0,
        "the thread settled the frame and woke the window"
    );
    // The second window's frame stays on the thread.
    let render = slots.hold_next_render();
    frame(&mut drawn_slot, &mut drawn);
    assert!(
        render.has_begun_within(THREAD_WAIT),
        "the thread renders it"
    );
    // Each runtime's wake while the raster host turns, when every floor is
    // owed, and as the loop reads it, with the floors the host owes.
    let wakes_of = |ui_runtime: &crate::app::ui_runtime::UiRuntime| {
        (
            shared
                .try_with(|_| ui_runtime.next_wake())
                .expect("the host is idle"),
            ui_runtime.next_wake(),
        )
    };
    let (with_floor, owed) = wakes_of(&settled);
    assert!(
        with_floor.is_some_and(|floor| owed.is_none_or(|other| floor < other)),
        "the settled window's runtime holds its frame pending, whose floor stands while the \
         host turns and is owed nowhere else: {with_floor:?} before {owed:?}"
    );
    let (with_floor, owed) = wakes_of(&drawn);
    assert!(
        with_floor.is_some(),
        "the rendered window's frame is pending"
    );
    assert_eq!(
        owed, with_floor,
        "the window whose frame the thread renders keeps its floor"
    );
    render.release();
    // The settled window's wake drains its frame: nothing is left pending.
    let (verdict, caught) = settled_slot.settle(&mut settled);
    assert!(caught.into_payload().is_none(), "nothing panicked");
    assert_eq!(verdict, ThreadSettled::Presented, "its frame presented");
    let (with_floor, owed) = wakes_of(&settled);
    assert_eq!(
        owed, with_floor,
        "no frame is left in flight, nor its floor"
    );
}

/// A frame the raster thread finished without presenting counts toward the
/// window's first reveal: the wake answers it not presented, which the
/// reveal's fallback counts as a frame of the wake that presented nothing,
/// so a window whose first frames the thread refuses is still shown.
///
/// Red-check: answer `Nothing` for a settlement that did not present and
/// the test fails; the desktop wake reveals on `NotPresented` in
/// `DesktopFrameDriver::after_settled`.
/// ```diff
/// src/app/runner/raster_host/raster_slot.rs
/// -            Self::NotPresented
/// +            self
/// ```
#[test]
fn a_threaded_frame_that_did_not_present_counts_toward_the_first_reveal() {
    let mut ui_runtime = crate::app::ui_runtime::UiRuntime::for_test();
    ui_runtime
        .attach_root_widget(&flui_widgets::SizedBox::new(20.0, 20.0))
        .expect("the root attaches");
    let at = PresentationAddress {
        ui_runtime_id: ui_runtime.id(),
        presentation_id: ui_runtime.active_presentation_for_test(),
    };
    let (shared, slots, _wakes) = threaded_host_at(at, None);
    slots.script_render(ScriptedAnswer::Fail(EngineError::DeviceLost));
    let mut slot = RasterSlot {
        host: shared,
        address: at,
        size: SIZE,
        device: DeviceHealth::Healthy,
        renderer_dead: false,
    };
    ui_runtime.mark_primary_needs_full_repaint();
    let presented = slot.pump(&mut ui_runtime, web_time::Instant::now(), None);
    assert!(!presented, "a queued frame has not presented yet");
    let started = std::time::Instant::now();
    let mut settled = ThreadSettled::Nothing;
    while settled == ThreadSettled::Nothing && started.elapsed() < THREAD_WAIT {
        let caught;
        (settled, caught) = slot.settle(&mut ui_runtime);
        assert!(
            caught.into_payload().is_none(),
            "nothing the settlements ran panicked"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(settled, ThreadSettled::NotPresented);
}

/// A window whose compositor paces its surface, as a Wayland window's is:
/// the host withholds its next frame only from the present that armed the
/// frame callback.
struct CompositorPaced(FakeWindow);

impl raw_window_handle::HasWindowHandle for CompositorPaced {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        raw_window_handle::HasWindowHandle::window_handle(&self.0)
    }
}

impl raw_window_handle::HasDisplayHandle for CompositorPaced {
    fn display_handle(
        &self,
    ) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        raw_window_handle::HasDisplayHandle::display_handle(&self.0)
    }
}

impl flui_platform::SurfaceTarget for CompositorPaced {
    fn pre_present_notify(
        &self,
        _: Option<flui_foundation::FrameStamp>,
        _: flui_platform::SwapChainStatistics,
    ) {
    }

    fn frame_pacing(&self) -> flui_platform::FramePacing {
        flui_platform::FramePacing::Compositor
    }

    fn keep_past_close(&self) {}
}

/// A raster thread holds one frame of a window its compositor paces, not
/// the two of its placement: the frame callback that withholds the window's
/// next frame is armed by the present, which the thread makes after the wake
/// that queued the frame returned, so until that present nothing but the
/// sink's limit holds the next frame back. The window's second frame stays
/// with the runtime while the first renders, and goes out once the first
/// settled.
///
/// Red-check: answer the placement's depth for every window in
/// `in_flight_limit` and the second frame is queued behind the first, to be
/// presented in the same refresh.
/// ```diff
/// src/app/runner/raster_host.rs
/// -        FramePacing::Compositor => NonZeroUsize::MIN,
/// +        FramePacing::Compositor => placement.depth(),
/// ```
#[test]
fn a_compositor_paced_window_holds_one_frame_on_a_raster_thread() {
    let mut ui_runtime = crate::app::ui_runtime::UiRuntime::for_test();
    ui_runtime
        .attach_root_widget(&flui_widgets::SizedBox::new(20.0, 20.0))
        .expect("the root attaches");
    let at = PresentationAddress {
        ui_runtime_id: ui_runtime.id(),
        presentation_id: ui_runtime.active_presentation_for_test(),
    };
    let (shared, slots, _wakes) =
        threaded_host_over(Arc::new(CompositorPaced(FakeWindow::new(1))), at, None);
    let render = slots.hold_next_render();
    let mut slot = RasterSlot {
        host: shared.clone(),
        address: at,
        size: SIZE,
        device: DeviceHealth::Healthy,
        renderer_dead: false,
    };
    let held = |shared: &SharedRasterHost| {
        shared
            .try_read(|host| {
                host.placed
                    .as_ref()
                    .and_then(|placed| placed.slots.get(&at))
                    .map_or(0, |slot| slot.pending.len())
            })
            .expect("the host is idle")
    };
    let frame = |slot: &mut RasterSlot, ui_runtime: &mut crate::app::ui_runtime::UiRuntime| {
        ui_runtime.mark_primary_needs_full_repaint();
        let presented = slot.pump(ui_runtime, web_time::Instant::now(), None);
        assert!(!presented, "a queued frame has not presented yet");
    };
    frame(&mut slot, &mut ui_runtime);
    assert!(
        render.has_begun_within(THREAD_WAIT),
        "the thread renders the first frame"
    );
    frame(&mut slot, &mut ui_runtime);
    assert_eq!(
        held(&shared),
        1,
        "the runtime holds the second frame until the first presented"
    );
    render.release();
    let started = std::time::Instant::now();
    let mut presented = false;
    while held(&shared) > 0 && started.elapsed() < THREAD_WAIT {
        let (settled, caught) = slot.settle(&mut ui_runtime);
        assert!(
            caught.into_payload().is_none(),
            "nothing the settlements ran panicked"
        );
        presented |= settled == ThreadSettled::Presented;
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(presented, "the first frame presented");
    assert_eq!(renders(&slots).len(), 1, "one frame was drawn, not two");
    frame(&mut slot, &mut ui_runtime);
    assert_eq!(held(&shared), 1, "the settled place takes the next frame");
}

/// A surface whose resize panics gets one retry, however its frames settle:
/// the first frame that settles stale on it is retried, and any other that
/// meets the panic on it (a frame queued behind the first, or the retry) is
/// refused, a frame held when the slot's panic was taken counted as one that
/// met it, until a frame settles any other way than a panicked render.
///
/// Red-check: drop the surface's record and a frame
/// queued behind the first is retried too.
/// ```diff
/// src/app/runner/raster_host/frame_submit.rs
/// -                    slot.stale_panic = (verdict == SubmitVerdict::SurfaceStale).then_some(key);
/// +                    slot.stale_panic = None;
/// ```
#[test]
fn a_surface_whose_resize_panics_gets_one_retry() {
    let (mut host, _slots) = host();
    let shown = TestScene::new(AT).publication().scene.id();
    let placed = host.placed.as_mut().expect("placed");
    let surface = flui_layer::SurfaceKey::new(SIZE, flui_foundation::SurfaceGeneration::ZERO);
    let frame = |epoch: u64, tainted: bool| super::PendingFrame {
        epoch: {
            let mut at = flui_foundation::FrameEpoch::ZERO;
            for _ in 0..epoch {
                at = at.next();
            }
            at
        },
        shown,
        key: surface,
        tainted,
    };
    let stale = Some(flui_engine::executor::FrameStatus::SurfaceStale);
    let settle = |placed: &mut super::Placed,
                  epoch: u64,
                  settled: Option<flui_engine::executor::FrameStatus>,
                  tainted: bool,
                  turned: super::SlotTurn| {
        RasterHost::settle_one(placed, address(), frame(epoch, tainted), settled, turned)
    };
    // The first frame on the surface whose resize panicked is retried.
    assert_eq!(
        settle(placed, 1, stale, false, super::SlotTurn::Panicked),
        Some(SubmitVerdict::SurfaceStale)
    );
    // One queued behind it, and the retry, meet the panic again: refused.
    assert_eq!(
        settle(placed, 2, stale, false, super::SlotTurn::Panicked),
        Some(SubmitVerdict::Refused)
    );
    // A frame whose turn settled nothing says nothing of the surface, and one
    // held when the slot's panic was taken (whose own mark may be gone) is
    // counted as the panicked one: refused, the retry spent.
    assert_eq!(settle(placed, 3, None, false, super::SlotTurn::Clean), None);
    assert_eq!(
        settle(placed, 4, stale, true, super::SlotTurn::Clean),
        Some(SubmitVerdict::Refused)
    );
    assert_eq!(
        settle(placed, 5, stale, false, super::SlotTurn::Panicked),
        Some(SubmitVerdict::Refused)
    );
    // A frame that settles without a panic ends the surface's retry.
    assert_eq!(
        settle(placed, 6, stale, false, super::SlotTurn::Clean),
        Some(SubmitVerdict::SurfaceStale)
    );
    // A tainted frame can be the first on the surface: it takes the retry.
    assert_eq!(
        settle(placed, 7, stale, true, super::SlotTurn::Clean),
        Some(SubmitVerdict::SurfaceStale)
    );
    assert_eq!(
        settle(placed, 8, stale, false, super::SlotTurn::Panicked),
        Some(SubmitVerdict::Refused)
    );
}

/// A window's surface goes back to the platform, which may hide the window or close
/// its native one at once, only after the raster thread let go of it: a frame the thread is
/// in the middle of ends first, whether the host was free or busy with the call the
/// platform's callback came from. One given back within the same call is not taken again
/// when that call ends.
///
/// Red-check: drop the host's wait from `RasterHost::set_surface_held`, or the busy one from
/// `SharedRasterHost::set_surface`, and the call returns inside the frame; keep the deferred
/// release's wait past the deferred restore, and the new surface is released.
/// ```diff
/// src/app/runner/raster_host/slot_surface.rs
/// -            self.leaving
/// -                .extend(self.link.borrow().wait_for(address, Leaving::Surface));
/// ```
/// ```diff
/// src/app/runner/raster_host/shared_host.rs
/// -            let _let_go = self.wait_while_busy(address, Leaving::Surface);
/// ```
/// ```diff
/// src/app/runner/raster_host/slot_surface.rs
/// -                .retain(|wait| wait.slot != id || wait.leaving != Leaving::Surface);
/// +                .retain(|_| true);
/// ```
#[test]
fn a_surface_goes_back_once_the_raster_thread_let_go_of_it() {
    use std::sync::atomic::{AtomicBool, Ordering};

    for busy in [false, true] {
        let (shared, slots, _wakes) = threaded_host();
        let mut scene = TestScene::new(AT);
        let render = slots.hold_next_render();
        let (_epoch, verdict) = submit_threaded(&shared, &mut scene);
        assert_eq!(verdict, SubmitVerdict::Queued);
        assert!(render.has_begun_within(THREAD_WAIT), "the thread draws");
        let ended = Arc::new(AtomicBool::new(false));
        let ending = Arc::clone(&ended);
        let drawing = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            ending.store(true, Ordering::SeqCst);
            render.release();
        });
        let taken_away = || {
            assert!(!shared.set_surface(address(), false));
            assert!(
                ended.load(Ordering::SeqCst),
                "the surface went back inside the frame; busy: {busy}"
            );
            assert!(
                slots
                    .calls()
                    .iter()
                    .any(|call| matches!(call, SlotCall::Release(_))),
                "the backend let go of the surface; busy: {busy}"
            );
        };
        if busy {
            shared
                .try_with(|_host| {
                    taken_away();
                    assert!(shared.set_surface(address(), true));
                })
                .expect("the host is idle");
        } else {
            taken_away();
            assert!(
                shared.set_surface(address(), true),
                "a surface on its way is drawn to in full"
            );
        }
        drawing.join().expect("the drawing thread ends");
        let started = std::time::Instant::now();
        while shared
            .try_read(hold)
            .is_none_or(|held| held != SurfaceState::Attached)
        {
            assert!(
                started.elapsed() < THREAD_WAIT,
                "the window has its new surface; busy: {busy}"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

/// A raster thread that stops answering quarantines its windows: a detach
/// past the deadline marks the executor dead and asks every open window for
/// a frame; that window's wake settles the frames the executor holds as
/// finished, so the input held for their commit replays, and tells its UI
/// runtime `DeviceRecovery::Dead` (ADR-0305 §9),
/// which a rebuild the application asks for leaves as it is, and the window
/// keeps taking pointer input and lifecycle changes while it draws nothing.
/// The window whose detach went unanswered keeps its surface target alive,
/// and its native window is kept past its close, whether the host was free
/// or busy with the call the window closed from.
/// The frame the death left either in the thread's render or in the
/// window's inbox (settled `Failed` by the death) commits.
///
/// Red-check: leave the dead executor's held frames in `drain_settled` and the
/// held pointer down never replays; drop `settle_death` and the
/// runtime reports no recovery; drop the keep from `SlotWait::wait`, or the
/// leak of the target in the link, and the closed window is not kept; drop the busy
/// detach's `keep_every_window` and a window still open is not kept.
/// ```diff
/// src/app/runner/raster_host/frame_submit.rs
/// -        if died
/// +        if died && false
/// ```
/// ```diff
/// src/app/runner/raster_host/raster_slot.rs
/// -        let _dead = caught.contain(|| self.settle_death(ui_runtime));
/// ```
/// ```diff
/// src/app/runner/raster_host/thread_link.rs
/// -                let _kept = caught.contain(|| self.target.keep_past_close());
/// ```
/// ```diff
/// src/app/runner/raster_host/thread_link.rs
/// -                std::mem::forget(self.target);
/// +                drop(self.target);
/// ```
/// ```diff
/// src/app/runner/raster_host/shared_host.rs
/// -        if !let_go {
/// -            self.keep_every_window(&mut caught);
/// -        }
/// ```
#[test]
fn a_wedged_raster_thread_quarantines_its_open_window() {
    // The thread wedges in this window's render, or in another window's
    // while this window's frame waits in its inbox, which the death settles
    // `Failed`.
    for wedged_here in [true, false] {
        for busy in [false, true] {
            quarantine_one_window(wedged_here, busy);
        }
    }
}

fn quarantine_one_window(wedged_here: bool, busy: bool) {
    use flui_runtime::frame_failure::DeviceRecovery;

    let downs = std::rc::Rc::new(std::cell::Cell::new(0_usize));
    let counted = std::rc::Rc::clone(&downs);
    let mut ui_runtime = crate::app::ui_runtime::UiRuntime::for_test();
    ui_runtime
        .attach_root_widget(
            &flui_widgets::Listener::new()
                .child(flui_widgets::SizedBox::new(20.0, 20.0))
                .behavior(flui_interaction::pointer::HitTestBehavior::Opaque)
                .on_pointer_down(move |_, _| counted.set(counted.get() + 1)),
        )
        .expect("the root attaches");
    let at = PresentationAddress {
        ui_runtime_id: ui_runtime.id(),
        presentation_id: ui_runtime.active_presentation_for_test(),
    };
    let (shared, slots, wakes) = threaded_host_at(at, None);
    let closed = Arc::new(FakeWindow::new(2));
    // A window still open when the thread wedges, attached only when the
    // thread wedges in another window's render.
    let third = Arc::new(FakeWindow::new(3));
    let other = PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(7),
        presentation_id: PresentationId::new(7),
    };
    shared
        .try_with(|host| {
            host.attach_target(
                Arc::clone(&closed) as Arc<dyn flui_platform::SurfaceTarget>,
                None,
                other,
                &crate::app::AppConfig::default(),
                None,
                None,
            )
        })
        .expect("the host is idle")
        .expect("the scripted backend attaches any window");
    let mut slot = RasterSlot {
        host: shared.clone(),
        address: at,
        size: SIZE,
        device: DeviceHealth::Healthy,
        renderer_dead: false,
    };
    // The first frame presents, so the window shows its tree.
    ui_runtime.mark_primary_needs_full_repaint();
    let _ = slot.pump(&mut ui_runtime, web_time::Instant::now(), None);
    let started = std::time::Instant::now();
    while slot.settle(&mut ui_runtime).0 != ThreadSettled::Presented {
        assert!(started.elapsed() < THREAD_WAIT, "the first frame presents");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    // The thread wedges in the next render, and the other window's detach
    // waits out the deadline. A pointer down that arrives meanwhile waits
    // for the commit of the frame the thread holds.
    let render = slots.hold_next_render();
    if !wedged_here {
        shared
            .try_with(|host| {
                host.attach_target(
                    Arc::clone(&third) as Arc<dyn flui_platform::SurfaceTarget>,
                    None,
                    address(),
                    &crate::app::AppConfig::default(),
                    None,
                    None,
                )
            })
            .expect("the host is idle")
            .expect("the scripted backend attaches any window");
        let (_, verdict) = submit_threaded(&shared, &mut TestScene::new(AT));
        assert_eq!(verdict, SubmitVerdict::Queued);
        assert!(render.has_begun_within(THREAD_WAIT), "the thread renders");
    }
    ui_runtime.mark_primary_needs_full_repaint();
    let _ = slot.pump(&mut ui_runtime, web_time::Instant::now(), None);
    if wedged_here {
        assert!(render.has_begun_within(THREAD_WAIT), "the thread renders");
    }
    let id = at.presentation_id;
    let down = |ui_runtime: &mut crate::app::ui_runtime::UiRuntime| {
        ui_runtime.enter(|ui_runtime| {
            ui_runtime.handle_input_addressed(
                id,
                flui_platform::PlatformInput::Pointer(
                    flui_interaction::events::make_down_event(
                        Offset::new(4.0, 6.0),
                        flui_interaction::events::PointerKind::Touch,
                    )
                    .expect("finite test position"),
                ),
            );
        });
    };
    down(&mut ui_runtime);
    assert_eq!(downs.get(), 0, "the down waits for the held frame's commit");
    let woken = wakes.load(std::sync::atomic::Ordering::SeqCst);
    let held = Arc::strong_count(&closed);
    if busy {
        // Closed from inside a call that holds the host: the wait runs
        // through the link, which keeps the window's target too.
        shared
            .try_with(|_| {
                shared.detach(other);
                assert!(
                    closed.kept_past_close() > 0,
                    "a busy detach keeps the closed window past its close"
                );
                // Before the host is free again, so the host's own deferred
                // detach has not run.
                assert!(
                    wedged_here || third.kept_past_close() > 0,
                    "a busy detach keeps a window still open too"
                );
            })
            .expect("the host is idle");
        assert!(
            Arc::strong_count(&closed) >= held - 1,
            "the closed window's target outlives the detach the thread did not answer"
        );
    } else {
        shared.detach(other);
        // The link lets go of its clone; the slot's is leaked.
        assert_eq!(
            Arc::strong_count(&closed),
            held - 1,
            "the closed window's target outlives the detach the thread did not answer"
        );
        assert_eq!(
            closed.kept_past_close(),
            1,
            "the host is asked to keep the closed window's native window past its close"
        );
    }
    assert!(
        wakes.load(std::sync::atomic::Ordering::SeqCst) > woken,
        "the death asks the open window for a frame"
    );
    if !wedged_here {
        assert!(
            third.kept_past_close() > 0,
            "a window still open is kept too, before any close of it"
        );
    }
    // The window's wake settles what the dead executor never will, and
    // tells its runtime the renderer is dead.
    let (_, caught) = slot.settle(&mut ui_runtime);
    assert!(
        caught.into_payload().is_none(),
        "nothing the settle ran panicked"
    );
    assert_eq!(
        downs.get(),
        1,
        "the held down replays once the frame commits"
    );
    assert_eq!(
        ui_runtime.primary_device_recovery(),
        Some(DeviceRecovery::Dead)
    );
    assert!(
        !ui_runtime.retry_render_device(),
        "a rebuild asked for changes nothing"
    );
    // A device health the window last saw is not reported over the death,
    // and a given-up rebuild is not asked for again.
    slot.device = DeviceHealth::Rebuilding { attempts: 2 };
    assert!(
        !slot.settle_device(&ui_runtime),
        "a dead renderer repaints nothing"
    );
    slot.device = DeviceHealth::GivenUp { attempts: 10 };
    assert!(
        !slot.device_retry_asked(&ui_runtime),
        "a dead renderer asks for no rebuild"
    );
    assert_eq!(
        ui_runtime.primary_device_recovery(),
        Some(DeviceRecovery::Dead)
    );
    // A frame still asked for commits without drawing; input and lifecycle
    // reach the quarantined window.
    ui_runtime.mark_primary_needs_full_repaint();
    assert!(
        !slot.pump(&mut ui_runtime, web_time::Instant::now(), None),
        "a dead renderer presents nothing"
    );
    down(&mut ui_runtime);
    assert_eq!(downs.get(), 2, "a later down reaches the window at once");
    ui_runtime.update_window_visibility(id, false);
    assert!(
        ui_runtime.presentation_hidden_for_test(id) == Some(true),
        "the lifecycle change reached the window"
    );
    render.release();
}

/// The loop's raster host while a test has put another in its place
/// ([`LoopRasterHost::swap_in`]), put back as the guard drops.
#[cfg(not(target_os = "android"))]
pub(in crate::app::runner) struct LoopRasterHost(Option<SharedRasterHost>);

#[cfg(not(target_os = "android"))]
impl LoopRasterHost {
    /// Make `shared` the loop's raster host until the answer drops: the host
    /// whose floor rule a runtime the runner's builder builds afterwards reads
    /// (`host::build_ui_runtime`), and whose raster work the loop's wake folds.
    pub(in crate::app::runner) fn swap_in(shared: &SharedRasterHost) -> Self {
        Self(Some(crate::app::runner::host::APP_RUNTIME.with(|slot| {
            std::mem::replace(&mut slot.borrow_mut().raster_host, shared.clone())
        })))
    }
}

#[cfg(not(target_os = "android"))]
impl Drop for LoopRasterHost {
    fn drop(&mut self) {
        if let Some(host) = self.0.take() {
            crate::app::runner::host::APP_RUNTIME.with(|slot| slot.borrow_mut().raster_host = host);
        }
    }
}

/// A threaded host over scripted slots with no window attached.
#[cfg(not(target_os = "android"))]
pub(in crate::app::runner) fn unattached_threaded_host() -> (SharedRasterHost, ScriptedSlots) {
    let slots = ScriptedSlots::new();
    let shared = SharedRasterHost::new(
        RasterFactory::Scripted(slots.clone()),
        RasterPlacement::Threaded,
    );
    (shared, slots)
}

/// Attach two windows to `shared`, `first`'s woken through the counter this
/// answers and `second`'s through none. For the wake tests that read the
/// in-flight floors of a window the raster thread settled beside one it
/// renders.
pub(in crate::app::runner) fn attach_two(
    shared: &SharedRasterHost,
    first: PresentationAddress,
    second: PresentationAddress,
) -> Arc<std::sync::atomic::AtomicUsize> {
    let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = Arc::clone(&wakes);
    let redraw: Arc<dyn flui_platform::RedrawRequester> = Arc::new(move || {
        counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
    for (at, window, redraw) in [(first, 1, Some(redraw)), (second, 2, None)] {
        shared
            .try_with(|host| {
                host.attach_target(
                    Arc::new(FakeWindow::new(window)),
                    redraw,
                    at,
                    &crate::app::AppConfig::default(),
                    None,
                    None,
                )
            })
            .expect("the host is idle")
            .expect("the scripted backend attaches any window");
    }
    wakes
}

/// An inline host's device request answers on its worker, which asks the
/// window it attached for a frame, and the frame gate, which counts the
/// request's deadline, runs the frame whose turn installs the device. The
/// deadline is the request's own, so a driver that
/// never answers still wakes the window.
///
/// Red-check: attach an inline window with no redraw requester and the answer asks for no frame.
/// ```diff
/// src/app/runner/raster_host/slot_lifecycle.rs
/// -        let redraw = Some(window.redraw_requester());
/// +        let redraw = None;
/// ```
#[test]
fn an_inline_device_request_asks_the_windows_for_the_frame_that_installs_it() {
    let slots = ScriptedSlots::new();
    let mut host = RasterHost::new(
        RasterFactory::Scripted(slots.clone()),
        RasterPlacement::Inline,
    );
    let window = flui_platform::testing::MockWindow::new();
    host.attach(
        &window,
        address(),
        &crate::app::AppConfig::default(),
        None,
        None,
    )
    .expect("the scripted backend attaches any window");
    slots.hold_device_requests();
    slots.lose_device();
    host.service(address());
    assert_eq!(slots.held_device_requests(), 1);
    assert!(host.device_health().is_lost());
    let waiting = host
        .window_deadline(address())
        .expect("a request under way owes its deadline");
    assert!(
        waiting > web_time::Instant::now() + std::time::Duration::from_secs(1),
        "the request's deadline is seconds away"
    );

    let asked = window.redraw_requests();
    assert!(slots.answer_device_request());
    assert_eq!(
        window.redraw_requests(),
        asked + 1,
        "the answer asks the window for a frame"
    );
    host.service(address());
    assert_eq!(host.device_health(), DeviceHealth::Healthy);
    assert_eq!(host.window_deadline(address()), None);
}

/// The GPU times the executor read back for a window's frames reach the
/// runtime through the window's sink, under the epochs of the frames they
/// timed, once a later frame of the window was rendered (ADR-0388). The window is
/// told of them too (ADR-0514).
///
/// Red-check: keep `FrameSink::take_gpu_times`'s default on `SlotFrame` and
/// the sink hands back nothing.
/// ```diff
/// src/app/runner/raster_host/raster_slot.rs
/// -            .try_read(|host| host.drain_gpu_times(address, into));
/// +            .try_read(|_| ());
/// ```
#[test]
fn a_windows_sink_hands_back_the_gpu_times_of_its_frames() {
    let window = Arc::new(FakeWindow::new(1));
    let target = Arc::clone(&window) as Arc<dyn flui_platform::SurfaceTarget>;
    let (shared, slots, _wakes) = threaded_host_over(target, address(), None);
    let mut scene = TestScene::new(AT);
    let (first, verdict) = submit_threaded(&shared, &mut scene);
    assert_eq!(verdict, SubmitVerdict::Queued);
    assert_eq!(settle_threaded(&shared, 1).len(), 1);
    let slot = shared
        .try_read(|host| {
            host.placed
                .as_ref()
                .and_then(|placed| placed.slots.get(&address()))
                .map(|slot| slot.slot)
        })
        .flatten()
        .expect("the window holds a slot");
    slots.push_gpu_time(slot, first, std::time::Duration::from_micros(300));

    scene.republish_child(AT, 3);
    let (_, verdict) = submit_threaded(&shared, &mut scene);
    assert_eq!(verdict, SubmitVerdict::Queued);
    assert_eq!(settle_threaded(&shared, 1).len(), 1);

    let mut frame = super::SlotFrame::new(shared.clone(), address(), SIZE);
    let mut times = Vec::new();
    flui_runtime::sink::FrameSink::take_gpu_times(&mut frame, &mut times);
    assert_eq!(
        times,
        [flui_foundation::GpuFrameTime::new(
            first,
            std::time::Duration::from_micros(300)
        )]
    );
    flui_runtime::sink::FrameSink::take_gpu_times(&mut frame, &mut times);
    assert_eq!(times.len(), 1, "each time is handed back once");
    assert_eq!(window.gpu_times(), times, "and told once");
}

/// A window's sink tells its slot to keep the time lines of its frames when the runtime says so,
/// and to stop when it says so (ADR-0603 §3).
///
/// Red-check: tell the slot nothing.
/// ```diff
/// src/app/runner/raster_host/raster_slot.rs
/// -            .try_with(|host| host.follow_time_line(address, keep));
/// +            .try_with(|_| (address, keep));
/// ```
#[test]
fn a_windows_sink_asks_its_slot_for_the_time_lines_of_its_frames() {
    let window = Arc::new(FakeWindow::new(1));
    let target = Arc::clone(&window) as Arc<dyn flui_platform::SurfaceTarget>;
    let (shared, _slots, _wakes) = threaded_host_over(target, address(), None);
    let mut scene = TestScene::new(AT);
    let (_, verdict) = submit_threaded(&shared, &mut scene);
    assert_eq!(verdict, SubmitVerdict::Queued);
    assert_eq!(settle_threaded(&shared, 1).len(), 1);
    let told = || {
        shared
            .try_read(|host| {
                host.placed
                    .as_ref()
                    .and_then(|placed| placed.slots.get(&address()))
                    .map(|slot| slot.time_line)
            })
            .flatten()
            .expect("the window holds a slot")
    };
    assert!(!told(), "a slot keeps none until it is asked");

    let mut frame = super::SlotFrame::new(shared.clone(), address(), SIZE);
    flui_runtime::sink::FrameSink::keep_frame_timings(&mut frame, true);
    assert!(told());
    scene.republish_child(AT, 3);
    let (_, verdict) = submit_threaded(&shared, &mut scene);
    assert_eq!(verdict, SubmitVerdict::Queued);
    assert_eq!(settle_threaded(&shared, 1).len(), 1);
    let mut timings = Vec::new();
    flui_runtime::sink::FrameSink::take_frame_timings(&mut frame, &mut timings);
    // The scripted slots time no frame, so the executor kept nothing to hand back.
    assert_eq!(timings.len(), 0);

    flui_runtime::sink::FrameSink::keep_frame_timings(&mut frame, false);
    assert!(!told());
}

/// Raster counters with distinct non-zero counts and no timings.
fn distinct_counters() -> flui_foundation::RasterCounters {
    let mut counters = flui_foundation::RasterCounters::default();
    counters.nodes_entered = 1;
    counters.cull_tests = 2;
    counters.chunks_recorded = 3;
    counters.recording_cache_hits = 4;
    counters.pipeline_builds = 5;
    counters.gpu = flui_foundation::GpuWork::default()
        .render_passes(7)
        .draws(8);
    counters
}

/// `counters` without the timings the executor and its backend measure:
/// the queue wait, the render call and the render call's phases.
fn counts(mut counters: flui_foundation::RasterCounters) -> flui_foundation::RasterCounters {
    counters.inbox_wait_us = 0;
    counters.raster_cpu_us = 0;
    counters.phases = flui_foundation::RasterPhases::default();
    counters
}

/// A frame its inline slot presented carries the counters its backend
/// reported into the frame's snapshot, and the next frame, whose backend
/// reported none, carries none: never the earlier frame's.
///
/// Red-check: leave `HostSlot::last_counters` unset in `RasterHost::submit`,
/// or answer `None` from `SlotFrame::take_raster_counters`, and the first
/// snapshot has no counters; keep them past the next submit and the second
/// has the first frame's.
/// ```diff
/// src/app/runner/raster_host/frame_submit.rs
/// -            slot.last_counters = counters;
/// +            let _ = counters;
/// ```
/// ```diff
/// src/app/runner/raster_host/raster_slot.rs
/// -            .try_with(|host| host.take_last_counters(address))
/// +            .try_with(|host| host.take_last_counters(address).filter(|_| false))
/// ```
/// ```diff
/// src/app/runner/raster_host/frame_submit.rs
/// -            slot.last_counters = None;
/// @@
/// -            slot.last_counters = counters;
/// +            if counters.is_some() { slot.last_counters = counters; }
/// @@
/// -            .last_counters
/// -            .take()
/// +            .last_counters
/// +            .clone()
/// ```
#[test]
fn an_inline_frame_carries_the_counters_its_backend_reported_and_no_others() {
    let (mut ui_runtime, mut slot, slots) = window_shown();
    let at = slot.address;
    let latest = |ui_runtime: &crate::app::ui_runtime::UiRuntime| {
        ui_runtime
            .latest_frame_snapshot(at.presentation_id)
            .expect("the frame is recorded")
            .raster
    };

    slots.report_counters(Some(distinct_counters()));
    assert!(
        window_frame(&mut slot, &mut ui_runtime),
        "the frame presents"
    );
    assert_eq!(latest(&ui_runtime).map(counts), Some(distinct_counters()));

    slots.report_counters(None);
    assert!(
        window_frame(&mut slot, &mut ui_runtime),
        "the frame presents"
    );
    assert_eq!(
        latest(&ui_runtime),
        None,
        "a frame with no counters of its own"
    );
}

/// A frame a raster thread presented settles with the counters its backend
/// reported for it.
///
/// Red-check: build the settlement in `RasterHost::drain_settled` without
/// `.counters(settlement.counters)` and it carries none.
/// ```diff
/// src/app/runner/raster_host/frame_submit.rs
/// -                    .counters(settlement.counters)
/// ```
#[test]
fn a_threaded_frame_settles_with_the_counters_its_backend_reported() {
    let (shared, slots, _wakes) = threaded_host();
    slots.report_counters(Some(distinct_counters()));
    let mut scene = TestScene::new(AT);
    let (epoch, verdict) = submit_threaded(&shared, &mut scene);
    assert_eq!(verdict, SubmitVerdict::Queued);
    let settled = settle_threaded(&shared, 1);
    assert_eq!(settled.len(), 1, "the frame settles");
    assert_eq!(
        (settled[0].epoch, settled[0].verdict),
        (epoch, SubmitVerdict::Presented)
    );
    assert_eq!(
        settled[0].counters.map(counts),
        Some(distinct_counters()),
        "the settlement carries its backend's counts"
    );
}

/// Hiding windows keeps the shared GPU caches warm for the uncover: no trim is
/// sent, whether a sibling stays shown or the last window hides, and a
/// transition that meets the host busy is deferred, not dropped.
#[test]
fn hiding_windows_keeps_the_shared_gpu_caches_warm() {
    use flui_engine::executor::SlotVisibility;
    use flui_foundation::memory::MemoryPressureLevel;

    let slots = ScriptedSlots::new();
    let shared = SharedRasterHost::new(
        RasterFactory::Scripted(slots.clone()),
        RasterPlacement::Inline,
    );
    let first = address();
    let second = PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(1),
        presentation_id: PresentationId::new(2),
    };
    shared
        .try_with(|host| {
            host.attach_target(
                Arc::new(FakeWindow::new(1)),
                None,
                first,
                &crate::app::AppConfig::default(),
                None,
                None,
            )
            .expect("attach first window");
            host.attach_target(
                Arc::new(FakeWindow::new(2)),
                None,
                second,
                &crate::app::AppConfig::default(),
                None,
                None,
            )
            .expect("attach second window");
        })
        .expect("host free");

    let reclaims = |slots: &ScriptedSlots| {
        slots
            .calls()
            .into_iter()
            .filter(|call| matches!(call, SlotCall::Reclaim(MemoryPressureLevel::Moderate)))
            .count()
    };

    shared.set_visibility(first, SlotVisibility::Hidden);
    shared.set_visibility(second, SlotVisibility::Hidden);
    assert_eq!(
        reclaims(&slots),
        0,
        "a hide keeps the recordings and caches an uncover redraws from"
    );

    // A visibility transition that arrives while the host is busy is deferred
    // and executed when the outer turn ends, never dropped.
    shared
        .try_with(|_host| {
            shared.set_visibility(second, SlotVisibility::Shown);
            shared.set_visibility(second, SlotVisibility::Hidden);
        })
        .expect("outer turn");
    assert_eq!(
        reclaims(&slots),
        0,
        "deferred transitions trim nothing either"
    );
}

/// The cadence a frame states reaches the executor on the snapshot the host builds (ADR-0439
/// §3): the window's frames move the scene's tracks on from there. The same scene stated with
/// no cadence is drawn at rest and moves in no frame.
///
/// Fails if the host drops the publication's cadence, or takes a draw that changed nothing on
/// the screen for a present.
#[test]
fn a_frame_cadence_reaches_the_executor() {
    use flui_layer::{
        BoundaryContent, CubicBezier, CubicBezierTrack, MotionTrack, SceneOp, TrackCadence,
        TrackTime, TransformLayer, TransformTrack,
    };
    use flui_runtime::sink::{TracksDrawn, TracksRedraw};

    let (mut host, slots) = host();
    let mut scene = TestScene::new(AT);
    let now = TrackTime::now(&flui_foundation::SystemClock);
    let axis = |from: f64| {
        MotionTrack::from(
            CubicBezierTrack::try_new(
                CubicBezier::LINEAR,
                now,
                std::time::Duration::from_secs(600),
                from,
                0.0,
            )
            .expect("a track"),
        )
    };
    let track = TransformTrack::translation(axis(-100.0), axis(0.0));
    {
        let mut writer = scene.owner.writer();
        let version = writer.next_content_version().expect("a version");
        let mut leaf = BoundaryContent::builder();
        leaf.push_effect(
            TransformLayer::tracked(flui_foundation::geometry::Matrix4::IDENTITY, track),
            flui_foundation::RenderId::new(2),
            0,
        );
        leaf.chunk(ten_by_ten_chunk(3, version));
        writer.push(SceneOp::Publish {
            node: scene.child,
            content: Arc::new(leaf.finish()),
        });
    }
    scene
        .owner
        .apply(PRODUCER_SURFACE)
        .expect("the child is tracked");

    let publication = scene.publication();
    let id = publication.scene.id();
    assert_eq!(
        host.submit(address(), SIZE, scene.next_epoch(), publication),
        SubmitVerdict::Presented
    );
    scene.acknowledge(id);
    assert!(
        !host.tracks_move(address()),
        "a scene with no cadence is drawn at rest"
    );

    scene.apply_empty_patch();
    let interval = std::time::Duration::from_millis(16);
    let mut publication = scene.publication();
    publication.cadence = TrackCadence::try_new(now, interval);
    assert_eq!(
        host.submit(address(), SIZE, scene.next_epoch(), publication),
        SubmitVerdict::Presented
    );
    assert!(host.tracks_move(address()));

    // Only a draw the window presented is told as one: no display paces the frame after another.
    let mut drawn_at = |millis| {
        let at = now.saturating_add(std::time::Duration::from_millis(millis));
        host.draw_tracks(address(), at)
    };
    let moves = |redraw| TracksDrawn::InFrame {
        redraw,
        moving: true,
    };
    assert_eq!(drawn_at(16), moves(TracksRedraw::Presented));
    assert_eq!(drawn_at(16), moves(TracksRedraw::NotDrawn), "shown already");
    slots.script_render(ScriptedAnswer::Answer(
        flui_engine::executor::PresentOutcome::NoDamage,
    ));
    assert_eq!(drawn_at(32), moves(TracksRedraw::Unchanged));
}

/// An inline executor's idle release is the owner's turn's work, not a frame's: the host
/// reads it from the executor once a frame drew, the next frame moves it, and neither a
/// window's deadline nor the loop's wake for frames counts it.
///
/// Fails if the host reads no release from its executor, so the loop never gives the turn
/// that releases, or if a window's frame deadline counts it, so every wake of a resting
/// application runs a frame.
#[test]
fn an_inline_executors_idle_release_is_the_owners_turns_and_no_frames() {
    let (mut host, slots) = host();
    assert_eq!(host.idle_release_at(), None, "nothing drew");
    let mut scene = TestScene::new(AT);
    let framed_at = web_time::Instant::now();
    let publication = scene.publication();
    let id = publication.scene.id();
    assert_eq!(
        host.submit(address(), SIZE, scene.next_epoch(), publication),
        SubmitVerdict::Presented
    );
    scene.acknowledge(id);
    let release = host
        .idle_release_at()
        .expect("a frame drawn owes the idle release");
    assert!(
        release > framed_at,
        "the release follows the frame on the executor's clock: {release:?}, framed at {framed_at:?}"
    );
    assert_eq!(host.window_deadline(address()), None, "no frame serves it");
    assert_eq!(host.wake_deadline(|_, at| Some(at)), None);

    // A turn before the release is not the executor's: nothing is asked of the backend.
    let calls = slots.calls().len();
    host.release_idle(framed_at);
    assert_eq!(slots.calls().len(), calls, "nothing is due");
    assert_eq!(host.idle_release_at(), Some(release));

    scene.apply_empty_patch();
    let publication = scene.publication();
    assert_eq!(
        host.submit(address(), SIZE, scene.next_epoch(), publication),
        SubmitVerdict::Presented
    );
    let moved = host
        .idle_release_at()
        .expect("the next frame owes the release again");
    assert!(moved > release, "the next frame moves the release");

    host.release_idle_now();
    assert_eq!(
        host.idle_release_at(),
        None,
        "a release taken is owed no more"
    );
    assert_eq!(
        slots.calls().last(),
        Some(&SlotCall::ReclaimTransient),
        "the backend gave its transient pools back"
    );
}

/// A window slot asks its surface for premultiplied alpha only where the
/// window can draw a material (ADR-0469 §3): its material capability is
/// available. A window whose material is absent on this platform, this
/// device or this host keeps an opaque surface.
///
/// Red-check: compare the capability with `NOT_ON_THIS_PLATFORM` alone and
/// the windows below the device's or the host's gate show a material; drop
/// `may_show_material` from `slot_config` and no window does.
/// ```diff
/// src/app/runner/raster_host/slot_lifecycle.rs
/// -    window.state().capabilities.material().is_available()
/// +    window.state().capabilities.material() != flui_platform::WindowCapability::NOT_ON_THIS_PLATFORM
/// ```
/// ```diff
/// src/app/runner/raster_host/slot_lifecycle.rs
/// -    surface_config(request, display).may_show_material(may_show_material(window))
/// +    let _ = window;
/// +    surface_config(request, display)
/// ```
#[test]
fn a_window_slot_shows_a_material_only_where_the_window_can_draw_one() {
    use flui_platform::{
        CapabilityAbsence, PlatformWindow, WindowCapabilities, WindowCommand, WindowMaterial,
        WindowOptions,
    };

    use crate::app::runner::window_routes::OpenRouted as _;

    let material = WindowCommand::SetMaterial(WindowMaterial::System);
    for (absence, shows) in [
        (None, true),
        (Some(CapabilityAbsence::NOT_ON_THIS_DEVICE), false),
        (Some(CapabilityAbsence::NOT_YET_ON_THIS_HOST), false),
        (Some(CapabilityAbsence::NOT_ON_THIS_PLATFORM), false),
    ] {
        let parts = match absence {
            Some(absence) => WindowCapabilities::ALL.unavailable(&material, absence),
            None => WindowCapabilities::ALL,
        };
        let window: std::rc::Rc<dyn flui_native::HostWindow> =
            flui_native::testing::HeadlessPlatform::new()
                .with_window_capabilities(parts.publish().expect("a publication is left"))
                .open_routed(WindowOptions::default())
                .expect("a headless window opens");
        let window: std::rc::Rc<dyn PlatformWindow> = window;
        let config = super::slot_lifecycle::slot_config(
            window.as_ref(),
            super::slot_lifecycle::SurfaceRequest::of(&crate::app::AppConfig::default()),
            None,
        );
        assert_eq!(config.may_show_material, shows, "material {absence:?}");
    }
}

/// The swap mode an application asks for reaches its windows' slots: the
/// desktop attach hands it to the executor in the slot's configuration, and
/// the request the web runner keeps (`SurfaceRequest::of`) configures a slot
/// in it through `slot_config`, the two calls its canvas's attach makes once
/// its device arrives. The web attach itself awaits a WebGPU device and runs
/// on wasm32 only.
///
/// Red-check: drop `.swap_mode(..)` from `surface_config`, or leave the mode
/// out of `SurfaceRequest::of`, and both slots ask for `Paced`.
/// ```diff
/// src/app/runner/raster_host/slot_lifecycle.rs
/// -        .swap_mode(request.swap_mode)
/// ```
/// ```diff
/// src/app/runner/raster_host/slot_lifecycle.rs
/// -            swap_mode: config.swap_mode,
/// +            swap_mode: flui_engine::SwapMode::default(),
/// ```
#[test]
fn app_swap_mode_reaches_the_desktop_slot_and_the_request_the_web_runner_keeps() {
    use flui_engine::SwapMode;
    use flui_platform::{PlatformWindow, WindowOptions};

    use super::slot_lifecycle::{SurfaceRequest, slot_config};
    use crate::app::runner::window_routes::OpenRouted as _;

    let config = crate::app::AppConfig::default().swap_mode(SwapMode::Newest);
    let window: std::rc::Rc<dyn flui_native::HostWindow> =
        flui_native::testing::HeadlessPlatform::new()
            .open_routed(WindowOptions::default())
            .expect("a headless window opens");
    let window: std::rc::Rc<dyn PlatformWindow> = window;

    let slots = ScriptedSlots::new();
    let mut host = RasterHost::new(
        RasterFactory::Scripted(slots.clone()),
        RasterPlacement::Inline,
    );
    host.attach(window.as_ref(), address(), &config, None, None)
        .expect("the scripted backend attaches any window");
    assert_eq!(
        slots
            .attach_configs()
            .iter()
            .map(|(_, attached)| attached.swap_mode)
            .collect::<Vec<SwapMode>>(),
        [SwapMode::Newest],
        "the desktop attach"
    );

    let kept = SurfaceRequest::of(&config);
    assert_eq!(
        slot_config(window.as_ref(), kept, None).swap_mode,
        SwapMode::Newest,
        "the web runner's copy"
    );
}

/// What a window's last presented frame was presented with is the host's
/// from its settlement on, inline and from a raster thread, until a later
/// presented frame replaces it, and a frame that showed nothing keeps it; a
/// window whose surface the display paces and whose present does not wait is
/// paced by the refresh deadline, one whose compositor paces it never is.
///
/// Red-check: leave `HostSlot::present_grant` unset in `RasterHost::submit`
/// or in `RasterHost::drain_settled` and the grant stays `None`; write it
/// for every settlement and the frame that showed nothing clears it; drop
/// the pacing from `paces_by_refresh` and the compositor-paced window is
/// paced by the refresh.
/// ```diff
/// src/app/runner/raster_host/frame_submit.rs
/// -                slot.present_grant = grant;
/// +                let _ = grant;
/// ```
/// ```diff
/// src/app/runner/raster_host/frame_submit.rs
/// -                slot.present_grant = settlement.grant;
/// ```
/// ```diff
/// src/app/runner/raster_host/frame_submit.rs
/// -            if grant.is_some() {
/// -                slot.present_grant = grant;
/// -            }
/// +            slot.present_grant = grant;
/// ```
/// ```diff
/// src/app/runner/raster_host/frame_submit.rs
/// -        slot.pacing == flui_platform::FramePacing::Display
/// -            && slot
/// +        slot
/// ```
#[cfg(all(
    not(target_os = "android"),
    not(target_os = "ios"),
    not(target_arch = "wasm32")
))]
#[test]
fn a_presented_frames_grant_is_the_windows_and_decides_its_refresh_pacing() {
    use flui_engine::{PresentGrant, PresentedMode, SwapMode};

    let tearing = PresentGrant::new(SwapMode::Tearing, PresentedMode::Immediate, true);
    let fifo = PresentGrant::new(SwapMode::Tearing, PresentedMode::Fifo, false);

    let (mut ui_runtime, mut slot, slots) = window_shown();
    let at = slot.address;
    let read = |slot: &RasterSlot| {
        slot.host
            .try_read(|host| (host.present_grant(at), host.paces_by_refresh(at)))
            .expect("the host is idle")
    };
    assert_eq!(read(&slot), (None, false), "nothing presented yet");
    slots.answer_present_grant(Some(tearing));
    assert!(
        window_frame(&mut slot, &mut ui_runtime),
        "the frame presents"
    );
    assert_eq!(read(&slot), (Some(tearing), true), "inline");
    slots.answer_present_grant(Some(fifo));
    assert!(
        window_frame(&mut slot, &mut ui_runtime),
        "the frame presents"
    );
    assert_eq!(read(&slot), (Some(fifo), false), "a later present");
    slots.answer_present_grant(Some(tearing));
    slots.script_render(ScriptedAnswer::Answer(
        flui_engine::executor::PresentOutcome::NotShown,
    ));
    assert!(
        !window_frame(&mut slot, &mut ui_runtime),
        "the frame shows nothing"
    );
    assert_eq!(
        read(&slot),
        (Some(fifo), false),
        "a frame that showed nothing keeps the last present's grant"
    );

    for (surface_target, paced) in [
        (
            Arc::new(FakeWindow::new(1)) as Arc<dyn flui_platform::SurfaceTarget>,
            true,
        ),
        (Arc::new(CompositorPaced(FakeWindow::new(2))), false),
    ] {
        let (shared, slots, _wakes) = threaded_host_over(surface_target, address(), None);
        slots.answer_present_grant(Some(tearing));
        let mut scene = TestScene::new(AT);
        let (_, verdict) = submit_threaded(&shared, &mut scene);
        assert_eq!(verdict, SubmitVerdict::Queued);
        assert_eq!(settle_threaded(&shared, 1).len(), 1, "the frame settles");
        assert_eq!(
            shared
                .try_read(|host| (
                    host.present_grant(address()),
                    host.paces_by_refresh(address())
                ))
                .expect("the host is idle"),
            (Some(tearing), paced),
            "a raster thread's settlement, paced by the display: {paced}"
        );
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
fn test_fragment_program(label: &str) -> flui_painting::paint::FragmentProgram {
    flui_painting::paint::FragmentProgram::try_new(
        label,
        "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(0.1, 0.7, 0.3, 1.0);
        }",
        0,
    )
    .expect("valid fragment program")
}

/// Fragment programs pre-registered on `AppConfig::fragment_program` reach the
/// placed backend before the first window slot attaches (and survive executor
/// retirement and replacement), and runtime `AppHandle::register_fragment_program`
/// / `unregister_fragment_program` validate shaders, enforce
/// `MAX_REGISTERED_PROGRAMS`, and flush updates ahead of the next frame.
///
/// Red-check: seed the programs into no backend as a window is placed, and
/// `slots.registered_programs()` is empty within the first attach.
/// ```diff
/// src/app/runner/raster_host/slot_lifecycle.rs
/// -        self.programs.seed_backend(&mut *backend);
/// @@
/// -        let _sent = Self::sync_programs(placed, &self.programs, None, &mut caught);
/// ```
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
#[test]
fn fragment_programs_configured_and_registered_via_app_handle_reach_the_backend_ahead_of_frames() {
    use crate::app::runner::terminal::RunRaising as _;

    use crate::{
        AppConfig, FragmentProgramError, MAX_REGISTERED_PROGRAMS, ProgramDraws,
        app::application_control::Ingress,
    };

    let boot = test_fragment_program("boot_program");
    let runtime_prog = test_fragment_program("runtime_program");
    let slots = ScriptedSlots::new();
    let shared = SharedRasterHost::new(
        RasterFactory::Scripted(slots.clone()),
        RasterPlacement::Inline,
    );

    let saved = std::rc::Rc::new(std::cell::RefCell::new(None));
    let returned = std::rc::Rc::clone(&saved);
    Box::new(flui_native::testing::HeadlessPlatform::new())
        .run_raising(crate::app::runner::app_handler(move |owner| {
            returned.replace(Some(owner));
            Ok(())
        }))
        .expect("headless owner");
    let owner = saved.take().expect("owner delivered");
    let ingress = Ingress::new(
        owner.proxy(),
        false,
        shared.device_reports(),
        shared.programs(),
    );
    let handle = ingress.handle();

    // A program that shadows a WGSL built-in (`clamp`) passes `flui-painting`'s
    // standalone validator (`FragmentProgram::try_new`), yet fails engine host
    // module validation because `fragment_program_host.wgsl` calls 3-arg `clamp`.
    // Both `AppConfig::fragment_program` and `AppHandle::register_fragment_program`
    // reject it before any backend registration changes.
    let shadows_clamp = flui_painting::paint::FragmentProgram::try_new(
        "shadows_clamp",
        "fn clamp(x: f32) -> f32 { return x; }\n\
         fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {\n\
             return vec4<f32>(clamp(0.5), 0.0, 0.0, 1.0);\n\
         }",
        0,
    )
    .expect("standalone painting validator accepts shadowing predeclared clamp");

    // Repeated register/unregister churn before placement stays bounded to
    // desired state and converges without growing an unbounded log.
    for _ in 0..256 {
        handle
            .register_fragment_program(ProgramDraws::new(runtime_prog.clone()))
            .expect("pre-placement register");
        handle
            .unregister_fragment_program(&runtime_prog)
            .expect("pre-placement unregister");
    }

    let config = AppConfig::new()
        .fragment_program(ProgramDraws::new(boot.clone()))
        .fragment_program(ProgramDraws::new(boot.clone()).mesh(true))
        .fragment_program(ProgramDraws::new(shadows_clamp.clone()));
    shared
        .programs()
        .install_configured(&config.fragment_programs);

    let at_attach = shared
        .try_with(|host| {
            host.attach_target(
                Arc::new(FakeWindow::new(1)),
                None,
                address(),
                &config,
                None,
                None,
            )
            .map(|()| slots.registered_programs().len())
        })
        .expect("host idle")
        .expect("first window attaches");
    assert_eq!(
        at_attach, 1,
        "the programs reach the backend within the attach"
    );

    let initial = slots.registered_programs();
    assert_eq!(initial.len(), 1, "duplicate program id replaced in place");
    assert_eq!(initial[0].program().id(), boot.id());

    // Runtime registration via `AppHandle` flushes on an idle owner wake
    // (`SharedRasterHost::flush_programs`) without requiring a frame submission.
    handle
        .register_fragment_program(ProgramDraws::new(runtime_prog.clone()))
        .expect("valid runtime program registers");
    shared.flush_programs();
    assert_eq!(
        slots
            .registered_programs()
            .iter()
            .map(|draws| draws.program().id())
            .collect::<Vec<_>>(),
        vec![boot.id(), runtime_prog.id()],
        "idle owner wake flushed runtime registration without a frame"
    );

    let scene = TestScene::new(Offset::ZERO);
    let publication = scene.publication();
    let verdict = shared
        .try_with(|host| {
            host.submit(
                address(),
                SIZE,
                flui_foundation::FrameEpoch::ZERO.next(),
                publication,
            )
        })
        .expect("host idle");
    assert_eq!(verdict, SubmitVerdict::Presented);

    // `AppHandle::register_fragment_program` returns `FragmentProgramError::InvalidShader`
    // for a `FragmentProgram` that fails engine host-module validation, leaving
    // registered state untouched.
    assert!(matches!(
        handle.register_fragment_program(ProgramDraws::new(shadows_clamp)),
        Err(FragmentProgramError::InvalidShader { ref label, .. }) if label == "shadows_clamp"
    ));

    // Unregistering while idle and running a `Critical` memory trim flushes the
    // unregistration onto the backend before `ReclaimTransient` executes.
    let transient_prog = test_fragment_program("transient_before_trim");
    handle
        .register_fragment_program(ProgramDraws::new(transient_prog.clone()))
        .expect("transient program registers");
    shared.flush_programs();
    assert!(
        slots
            .registered_programs()
            .iter()
            .any(|draws| draws.program().id() == transient_prog.id())
    );
    handle
        .unregister_fragment_program(&transient_prog)
        .expect("transient program unregisters");
    shared.reclaim(flui_foundation::memory::MemoryPressureLevel::Critical);
    assert!(
        !slots
            .registered_programs()
            .iter()
            .any(|draws| draws.program().id() == transient_prog.id()),
        "Critical trim flushed pending unregistration without waiting for a frame"
    );

    // Bound of `MAX_REGISTERED_PROGRAMS` is enforced, and unregistration frees room.
    for index in 2..MAX_REGISTERED_PROGRAMS {
        let extra = test_fragment_program(&format!("extra_{index}"));
        handle
            .register_fragment_program(ProgramDraws::new(extra))
            .expect("within MAX_REGISTERED_PROGRAMS");
    }
    let overflow = test_fragment_program("overflow");
    assert_eq!(
        handle.register_fragment_program(ProgramDraws::new(overflow.clone())),
        Err(FragmentProgramError::LimitReached {
            limit: MAX_REGISTERED_PROGRAMS,
        })
    );
    handle
        .unregister_fragment_program(&runtime_prog)
        .expect("unregistration succeeds");
    handle
        .register_fragment_program(ProgramDraws::new(overflow.clone()))
        .expect("unregistration freed a slot");

    let second_scene = TestScene::new(Offset::new(1.0, 1.0));
    let second_publication = second_scene.publication();
    let second_verdict = shared
        .try_with(|host| {
            host.submit(
                address(),
                SIZE,
                flui_foundation::FrameEpoch::ZERO.next().next(),
                second_publication,
            )
        })
        .expect("host idle");
    assert_eq!(second_verdict, SubmitVerdict::Presented);
    let flushed_ids: Vec<_> = slots
        .registered_programs()
        .into_iter()
        .map(|draws| draws.program().id())
        .collect();
    assert_eq!(flushed_ids.len(), MAX_REGISTERED_PROGRAMS);
    assert!(!flushed_ids.contains(&runtime_prog.id()));
    assert_eq!(flushed_ids.last().copied(), Some(overflow.id()));

    // Retiring and replacing the executor re-applies the current registered set
    // onto a clean backend.
    shared
        .try_with(RasterHost::retire_executor)
        .expect("retired");
    for held in slots.registered_programs() {
        flui_engine::executor::RasterBackend::unregister_fragment_program(
            &mut slots.clone(),
            held.program(),
        );
    }
    assert!(
        slots.registered_programs().is_empty(),
        "cleared from scripted backend before re-placement"
    );
    shared
        .try_with(|host| {
            host.attach_target(
                Arc::new(FakeWindow::new(2)),
                None,
                address(),
                &config,
                None,
                None,
            )
        })
        .expect("host idle")
        .expect("re-placed executor attaches");
    let ids: Vec<_> = slots
        .registered_programs()
        .into_iter()
        .map(|draws| draws.program().id())
        .collect();
    assert_eq!(ids.len(), MAX_REGISTERED_PROGRAMS);
    assert!(!ids.contains(&runtime_prog.id()));
    assert_eq!(ids.first().copied(), Some(boot.id()));
    assert_eq!(ids.last().copied(), Some(overflow.id()));

    ingress.close();
    assert_eq!(
        handle.register_fragment_program(ProgramDraws::new(boot.clone())),
        Err(FragmentProgramError::Control(
            crate::AppControlError::OwnerGone
        ))
    );
    assert_eq!(
        handle.unregister_fragment_program(&boot),
        Err(crate::AppControlError::OwnerGone)
    );
}

/// On a threaded raster executor whose lifecycle queue is temporarily full
/// while a render is in flight, `flush_programs` retains unsynced program
/// registrations in `HostPrograms` instead of dropping them, and delivers them
/// once the raster thread drains the lifecycle queue.
///
/// Red-check: drain pending registrations destructively before sending in
/// `sync_programs` and `slots.registered_programs()` stays empty after the
/// blocked render releases.
/// ```diff
/// src/app/runner/raster_host/executor_turn.rs
///                  Err(RasterSendError::Full(_)) => {
/// +                    programs.complete_step(completion);
///                      break;
/// ```
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
#[test]
fn threaded_full_lifecycle_queue_retains_unsynced_programs_until_drained() {
    use crate::app::runner::terminal::RunRaising as _;
    use crate::{ProgramDraws, app::application_control::Ingress};

    let (shared, slots, _wakes) = threaded_host();
    let saved = std::rc::Rc::new(std::cell::RefCell::new(None));
    let returned = std::rc::Rc::clone(&saved);
    Box::new(flui_native::testing::HeadlessPlatform::new())
        .run_raising(crate::app::runner::app_handler(move |owner| {
            returned.replace(Some(owner));
            Ok(())
        }))
        .expect("headless owner");
    let owner = saved.take().expect("owner delivered");
    let ingress = Ingress::new(
        owner.proxy(),
        false,
        shared.device_reports(),
        shared.programs(),
    );
    let handle = ingress.handle();

    let held = slots.hold_next_render();
    let mut scene = TestScene::new(AT);
    let (_first_epoch, verdict) = submit_threaded(&shared, &mut scene);
    assert_eq!(verdict, SubmitVerdict::Queued);
    assert!(held.has_begun_within(THREAD_WAIT));

    // Fill the placed threaded sender's lifecycle ring completely while the
    // raster thread is blocked inside `held`.
    let filler = test_fragment_program("lifecycle_filler");
    let mut hit_full = false;
    shared
        .try_with(|host| {
            let placed = host.placed.as_mut().expect("placed");
            for _ in 0..256 {
                if matches!(
                    placed.sender.send(
                        flui_engine::executor::RasterCommand::UnregisterFragmentProgram {
                            program: filler.clone(),
                        },
                    ),
                    Err(flui_engine::executor::RasterSendError::Full(_))
                ) {
                    hit_full = true;
                    break;
                }
            }
        })
        .expect("host idle");
    assert!(hit_full, "lifecycle ring filled to capacity");

    let prog = test_fragment_program("queued_while_lifecycle_full");
    handle
        .register_fragment_program(ProgramDraws::new(prog.clone()))
        .expect("staged in HostPrograms");
    shared.flush_programs();
    assert!(
        !shared.programs().is_synced(),
        "unsent registration remains unsynced while lifecycle queue is full"
    );

    held.release();
    assert_eq!(settle_threaded(&shared, 1).len(), 1);

    // Wait for the raster thread to drain the lifecycle queue, then flush.
    let started = std::time::Instant::now();
    while !shared.programs().is_synced() && started.elapsed() < THREAD_WAIT {
        shared.flush_programs();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(
        shared.programs().is_synced(),
        "registration synced after queue drained"
    );

    // Submit one more frame and wait for settlement so the raster thread has
    // definitely processed the `RegisterFragmentProgram` command before reading `slots`.
    scene.republish_child(AT, 3);
    let (_second_epoch, second_verdict) = submit_threaded(&shared, &mut scene);
    assert_eq!(second_verdict, SubmitVerdict::Queued);
    assert_eq!(settle_threaded(&shared, 1).len(), 1);
    assert_eq!(
        slots
            .registered_programs()
            .into_iter()
            .map(|draws| draws.program().id())
            .collect::<Vec<_>>(),
        vec![prog.id()]
    );
}

#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
struct OwnerTurnWakeGuard {
    previous: Option<std::rc::Rc<dyn Fn() -> bool>>,
    wakes: std::rc::Rc<std::cell::Cell<usize>>,
}

#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
impl OwnerTurnWakeGuard {
    fn install() -> Self {
        let wakes = std::rc::Rc::new(std::cell::Cell::new(0usize));
        let counter = std::rc::Rc::clone(&wakes);
        let previous = crate::app::runner::host::APP_RUNTIME.with(|slot| {
            slot.borrow_mut()
                .owner_turn_wake
                .replace(std::rc::Rc::new(move || {
                    counter.set(counter.get() + 1);
                    true
                }))
        });
        Self { previous, wakes }
    }

    fn count(&self) -> usize {
        self.wakes.get()
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
impl Drop for OwnerTurnWakeGuard {
    fn drop(&mut self) {
        let previous = self.previous.take();
        crate::app::runner::host::APP_RUNTIME.with(|slot| {
            slot.borrow_mut().owner_turn_wake = previous;
        });
    }
}

/// A full threaded lifecycle queue arms a paced `turn_deadline` and requests
/// one owner turn on the initial `None -> Some` transition without re-arming
/// `owner_turn_owed` on pre-deadline wakes or spinning while still full; once
/// the deadline arrives and space opens, the pending registration drains and
/// clears `turn_deadline`.
///
/// Red-check: set `placed.owner_turn_owed = true` whatever sent the refused registration, and an
/// owner turn at the deadline asks for another turn.
/// ```diff
/// src/app/runner/raster_host/executor_turn.rs
/// -            placed.owner_turn_owed |=
/// -                !from_owner_turn && !had_retry && placed.program_retry_at.is_some();
/// +            placed.owner_turn_owed = true;
/// ```
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
#[test]
fn threaded_full_program_sync_paces_retries_without_busy_spin() {
    use crate::app::runner::terminal::RunRaising as _;
    use crate::{ProgramDraws, app::application_control::Ingress};

    let wakes = OwnerTurnWakeGuard::install();
    let (shared, slots, _redraw_wakes) = threaded_host();
    let saved = std::rc::Rc::new(std::cell::RefCell::new(None));
    let returned = std::rc::Rc::clone(&saved);
    Box::new(flui_native::testing::HeadlessPlatform::new())
        .run_raising(crate::app::runner::app_handler(move |owner| {
            returned.replace(Some(owner));
            Ok(())
        }))
        .expect("headless owner");
    let owner = saved.take().expect("owner delivered");
    let ingress = Ingress::new(
        owner.proxy(),
        false,
        shared.device_reports(),
        shared.programs(),
    );
    let handle = ingress.handle();

    let held = slots.hold_next_render();
    let mut scene = TestScene::new(AT);
    let (_first_epoch, verdict) = submit_threaded(&shared, &mut scene);
    assert_eq!(verdict, SubmitVerdict::Queued);
    assert!(held.has_begun_within(THREAD_WAIT));

    // Fill the placed threaded sender's lifecycle ring completely while the
    // raster thread is blocked inside `held`.
    let filler = test_fragment_program("pace_filler");
    let mut hit_full = false;
    shared
        .try_with(|host| {
            let placed = host.placed.as_mut().expect("placed");
            for _ in 0..256 {
                if matches!(
                    placed.sender.send(
                        flui_engine::executor::RasterCommand::UnregisterFragmentProgram {
                            program: filler.clone(),
                        },
                    ),
                    Err(flui_engine::executor::RasterSendError::Full(_))
                ) {
                    hit_full = true;
                    break;
                }
            }
        })
        .expect("host idle");
    assert!(hit_full, "lifecycle ring filled to capacity");

    let prog = test_fragment_program("paced_retry_program");
    handle
        .register_fragment_program(ProgramDraws::new(prog.clone()))
        .expect("staged in HostPrograms");

    // The host reads the run's clock at the end of each access too. It stands still here, or a busy
    // machine passes the deadline in the middle of the turns before it.
    let clock = flui_scheduler::ClockSource::Manual(flui_foundation::ManualClock::new());
    let _installed = crate::app::runner::run_clock::install(clock);
    let before_wakes = wakes.count();
    let start = crate::app::runner::run_clock::now();
    shared.flush_programs();
    let first_deadline = shared
        .try_read(RasterHost::turn_deadline)
        .flatten()
        .expect("Full arms a paced turn_deadline");
    assert!(
        first_deadline > start,
        "retry deadline must be paced in the future"
    );
    assert_eq!(
        wakes.count(),
        before_wakes + 1,
        "initial None -> Some retry transition requests exactly one owner turn"
    );

    // Pre-deadline owner turns and idle-release checks neither re-arm
    // `owner_turn_owed` nor shift the armed deadline.
    for _ in 0..5 {
        shared.flush_programs_on_owner_turn(start);
        shared.release_idle(start);
    }
    assert_eq!(
        wakes.count(),
        before_wakes + 1,
        "pre-deadline wakes must not re-arm owner_turn_owed"
    );
    assert_eq!(
        shared.try_read(RasterHost::turn_deadline).flatten(),
        Some(first_deadline),
        "pre-deadline wakes keep the armed retry deadline"
    );

    // Reaching the deadline while the queue is still full advances the deadline
    // without firing an immediate owner-turn wake.
    shared.flush_programs_on_owner_turn(first_deadline);
    let second_deadline = shared
        .try_read(RasterHost::turn_deadline)
        .flatten()
        .expect("still-full queue re-arms a later deadline");
    assert!(second_deadline > first_deadline);
    assert_eq!(
        wakes.count(),
        before_wakes + 1,
        "owner-turn retry while still full relies on turn_deadline, not ask_owner_turn"
    );

    // Release the blocked render so the raster thread drains the lifecycle ring,
    // then run an owner turn at/after the deadline to sync the program.
    held.release();
    assert_eq!(settle_threaded(&shared, 1).len(), 1);
    let started = std::time::Instant::now();
    let mut probe_at = second_deadline;
    while !shared.programs().is_synced() && started.elapsed() < THREAD_WAIT {
        shared.flush_programs_on_owner_turn(probe_at);
        if let Some(next) = shared.try_read(RasterHost::turn_deadline).flatten() {
            probe_at = next;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(shared.programs().is_synced());
    assert_eq!(
        shared.try_read(RasterHost::turn_deadline).flatten(),
        None,
        "synced host clears program_retry_at"
    );

    scene.republish_child(AT, 3);
    let (_second_epoch, second_verdict) = submit_threaded(&shared, &mut scene);
    assert_eq!(second_verdict, SubmitVerdict::Queued);
    assert_eq!(settle_threaded(&shared, 1).len(), 1);
    assert_eq!(
        slots
            .registered_programs()
            .into_iter()
            .map(|draws| draws.program().id())
            .collect::<Vec<_>>(),
        vec![prog.id()]
    );
}

/// When the placed executor is stopped (`ExecutorHealth::ShutDown` /
/// `RasterSendError::Gone`), fragment-program sync schedules zero owner-turn
/// wakes, leaves `turn_deadline` as `None`, and latches `sender_closed` so
/// subsequent turns neither retry nor repeat warnings.
///
/// Red-check: return from the stopped-sender check of `sync_programs_at` without latching
/// `sender_closed`.
/// ```diff
/// src/app/runner/raster_host/executor_turn.rs
/// -            placed.sender_closed = true;
/// -            placed.program_retry_at = None;
/// -            return false;
/// +            return false;
/// ```
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
#[test]
fn stopped_threaded_executor_schedules_no_program_retry_or_owner_wake() {
    use crate::app::runner::terminal::RunRaising as _;
    use crate::{ProgramDraws, app::application_control::Ingress};

    let wakes = OwnerTurnWakeGuard::install();
    let (shared, _slots, _redraw_wakes) = threaded_host();
    let saved = std::rc::Rc::new(std::cell::RefCell::new(None));
    let returned = std::rc::Rc::clone(&saved);
    Box::new(flui_native::testing::HeadlessPlatform::new())
        .run_raising(crate::app::runner::app_handler(move |owner| {
            returned.replace(Some(owner));
            Ok(())
        }))
        .expect("headless owner");
    let owner = saved.take().expect("owner delivered");
    let ingress = Ingress::new(
        owner.proxy(),
        false,
        shared.device_reports(),
        shared.programs(),
    );
    let handle = ingress.handle();

    shared
        .try_with(|host| {
            host.link.borrow_mut().thread = None;
            let placed = host.placed.as_mut().expect("placed");
            if let super::Executor::Threaded(handle) = &mut placed.executor {
                std::rc::Rc::get_mut(handle)
                    .expect("unique handle")
                    .shutdown(THREAD_WAIT)
                    .expect("raster thread shut down");
            }
            assert_eq!(
                placed.sender.health(),
                flui_engine::executor::ExecutorHealth::ShutDown
            );
        })
        .expect("host idle");

    let prog = test_fragment_program("after_shutdown_program");
    handle
        .register_fragment_program(ProgramDraws::new(prog))
        .expect("staged in HostPrograms");

    let before_wakes = wakes.count();
    let now = crate::app::runner::run_clock::now();
    shared.flush_programs();
    shared.flush_programs_on_owner_turn(now);
    shared.flush_programs_on_owner_turn(now + std::time::Duration::from_secs(1));

    assert_eq!(
        wakes.count(),
        before_wakes,
        "stopped/gone sender must schedule zero owner-turn wakes"
    );
    assert_eq!(
        shared.try_read(RasterHost::turn_deadline).flatten(),
        None,
        "stopped/gone sender must leave turn_deadline as None"
    );
    assert!(
        shared
            .try_read(|host| host
                .placed
                .as_ref()
                .is_some_and(|placed| placed.sender_closed))
            .unwrap_or(false),
        "stopped/gone sender latches sender_closed"
    );
}

/// Two open windows resizing concurrently across frames, a third hidden window,
/// a delayed UI thread with queued frames in flight, and closing windows while
/// another continues rendering: every detach completes inside `WEDGED_AFTER`
/// with zero quarantine, zero hangs and zero panics (ADR-0305 §10).
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
#[test]
fn two_resizing_windows_a_hidden_window_and_delayed_ui_detach_within_deadline() {
    use flui_engine::executor::{SlotVisibility, WEDGED_AFTER};

    let addr_a = PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(10),
        presentation_id: PresentationId::new(10),
    };
    let addr_b = PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(11),
        presentation_id: PresentationId::new(11),
    };
    let addr_c = PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(12),
        presentation_id: PresentationId::new(12),
    };

    let target_a = Arc::new(FakeWindow::new(101));
    let target_b = Arc::new(FakeWindow::new(102));
    let target_c = Arc::new(FakeWindow::new(103));

    let slots = ScriptedSlots::new();
    let shared = SharedRasterHost::new(
        RasterFactory::Scripted(slots.clone()),
        RasterPlacement::Threaded,
    );

    let config = crate::app::AppConfig::default();
    for (target, addr) in [
        (
            Arc::clone(&target_a) as Arc<dyn flui_platform::SurfaceTarget>,
            addr_a,
        ),
        (
            Arc::clone(&target_b) as Arc<dyn flui_platform::SurfaceTarget>,
            addr_b,
        ),
        (
            Arc::clone(&target_c) as Arc<dyn flui_platform::SurfaceTarget>,
            addr_c,
        ),
    ] {
        shared
            .try_with(|host| host.attach_target(target, None, addr, &config, None, None))
            .expect("host idle")
            .expect("scripted backend attaches every window");
    }

    // Window C stays hidden for the run.
    shared.set_visibility(addr_c, SlotVisibility::Hidden);

    let mut scene_a = TestScene::new(AT);
    let mut scene_b = TestScene::new(AT);
    let mut scene_c = TestScene::new(AT);
    let mut settled_a = 0usize;
    let mut settled_b = 0usize;

    let drain_all = |shared: &SharedRasterHost, addr: PresentationAddress| -> usize {
        let mut out = Vec::new();
        shared
            .try_with(|host| host.drain_settled(addr, &mut out))
            .expect("host idle");
        out.len()
    };

    // Drive concurrent resizes on A and B while C is hidden, with periodic UI
    // delays that let queued frames accumulate on the raster thread.
    for round in 0u32..12 {
        let size_a = (320 + round * 16, 240 + round * 12);
        let size_b = (400 + round * 20, 300 + round * 10);

        scene_a.republish_child(Offset::new(f64::from(round) * 4.0, 10.0), 2);
        let epoch_a = scene_a.next_epoch();
        let pub_a = scene_a.publication();
        let verdict_a = shared
            .try_with(|host| host.submit(addr_a, size_a, epoch_a, pub_a))
            .expect("host idle");
        assert!(
            matches!(verdict_a, SubmitVerdict::Queued | SubmitVerdict::Presented),
            "window A frame {round} accepted: {verdict_a:?}"
        );

        scene_b.republish_child(Offset::new(10.0, f64::from(round) * 4.0), 3);
        let epoch_b = scene_b.next_epoch();
        let pub_b = scene_b.publication();
        let verdict_b = shared
            .try_with(|host| host.submit(addr_b, size_b, epoch_b, pub_b))
            .expect("host idle");
        assert!(
            matches!(verdict_b, SubmitVerdict::Queued | SubmitVerdict::Presented),
            "window B frame {round} accepted: {verdict_b:?}"
        );

        // Hidden window C submits occasionally; it must not block A or B.
        if round % 3 == 0 {
            let epoch_c = scene_c.next_epoch();
            let pub_c = scene_c.publication();
            let _ = shared
                .try_with(|host| host.submit(addr_c, SIZE, epoch_c, pub_c))
                .expect("host idle");
            let _ = drain_all(&shared, addr_c);
        }

        // Simulate a delayed UI thread every 4th round before draining.
        if round % 4 == 3 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }

        // Wait until at least one settlement lands so neither window stalls at
        // its in-flight limit.
        let wait_start = std::time::Instant::now();
        while wait_start.elapsed() < THREAD_WAIT {
            settled_a += drain_all(&shared, addr_a);
            settled_b += drain_all(&shared, addr_b);
            let pending_a = shared
                .try_read(|host| host.has_pending(addr_a))
                .unwrap_or(false);
            let pending_b = shared
                .try_read(|host| host.has_pending(addr_b))
                .unwrap_or(false);
            if !pending_a && !pending_b {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    assert!(settled_a >= 12, "window A settled every submitted frame");
    assert!(settled_b >= 12, "window B settled every submitted frame");

    // Submit a frame on A and B, then close A immediately while B has work in
    // flight: detach must finish well within WEDGED_AFTER.
    scene_a.republish_child(Offset::new(99.0, 99.0), 2);
    let epoch_a = scene_a.next_epoch();
    let pub_a = scene_a.publication();
    let _ = shared
        .try_with(|host| host.submit(addr_a, (512, 384), epoch_a, pub_a))
        .expect("host idle");
    scene_b.republish_child(Offset::new(88.0, 88.0), 3);
    let epoch_b = scene_b.next_epoch();
    let pub_b = scene_b.publication();
    let _ = shared
        .try_with(|host| host.submit(addr_b, (640, 480), epoch_b, pub_b))
        .expect("host idle");

    let detach_a_start = std::time::Instant::now();
    shared.detach(addr_a);
    let detach_a_elapsed = detach_a_start.elapsed();
    assert!(
        detach_a_elapsed < WEDGED_AFTER,
        "window A detach took {detach_a_elapsed:?}, past WEDGED_AFTER ({WEDGED_AFTER:?})"
    );

    // Window B continues resizing and rendering after A closed.
    for round in 12u32..16 {
        let size_b = (400 + round * 20, 300 + round * 10);
        scene_b.republish_child(Offset::new(20.0, f64::from(round) * 4.0), 3);
        let epoch_b = scene_b.next_epoch();
        let pub_b = scene_b.publication();
        let verdict_b = shared
            .try_with(|host| host.submit(addr_b, size_b, epoch_b, pub_b))
            .expect("host idle");
        assert!(
            matches!(verdict_b, SubmitVerdict::Queued | SubmitVerdict::Presented),
            "window B kept rendering after A closed: {verdict_b:?}"
        );
        let wait_start = std::time::Instant::now();
        while wait_start.elapsed() < THREAD_WAIT {
            settled_b += drain_all(&shared, addr_b);
            if !shared
                .try_read(|host| host.has_pending(addr_b))
                .unwrap_or(false)
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
    assert!(
        settled_b >= 16,
        "window B settled frames after A closed (settled_b={settled_b})"
    );

    // Close hidden window C and remaining window B inside WEDGED_AFTER.
    let detach_c_start = std::time::Instant::now();
    shared.detach(addr_c);
    let detach_c_elapsed = detach_c_start.elapsed();
    assert!(
        detach_c_elapsed < WEDGED_AFTER,
        "hidden window C detach took {detach_c_elapsed:?}, past WEDGED_AFTER ({WEDGED_AFTER:?})"
    );

    let detach_b_start = std::time::Instant::now();
    shared.detach(addr_b);
    let detach_b_elapsed = detach_b_start.elapsed();
    assert!(
        detach_b_elapsed < WEDGED_AFTER,
        "window B detach took {detach_b_elapsed:?}, past WEDGED_AFTER ({WEDGED_AFTER:?})"
    );

    assert_eq!(
        target_a.kept_past_close(),
        0,
        "window A was not quarantined"
    );
    assert_eq!(
        target_b.kept_past_close(),
        0,
        "window B was not quarantined"
    );
    assert_eq!(
        target_c.kept_past_close(),
        0,
        "window C was not quarantined"
    );
    assert!(
        shared.take_deferred_panic().into_payload().is_none(),
        "no deferred panic during threaded stress run"
    );
    assert!(
        slots.renders().len() >= 28,
        "both open windows rendered across the stress run"
    );
}

/// Changing `DebugOverlays` on an idle window (both through `UiRuntime` and
/// through the development agent's `overlay.set_debug_overlays` command)
/// asks the host for a frame, republishes the held scene with
/// `DamageRegion::Unchanged`, forwards `SlotChange::DebugOverlays` ahead of
/// the frame, and returns the window to idle once shown (ADR-0459 §4).
///
/// Red-check: omit `owes_debug_overlays` from `PresentationState::owes_publication`
/// or `FrameSink::set_debug_overlays` from `SlotFrame`, and an idle window
/// either skips the frame or renders without updating the slot's overlays.
/// ```diff
/// /crates/flui-runtime/src/presentation/frame_demand.rs
/// -            || self.owes_debug_overlays()
/// ```
/// ```diff
/// src/app/runner/raster_host/raster_slot.rs
/// -            .try_with(|host| host.follow_debug_overlays(address, overlays));
/// +            .try_with(|_| ());
/// ```
#[test]
fn setting_debug_overlays_on_an_idle_window_requests_a_frame() {
    use flui_engine::DebugOverlays;
    use flui_protocol::{method, overlay::DebugOverlaysParams, session::ClientRole};
    use flui_runtime::dev_agent::{AgentWindowSource, DevAgentHost};
    use flui_view::dev_agent::{AgentWindow, DevAgentHook};

    struct ServingHook;
    impl DevAgentHook for ServingHook {
        fn attach(&mut self) -> bool {
            true
        }
        fn window_opened(&mut self, _window: AgentWindow) {}
    }

    let (mut ui_runtime, mut slot, slots) = window_shown();
    let presentation_id = ui_runtime.presentation_id();
    let slot_id = slots.attach_configs().first().expect("window attached").0;

    // Open an observer lease on the window's development agent handle and
    // settle any lease-open work so the window starts completely idle.
    let agent_host = DevAgentHost::attach(
        AgentWindowSource::dev_agent(),
        flui_foundation::trail::Trail::new(),
        [Box::new(ServingHook) as Box<dyn DevAgentHook>],
    );
    let agent_window = agent_host
        .vend(&ui_runtime, presentation_id)
        .expect("primary presentation has an agent window");
    let mut lease_ticket = agent_window
        .lease(ClientRole::Observer)
        .expect("inbox room");
    let _ = ui_runtime.drain_owner_inbox();
    let lease = lease_ticket
        .try_take()
        .expect("lease answered")
        .expect("observer lease granted");
    let _ = slot.pump(&mut ui_runtime, web_time::Instant::now(), None);
    assert!(
        !slot.pump(&mut ui_runtime, web_time::Instant::now(), None),
        "window is idle before debug overlays change"
    );
    assert!(!ui_runtime.needs_redraw());
    assert!(!ui_runtime.has_pending_tree_work());
    let baseline_calls = slots.calls().len();

    // 1. Turn overlays ON while idle: draining the agent command requests a
    // redraw and marks pending publication debt without dirtying widget build/paint.
    let wanted = DebugOverlays::DAMAGE | DebugOverlays::LAYER_BOUNDS;
    let mut set_on = lease
        .call::<method::OverlaySetDebugOverlays>(DebugOverlaysParams::new(
            agent_window.id(),
            true,
            false,
            true,
        ))
        .expect("inbox room");
    let _ = ui_runtime.drain_owner_inbox();
    set_on
        .try_take()
        .expect("call answered")
        .expect("observer may set debug overlays");
    assert!(
        ui_runtime.needs_redraw(),
        "setting debug overlays on an idle window requests a redraw"
    );
    assert!(
        ui_runtime.has_pending_tree_work(),
        "the presentation owes a republication frame for the overlay change"
    );

    assert!(
        slot.pump(&mut ui_runtime, web_time::Instant::now(), None),
        "pumping the idle window presents the overlay update"
    );
    let delta_on = &slots.calls()[baseline_calls..];
    assert_eq!(
        delta_on,
        &[
            SlotCall::DebugOverlays(slot_id, wanted),
            SlotCall::Render(slot_id, DamageRegion::Unchanged),
        ],
        "slot receives DebugOverlays ahead of an Unchanged republication render"
    );
    assert!(!ui_runtime.needs_redraw());
    assert!(!ui_runtime.has_pending_tree_work());
    assert!(
        !slot.pump(&mut ui_runtime, web_time::Instant::now(), None),
        "window returns to idle once the overlay frame is shown"
    );

    // 2. Clear overlays via an undrained agent command right before `slot.pump`
    // (exercising `drain_commands` inside `UiRuntime::pump` -> `FrameSink::set_debug_overlays`).
    let before_off = slots.calls().len();
    let mut set_off = lease
        .call::<method::OverlaySetDebugOverlays>(DebugOverlaysParams::new(
            agent_window.id(),
            false,
            false,
            false,
        ))
        .expect("inbox room");
    assert!(
        slot.pump(&mut ui_runtime, web_time::Instant::now(), None),
        "clearing overlays inside pump presents the clearing frame"
    );
    set_off
        .try_take()
        .expect("call answered inside pump")
        .expect("observer may clear debug overlays");
    assert_eq!(
        &slots.calls()[before_off..],
        &[
            SlotCall::DebugOverlays(slot_id, DebugOverlays::NONE),
            SlotCall::Render(slot_id, DamageRegion::Unchanged),
        ],
        "clearing flags forwards DebugOverlays::NONE and presents the clearing frame"
    );
    assert!(
        !slot.pump(&mut ui_runtime, web_time::Instant::now(), None),
        "window is idle again after clearing overlays"
    );
}

/// `AppConfig::debug_overlays` reaches both the desktop slot's attach config
/// and the `SurfaceRequest` the web runner keeps, while `StandInBackend`
/// answers `Error::Unsupported` to `set_debug_overlays` without dropping the
/// headless run's frames (ADR-0459 §4).
#[test]
fn app_debug_overlays_reach_the_slot_and_stand_in_refuses_without_dropping_the_frame() {
    use flui_engine::DebugOverlays;
    use flui_platform::{PlatformWindow, WindowOptions};

    use super::slot_lifecycle::{SurfaceRequest, slot_config};
    use crate::app::runner::window_routes::OpenRouted as _;

    let wanted = DebugOverlays::DAMAGE | DebugOverlays::RECORDED;
    let config = crate::app::AppConfig::default().debug_overlays(wanted);
    let window: std::rc::Rc<dyn flui_native::HostWindow> =
        flui_native::testing::HeadlessPlatform::new()
            .open_routed(WindowOptions::default())
            .expect("a headless window opens");
    let window: std::rc::Rc<dyn PlatformWindow> = window;

    let slots = ScriptedSlots::new();
    let mut host = RasterHost::new(
        RasterFactory::Scripted(slots.clone()),
        RasterPlacement::Inline,
    );
    host.attach(window.as_ref(), address(), &config, None, None)
        .expect("the scripted backend attaches any window");
    assert_eq!(
        slots
            .attach_configs()
            .iter()
            .map(|(_, attached)| attached.debug_overlays)
            .collect::<Vec<DebugOverlays>>(),
        [wanted],
        "the desktop attach carries AppConfig::debug_overlays"
    );

    // Clearing overlays to `NONE` before frame 1 forwards `SlotChange::DebugOverlays(NONE)`
    // ahead of frame 1 because `HostSlot.debug_overlays` mirrors `slot_config.debug_overlays`
    // from attach.
    let attached_slot = slots.attach_configs()[0].0;
    let before_frame1 = slots.calls().len();
    host.follow_debug_overlays(address(), DebugOverlays::NONE);
    let mut scene = TestScene::new(AT);
    assert_eq!(scene.submit(&mut host), SubmitVerdict::Presented);
    assert!(
        matches!(
            &slots.calls()[before_frame1..],
            [
                SlotCall::DebugOverlays(slot, DebugOverlays::NONE),
                SlotCall::Resize(..),
                SlotCall::Render(..),
            ] | [
                SlotCall::DebugOverlays(slot, DebugOverlays::NONE),
                SlotCall::Render(..),
            ] if *slot == attached_slot
        ),
        "clearing initial AppConfig::debug_overlays before frame 1 updates the slot: {:?}",
        &slots.calls()[before_frame1..]
    );

    let kept = SurfaceRequest::of(&config);
    assert_eq!(
        slot_config(window.as_ref(), kept, None).debug_overlays,
        wanted,
        "the web runner's SurfaceRequest carries AppConfig::debug_overlays"
    );

    // StandInBackend explicitly refuses `set_debug_overlays` with `Error::Unsupported`.
    #[cfg(all(
        feature = "testing",
        not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
    ))]
    {
        use flui_engine::executor::RasterBackend as _;

        let stand_in = crate::app::runner::stand_in_renderer::StandInRenderers::default();
        let mut backend = stand_in.backend();
        let fake_slot = slots.attach_configs()[0].0;
        assert!(matches!(
            backend.set_debug_overlays(fake_slot, DebugOverlays::DAMAGE),
            Err(EngineError::Unsupported { .. })
        ));
    }
}

/// `AppConfig::memory_budget` reaches the raster backend before the first
/// window renders, across both inline and threaded placements, reaches the
/// headless stand-in renderer, and stays in `SurfaceRequest` for the web
/// runner's awaited GPU context (ADR-0461 §3).
///
/// Red-check: drop `RasterCommand::SetMemoryBudget` from `RasterHost::attach_on`
/// or `memory_budget` from `SurfaceRequest::of`, and the backend keeps `None`.
/// ```diff
/// src/app/runner/raster_host/slot_lifecycle.rs
/// -            if let Some(bytes) = self.memory_budget {
/// +            if let Some(bytes) = self.memory_budget.filter(|_| false) {
/// ```
/// ```diff
/// src/app/runner/raster_host/slot_lifecycle.rs
/// -            memory_budget: config.memory_budget,
/// +            memory_budget: None,
/// ```
#[test]
fn app_memory_budget_reaches_the_raster_backend_and_the_web_runners_request() {
    use flui_platform::{PlatformWindow, WindowOptions};

    use super::slot_lifecycle::SurfaceRequest;
    use crate::app::runner::window_routes::OpenRouted as _;

    const BUDGET: u64 = 96 * 1024 * 1024;
    const SECOND_BUDGET: u64 = 128 * 1024 * 1024;

    let config = crate::app::AppConfig::default().memory_budget(BUDGET);
    let second_config = crate::app::AppConfig::default().memory_budget(SECOND_BUDGET);
    let platform = flui_native::testing::HeadlessPlatform::new();
    let window: std::rc::Rc<dyn flui_native::HostWindow> = platform
        .open_routed(WindowOptions::default())
        .expect("a headless window opens");
    let window: std::rc::Rc<dyn PlatformWindow> = window;
    let second_window: std::rc::Rc<dyn flui_native::HostWindow> = platform
        .open_routed(WindowOptions::default())
        .expect("a second headless window opens");
    let second_window: std::rc::Rc<dyn PlatformWindow> = second_window;

    let placements: &[RasterPlacement] = &[
        RasterPlacement::Inline,
        #[cfg(not(target_arch = "wasm32"))]
        RasterPlacement::Threaded,
    ];
    for &placement in placements {
        let slots = ScriptedSlots::new();
        let mut host = RasterHost::new(RasterFactory::Scripted(slots.clone()), placement);
        let first_address = address();
        let second_address = PresentationAddress {
            ui_runtime_id: UiRuntimeId::new(1),
            presentation_id: PresentationId::new(2),
        };
        host.attach(window.as_ref(), first_address, &config, None, None)
            .expect("the scripted backend attaches any window");
        assert_eq!(
            slots.memory_budgets(),
            [Some(BUDGET)],
            "{placement:?}: the configured budget reaches the backend on attach"
        );
        host.attach(
            second_window.as_ref(),
            second_address,
            &second_config,
            None,
            None,
        )
        .expect("attaching a second window on an already-placed executor succeeds");
        assert_eq!(
            slots.memory_budgets(),
            [Some(BUDGET), Some(SECOND_BUDGET)],
            "{placement:?}: attaching a window with a new budget updates the already-placed executor"
        );
        host.set_memory_budget(None);
        if matches!(placement, RasterPlacement::Threaded) {
            // Wait for the raster thread to wake and drain the coalesced
            // `SetMemoryBudget(None)` before detaching and retiring it.
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while slots.memory_budgets().len() < 3 && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            host.detach(second_address);
            host.detach(first_address);
        }
        assert_eq!(
            slots.memory_budgets(),
            [Some(BUDGET), Some(SECOND_BUDGET), None],
            "{placement:?}: clearing the budget forwards `None` to the backend"
        );
    }

    #[cfg(all(
        feature = "testing",
        not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
    ))]
    {
        let renderers = crate::app::runner::stand_in_renderer::StandInRenderers::default();
        renderers.expect_window(window.id());
        let mut host = RasterHost::new(
            RasterFactory::StandIn(renderers.clone()),
            RasterPlacement::Inline,
        );
        host.attach(window.as_ref(), address(), &config, None, None)
            .expect("the stand-in backend attaches");
        let stand_in = renderers
            .of(window.id())
            .expect("stand-in renderer is registered for the attached window");
        assert_eq!(stand_in.memory_budget(), Some(BUDGET));
    }

    assert_eq!(SurfaceRequest::of(&config).memory_budget, Some(BUDGET));
}
