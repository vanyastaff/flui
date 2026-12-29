//! Throwaway: glass, lenses and mesh gradients over a full page, at rest and in motion.
#![allow(missing_docs, clippy::all, clippy::pedantic, reason = "throwaway")]
use flui_engine::HeadlessRenderer;
use flui_engine::testing::ScriptedWindowSlot;
use flui_foundation::RenderId;
use flui_foundation::geometry::{Offset, Point, RRect, Rect};
use flui_layer::*;
use flui_painting::{Canvas, paint::{BlendMode, FilterLength, GlassLens, ImageFilter, Paint, Shader, TileMode}, styling::{Color, ColorRamp, MeshGradient}};
use std::sync::Arc;
use std::time::{Duration, Instant};

const SIZE: (u32, u32) = (1920, 1080);
const START: TrackTime = TrackTime::from_nanos(5_000_000);
/// The scene, and whether each tick draws the whole window.
const CASES: [(&str, bool); 4] = [
    ("page_linear", true),
    ("page_mesh", true),
    ("tick_mesh", false),
    ("tick_mesh_whole", true),
];

fn card(canvas: &mut Canvas, x: f64, y: f64) {
    let card = RRect::from_rect_circular(Rect::from_xywh(x, y, 56.0, 56.0), 8.0);
    canvas.draw_rrect(card, &Paint::fill(Color::rgba(230, 235, 240, 255)));
    canvas.draw_rrect(card, &Paint::stroke(Color::BLUE, 1.0));
    canvas.draw_circle(Point::new(x + 16.0, y + 16.0), 8.0, &Paint::fill(Color::rgba(200, 40, 40, 160)));
}

fn mesh(shift: f64) -> MeshGradient {
    let colors = [Color::rgb(48, 25, 120), Color::rgb(240, 110, 150), Color::rgb(90, 180, 250), Color::rgb(250, 220, 120)];
    let mesh = MeshGradient::try_even(4, (0..16).map(|n| colors[(n * 7 + n / 4) % 4]).collect::<Vec<_>>()).unwrap();
    mesh.with_point_at(1, 1, Point::new(0.33 + shift, 0.33 - shift)).with_point_at(2, 2, Point::new(0.66 - shift, 0.66 + shift))
}

fn scene(name: &str) -> Scene {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let mut content = BoundaryContent::builder();
    let mut index = 1;
    let mut chunk = |canvas: Canvas, writer: &mut SceneWriter<'_>| {
        index += 1;
        let version = writer.next_content_version().unwrap();
        Arc::new(Chunk::new(RenderId::new(index), 0, version, canvas.finish()))
    };
    let page = Rect::from_xywh(0.0, 0.0, 1920.0, 1080.0);
    let mut ground = Canvas::new();
    match name {
        "page_linear" => {
            let ramp = ColorRamp::try_even([Color::rgb(48, 25, 120), Color::rgb(240, 110, 150), Color::rgb(90, 180, 250)]).unwrap();
            let shader = Shader::linear_gradient(Offset::new(0.0, 0.0), Offset::new(1920.0, 1080.0), ramp, TileMode::Clamp);
            ground.draw_rect(page, &Paint::fill(Color::WHITE).with_shader(shader));
        }
        "page_mesh" => ground.draw_mesh_gradient(&mesh(0.1), page, &Paint::fill(Color::WHITE)),
        _ => ground.draw_rect(page, &Paint::fill(Color::WHITE)),
    }
    content.chunk(chunk(ground, &mut writer));
    if !name.starts_with("page") {
        for n in 0..32 * 18 {
            let mut canvas = Canvas::new();
            card(&mut canvas, f64::from(n % 32) * 60.0 + 2.0, f64::from(n / 32) * 60.0 + 2.0);
            content.chunk(chunk(canvas, &mut writer));
        }
    }
    let curve = |from: f64, to: f64| MotionTrack::from(CubicBezierTrack::try_new(CubicBezier::EASE_IN_OUT, START, Duration::from_millis(1000), from, to).unwrap());
    let blur = || LayerFilter::from(ImageFilter::blur(FilterLength::new(12.0)));
    let over = BlendMode::SrcOver;
    let round = GlassLens::new(f64::INFINITY);
    let sent = LensTrack::still(GlassLens::new(8.0)).try_sent(round, START, curve(1.0, 0.0)).unwrap();
    let one = Rect::from_xywh(840.0, 480.0, 240.0, 120.0);
    let mut panes = Vec::new();
    match name {
        "panes_flat" | "panes_lens" => {
            for n in 0..24 {
                let at = Rect::from_xywh(f64::from(n % 6) * 310.0 + 40.0, f64::from(n / 6) * 260.0 + 60.0, 240.0, 120.0);
                let pane = BackdropFilterLayer::new(blur(), over, at);
                panes.push(if name == "panes_lens" { pane.with_lens(Some(round)) } else { pane });
            }
        }
        "tick_blur" => panes.push(BackdropFilterLayer::new(BlurTrack::with_tile_mode(curve(2.0, 12.0), TileMode::Mirror), over, one)),
        "tick_lens" | "tick_lens_whole" => panes.push(BackdropFilterLayer::new(blur(), over, one).with_lens(Some(sent))),
        "tick_mesh" | "tick_mesh_whole" => {
            let track = MeshTrack::still(mesh(-0.1)).try_sent(mesh(0.1), START, curve(1.0, 0.0)).unwrap();
            content.push_effect(Effect::from(MeshMotionLayer::new(track)), RenderId::new(5000), 0);
            let mut canvas = Canvas::new();
            canvas.draw_mesh_gradient(&mesh(0.1), Rect::from_xywh(660.0, 340.0, 600.0, 400.0), &Paint::fill(Color::WHITE));
            content.chunk(chunk(canvas, &mut writer));
            content.pop_effect();
        }
        _ => {}
    }
    for (n, pane) in panes.into_iter().enumerate() {
        content.push_effect(Effect::from(pane), RenderId::new(6000 + n), 0);
        content.pop_effect();
    }
    writer.push(SceneOp::Publish { node: root, content: Arc::new(content.finish()) });
    owner.apply(SurfaceKey::new(SIZE, flui_foundation::SurfaceGeneration::ZERO)).unwrap();
    Scene::from_version(owner.current().clone())
}

fn main() {
    let rounds: usize = std::env::args().nth(1).map_or(6, |a| a.parse().unwrap());
    let ticks: u64 = std::env::args().nth(2).map_or(100, |a| a.parse().unwrap());
    let renderer = pollster::block_on(HeadlessRenderer::try_new()).unwrap();
    let info = renderer.adapter_info();
    println!("{} {:?}", info.name, info.backend);
    println!("scene: median CPU us, median GPU us, fastest tenth GPU us, frames, region passes");
    let mut all: Vec<(Vec<f64>, Vec<f64>, u32)> = CASES.iter().map(|_| Default::default()).collect();
    for round in 0..rounds + 1 {
        // Every second round goes the other way, so a card that slows down or speeds up favours none.
        let mut order: Vec<usize> = (0..CASES.len()).collect();
        if round % 2 == 1 {
            order.reverse();
        }
        for case in order {
            let (name, whole) = CASES[case];
            let scene = scene(name);
            let mut slot = ScriptedWindowSlot::srgb8(&renderer, SIZE).unwrap();
            slot.render(&scene, DamageRegion::Full(FullReason::FirstFrame), START).unwrap();
            let mut epoch = 1;
            let damage = if whole { DamageRegion::Full(FullReason::DamageOff) } else { DamageRegion::Unchanged };
            for tick in 0..ticks {
                let at = START.saturating_add(Duration::from_millis(100 + tick * 800 / ticks));
                let start = Instant::now();
                slot.render(&scene, damage, at).unwrap();
                let cpu = start.elapsed().as_secs_f64() * 1e6;
                epoch += 1;
                let passes = slot.take_last_counters().map_or(0, |c| c.region_passes);
                let mut gpu = None;
                while gpu.is_none() && start.elapsed() < Duration::from_millis(500) {
                    gpu = slot.take_gpu_time().filter(|t| t.epoch == flui_foundation::FrameEpoch::from_raw(epoch));
                    std::hint::spin_loop();
                }
                // The first round and the first ticks of a scene build what the others reuse.
                if round > 0 && tick > 4 {
                    all[case].0.push(cpu);
                    all[case].1.extend(gpu.map(|t| t.gpu.as_secs_f64() * 1e6));
                    all[case].2 = passes as u32;
                }
            }
        }
    }
    for ((name, _), (cpu, gpu, passes)) in CASES.iter().zip(&mut all) {
        let part = |v: &mut Vec<f64>, share: usize| { v.sort_by(f64::total_cmp); v.get(v.len() / share).copied().unwrap_or(f64::NAN) };
        println!("{name:16} {:8.1} {:8.1} {:8.1} {:5} {passes}", part(cpu, 2), part(gpu, 2), part(gpu, 10), gpu.len());
    }
}
