//! The bytecode kept of the engine's shaders, on Direct3D 12 (ADR-0519).

use std::{collections::BTreeSet, sync::Arc};

use flui_foundation::sync::CrossThreadMutex;
use flui_layer::Scene;
use flui_platform::testing::MemoryStorage;

use super::{
    GpuContext,
    slots::ContextSlot,
    tests::context_or_skip,
    warm_up_tests::{
        FORMAT, SIDE, builds_of, card_scene, every_cache_scene, everyday_scenes, filtered_scene,
        program, warm_every_pipeline, with_slot,
    },
};
use crate::{
    device::bytecode::{Compiler, shipped::ShippedBytecode},
    pipelines::store::PIPELINE_CACHE,
    tests::support::readback_bytes,
};

/// A context on Direct3D 12 that keeps its bytecode in `storage`; `None` on another backend.
#[expect(
    unsafe_code,
    reason = "loads the stored bytecode, which the test alone wrote"
)]
fn keeping_context(storage: &MemoryStorage) -> Option<GpuContext> {
    let mut context = context_or_skip()?;
    let backend = context.adapter.get_info().backend;
    if backend != wgpu::Backend::Dx12 {
        eprintln!("skipping: {backend:?} takes no bytecode");
        return None;
    }
    // SAFETY: `storage` is empty or holds what a context of the test saved.
    pollster::block_on(unsafe { context.load_pipeline_cache(Arc::new(storage.clone())) });
    assert!(
        context.pipeline_store.is_some(),
        "a Direct3D 12 device takes bytecode"
    );
    Some(context)
}

/// Texts that wait for a comparison: the calls that give them have no place for the test's own.
static GIVEN: CrossThreadMutex<BTreeSet<String>> = CrossThreadMutex::new(BTreeSet::new());
static COMPILED_BY_WGPU: CrossThreadMutex<BTreeSet<String>> =
    CrossThreadMutex::new(BTreeSet::new());

/// Hears the text wgpu hands its compiler, which it logs.
struct Listener;

impl log::Log for Listener {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.target().starts_with("wgpu_hal::dx12")
    }

    fn log(&self, record: &log::Record<'_>) {
        let message = record.args().to_string();
        if message.starts_with("Naga generated shader for") {
            let (_, text) = message.split_once('\n').expect("a text of its own lines");
            COMPILED_BY_WGPU.lock().insert(text.to_owned());
        }
    }

    fn flush(&self) {}
}

/// Every stage of every pipeline of the engine is written as the text wgpu compiles for it, to
/// the byte: the same registers and the same checks, so its bytecode stands in for wgpu's.
///
/// Red-check: move a register in `hlsl::options`, leave the fragment stage out of
/// `hlsl::vertex` or write a four-sample pipeline as one of one sample, and the texts differ.
/// ```diff windows
/// src/device/bytecode/hlsl.rs
///              bind(binding, constant_buffers);
/// -            constant_buffers.register += 1;
/// +            constant_buffers.register += 2;
/// ```
/// ```diff windows
/// src/device/bytecode/hlsl.rs
/// -        reader.as_ref(),
/// +        None,
/// ```
/// ```diff windows
/// src/device/bytecode/hlsl.rs
///              entry_point: Some((kind, stage.entry_point.to_owned())),
/// -            multisampled,
/// +            multisampled: false,
/// ```
#[test]
fn every_stage_is_the_text_wgpu_compiles() {
    let listed = Compiler::new("a list", |hlsl| {
        GIVEN.lock().insert(hlsl.source.clone());
        Err("the test has wgpu compile it".to_owned())
    });
    let Some(mut context) = keeping_context(&MemoryStorage::new()) else {
        return;
    };
    context.pipeline_store = context.pipeline_store.take().map(|store| {
        store
            .shipping(ShippedBytecode::default())
            .compiled_by(listed)
    });
    log::set_logger(&Listener).expect("the test's process has no other logger");
    log::set_max_level(log::LevelFilter::Debug);
    warm_every_pipeline(&mut context);

    let watch = &context.domain.pipeline_table().watch;
    assert_eq!(watch.without_hlsl(), Vec::<String>::new());
    let (given, compiled) = (GIVEN.lock(), COMPILED_BY_WGPU.lock());
    assert!(!given.is_empty());
    if let Some(ours) = given.difference(&compiled).next() {
        let nearest = compiled
            .iter()
            .max_by_key(|text| {
                text.lines()
                    .zip(ours.lines())
                    .take_while(|(theirs, ours)| theirs == ours)
                    .count()
            })
            .map_or("", String::as_str);
        let line = nearest
            .lines()
            .zip(ours.lines())
            .find(|(theirs, ours)| theirs != ours);
        panic!("wgpu compiles no such text; it differs from the nearest in {line:?}:\n{ours}");
    }
    assert_eq!(given.len(), compiled.len(), "wgpu compiled another stage");
}

/// The pixels of every scene, drawn by a context that builds what it needs.
fn pixels_of_every_scene(context: GpuContext) -> (GpuContext, Vec<Vec<u8>>) {
    let mut scenes = vec![every_cache_scene(&program())];
    scenes.extend(scenes_of_the_engine());
    pixels_of(context, &scenes)
}

/// Scenes drawn with the shaders of the engine alone.
fn scenes_of_the_engine() -> Vec<Scene> {
    let mut scenes = vec![card_scene(), filtered_scene()];
    scenes.extend(everyday_scenes());
    scenes
}

fn pixels_of(context: GpuContext, scenes: &[Scene]) -> (GpuContext, Vec<Vec<u8>>) {
    let (mut context, slot, _mint) = with_slot(context);
    let pixels = scenes
        .iter()
        .map(|scene| {
            let _ = builds_of(&mut context, slot, scene);
            let texture = match &context.slots.get(slot).expect("attached").target {
                ContextSlot::Offscreen(entry) => entry.texture.clone().expect("drawn"),
                ContextSlot::Standing(_) | ContextSlot::Window(_) => {
                    panic!("the slot is offscreen")
                }
            };
            let (device, queue) = (context.domain.device(), context.domain.queue());
            readback_bytes(device, queue, &texture, SIDE, SIDE)
        })
        .collect();
    (context, pixels)
}

/// A pipeline made from the engine's bytecode draws what one made from the shader's text does,
/// and the launch after compiles nothing: neither the engine nor wgpu.
///
/// Red-check: give `Stages::modules` the vertex stage's code for both, and Direct3D refuses the
/// pipelines, whose texts wgpu then compiles; leave the publish out of `PipelineStore::save`, and
/// nothing is stored for the second launch.
/// ```diff windows
/// src/device/bytecode.rs
/// -                .zip(self.fragment.as_deref())
/// +                .zip(self.fragment.as_ref().map(|_| &*self.vertex))
/// ```
/// ```diff windows
/// src/pipelines/store.rs
/// -        drop(
/// -            self.storage
/// -                .publish(&PIPELINE_CACHE, envelope, WriteMode::Replace),
/// -        );
/// +        drop(envelope);
/// ```
#[test]
fn a_second_launch_compiles_no_shader_and_draws_the_same() {
    let nothing = Compiler::new("none", |hlsl| {
        Err(format!("{} was not kept", hlsl.entry_point))
    });
    let storage = MemoryStorage::new();
    let Some(mut first) = keeping_context(&storage) else {
        return;
    };
    first.pipeline_store = first
        .pipeline_store
        .take()
        .map(|store| store.shipping(ShippedBytecode::default()));
    // What a frame builds is saved with the warm-up's next order.
    let (mut first, _) = pixels_of_every_scene(first);
    warm_every_pipeline(&mut first);
    let compiled_by_wgpu =
        |context: &GpuContext| context.domain.pipeline_table().watch.take_compiled();
    assert_eq!(compiled_by_wgpu(&first), Vec::<String>::new());
    assert!(storage.contents(&PIPELINE_CACHE).is_some());
    drop(first);

    let mut second = keeping_context(&storage).expect("the same adapter");
    assert_eq!(second.is_pipeline_cache_seeded(), Some(true));
    second.pipeline_store = second.pipeline_store.take().map(|store| {
        store
            .shipping(ShippedBytecode::default())
            .compiled_by(nothing)
    });
    warm_every_pipeline(&mut second);
    let (second, kept) = pixels_of_every_scene(second);
    assert_eq!(compiled_by_wgpu(&second), Vec::<String>::new());
    assert_eq!(
        second.domain.frame_errors().take_log(),
        Vec::<String>::new()
    );

    let plain = context_or_skip().expect("the same adapter");
    let (_plain, compiled) = pixels_of_every_scene(plain);
    for (scene, (kept, compiled)) in kept.iter().zip(&compiled).enumerate() {
        let apart = kept.iter().zip(compiled).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(apart <= Some(1), "scene {scene} is {apart:?} apart");
    }
}

/// The first launch of an application compiles none of the engine's own shaders: their bytecode
/// is built in, and draws what the shaders' texts do.
///
/// Red-check: leave `ShippedBytecode::of_the_engine` out of `PipelineStore::with` and wgpu compiles
/// every stage.
/// ```diff windows
/// src/pipelines/store.rs
/// -                let bytecode = bytecode.shipping(ShippedBytecode::of_the_engine());
/// ```
#[test]
fn a_first_launch_compiles_no_shader_of_the_engine_and_draws_the_same() {
    let storage = MemoryStorage::new();
    let Some(mut first) = keeping_context(&storage) else {
        return;
    };
    let nothing = Compiler::new("none", |hlsl| {
        Err(format!("{} is not shipped", hlsl.entry_point))
    });
    first.pipeline_store = first
        .pipeline_store
        .take()
        .map(|store| store.compiled_by(nothing));
    first.warm_every_key(FORMAT);
    let scenes = scenes_of_the_engine();
    let (mut first, shipped) = pixels_of(first, &scenes);
    first.finish_warmup();
    let compiled = first.domain.pipeline_table().watch.take_compiled();
    assert_eq!(compiled, Vec::<String>::new());
    assert_eq!(first.domain.frame_errors().take_log(), Vec::<String>::new());

    let plain = context_or_skip().expect("the same adapter");
    let (_plain, compiled) = pixels_of(plain, &scenes);
    for (scene, (shipped, compiled)) in shipped.iter().zip(&compiled).enumerate() {
        let apart = shipped
            .iter()
            .zip(compiled)
            .map(|(a, b)| a.abs_diff(*b))
            .max();
        assert!(apart <= Some(1), "scene {scene} is {apart:?} apart");
    }
}
