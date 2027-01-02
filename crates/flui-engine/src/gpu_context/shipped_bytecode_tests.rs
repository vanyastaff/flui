//! The bytecode of the engine's own shaders that is built into it (ADR-0646).

use std::{collections::BTreeMap, sync::Arc};

use flui_foundation::sync::CrossThreadMutex;

use super::{
    GpuContext,
    pipeline_warmup::{Order, WarmUpExtent},
    warm_up_tests::{FORMAT, context_keeping_bytecode},
};
use crate::device::bytecode::{Compiler, hlsl::Hlsl, shipped::ShippedBytecode};

/// Every stage the engine asks the compiler for as its warm-up builds `extent` of a window, in
/// an order that is the same each time.
fn stages_of_the_engine(extent: WarmUpExtent) -> Vec<Hlsl> {
    let asked = Arc::new(CrossThreadMutex::new(BTreeMap::new()));
    let hears = Arc::clone(&asked);
    let listener = Compiler::new("a list", move |hlsl: &Hlsl| {
        let place = (
            hlsl.profile.clone(),
            hlsl.source.clone(),
            hlsl.entry_point.clone(),
        );
        hears.lock().insert(place, hlsl.clone());
        Err("the test reads what is asked".to_owned())
    });
    let mut context: GpuContext = context_keeping_bytecode();
    context.pipeline_store = context.pipeline_store.take().map(|store| {
        store
            .shipping(ShippedBytecode::default())
            .compiled_by(listener)
    });
    context.warm_up_extent = extent;
    // A target of half floats keeps colours past white, where the shaders clamp for another.
    for format in [FORMAT, wgpu::TextureFormat::Rgba16Float] {
        context.order([
            Order::Presentation(format),
            Order::Frames(format),
            Order::Stripes(format),
            Order::Overlays(format),
        ]);
    }
    context.finish_warmup();
    drop(context);
    let asked = std::mem::take(&mut *asked.lock());
    asked.into_values().collect()
}

/// Every shader a window of the engine draws with has its bytecode built in, so that the first
/// launch of an application on Direct3D 12 compiles none of them.
///
/// A change to a shader, or an update of naga or wgpu, writes other HLSL: run
/// `tools/shipped-bytecode.sh`, which runs this test on Windows or under Wine with `FLUI_BLESS=1`,
/// and commit `shipped.bin`.
#[test]
fn every_shader_of_the_engine_is_shipped_as_bytecode() {
    let likely = stages_of_the_engine(WarmUpExtent::Likely);
    let all = stages_of_the_engine(WarmUpExtent::KeySpace);
    assert!(likely.len() > 20 && all.len() > 100, "a window's shaders");

    #[cfg(windows)]
    if std::env::var_os("FLUI_BLESS").is_some() {
        write(&likely, &all);
        return;
    }
    let shipped = ShippedBytecode::of_the_engine();
    let missing: Vec<_> = all
        .iter()
        .filter(|hlsl| {
            let code = shipped.code_of(hlsl);
            code.is_none_or(|code| !code.starts_with(b"DXBC"))
        })
        .map(|hlsl| (&hlsl.profile, hlsl.source.len()))
        .collect();
    assert!(
        missing.is_empty() && shipped.len() == all.len(),
        "the bytecode built into the engine is out of date: {} of {} shaders have none, and {} \
         are shipped. Run tools/shipped-bytecode.sh and commit shipped.bin",
        missing.len(),
        all.len(),
        shipped.len(),
    );
}

/// Compiles the stages on every core and writes the table.
#[cfg(windows)]
fn write(likely: &[Hlsl], all: &[Hlsl]) {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let compiler = Compiler::of_system().expect("d3dcompiler_47.dll");
    let next = AtomicUsize::new(0);
    let compiled = CrossThreadMutex::new(BTreeMap::new());
    std::thread::scope(|threads| {
        for _ in 0..std::thread::available_parallelism().map_or(1, usize::from) {
            threads.spawn(|| {
                while let Some(hlsl) = all.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let code = compiler
                        .compile(hlsl)
                        .expect("the engine's shader compiles");
                    compiled
                        .lock()
                        .insert(hlsl.source.clone() + &hlsl.entry_point, code);
                }
            });
        }
    });
    let compiled = std::mem::take(&mut *compiled.lock());
    let with_code = |hlsl: &Hlsl| {
        let code = compiled[&(hlsl.source.clone() + &hlsl.entry_point)].clone();
        (hlsl.clone(), code)
    };
    let groups: (Vec<_>, Vec<_>) = all.iter().partition(|hlsl| likely.contains(hlsl));
    let groups = <[Vec<_>; 2]>::from(groups)
        .map(|group| group.into_iter().map(with_code).collect::<Vec<_>>());
    let table = ShippedBytecode::write(&groups);
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/device/bytecode/shipped.bin"
    );
    std::fs::write(path, &table).expect("the checkout is writable");
    println!("{} stages, {} bytes", all.len(), table.len());
}
