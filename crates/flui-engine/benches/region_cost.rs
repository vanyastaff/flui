#![allow(missing_docs, reason = "a bench binary has no external consumers")]
//! What a partial frame costs redrawn rect by rect and under its bounding box,
//! and which of the two the planner takes (ADR-0304 §9).
//!
//! Each row is the median over interleaved rounds of the CPU time of one
//! window frame (walk, replay, encode, submit) and of its GPU time. The fit
//! at the end prices a command, a chunk, a pixel and a pass by least squares
//! over the flat grids, from the chunks the engine counted; the grids of cards
//! and of nested boundaries are left out of it and only check the planner. A
//! `planner` row ends with its time over the cheaper shape's.

use std::sync::Arc;
use std::time::{Duration, Instant};

use flui_engine::HeadlessRenderer;
use flui_engine::testing::ScriptedWindowSlot;
use flui_foundation::RenderId;
use flui_foundation::geometry::{Point, RRect, Rect};
use flui_layer::{
    BoundaryContent, Chunk, DamageRect, DamageRegion, FullReason, Region, Scene, SceneOp,
    SceneOwner, SceneWriter, SurfaceKey,
};
use flui_painting::styling::Color;
use flui_painting::{Canvas, paint::Paint};

const ROUNDS: usize = 60;
const WARM: usize = 12;
/// Coprime to the 15 cases of a grid, so each round visits every case once.
const STRIDES: [usize; 8] = [1, 2, 4, 7, 8, 11, 13, 14];

/// A square surface: one chunk of `root` small rects under a `cells` × `cells`
/// grid with a chunk per cell.
struct Grid {
    side: u32,
    root: usize,
    cells: u32,
    cell: Cell,
    /// Whether each cell is a boundary of its own, not a chunk of the root's.
    nested: bool,
}

/// What a cell of a [`Grid`] draws.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cell {
    /// Two opaque rects.
    Flat,
    /// A rounded card: its fill, its border, a translucent disc and two bars.
    Card,
}

impl Cell {
    fn commands(self) -> f64 {
        match self {
            Self::Flat => 2.0,
            Self::Card => 5.0,
        }
    }

    fn draw(self, canvas: &mut Canvas, bounds: Rect<f64>) {
        let (x, y, side) = (bounds.left(), bounds.top(), bounds.width());
        let inset = Rect::from_xywh(x + 1.0, y + 1.0, side - 2.0, side - 2.0);
        match self {
            Self::Flat => {
                canvas.draw_rect(bounds, &Paint::fill(Color::RED));
                canvas.draw_rect(inset, &Paint::fill(Color::GREEN));
            }
            Self::Card => {
                let card = RRect::from_rect_circular(inset, side / 8.0);
                canvas.draw_rrect(card, &Paint::fill(Color::WHITE));
                canvas.draw_rrect(card, &Paint::stroke(Color::BLUE, 1.0));
                canvas.draw_circle(
                    Point::new(x + side / 4.0, y + side / 4.0),
                    side / 8.0,
                    &Paint::fill(Color::rgba(200, 40, 40, 160)),
                );
                for bar in [0.5, 0.7] {
                    canvas.draw_rrect(
                        RRect::from_rect_circular(
                            Rect::from_xywh(
                                x + side / 8.0,
                                y + side * bar,
                                side * 0.75,
                                side / 10.0,
                            ),
                            side / 20.0,
                        ),
                        &Paint::fill(Color::rgba(30, 30, 30, 200)),
                    );
                }
            }
        }
    }
}

impl Grid {
    fn scene(&self) -> Scene {
        let side = f64::from(self.side);
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root_node = writer.current().root();
        let mut content = BoundaryContent::builder();
        let chunk = |canvas: Canvas, index: usize, writer: &mut SceneWriter<'_>| {
            let version = writer.next_content_version().expect("a content version");
            Arc::new(Chunk::new(
                RenderId::new(index + 2),
                0,
                version,
                canvas.finish(),
            ))
        };
        if self.root > 0 {
            let mut canvas = Canvas::new();
            let step = side / (self.root as f64).sqrt();
            let across = (side / step) as usize;
            for index in 0..self.root {
                let (x, y) = (
                    (index % across) as f64 * step,
                    (index / across) as f64 * step,
                );
                canvas.draw_rect(Rect::from_xywh(x, y, 4.0, 4.0), &Paint::fill(Color::BLUE));
            }
            content.chunk(chunk(canvas, 0, &mut writer));
        }
        let cell = side / f64::from(self.cells.max(1));
        for index in 0..self.cells * self.cells {
            let (x, y) = (
                f64::from(index % self.cells) * cell,
                f64::from(index / self.cells) * cell,
            );
            let mut canvas = Canvas::new();
            self.cell
                .draw(&mut canvas, Rect::from_xywh(x, y, cell, cell));
            let chunk = chunk(canvas, index as usize + 1, &mut writer);
            if self.nested {
                let node = writer.mint_node();
                let mut own = BoundaryContent::builder();
                own.chunk(chunk);
                writer.push(SceneOp::Publish {
                    node,
                    content: Arc::new(own.finish()),
                });
                content.slot(node);
            } else {
                content.chunk(chunk);
            }
        }
        writer.push(SceneOp::Publish {
            node: root_node,
            content: Arc::new(content.finish()),
        });
        owner
            .apply(SurfaceKey {
                size: (self.side, self.side),
                generation: flui_foundation::SurfaceGeneration::ZERO,
            })
            .expect("the scene applies");
        Scene::from_version(owner.current().clone())
    }

    /// The commands of `chunks` chunks replayed over `passes` passes.
    fn commands(&self, chunks: u64, passes: usize) -> f64 {
        let roots = if self.root > 0 { passes as f64 } else { 0.0 };
        roots * self.root as f64 + (chunks as f64 - roots) * self.cell.commands()
    }
}

struct Case {
    name: String,
    damage: DamageRegion,
    forced: bool,
    /// The pixels of the damage's rects together and of their bounding box.
    areas: (u64, u64),
    /// Chunks replayed, as the engine counted them.
    chunks: u64,
    cpu: Vec<f64>,
    gpu: Vec<f64>,
    passes: usize,
}

impl Case {
    /// Commands and chunks replayed, pixels redrawn, passes.
    fn features(&self, grid: &Grid) -> [f64; 4] {
        let (rects, bounds) = self.areas;
        let pixels = if self.passes == 1 { bounds } else { rects };
        [
            grid.commands(self.chunks, self.passes),
            self.chunks as f64,
            pixels as f64,
            self.passes as f64,
        ]
    }
}

fn rect([l, t, r, b]: [u32; 4]) -> DamageRect {
    DamageRect::try_enclosing(
        Rect::from_ltrb(f64::from(l), f64::from(t), f64::from(r), f64::from(b)),
        (8192, 8192),
    )
    .expect("finite")
    .expect("on the surface")
}

fn region(rects: &[[u32; 4]]) -> Region {
    let mut region = Region::new(rect(rects[0]));
    for &next in &rects[1..] {
        region.insert(rect(next));
    }
    region
}

fn median(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return f64::NAN;
    }
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

/// Least squares of `y = x · beta` with an intercept, by the normal equations.
fn fit(rows: &[([f64; 4], f64)]) -> [f64; 5] {
    let mut a = [[0.0_f64; 6]; 5];
    for (x, y) in rows {
        let row = [x[0], x[1], x[2], x[3], 1.0];
        let weight = 1.0 / (y * y).max(1.0);
        for i in 0..5 {
            for j in 0..5 {
                a[i][j] += weight * row[i] * row[j];
            }
            a[i][5] += weight * row[i] * y;
        }
    }
    for i in 0..5 {
        let pivot = (i..5)
            .max_by(|&p, &q| a[p][i].abs().total_cmp(&a[q][i].abs()))
            .expect("rows");
        a.swap(i, pivot);
        for j in 0..5 {
            if j != i {
                let factor = a[j][i] / a[i][i];
                for k in i..6 {
                    a[j][k] -= factor * a[i][k];
                }
            }
        }
    }
    std::array::from_fn(|i| a[i][5] / a[i][i])
}

fn main() {
    let renderer = pollster::block_on(HeadlessRenderer::try_new()).expect("a GPU adapter");
    let info = renderer.adapter_info();
    println!(
        "adapter: {} / {:?} / {}",
        info.name, info.backend, info.driver_info
    );

    let grids = [
        Grid {
            side: 1200,
            root: 0,
            cells: 60,
            cell: Cell::Flat,
            nested: false,
        },
        Grid {
            side: 1200,
            root: 0,
            cells: 10,
            cell: Cell::Flat,
            nested: false,
        },
        Grid {
            side: 1200,
            root: 2_000,
            cells: 0,
            cell: Cell::Flat,
            nested: false,
        },
        Grid {
            side: 1200,
            root: 20_000,
            cells: 0,
            cell: Cell::Flat,
            nested: false,
        },
        Grid {
            side: 2160,
            root: 0,
            cells: 60,
            cell: Cell::Flat,
            nested: false,
        },
        Grid {
            side: 2160,
            root: 300,
            cells: 10,
            cell: Cell::Flat,
            nested: false,
        },
        Grid {
            side: 1600,
            root: 0,
            cells: 24,
            cell: Cell::Card,
            nested: false,
        },
        Grid {
            side: 1400,
            root: 5_000,
            cells: 40,
            cell: Cell::Card,
            nested: false,
        },
        Grid {
            side: 1080,
            root: 1_000,
            cells: 12,
            cell: Cell::Card,
            nested: false,
        },
        Grid {
            side: 1200,
            root: 0,
            cells: 60,
            cell: Cell::Flat,
            nested: true,
        },
    ];
    let mut fitted = Vec::new();
    for grid in &grids {
        let scene = grid.scene();
        let s = grid.side;
        let q = s / 40;
        let eight_spread: Vec<[u32; 4]> = (0..8)
            .map(|i| {
                let (x, y) = (q + (s / 4) * (i % 4), if i < 4 { q } else { s - 3 * q });
                [x, y, x + q, y + q]
            })
            .collect();
        let eight_packed: Vec<[u32; 4]> = (0..8)
            .map(|i| {
                let (x, y) = (
                    s / 3 + 2 * q * (i % 4),
                    s / 3 + if i < 4 { 0 } else { 2 * q },
                );
                [x, y, x + q, y + q]
            })
            .collect();
        let shapes = [
            (
                "two far cells",
                vec![[q, q, 2 * q, 2 * q], [s - 2 * q, s - 2 * q, s - q, s - q]],
            ),
            (
                "two near cells",
                vec![[q, q, 2 * q, 2 * q], [3 * q, q, 4 * q, 2 * q]],
            ),
            ("two half panels", vec![[0, 0, s / 3, s], [s / 2, 0, s, s]]),
            ("eight spread", eight_spread),
            ("eight packed", eight_packed),
        ];
        let mut cases = Vec::new();
        for (name, rects) in &shapes {
            let whole = region(rects);
            assert_eq!(whole.rects().len(), rects.len(), "{name} stays apart");
            for (shape, damage, forced) in [
                ("rects", DamageRegion::Region(whole), true),
                (
                    "box",
                    DamageRegion::Region(Region::new(whole.bounds())),
                    true,
                ),
                ("planner", DamageRegion::Region(whole), false),
            ] {
                cases.push(Case {
                    name: format!("{name}: {shape}"),
                    damage,
                    forced,
                    areas: (whole.area(), whole.bounds().area()),
                    chunks: 0,
                    cpu: Vec::new(),
                    gpu: Vec::new(),
                    passes: 0,
                });
            }
        }
        measure(&renderer, grid, &scene, &mut cases);
        report(grid, &mut cases, &mut fitted);
    }
    print_fit(&fitted);
}

fn measure(renderer: &HeadlessRenderer, grid: &Grid, scene: &Scene, cases: &mut [Case]) {
    let mut slot = ScriptedWindowSlot::srgb8(renderer, (grid.side, grid.side)).expect("a slot");
    // The slot numbers its frames from 1, the first frame.
    let mut epoch = 1_u64;
    let mut timed = false;
    slot.render(scene, DamageRegion::Full(FullReason::FirstFrame))
        .expect("first frame");
    for round in 0..WARM + ROUNDS {
        // Each round steps through the cases by another stride, so no case always
        // follows the same one and pays for the caches it left cold.
        let stride = STRIDES[round % STRIDES.len()];
        for step in 0..cases.len() {
            let at = step * stride % cases.len();
            let case = &mut cases[at];
            slot.pin_region_to_rects(case.forced);
            let start = Instant::now();
            slot.render(scene, case.damage).expect("a region frame");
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
                case.cpu.push(cpu);
                case.passes = counters.region_passes as usize;
                case.chunks = counters.chunks_recorded + counters.recording_cache_hits;
                if let Some(time) = gpu {
                    case.gpu.push(time.gpu.as_secs_f64() * 1e6);
                }
            }
        }
    }
}

/// A forced case's features, CPU time and GPU time.
type Fitted = ([f64; 4], f64, f64);

fn report(grid: &Grid, cases: &mut [Case], fitted: &mut Vec<Fitted>) {
    let kind = match (grid.cell, grid.nested) {
        (Cell::Card, _) => "card",
        (Cell::Flat, true) => "nested",
        (Cell::Flat, false) => "flat",
    };
    println!(
        "\n== {}², root chunk {}, {}x{} {kind} cells",
        grid.side, grid.root, grid.cells, grid.cells
    );
    println!(
        "{:<26}{:>9}{:>8}{:>11}{:>7}{:>10}{:>10}{:>10}{:>6}",
        "case", "commands", "chunks", "pixels", "passes", "cpu us", "gpu us", "sum us", "n"
    );
    // Each damage is three cases: the rects, the box and the planner's choice.
    for damage in cases.as_chunks_mut::<3>().0 {
        let mut cheaper = f64::INFINITY;
        for case in damage {
            let (cpu, gpu) = (median(&mut case.cpu), median(&mut case.gpu));
            let sum = cpu + gpu;
            let features = case.features(grid);
            print!(
                "{:<26}{:>9}{:>8}{:>11}{:>7}{cpu:>10.1}{gpu:>10.1}{sum:>10.1}{:>6}",
                case.name,
                features[0],
                features[1],
                features[2],
                case.passes,
                case.gpu.len()
            );
            if case.forced {
                println!();
                cheaper = cheaper.min(sum);
                if grid.cell == Cell::Flat && !grid.nested {
                    fitted.push((features, cpu, gpu));
                }
            } else {
                println!("  x{:.2}", sum / cheaper);
            }
        }
    }
}

fn print_fit(fitted: &[Fitted]) {
    println!();
    let print = |label: &str, time: fn(f64, f64) -> f64| {
        let rows: Vec<_> = fitted.iter().map(|&(x, c, g)| (x, time(c, g))).collect();
        let [command, chunk, pixel, pass, base] = fit(&rows);
        println!(
            "{label}: command {command:.5} us, chunk {chunk:.4} us, pixel {pixel:.7} us, \
             pass {pass:.2} us, base {base:.1} us; in commands: chunk {:.1}, pixel {:.4}, pass {:.0}",
            chunk / command,
            pixel / command,
            pass / command
        );
    };
    print("cpu", |cpu, _| cpu);
    print("gpu", |_, gpu| gpu);
    print("sum", |cpu, gpu| cpu + gpu);
}
