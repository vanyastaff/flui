//! Contract tests for `FragmentProgram`, `FragmentShader`, `ImageSlot`, `Reach`,
//! and `ImageFilter::Program` (ADR-0467 §1–§4).

use flui_foundation::geometry::Rect;
use flui_painting::{
    Canvas,
    paint::{
        FragmentProgram, FragmentShaderError, Image, ImageFilter, ImageShader, ImageSlot, Paint,
        Reach, Shader, TileMode,
    },
    styling::Color,
};

fn solid_program() -> FragmentProgram {
    FragmentProgram::try_new(
        "solid",
        "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            return flui_image(0u, uv) + flui_uniform(0u);
        }",
        16,
    )
    .expect("valid fragment program")
}

fn solid_image(rgba: [u8; 4]) -> Image {
    let mut pixels = Vec::with_capacity(4 * 4 * 4);
    for _ in 0..16 {
        pixels.extend_from_slice(&rgba);
    }
    Image::from_rgba8(4, 4, pixels)
}

/// Two fragment shaders that differ only in a slot's image must be unequal,
/// produce distinct display-list fingerprints, and intern into distinct paints
/// (ADR-0467 §1).
#[test]
fn two_fragment_shaders_that_differ_in_a_slot_image_have_distinct_fingerprints() {
    let prog = solid_program();
    let red = ImageShader::from_image(
        solid_image([255, 0, 0, 255]),
        TileMode::Clamp,
        TileMode::Clamp,
    );
    let blue = ImageShader::from_image(
        solid_image([0, 0, 255, 255]),
        TileMode::Clamp,
        TileMode::Clamp,
    );

    let shader_a = prog
        .shader()
        .try_image(ImageSlot::SLOT_2, red)
        .expect("slot 2 is valid");
    let shader_b = prog
        .shader()
        .try_image(ImageSlot::SLOT_2, blue)
        .expect("slot 2 is valid");

    assert_ne!(shader_a, shader_b);
    assert_eq!(shader_a, shader_a.clone());

    let rect = Rect::from_xywh(0.0, 0.0, 32.0, 32.0);
    let mut canvas_a = Canvas::new();
    canvas_a.draw_rect(
        rect,
        &Paint::fill(Color::WHITE).with_shader(Shader::fragment(shader_a)),
    );
    let list_a = canvas_a.finish();

    let mut canvas_b = Canvas::new();
    canvas_b.draw_rect(
        rect,
        &Paint::fill(Color::WHITE).with_shader(Shader::fragment(shader_b)),
    );
    let list_b = canvas_b.finish();

    assert_ne!(
        list_a.fingerprint(),
        list_b.fingerprint(),
        "display lists whose FragmentShader differs only in a slot image must have distinct fingerprints"
    );
}

/// A fragment shader whose slot image has a non-finite transform is refused at
/// canvas recording (ADR-0467 §1).
#[test]
fn a_fragment_slot_with_a_non_finite_transform_is_refused_at_recording() {
    let prog = solid_program();
    let bad_img = ImageShader::from_image(
        solid_image([255, 0, 0, 255]),
        TileMode::Clamp,
        TileMode::Clamp,
    )
    .with_transform([[f64::NAN, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
    let shader = prog
        .shader()
        .try_image(ImageSlot::SLOT_0, bad_img)
        .expect("slot 0 is valid");
    assert!(!shader.is_finite());

    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::fragment(shader)),
    );
    let list = canvas.finish();
    assert!(
        list.is_empty(),
        "draw with non-finite fragment slot transform must be refused at recording"
    );
}

/// User WGSL naming any host slot texture/sampler or redefining `flui_image` /
/// `flui_input` is refused at `FragmentProgram::try_new`.
#[test]
fn a_program_naming_a_slot_texture_or_sampler_is_refused() {
    let cases = [
        (
            "slot texture in non-uniform branch",
            "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
                if (uv.x > 0.5) {
                    return textureSample(flui_slot_tex_0, flui_slot_sampler_0, uv);
                }
                return vec4<f32>(0.0);
            }",
        ),
        (
            "slot sampler",
            "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
                return textureSampleLevel(flui_slot_tex_2, flui_slot_sampler_2, uv, 0.0);
            }",
        ),
        (
            "input texture",
            "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
                return textureSampleLevel(flui_input_tex, flui_input_sampler, uv, 0.0);
            }",
        ),
        (
            "redefining flui_image",
            "fn flui_image(slot: u32, uv: vec2<f32>) -> vec4<f32> { return vec4<f32>(uv, 0.0, 1.0); }
             fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { return flui_image(0u, uv); }",
        ),
        (
            "redefining flui_image_grad",
            "fn flui_image_grad(slot: u32) -> vec4<f32> { return vec4<f32>(f32(slot)); }
             fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> { return flui_image_grad(0u); }",
        ),
        (
            "redefining flui_uv_dx",
            "fn flui_uv_dx() -> vec2<f32> { return vec2<f32>(0.0); }
             fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { return uv.xyxy; }",
        ),
        (
            "redefining flui_uv_dy",
            "fn flui_uv_dy() -> vec2<f32> { return vec2<f32>(0.0); }
             fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> { return uv.xyxy; }",
        ),
        (
            "redefining flui_input",
            "fn flui_input(offset: vec2<f32>) -> vec4<f32> { return vec4<f32>(offset, 0.0, 1.0); }
             fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> { return flui_input(vec2<f32>(0.0)); }",
        ),
    ];
    for (name, wgsl) in cases {
        let err =
            FragmentProgram::try_new(name, wgsl, 0).expect_err(&format!("{name} must be refused"));
        assert!(
            matches!(err, FragmentShaderError::ReservedHostIdentifier { .. }),
            "{name}: expected ReservedHostIdentifier, got {err:?}"
        );
    }
}

/// Refusal contracts: `try_f32(_, NAN)`, out-of-range uniform offset,
/// `try_image` with a slot past 3, and `try_program` with reach 300 all return
/// `FragmentShaderError` (ADR-0467 §1, §2, §4).
#[test]
fn refusal_try_f32_nan_try_image_past_3_and_try_program_reach_300() {
    let prog = solid_program();

    assert!(matches!(
        prog.shader().try_f32(0, f32::NAN),
        Err(FragmentShaderError::NonFiniteUniform)
    ));
    assert!(matches!(
        prog.shader().try_f32(16, 1.0),
        Err(FragmentShaderError::UniformOffsetOutOfBounds { .. })
    ));
    assert!(matches!(
        prog.shader().try_f32(2, 1.0),
        Err(FragmentShaderError::UniformOffsetOutOfBounds { .. })
    ));
    assert!(matches!(
        prog.shader().try_vec4(0, [1.0, f32::INFINITY, 0.0, 0.0]),
        Err(FragmentShaderError::NonFiniteUniform)
    ));
    assert!(matches!(
        prog.shader().try_vec4(1, [1.0, 0.0, 0.0, 1.0]),
        Err(FragmentShaderError::UniformOffsetOutOfBounds { .. })
    ));

    let img = ImageShader::from_image(
        solid_image([255, 0, 0, 255]),
        TileMode::Clamp,
        TileMode::Clamp,
    );
    assert!(matches!(
        ImageSlot::try_new(4),
        Err(FragmentShaderError::InvalidImageSlot { slot: 4 })
    ));
    assert!(matches!(
        prog.shader().try_image(4, img),
        Err(FragmentShaderError::InvalidImageSlot { slot: 4 })
    ));

    assert!(matches!(
        Reach::try_new(300.0, 0.0),
        Err(FragmentShaderError::InvalidReach { .. })
    ));
    assert!(matches!(
        Reach::try_new(-1.0, 0.0),
        Err(FragmentShaderError::InvalidReach { .. })
    ));
    assert!(matches!(
        Reach::try_new(f64::NAN, 0.0),
        Err(FragmentShaderError::InvalidReach { .. })
    ));
    assert!(matches!(
        ImageFilter::try_program(prog.shader(), 300.0, 0.0),
        Err(FragmentShaderError::InvalidReach { .. })
    ));
}

/// Deserializing `ImageFilter::Program` with a reach past 256 must fail
/// because `Reach` validates its bounds on `Deserialize` (ADR-0467 §2).
#[cfg(feature = "serde")]
#[test]
fn a_deserialized_program_filter_with_reach_300_is_refused() {
    let prog = solid_program();
    let valid = ImageFilter::try_program(prog.shader(), 8.0, 2.0).expect("valid reach");
    let json = serde_json::to_string(&valid).expect("serialize ImageFilter::Program");
    let tampered = json.replace("8.0", "300.0");
    assert_ne!(json, tampered);
    let err = serde_json::from_str::<ImageFilter>(&tampered)
        .expect_err("deserializing Reach(300.0, 2.0) must be refused");
    assert!(
        err.to_string().contains("256"),
        "expected reach bound error, got: {err}"
    );
}

/// Deserializing `FragmentShader` with wrong uniform length or `f32::NAN`
/// uniform bytes must be refused (ADR-0467 §4).
#[cfg(feature = "serde")]
#[test]
fn a_deserialized_fragment_shader_with_wrong_uniform_len_or_nan_is_refused() {
    let prog = solid_program(); // declares 16 uniform bytes
    let valid = prog
        .shader()
        .try_vec4(0, [1.0, 2.0, 3.0, 4.0])
        .expect("valid vec4");
    let mut value = serde_json::to_value(&valid).expect("serialize FragmentShader");

    // 1. Wrong uniform byte length (4 bytes instead of 16).
    let mut wrong_len = value.clone();
    wrong_len["uniforms"] = serde_json::json!([0, 0, 0, 0]);
    let err = serde_json::from_value::<flui_painting::paint::FragmentShader>(wrong_len)
        .expect_err("wrong uniform length must be refused on deserialize");
    assert!(
        err.to_string().contains("16"),
        "expected uniform size mismatch, got: {err}"
    );

    // 2. Non-finite (`f32::NAN`) uniform bytes.
    let mut nan_bytes = [0_u8; 16];
    nan_bytes[0..4].copy_from_slice(&f32::NAN.to_ne_bytes());
    value["uniforms"] = serde_json::json!(nan_bytes.to_vec());
    let err = serde_json::from_value::<flui_painting::paint::FragmentShader>(value)
        .expect_err("NaN uniform bytes must be refused on deserialize");
    assert!(
        err.to_string().contains("non-finite"),
        "expected non-finite error, got: {err}"
    );
}

/// The `Debug` of a program and of a colour table says which bytes it holds, in a hash: a record of
/// a frame tells one digit of a source, or one texel, by it.
///
/// Red-check:
///
/// ```diff
/// src/paint/shader.rs
/// -            .field("source", &Digest::of(self.inner.wgsl_source.as_bytes()))
/// +            .field("source", &self.inner.wgsl_source.len())
/// ```
#[test]
fn the_debug_of_a_program_and_of_a_table_tells_their_bytes() {
    use flui_painting::paint::ColorLut;

    let program = |red: &str| {
        let source = format!(
            "fn flui_fragment(_at: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {{ return vec4({red}); }}"
        );
        format!(
            "{:?}",
            FragmentProgram::try_new("glow", source, 0).expect("a program")
        )
    };
    assert_eq!(program("0.5"), program("0.5"));
    assert_ne!(program("0.5"), program("0.7"));

    let ramp = |first: u8| {
        let mut texels = [7; 1024];
        texels[0] = first;
        format!("{:?}", ColorLut::try_from_1d_rgba8(texels).expect("a ramp"))
    };
    assert_eq!(ramp(1), ramp(1));
    assert_ne!(ramp(1), ramp(2));
    let cube = |first: u8| {
        let mut texels = vec![7; 2 * 2 * 2 * 4];
        texels[0] = first;
        format!(
            "{:?}",
            ColorLut::try_from_3d_rgba8(2, texels).expect("a cube")
        )
    };
    assert_eq!(cube(1), cube(1));
    assert_ne!(cube(1), cube(2));
}
