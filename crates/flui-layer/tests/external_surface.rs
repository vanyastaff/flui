//! External surfaces through a presentation's texture registry (ADR-0444):
//! one pending frame per texture of either kind, and an access that ends
//! once, outside the registry's lock, on every exit.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use flui_foundation::sync::CrossThreadMutex;
use flui_layer::{
    ExternalSurface, SurfaceAccess, SurfaceAlpha, SurfaceEnd, SurfaceFormat, SurfaceMemory,
    SurfaceRefusal, TextureRegistry, TextureUpdates, YuvColor, YuvMatrix, YuvRange,
};
use flui_painting::paint::Image;

type Ends = Arc<CrossThreadMutex<Vec<SurfaceEnd>>>;

fn ends() -> Ends {
    Arc::new(CrossThreadMutex::new(Vec::new()))
}

fn seen(ends: &Ends) -> Vec<SurfaceEnd> {
    ends.lock().clone()
}

fn nv12(ends: &Ends) -> ExternalSurface {
    let log = Arc::clone(ends);
    ExternalSurface::new(
        (4, 2),
        SurfaceFormat::Nv12(YuvColor::new(YuvMatrix::Bt709, YuvRange::Limited)),
        SurfaceMemory::Unbacked,
    )
    .ended(move |end| log.lock().push(end))
}

fn frame() -> Image {
    Image::from_rgba8(1, 1, vec![9, 9, 9, 255])
}

fn registry() -> (TextureRegistry, Arc<AtomicUsize>) {
    let wakes = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&wakes);
    let registry = TextureRegistry::new(Arc::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    }));
    (registry, wakes)
}

/// A surface wakes the presentation, goes out once with its texture's id and
/// its description, and ends as unused when the backend drops it without a
/// device having taken it.
pub(crate) fn a_surface_goes_out_once_and_ends_when_the_backend_lets_go() {
    let (registry, wakes) = registry();
    let texture = registry.register().expect("id");
    let log = ends();
    texture.submit_surface(nv12(&log));
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    assert!(registry.has_updates_for(|id| id == texture.id()));

    let updates = registry.take_updates();
    assert_eq!(updates.frames.len(), 0);
    assert_eq!(updates.surfaces.len(), 1);
    let (id, access) = &updates.surfaces[0];
    assert_eq!(*id, texture.id());
    assert_eq!(access.size(), (4, 2));
    assert_eq!(access.format().plane_count(), 2);
    assert!(matches!(access.memory(), SurfaceMemory::Unbacked));
    assert_eq!(updates.changed().collect::<Vec<_>>(), [texture.id()]);
    assert!(
        registry.take_updates().is_empty(),
        "a surface goes out once"
    );
    assert!(seen(&log).is_empty(), "the backend still holds the access");

    drop(updates);
    assert_eq!(seen(&log), [SurfaceEnd::Unused]);
}

/// A texture has one pending frame: a newer surface or image replaces a
/// waiting surface, which ends unused at once, and a surface replaces a
/// waiting image.
pub(crate) fn a_newer_frame_of_either_kind_replaces_a_waiting_surface() {
    let (registry, _) = registry();
    let texture = registry.register().expect("id");
    let log = ends();
    texture.submit_surface(nv12(&log));
    texture.submit_surface(nv12(&log));
    assert_eq!(seen(&log), [SurfaceEnd::Unused], "the first was replaced");
    texture.submit_frame(frame());
    assert_eq!(seen(&log).len(), 2, "the image replaced the second");
    let updates = registry.take_updates();
    assert_eq!((updates.frames.len(), updates.surfaces.len()), (1, 0));

    texture.submit_frame(frame());
    texture.submit_surface(nv12(&log));
    let updates = registry.take_updates();
    assert_eq!((updates.frames.len(), updates.surfaces.len()), (0, 1));
}

/// Updates folded into held ones keep one entry per texture across the two
/// kinds, whether taken into the held buffer or merged, and a retirement
/// drops the held surface, which ends.
pub(crate) fn held_updates_keep_one_entry_per_texture_across_kinds() {
    let (registry, _) = registry();
    let texture = registry.register().expect("id");
    let log = ends();

    texture.submit_surface(nv12(&log));
    let mut held = registry.take_updates();
    texture.submit_frame(frame());
    registry.take_updates_into(&mut held);
    assert_eq!((held.frames.len(), held.surfaces.len()), (1, 0));
    assert_eq!(seen(&log), [SurfaceEnd::Unused]);

    texture.submit_surface(nv12(&log));
    held.merge(registry.take_updates());
    assert_eq!((held.frames.len(), held.surfaces.len()), (0, 1));

    texture.submit_frame(frame());
    let mut older = TextureUpdates::default();
    older.merge(held);
    older.merge(registry.take_updates());
    assert_eq!((older.frames.len(), older.surfaces.len()), (1, 0));
    assert_eq!(seen(&log).len(), 2, "the merged-over surface ended");

    texture.submit_surface(nv12(&log));
    let mut held = registry.take_updates();
    let id = texture.id();
    drop(texture);
    registry.take_updates_into(&mut held);
    assert!(
        held.surfaces.is_empty(),
        "a retired texture keeps no surface"
    );
    assert_eq!(held.retired, [id]);
    assert_eq!(seen(&log).len(), 3);
}

/// Past eight held entries the fold indexes the held buffer: each texture
/// still keeps one entry when its new frame is of the other kind, the
/// replaced surfaces end, and a retirement takes entries of both kinds.
pub(crate) fn a_large_held_buffer_keeps_one_entry_per_texture_across_kinds() {
    let (registry, _) = registry();
    let textures: Vec<_> = (0..12).map(|_| registry.register().expect("id")).collect();
    let log = ends();
    for (at, texture) in textures.iter().enumerate() {
        if at % 2 == 0 {
            texture.submit_surface(nv12(&log));
        } else {
            texture.submit_frame(frame());
        }
    }
    let mut held = registry.take_updates();
    assert_eq!((held.frames.len(), held.surfaces.len()), (6, 6));

    // Every texture but the first two changes kind.
    for (at, texture) in textures.iter().enumerate() {
        if (at % 2 == 0) == (at >= 2) {
            texture.submit_frame(frame());
        } else {
            texture.submit_surface(nv12(&log));
        }
    }
    registry.take_updates_into(&mut held);
    assert_eq!((held.frames.len(), held.surfaces.len()), (6, 6));
    let ids: rustc_hash::FxHashSet<_> = held.changed().collect();
    assert_eq!(ids.len(), 12, "one entry per texture");
    assert!(held.surfaces.iter().any(|(id, _)| *id == textures[0].id()));
    assert!(held.frames.iter().any(|(id, _)| *id == textures[1].id()));
    assert!(held.surfaces.iter().any(|(id, _)| *id == textures[3].id()));
    assert!(held.frames.iter().any(|(id, _)| *id == textures[2].id()));
    assert_eq!(
        seen(&log),
        [SurfaceEnd::Unused; 6],
        "texture 0's replaced surface and the five that became frames ended"
    );

    // Retiring eight textures of both kinds holds more than 64 pairs.
    let mut textures = textures;
    let retired: Vec<_> = textures.drain(..8).map(|texture| texture.id()).collect();
    registry.take_updates_into(&mut held);
    assert_eq!(held.frames.len() + held.surfaces.len(), 4);
    let mut kept =
        (held.frames.iter().map(|(id, _)| *id)).chain(held.surfaces.iter().map(|(id, _)| *id));
    assert!(
        kept.all(|id| !retired.contains(&id)),
        "a retired texture keeps no entry"
    );
    assert_eq!(seen(&log).len(), 6 + 4, "the retired surfaces ended");
}

/// Dropping a registration ends its waiting surface and retires the id.
pub(crate) fn dropping_the_registration_ends_its_waiting_surface() {
    let (registry, _) = registry();
    let texture = registry.register().expect("id");
    let log = ends();
    texture.submit_surface(nv12(&log));
    drop(texture);
    assert_eq!(seen(&log), [SurfaceEnd::Unused]);
    let updates = registry.take_updates();
    assert_eq!(updates.surfaces.len(), 0);
    assert_eq!(updates.retired.len(), 1);
}

/// The end is told once, when the last clone drops: sampled when any device
/// imported the surface, else the first refusal, else unused.
pub(crate) fn the_end_reports_what_became_of_the_surface() {
    let log = ends();
    let access = SurfaceAccess::begin(nv12(&log));
    let second = access.clone();
    access.refuse(SurfaceRefusal::Driver);
    second.mark_sampled();
    drop(access);
    assert!(seen(&log).is_empty(), "a clone still reads the buffer");
    drop(second);
    assert_eq!(seen(&log), [SurfaceEnd::Sampled]);

    let log = ends();
    let access = SurfaceAccess::begin(nv12(&log));
    access.refuse(SurfaceRefusal::Size);
    access.refuse(SurfaceRefusal::Driver);
    drop(access);
    assert_eq!(seen(&log), [SurfaceEnd::Refused(SurfaceRefusal::Size)]);

    // Per-device tracking: a surface sampled on device 1 and later refused on
    // replacement device 2 after recovery reports the refusal so the producer
    // falls back to CPU frames (ADR-0444 §6).
    let log = ends();
    let access =
        SurfaceAccess::begin(nv12(&log).with_buffer_key(flui_layer::SurfaceBufferKey::new(7, 2)));
    assert_eq!(
        access.buffer_key(),
        Some(flui_layer::SurfaceBufferKey::new(7, 2))
    );
    access.mark_sampled_on(1);
    access.refuse_on(2, SurfaceRefusal::Unsupported);
    drop(access);
    assert_eq!(
        seen(&log),
        [SurfaceEnd::Refused(SurfaceRefusal::Unsupported)]
    );

    // A surface nobody asked to be told about ends silently.
    drop(SurfaceAccess::begin(ExternalSurface::new(
        (1, 1),
        SurfaceFormat::Rgba8(SurfaceAlpha::Premultiplied),
        SurfaceMemory::Unbacked,
    )));
}

/// The end callback is the producer's code: it runs with the registry's lock
/// released, so it may reach the registry, and its panic is contained, so
/// the submit that replaced its surface returns and the registry works on.
pub(crate) fn an_end_callback_may_reach_the_registry_and_its_panic_is_contained() {
    let (registry, _) = registry();
    let texture = registry.register().expect("id");
    let reached = Arc::new(AtomicUsize::new(0));
    let (inner, count) = (registry.clone(), Arc::clone(&reached));
    texture.submit_surface(
        ExternalSurface::new(
            (2, 2),
            SurfaceFormat::Bgra8(SurfaceAlpha::Opaque),
            SurfaceMemory::Unbacked,
        )
        .ended(move |_| {
            // Deadlocks if the replaced surface dropped under the lock.
            assert!(inner.has_updates_for(|_| true));
            count.fetch_add(1, Ordering::SeqCst);
            panic!("the producer's callback fails");
        }),
    );
    let log = ends();
    texture.submit_surface(nv12(&log));
    assert_eq!(reached.load(Ordering::SeqCst), 1, "the callback ran once");
    assert_eq!(
        registry.take_updates().surfaces.len(),
        1,
        "the newer surface is pending after the panic"
    );
}
