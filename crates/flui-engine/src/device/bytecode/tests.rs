use std::sync::Arc;

use super::{
    Bytecode, Compiler, ENTRY_HEADER_BYTES, Key, LeftToWgpu, MAX_IDLE_RUNS, MalformedPayload,
    Stages,
    hlsl::{self, Group, Hlsl, ParsedShader, ParsedStage},
    shipped::ShippedBytecode,
};
use crate::device::{pipeline_descriptor::Stage, shader::Shader};

/// A stage whose text is `source`; [`compiler`] answers with the text.
fn stage(source: &str) -> Hlsl {
    Hlsl {
        source: source.to_owned(),
        entry_point: "main".to_owned(),
        profile: "ps_5_1".to_owned(),
    }
}

fn compiler() -> Compiler {
    Compiler::new("a test's", |hlsl| {
        if hlsl.source.contains("refuse") {
            return Err("refused".to_owned());
        }
        Ok(hlsl.source.as_bytes().into())
    })
}

/// Fails the test that has it compile.
fn no_compiler() -> Compiler {
    Compiler::new("a test's", |hlsl| panic!("compiled {}", hlsl.source))
}

fn bytes_of(bytecode: &Bytecode, source: &str) -> Option<Vec<u8>> {
    let code = bytecode.code(&stage(source)).ok()?;
    Some(code.bytes.to_vec())
}

/// A run that saved `sources` and nothing else.
fn payload_of(sources: &[&str]) -> Vec<u8> {
    let run = Bytecode::empty(compiler());
    for source in sources {
        assert!(run.code(&stage(source)).is_ok());
    }
    run.unsaved_payload().expect("something was compiled")
}

/// The run after the one that saved `payload`.
fn run_after(payload: &[u8], compiler: Compiler) -> Bytecode {
    Bytecode::from_payload(compiler, payload).expect("a whole payload")
}

/// What one run compiled the next one has, and compiles nothing; a run that compiled nothing
/// has nothing to save.
///
/// Red-check: leave the code out of `Payload::push` and the payload does not read back; drop
/// `left` in `Bytecode::code` and the second run compiles.
/// ```diff
/// src/device/bytecode.rs
/// -        self.0.extend_from_slice(bytes);
/// ```
/// ```diff
/// src/device/bytecode.rs
/// -        let code = match self.shipped.code(key).or_else(|| self.left(key)) {
/// -            Some(code) => code,
/// -            None => self.compiled(key, hlsl).map_err(LeftToWgpu::NotCompiled)?,
/// -        };
/// +        let code = self.compiled(key, hlsl).map_err(LeftToWgpu::NotCompiled)?;
/// ```
#[test]
fn a_run_finds_the_bytecode_of_the_one_before() {
    let payload = payload_of(&["one", "another"]);
    let next = run_after(&payload, no_compiler());
    assert_eq!(bytes_of(&next, "one").as_deref(), Some(&b"one"[..]));
    assert_eq!(bytes_of(&next, "another").as_deref(), Some(&b"another"[..]));
    assert_eq!(next.unsaved_payload(), None);
}

/// Bytecode is found by everything the compiler is given.
///
/// Red-check: leave a field out of `Key::of` and the stage that differs in it alone is
/// answered with the first one's bytes.
/// ```diff
/// src/device/bytecode.rs
/// -        for text in [profile, entry_point] {
/// +        for text in [profile] {
/// ```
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
/// ```diff
/// src/device/bytecode.rs
/// -        let (code, object_origin) = kept.compiled.get_or_build(key, || {
/// -            (kept.compiler.compile)(hlsl)
/// -                .map(Code::new)
/// -                .map_err(Arc::from)
/// -        });
/// +        let early = (kept.compiler.compile)(hlsl);
/// +        let (code, object_origin) = kept.compiled.get_or_build(key, || {
/// +            early.map(Code::new).map_err(Arc::from)
/// +        });
/// ```
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn threads_that_ask_for_one_stage_compile_it_once() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let times = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&times);
    let run = Bytecode::empty(Compiler::new("a slow one", move |hlsl| {
        counted.fetch_add(1, Ordering::Relaxed);
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: the others are to be waiting by then, and nothing tells of a parked thread"
        )]
        std::thread::sleep(std::time::Duration::from_millis(20));
        Ok(hlsl.source.as_bytes().into())
    }));
    std::thread::scope(|threads| {
        for _ in 0..4 {
            threads.spawn(|| assert!(run.code(&stage("one")).is_ok()));
        }
    });
    assert_eq!(times.load(Ordering::Relaxed), 1);
}

/// A stage the compiler refuses has no bytecode, and neither has one a pipeline could not be
/// created from: it goes from what is saved, also where an earlier run left it and this one
/// compiles nothing.
///
/// Red-check: save the refused code and the next run has it; leave `unsaved` as it is in
/// `Bytecode::refuse` and the last run saves nothing.
/// ```diff
/// src/device/bytecode.rs
/// -        entries.retain(|(idle_runs, _, code)| *idle_runs <= MAX_IDLE_RUNS && !code.is_refused());
/// +        entries.retain(|(idle_runs, _, _)| *idle_runs <= MAX_IDLE_RUNS);
/// ```
/// ```diff
/// src/device/bytecode.rs
///              let _ = code.refused.set(Arc::clone(reason));
///          }
/// -        self.save_again();
/// ```
#[test]
fn what_is_refused_is_not_used_again_nor_saved() {
    let refuse = |run: &Bytecode| {
        let stages = Stages {
            vertex: run.code(&stage("torn")).expect("there is bytecode"),
            fragment: None,
        };
        run.refuse(&stages, &"torn".into());
        assert_eq!(bytes_of(run, "torn"), None);
    };
    let whole = ENTRY_HEADER_BYTES + "whole".len();

    let run = Bytecode::empty(compiler());
    assert_eq!(bytes_of(&run, "refuse this"), None);
    assert!(run.code(&stage("whole")).is_ok());
    refuse(&run);
    let payload = run.unsaved_payload().expect("something was compiled");
    assert_eq!(payload.len(), whole);

    let next = run_after(&payload_of(&["torn", "whole"]), no_compiler());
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
/// `Bytecode::from_payload` too and it goes while runs still ask for it.
/// ```diff
/// src/device/bytecode.rs
/// -                stored_bytecode.idle_runs.saturating_add(1)
/// +                stored_bytecode.idle_runs
/// ```
/// ```diff
/// src/device/bytecode.rs
/// -                    idle_runs: *idle_runs,
/// +                    idle_runs: idle_runs.saturating_add(1),
/// ```
#[test]
fn bytecode_no_run_uses_goes_after_a_while() {
    let mut payload = payload_of(&["old", "used"]);
    for run in 1..=MAX_IDLE_RUNS {
        let next = run_after(&payload, compiler());
        assert!(next.code(&stage("used")).is_ok());
        assert!(next.code(&stage(&format!("new {run}"))).is_ok());
        payload = next.unsaved_payload().expect("something was compiled");
        let after = run_after(&payload, no_compiler());
        assert!(after.code(&stage("old")).is_ok(), "after {run} runs");
    }
    let next = run_after(&payload, compiler());
    assert!(next.code(&stage("one more")).is_ok());
    let payload = next.unsaved_payload().expect("something was compiled");
    let last = run_after(&payload, compiler());
    // The one every run used, and what each of the runs compiled.
    assert_eq!(
        last.run.stored_bytecodes.lock().len(),
        1 + usize::from(MAX_IDLE_RUNS) + 1
    );
    assert!(last.code(&stage("old")).is_ok());
    assert!(
        last.unsaved_payload().is_some(),
        "the old shader had to be compiled again"
    );
}

/// Bytecode used after a save of the same run, which had it down as passed by, is saved again as
/// used: however often an application is updated, what every run draws with stays.
///
/// Red-check: leave `save_again` out of `Bytecode::left` and what is saved still has the
/// shader as passed by.
/// ```diff
/// src/device/bytecode.rs
/// -        if before == InThisRun::SavedAsIdle {
/// -            self.save_again();
/// -        }
/// +        let _ = before;
/// ```
#[test]
fn bytecode_used_after_a_save_does_not_age() {
    let mut payload = payload_of(&["used late"]);
    for run in 0..=MAX_IDLE_RUNS {
        let next = run_after(&payload, compiler());
        assert!(next.code(&stage(&format!("new {run}"))).is_ok());
        assert!(next.unsaved_payload().is_some(), "something was compiled");
        assert!(next.code(&stage("used late")).is_ok());
        payload = next
            .unsaved_payload()
            .expect("what is saved is out of date");
        assert_eq!(next.unsaved_payload(), None);
    }
    assert!(
        run_after(&payload, no_compiler())
            .code(&stage("used late"))
            .is_ok()
    );
}

/// A payload written while other threads take what an earlier run left holds all of that.
///
/// Red-check: take the entry out of the table in `Bytecode::left` and put it back when the lock
/// was let go, and a payload written in between lacks it.
/// ```diff
/// src/device/bytecode.rs
/// -        let stored_bytecode = table.get_mut(&key)?;
/// -        let before = std::mem::replace(&mut stored_bytecode.now, InThisRun::Used);
/// -        let code = Arc::clone(&stored_bytecode.code);
/// -        drop(table);
/// +        let mut stored_bytecode = table.remove(&key)?;
/// +        drop(table);
/// +        let before = std::mem::replace(&mut stored_bytecode.now, InThisRun::Used);
/// +        let code = Arc::clone(&stored_bytecode.code);
/// +        std::thread::sleep(std::time::Duration::from_micros(50));
/// +        self.run.stored_bytecodes.lock().insert(key, stored_bytecode);
/// ```
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn a_payload_written_beside_other_threads_lacks_nothing() {
    let names: Vec<_> = (100..400).map(|name| name.to_string()).collect();
    let sources: Vec<_> = names.iter().map(String::as_str).collect();
    let payload = payload_of(&sources);
    let run = run_after(&payload, no_compiler());
    std::thread::scope(|threads| {
        let taking = threads.spawn(|| {
            for source in &sources {
                assert!(run.code(&stage(source)).is_ok());
            }
        });
        loop {
            let last = taking.is_finished();
            run.save_again();
            let written = run.unsaved_payload().expect("it was asked for");
            assert_eq!(written.len(), payload.len());
            if last {
                break;
            }
        }
    });
}

/// A payload cut anywhere but between two entries is refused, whatever the lengths in it say, and so
/// is one with an entry of no bytecode.
///
/// Red-check: take the length of an entry on trust and the slice panics.
/// ```diff
/// src/device/bytecode.rs
/// -            let (bytes, after) = after.split_at_checked(len).ok_or(MalformedPayload)?;
/// +            let (bytes, after) = after.split_at(len);
/// ```
#[test]
fn a_payload_cut_short_is_refused() {
    let payload = payload_of(&["one"]);
    for len in 1..payload.len() {
        assert_eq!(
            Bytecode::from_payload(compiler(), &payload[..len]).err(),
            Some(MalformedPayload),
            "{len} bytes"
        );
    }
    assert!(Bytecode::from_payload(compiler(), &payload).is_ok());
    assert!(Bytecode::from_payload(compiler(), &[]).is_ok());
    // Direct3D would take a stage of no bytes for no stage.
    let empty = &[&payload[..Key::BYTES], &[0; 5]].concat();
    assert_eq!(
        Bytecode::from_payload(compiler(), empty).err(),
        Some(MalformedPayload)
    );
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
    // Out of order, as a layout may name them.
    let first = [
        entry(3, uniform(false)),
        entry(0, uniform(true)),
        entry(1, texture),
        entry(2, sampler),
    ];
    let third = [
        entry(0, texture),
        entry(1, uniform(false)),
        entry(2, sampler),
        entry(3, shadow),
        entry(4, sampler),
        entry(5, BindingType::Sampler(SamplerBindingType::Comparison)),
    ];
    let groups: Vec<Group<'_>> = vec![Some(&first), None, Some(&third)];
    let shader = Shader::of_program(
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
    let parsed_shader = ParsedShader::read(&shader.wgsl()).expect("naga reads it");
    let fragment = ParsedStage {
        parsed_shader: &parsed_shader,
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
    let storage = [entry(
        0,
        BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format: wgpu::TextureFormat::Rgba8Unorm,
            view_dimension: wgpu::TextureViewDimension::D2,
        },
    )];
    let mut unknown = groups.clone();
    unknown.push(Some(&storage));
    assert!(hlsl::fragment(&unknown, fragment, false).is_err());
}

/// A table with `groups` of sources, compiled as [`compiler`] does.
fn shipped(groups: &[&[&str]]) -> ShippedBytecode {
    let compiled = |source: &&str| (stage(source), source.as_bytes().into());
    let groups: Vec<Vec<_>> = groups
        .iter()
        .map(|group| group.iter().map(compiled).collect())
        .collect();
    ShippedBytecode::read(ShippedBytecode::write(&groups))
}

/// A stage the engine ships is not compiled, and not saved for the next run either.
///
/// Red-check: leave `shipped` out of `Bytecode::code` and the stage is compiled.
/// ```diff
/// src/device/bytecode.rs
/// -        let code = match self.shipped.code(key).or_else(|| self.left(key)) {
/// +        let code = match self.left(key) {
/// ```
#[test]
fn a_shipped_stage_is_neither_compiled_nor_saved() {
    let run = Bytecode::empty(no_compiler()).shipping(shipped(&[&["one", "another"], &["third"]]));
    for source in ["third", "one", "another"] {
        assert_eq!(bytes_of(&run, source).as_deref(), Some(source.as_bytes()));
    }
    assert_eq!(run.unsaved_payload(), None);

    let run = Bytecode::empty(compiler()).shipping(shipped(&[&["one"]]));
    assert_eq!(bytes_of(&run, "two").as_deref(), Some(&b"two"[..]));
    let next = run_after(&run.unsaved_payload().expect("compiled"), no_compiler());
    assert_eq!(bytes_of(&next, "two").as_deref(), Some(&b"two"[..]));
}

/// A block is inflated for the first of its stages that is asked for, and let go of when nothing
/// more is built; what the device refused is not handed to it again.
///
/// Red-check: let go of every block, or of none, in `ShippedBytecode::forget_inflated` and the count
/// is another.
/// ```diff
/// src/device/bytecode/shipped.rs
/// -            if inflated.as_deref().is_some_and(|codes| !is_in_use(codes)) {
/// +            if inflated.is_some() {
/// ```
/// ```diff
/// src/device/bytecode/shipped.rs
/// -                *inflated = None;
/// ```
#[test]
fn a_shipped_block_is_inflated_while_pipelines_are_built_and_keeps_a_refusal() {
    let run = Bytecode::empty(no_compiler()).shipping(shipped(&[&["one"], &["two"], &["three"]]));
    assert_eq!(run.shipped.inflated(), 0);
    let stages = Stages {
        vertex: run.code(&stage("one")).expect("shipped"),
        fragment: None,
    };
    assert!(run.code(&stage("two")).is_ok());
    assert_eq!(run.shipped.inflated(), 2);

    run.forget_inflated();
    assert_eq!(
        run.shipped.inflated(),
        1,
        "the block a pipeline is made from"
    );
    run.refuse(&stages, &"no such register".into());
    run.forget_inflated();
    assert_eq!(run.shipped.inflated(), 1, "the block of the refused stage");
    assert!(matches!(
        run.code(&stage("one")),
        Err(LeftToWgpu::Refused(_))
    ));
    assert_eq!(bytes_of(&run, "two").as_deref(), Some(&b"two"[..]));
}

/// A large group is cut into blocks, and each of its stages is found.
#[test]
fn a_group_of_many_stages_is_cut_into_blocks() {
    let sources: Vec<String> = (0..5).map(|n| n.to_string().repeat(60 * 1024)).collect();
    let sources: Vec<&str> = sources.iter().map(String::as_str).collect();
    let run = Bytecode::empty(no_compiler()).shipping(shipped(&[&sources]));
    for source in &sources {
        assert_eq!(bytes_of(&run, source).as_deref(), Some(source.as_bytes()));
    }
    assert_eq!(run.shipped.inflated(), 3, "two stages of 60 KiB a block");
}
