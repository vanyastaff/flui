#![allow(missing_docs, reason = "a bench binary has no external consumers")]
//! What a full window frame costs when its tessellated edges draw at four
//! samples over the whole window and over the rects that hold them, and which
//! of the two the engine takes (ADR-0482).
//!
//! Each row is the median over interleaved rounds of the frame's CPU time
//! (walk, replay, encode, submit) and of its GPU time. A `cheaper` row ends
//! with its time over the faster shape's.

use std::sync::Arc;
use std::time::{Duration, Instant};

use flui_engine::HeadlessRenderer;
use flui_engine::testing::{PinnedEdges, ScriptedWindowSlot};
use flui_foundation::RenderId;
use flui_foundation::geometry::{Point, Rect};
use flui_layer::{
    BoundaryContent, Chunk, DamageRegion, FullReason, Scene, SceneOp, SceneOwner, SurfaceKey,
};
use flui_painting::styling::Color;
use flui_painting::{
    Canvas,
    paint::{Paint, Path},
};

const ROUNDS: usize = 40;
const WARM: usize = 8;
const SHAPES: [(&str, PinnedEdges); 3] = [
    ("whole", PinnedEdges::Whole),
    ("rects", PinnedEdges::Rects),
    ("cheaper", PinnedEdges::Cheaper),
];

/// Where a page's icons stand.
#[derive(Clone, Copy)]
enum Icons {
    /// One, near the page's start.
    One,
    /// One in each corner.
    Corners,
    /// `n` down the leading edge, as in a list.
    Column(u32),
    /// `n` × `n` over the whole page.
    Spread(u32),
}

/// A page of `rects` small rects under icons of `side` px.
struct Page {
    size: (u32, u32),
    rects: usize,
    icons: Icons,
    side: f64,
}

impl Page {
    fn name(&self) -> String {
        let icons = match self.icons {
            Icons::One => "one".to_owned(),
            Icons::Corners => "corners".to_owned(),
            Icons::Column(n) => format!("column of {n}"),
            Icons::Spread(n) => format!("{n}x{n} spread"),
        };
        format!(
            "{}x{}, {} rects, {icons}, {} px",
            self.size.0, self.size.1, self.rects, self.side
        )
    }

    fn places(&self) -> Vec<(f64, f64)> {
        let (w, h) = (f64::from(self.size.0), f64::from(self.size.1));
        let (far_x, far_y) = (w - self.side - 24.0, h - self.side - 24.0);
        match self.icons {
            Icons::One => vec![(24.0, 24.0)],
            Icons::Corners => vec![(24.0, 24.0), (far_x, 24.0), (24.0, far_y), (far_x, far_y)],
            Icons::Column(n) => (0..n)
                .map(|i| {
                    (
                        24.0,
                        24.0 + f64::from(i) * (far_y - 24.0) / f64::from(n - 1),
                    )
                })
                .collect(),
            Icons::Spread(n) => (0..n * n)
                .map(|i| {
                    let step = f64::from(n - 1);
                    (
                        24.0 + f64::from(i % n) * (far_x - 24.0) / step,
                        24.0 + f64::from(i / n) * (far_y - 24.0) / step,
                    )
                })
                .collect(),
        }
    }

    fn scene(&self) -> Scene {
        let (w, h) = (f64::from(self.size.0), f64::from(self.size.1));
        let mut canvas = Canvas::new();
        let across = (self.rects as f64 * w / h).sqrt().ceil();
        let step = w / across;
        for index in 0..self.rects {
            let x = (index as f64 % across).floor() * step;
            let y = (index as f64 / across).floor() * step;
            canvas.draw_rect(
                Rect::from_xywh(x, y, step * 0.8, step * 0.8),
                &Paint::fill(Color::rgba(40, 90, 200, 200)),
            );
        }
        for (x, y) in self.places() {
            canvas.draw_path(&star(x, y, self.side), &Paint::fill(Color::BLACK));
        }
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let node = writer.current().root();
        let version = writer.next_content_version().expect("a content version");
        let mut content = BoundaryContent::builder();
        content.chunk(Arc::new(Chunk::new(
            RenderId::new(2),
            0,
            version,
            canvas.finish(),
        )));
        writer.push(SceneOp::Publish {
            node,
            content: Arc::new(content.finish()),
        });
        owner
            .apply(SurfaceKey {
                size: self.size,
                generation: flui_foundation::SurfaceGeneration::ZERO,
            })
            .expect("the scene applies");
        Scene::from_version(owner.current().clone())
    }
}

/// A five-pointed star in the square of `side` px at `(x, y)`.
fn star(x: f64, y: f64, side: f64) -> Path {
    let mut path = Path::new();
    for corner in 0..10_u32 {
        let reach = if corner % 2 == 0 { 0.5 } else { 0.2 } * side;
        let turn = f64::from(corner) * std::f64::consts::PI / 5.0;
        let at = Point::new(
            x + side / 2.0 + reach * turn.sin(),
            y + side / 2.0 - reach * turn.cos(),
        );
        if corner == 0 {
            path.move_to(at);
        } else {
            path.line_to(at);
        }
    }
    path.close();
    path
}

fn median(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return f64::NAN;
    }
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

fn main() {
    let renderer = pollster::block_on(HeadlessRenderer::try_new()).expect("a GPU adapter");
    let info = renderer.adapter_info();
    println!(
        "adapter: {} / {:?} / {} / transient saves memory: {:?}",
        info.name, info.backend, info.driver_info, info.transient_saves_memory
    );
    for size in [(1280, 720), (1920, 1080), (3840, 2160)] {
        for (rects, icons, side) in [
            (400, Icons::One, 16.0),
            (400, Icons::One, 256.0),
            (400, Icons::One, 600.0),
            (400, Icons::Corners, 24.0),
            (400, Icons::Corners, 256.0),
            (400, Icons::Column(20), 24.0),
            (400, Icons::Spread(5), 24.0),
            (10_000, Icons::One, 16.0),
            (10_000, Icons::Corners, 24.0),
        ] {
            measure(
                &renderer,
                &Page {
                    size,
                    rects,
                    icons,
                    side,
                },
            );
        }
    }
}

fn measure(renderer: &HeadlessRenderer, page: &Page) {
    let scene = page.scene();
    let mut slot = ScriptedWindowSlot::srgb8(renderer, page.size).expect("a slot");
    // The slot numbers its frames from 1, the first frame.
    let mut epoch = 1_u64;
    let full = DamageRegion::Full(FullReason::FirstFrame);
    slot.render(&scene, full).expect("first frame");
    let mut times: [(Vec<f64>, Vec<f64>); 3] = Default::default();
    let mut passes = [(0, 0); 3];
    let mut timed = false;
    for round in 0..WARM + ROUNDS {
        for step in 0..SHAPES.len() {
            // Alternating direction, so no shape always follows the same one.
            let at = if round % 2 == 0 { step } else { 2 - step };
            slot.pin_edges(SHAPES[at].1);
            let start = Instant::now();
            slot.render(&scene, full).expect("a full frame");
            let cpu = start.elapsed().as_secs_f64() * 1e6;
            let counters = slot.take_last_counters().expect("the frame's counters");
            let deadline = Instant::now() + Duration::from_millis(500);
            let mut gpu = None;
            epoch += 1;
            while gpu.is_none() && Instant::now() < deadline {
                gpu = slot
                    .take_gpu_time()
                    .filter(|time| time.epoch == flui_foundation::FrameEpoch::from_raw(epoch));
                std::hint::spin_loop();
            }
            timed |= gpu.is_some();
            assert!(
                timed || round < 2,
                "the adapter writes no timestamps, so nothing prices its passes"
            );
            if round >= WARM {
                times[at].0.push(cpu);
                passes[at] = (counters.gpu.multisample_passes, counters.gpu.render_passes);
                if let Some(time) = gpu {
                    times[at].1.push(time.gpu.as_secs_f64() * 1e6);
                }
            }
        }
    }
    println!("\n== {}", page.name());
    let mut faster = f64::INFINITY;
    for (at, (name, _)) in SHAPES.iter().enumerate() {
        let (cpu, gpu) = (median(&mut times[at].0), median(&mut times[at].1));
        let (multisample, passes) = passes[at];
        let sum = cpu + gpu;
        print!(
            "{name:<9} cpu {cpu:>8.1} us  gpu {gpu:>8.1} us  sum {sum:>8.1} us  \
             {multisample} of {passes} passes at four samples"
        );
        if *name == "cheaper" {
            println!("  x{:.2}", sum / faster);
        } else {
            println!();
            faster = faster.min(sum);
        }
    }
}
