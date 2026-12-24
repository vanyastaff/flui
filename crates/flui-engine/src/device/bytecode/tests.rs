use super::{
    Bytecode, ENTRY_HEADER_BYTES, MAX_IDLE_RUNS, Malformed, Stages,
    hlsl::{self, Group, Hlsl, Parsed, ParsedStage},
};
use crate::device::{pipeline_descriptor::Stage, shader::Shader};

/// A stage whose text is `source`; [`compile`] answers with the text.
fn stage(source: &str) -> Hlsl {
    Hlsl {
        source: source.to_owned(),
        entry_point: "main".to_owned(),
        profile: "ps_5_1".to_owned(),
    }
}

fn compile(hlsl: &Hlsl) -> Result<Box<[u8]>, String> {
    if hlsl.source.contains("refuse") {
        return Err("refused".to_owned());
    }
    Ok(hlsl.source.as_bytes().into())
}

fn compiles_nothing(hlsl: &Hlsl) -> Result<Box<[u8]>, String> {
    panic!("compiled {}", hlsl.source)
}

fn bytes_of(bytecode: &Bytecode, source: &str) -> Option<Vec<u8>> {
    bytecode
        .code(&stage(source))
        .map(|code| code.bytes.to_vec())
}

/// A run that saved `sources` and nothing else.
fn payload_of(sources: &[&str]) -> Vec<u8> {
    let run = Bytecode::empty(compile);
    for source in sources {
        assert!(run.code(&stage(source)).is_some());
    }
    run.unsaved_payload().expect("something was compiled")
}

/// What one run compiled the next one has, and compiles nothing; a run that compiled nothing
/// has nothing to save.
///
/// Red-check: leave the code out of `Payload::push`, or drop `left` in `Bytecode::code`, and
/// the second run compiles.
#[test]
fn a_run_finds_the_bytecode_of_the_one_before() {
    let payload = payload_of(&["one", "another"]);
    let next = Bytecode::from_payload(compiles_nothing, &payload).expect("a whole payload");
    assert_eq!(bytes_of(&next, "one").as_deref(), Some(&b"one"[..]));
    assert_eq!(bytes_of(&next, "another").as_deref(), Some(&b"another"[..]));
    assert_eq!(next.unsaved_payload(), None);
}

/// Bytecode is found by everything the compiler is given.
///
/// Red-check: leave a field out of `Key::of` and the stage that differs in it alone is
/// answered with the first one's bytes.
#[test]
fn a_stage_that_differs_in_anything_has_bytecode_of_its_own() {
    let first = stage("text");
    let others = [
        stage("texts"),
        Hlsl {
            entry_point: "mai".to_owned(),
            source: "ntext".to_owned(),
            ..first.clone()
        },
        Hlsl {
            entry_point: "other".to_owned(),
            ..first.clone()
        },
        Hlsl {
            profile: "vs_5_1".to_owned(),
            ..first.clone()
        },
    ];
    let mut keys = vec![super::Key::of(&first)];
    for other in &others {
        let key = super::Key::of(other);
        assert!(!keys.contains(&key), "{other:?}");
        keys.push(key);
    }
}

/// Each thread that asks for one stage at a time has it, and it is compiled once.
///
/// Red-check: compile before the place is taken in `Bytecode::code` and the count is more
/// than one.
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn threads_that_ask_for_one_stage_compile_it_once() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COMPILED: AtomicUsize = AtomicUsize::new(0);
    fn slowly(hlsl: &Hlsl) -> Result<Box<[u8]>, String> {
        COMPILED.fetch_add(1, Ordering::Relaxed);
        std::thread::sleep(std::time::Duration::from_millis(20));
        compile(hlsl)
    }
    let run = Bytecode::empty(slowly);
    std::thread::scope(|threads| {
        for _ in 0..4 {
            threads.spawn(|| assert!(run.code(&stage("one")).is_some()));
        }
    });
    assert_eq!(COMPILED.load(Ordering::Relaxed), 1);
}

/// A stage the compiler refuses has no bytecode, and neither has one a pipeline could not be
/// created from: it goes from what is saved, also where an earlier run left it and this one
/// compiles nothing.
///
/// Red-check: save the refused code and the next run has it; leave `unsaved` as it is in
/// `Bytecode::refuse` and the last run saves nothing.
#[test]
fn what_is_refused_is_not_used_again_nor_saved() {
    let refuse = |run: &Bytecode| {
        run.refuse(&Stages {
            vertex: run.code(&stage("torn")).expect("there is bytecode"),
            fragment: None,
        });
        assert_eq!(bytes_of(run, "torn"), None);
    };
    let whole = ENTRY_HEADER_BYTES + "whole".len();

    let run = Bytecode::empty(compile);
    assert_eq!(bytes_of(&run, "refuse this"), None);
    assert!(run.code(&stage("whole")).is_some());
    refuse(&run);
    let payload = run.unsaved_payload().expect("something was compiled");
    assert_eq!(payload.len(), whole);

    let next = Bytecode::from_payload(compiles_nothing, &payload_of(&["torn", "whole"]))
        .expect("a whole payload");
    refuse(&next);
    let payload = next
        .unsaved_payload()
        .expect("what is saved is out of date");
    assert_eq!(payload.len(), whole);
    assert_eq!(next.unsaved_payload(), None);
}

/// Bytecode no run asks for is saved with each run that compiles something, until it has lain
/// unused through [`MAX_IDLE_RUNS`] of them; one that is asked for again starts anew.
///
/// Red-check: save what is left without counting and the first shader never goes; count in
/// `Bytecode::from_payload` and a run that saves nothing ages it.
#[test]
fn bytecode_no_run_uses_goes_after_a_while() {
    let mut payload = payload_of(&["old", "used"]);
    for run in 1..=MAX_IDLE_RUNS {
        let next = Bytecode::from_payload(compile, &payload).expect("a whole payload");
        assert!(next.code(&stage("used")).is_some());
        assert!(next.code(&stage(&format!("new {run}"))).is_some());
        payload = next.unsaved_payload().expect("something was compiled");
        let after = Bytecode::from_payload(compiles_nothing, &payload).expect("a whole payload");
        assert!(after.code(&stage("old")).is_some(), "after {run} runs");
    }
    let next = Bytecode::from_payload(compile, &payload).expect("a whole payload");
    assert!(next.code(&stage("one more")).is_some());
    let payload = next.unsaved_payload().expect("something was compiled");
    let last = Bytecode::from_payload(compile, &payload).expect("a whole payload");
    // The one every run used, and what each of the runs compiled.
    assert_eq!(last.0.left.lock().len(), 1 + usize::from(MAX_IDLE_RUNS) + 1);
    assert!(last.code(&stage("old")).is_some());
    assert!(
        last.unsaved_payload().is_some(),
        "the old shader had to be compiled again"
    );
}

/// A payload cut anywhere but between two entries is refused, whatever the lengths in it say.
///
/// Red-check: take the length of an entry on trust and the slice panics.
#[test]
fn a_payload_cut_short_is_refused() {
    let payload = payload_of(&["one"]);
    for len in 1..payload.len() {
        assert_eq!(
            Bytecode::from_payload(compile, &payload[..len]).err(),
            Some(Malformed),
            "{len} bytes"
        );
    }
    assert!(Bytecode::from_payload(compile, &payload).is_ok());
    assert!(Bytecode::from_payload(compile, &[]).is_ok());
}

/// The shader reads each binding from the register wgpu's root signature gives it, counted by
/// kind over the groups, each group's samplers after its textures and its buffers of a dynamic
/// offset after its others. A binding the layout lacks, or one of a kind whose register is not
/// known, is refused.
///
/// The expected registers are `wgpu_hal::dx12::Device::create_pipeline_layout`'s for this
/// layout, worked out by hand; on Direct3D `every_stage_is_the_text_wgpu_compiles` compares
/// with wgpu itself.
#[test]
fn each_binding_is_read_from_the_register_wgpu_gives_it() {
    use wgpu::{BindingType, BufferBindingType, SamplerBindingType, TextureSampleType};

    let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty,
        count: None,
    };
    let uniform = |has_dynamic_offset| BindingType::Buffer {
        ty: BufferBindingType::Uniform,
        has_dynamic_offset,
        min_binding_size: None,
    };
    let texture = BindingType::Texture {
        sample_type: TextureSampleType::Float { filterable: true },
        view_dimension: wgpu::TextureViewDimension::D2,
        multisampled: false,
    };
    let shadow = BindingType::Texture {
        sample_type: TextureSampleType::Depth,
        view_dimension: wgpu::TextureViewDimension::D2,
        multisampled: false,
    };
    let sampler = BindingType::Sampler(SamplerBindingType::Filtering);
    let groups: Vec<Group> = vec![
        // Out of order, as a layout may name them.
        Some(Box::new([
            entry(3, uniform(false)),
            entry(0, uniform(true)),
            entry(1, texture),
            entry(2, sampler),
        ])),
        None,
        Some(Box::new([
            entry(0, texture),
            entry(1, uniform(false)),
            entry(2, sampler),
            entry(3, shadow),
            entry(4, sampler),
            entry(5, BindingType::Sampler(SamplerBindingType::Comparison)),
        ])),
    ];
    let shader = Shader::new(
        "registers",
        "
        @group(0) @binding(0) var<uniform> moved: vec4<f32>;
        @group(0) @binding(1) var first: texture_2d<f32>;
        @group(0) @binding(2) var first_sampler: sampler;
        @group(0) @binding(3) var<uniform> fixed: vec4<f32>;
        @group(2) @binding(0) var second: texture_2d<f32>;
        @group(2) @binding(1) var<uniform> last: vec4<f32>;
        @group(2) @binding(2) var second_sampler: sampler;
        @group(2) @binding(3) var shadow: texture_depth_2d;
        @group(2) @binding(4) var third_sampler: sampler;
        @group(2) @binding(5) var shadow_sampler: sampler_comparison;
        @fragment fn fs() -> @location(0) vec4<f32> {
            return moved + fixed + last
                + textureSample(first, first_sampler, vec2<f32>(0.5))
                + textureSample(second, second_sampler, vec2<f32>(0.5))
                + textureSample(second, third_sampler, vec2<f32>(0.5))
                + textureSampleCompareLevel(shadow, shadow_sampler, vec2<f32>(0.5), 0.5);
        }"
        .into(),
    );
    let parsed = Parsed::read(shader.wgsl()).expect("naga reads it");
    let fragment = ParsedStage {
        parsed: &parsed,
        stage: Stage::new(&shader, "fs"),
    };
    let hlsl = hlsl::fragment(&groups, fragment, false).expect("naga writes it");
    assert_eq!(hlsl.profile, "ps_5_1");
    let line_of = |text: &str| {
        hlsl.source
            .lines()
            .find(|line| line.contains(text))
            .unwrap_or_else(|| panic!("no {text:?} in\n{}", hlsl.source))
    };
    for (what, register) in [
        ("cbuffer fixed", "register(b0)"),
        ("cbuffer moved", "register(b1)"),
        ("cbuffer last", "register(b2)"),
        ("Texture2D<float4> first", "register(t0)"),
        ("nagaGroup0SamplerIndexArray :", "register(t1)"),
        ("Texture2D<float4> second", "register(t2)"),
        ("Texture2D<float> shadow", "register(t3)"),
        ("nagaGroup2SamplerIndexArray :", "register(t4)"),
        ("first_sampler =", "nagaGroup0SamplerIndexArray[0]"),
        ("second_sampler =", "nagaGroup2SamplerIndexArray[0]"),
        ("third_sampler =", "nagaGroup2SamplerIndexArray[1]"),
        ("shadow_sampler =", "nagaGroup2SamplerIndexArray[2]"),
        ("SamplerState nagaSamplerHeap", "register(s0)"),
        (
            "SamplerComparisonState nagaComparisonSamplerHeap",
            "register(s2048)",
        ),
    ] {
        let line = line_of(what);
        // `register(b1)` or `register(b1, space0)`, which are the same.
        let line = line.replace(", space0)", ")");
        assert!(line.contains(register), "{what}: {line}");
    }

    let without_the_last = &groups[..1];
    assert!(hlsl::fragment(without_the_last, fragment, false).is_err());
    let mut unknown = groups.clone();
    unknown.push(Some(Box::new([entry(
        0,
        BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format: wgpu::TextureFormat::Rgba8Unorm,
            view_dimension: wgpu::TextureViewDimension::D2,
        },
    )])));
    assert!(hlsl::fragment(&unknown, fragment, false).is_err());
}
