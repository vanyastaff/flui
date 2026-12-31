//! A fill that nothing but its scissor cuts is drawn by a shader with no clip, and shows what the
//! shader that reads the clip does.

use super::{clip_frames::Stage, *};
use flui_foundation::geometry::{Offset, RRect};
use flui_painting::{
    paint::{
        Clip, ColorFilter, ColorMatrix, FilterAmount, FilterQuality, FragmentProgram, Image,
        ImageRepeat, ImageShader, Paint, Shader, TileMode,
    },
    styling::{Color, MeshGradient},
};

const SIZE: (u32, u32) = (64, 64);
const AT: Rect<f64> = Rect::from_ltrb(20.25, 19.5, 44.0, 43.75);

type Fill = Box<dyn Fn(&mut FramePainter)>;

fn picture() -> Image {
    let texels = (0..256_u32).flat_map(|at| {
        let (x, y) = (at % 16, at / 16);
        [x * 17, y * 17, 255 - x * 17, at].map(|channel| channel as u8)
    });
    Image::from_rgba8(16, 16, texels.collect())
}

/// One of each fill that has a pipeline of its own under no clip.
fn fills() -> Vec<(&'static str, Fill)> {
    let ramp = [Color::RED, Color::rgba(20, 200, 90, 130), Color::BLUE];
    let middle = Offset::new(32.0, 32.0);
    let shaded = |shader: Shader| -> Fill {
        let paint = Paint::fill(Color::WHITE).with_shader(shader);
        Box::new(move |painter| painter.draw_rect(AT, &paint))
    };
    let image = |filter: Option<ColorFilter>, quality| -> Fill {
        let paint = Paint::default().with_filter_quality(quality);
        Box::new(move |painter| {
            let texels = Rect::from_xywh(0.0, 0.0, 16.0, 16.0);
            let repeat = ImageRepeat::NoRepeat;
            painter.draw_image_region(&picture(), texels, AT, None, repeat, filter, Some(&paint));
        })
    };
    let matrix = ColorFilter::Matrix(ColorMatrix::saturation(FilterAmount::new(0.3)));
    let source = "fn flui_fragment(at: vec2f, uv: vec2f) -> vec4f { return vec4f(uv, 0.5, 0.8); }";
    let program = FragmentProgram::try_new("unclipped", source, 0).expect("the program is valid");
    let tiled = ImageShader::from_image(picture(), TileMode::Repeat, TileMode::Mirror);
    let mesh = MeshGradient::try_even(2, [ramp[0], ramp[1], ramp[2], Color::WHITE])
        .expect("two rows of two colours");
    let (from, to) = (Offset::new(20.0, 20.0), Offset::new(44.0, 40.0));
    let clamp = TileMode::Clamp;
    vec![
        ("an image", image(None, FilterQuality::Low)),
        ("a walked image", image(None, FilterQuality::High)),
        ("a filtered image", image(Some(matrix), FilterQuality::Low)),
        (
            "a linear gradient",
            shaded(Shader::linear_gradient(from, to, ramp, clamp)),
        ),
        (
            "a radial gradient",
            shaded(Shader::radial_gradient(
                middle, 14.0, ramp, clamp, None, None,
            )),
        ),
        (
            "a sweep gradient",
            shaded(Shader::sweep_gradient(middle, ramp, clamp, 0.0, 6.0)),
        ),
        ("an image shader", shaded(Shader::image(tiled))),
        ("a program", shaded(Shader::fragment(program.shader()))),
        (
            "a mesh gradient",
            Box::new(move |painter| {
                painter.draw_mesh_gradient(&mesh, AT, &Paint::fill(Color::WHITE));
            }),
        ),
    ]
}

/// Each fill shows the same where a clip covers it whole, under a scissor and under nothing: under one
/// that cuts it by another pipeline, under any other by the same.
///
/// Red-check: answer `BlendKey::of_mode` from `BlendKey::of_draw`, or ask `FillOutput::unclipped` of no fill in
/// `output_of`, and the clip builds no pipeline; leave `is_unclipped` as it is in `name_slots` and the clip that
/// cuts nothing builds one.
///
/// ```diff
/// src/pipelines/variants.rs
/// -        if mode == BlendMode::SrcOver && matches!(form, ClipForm::Unclipped | ClipForm::Scissor) {
/// +        if false && mode == BlendMode::SrcOver && matches!(form, ClipForm::Unclipped | ClipForm::Scissor) {
/// ```
///
/// ```diff
/// src/replay/flush/shader_fills.rs
/// -    if fill.is_unclipped {
/// +    if false {
/// ```
///
/// ```diff
/// src/record/command_ir/clip_slots.rs
/// -                fill.is_unclipped = name.slot.is_none();
/// ```
#[test]
fn a_fill_nothing_cuts_shows_what_the_same_under_a_clip_does() {
    for (name, fill) in fills() {
        let mut stage = Stage::new(SIZE);
        let mut frame = |clip: &dyn Fn(&mut FramePainter)| {
            let drawn = stage.in_order(|painter| {
                let page = Rect::from_xywh(0.0, 0.0, 64.0, 64.0);
                painter.draw_rect(page, &Paint::fill(Color::rgb(90, 130, 170)));
                painter.save();
                clip(painter);
                fill(painter);
                painter.restore();
            });
            (drawn.pixels, stage.take_pipeline_builds())
        };
        let (free, _) = frame(&|_| ());
        let (scissored, builds) = frame(&|painter| {
            painter.clip_rect(Rect::from_xywh(4.0, 4.0, 56.0, 56.0), Clip::HardEdge);
        });
        assert_eq!(builds, 0, "{name} under a scissor");
        assert!(free == scissored, "{name} under a scissor");
        let (held, builds) = frame(&|painter| {
            let round = RRect::from_rect_circular(Rect::from_ltrb(4.0, 4.0, 60.0, 60.0), 10.0);
            painter.clip_rrect(round, Clip::AntiAlias);
        });
        assert_eq!(
            builds, 0,
            "{name} inside a rounded clip that cuts none of it"
        );
        assert!(
            free == held,
            "{name} inside a rounded clip that cuts none of it"
        );
        // Cuts the corners of the fill and holds the rows between them whole.
        let (clipped, builds) = frame(&|painter| {
            let round = RRect::from_rect_circular(Rect::from_ltrb(18.0, 18.0, 46.0, 46.0), 10.0);
            painter.clip_rrect(round, Clip::AntiAlias);
        });
        assert!(builds > 0, "{name} reads its clip by a pipeline of its own");
        let row = |y: usize| y * SIZE.0 as usize * 4..(y + 1) * SIZE.0 as usize * 4;
        for y in 28..36 {
            assert_eq!(free[row(y)], clipped[row(y)], "{name}, row {y}");
        }
        assert_ne!(free[row(20)], clipped[row(20)], "{name}: the clip cuts it");
    }
}
