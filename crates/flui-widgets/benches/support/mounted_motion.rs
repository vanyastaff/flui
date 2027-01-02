//! Shared mounted-frame fixture for timing and allocation observations.
//! Scene inspection and frame telemetry allocate; keep them outside measurement.

use std::time::Duration;

use flui_animation::{Curve, Linear, SharedCurve, curves};
use flui_foundation::geometry::{Matrix4, Rect};
use flui_layer::Layer;
use flui_painting::{DrawOp, styling::Color};
use flui_testing::fixture::SharedSignal;
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_view::{View, ViewExt};
use flui_widgets::prelude::*;
use flui_widgets::{
    AnimatedContainer, AnimatedOpacity, ScrollController, ScrollView, SingleChildScrollView,
};

pub(super) const FRAME: Duration = Duration::from_millis(17);
pub(super) const RUN: Duration = Duration::from_secs(2);
pub(super) const BATCH: u64 = 32;

#[derive(Clone, Copy, Debug)]
pub(super) enum Workload {
    Color,
    Opacity,
    ColorAndOpacity,
    FractionalAlpha,
}

impl Workload {
    fn changes_color(self) -> bool {
        !matches!(self, Self::Opacity)
    }

    fn changes_opacity(self) -> bool {
        matches!(self, Self::Opacity | Self::ColorAndOpacity)
    }

    fn color(self, target: bool) -> Color {
        if matches!(self, Self::FractionalAlpha) {
            Color::from_rgba_f32_array([1.0, 0.0, 0.0, if target { 0.0018 } else { 0.001 }])
        } else if target {
            Color::RED
        } else {
            Color::BLUE
        }
    }
}

/// [`Linear`] that no motion track states: the colour and the fade stay animations, a frame of the tree at each
/// refresh, as this bench measures it.
#[derive(Debug)]
struct Untold;

impl Curve for Untold {
    fn transform(&self, t: f64) -> f64 {
        Linear.transform(t)
    }
}

#[derive(Clone, StatefulView)]
struct Population {
    count: usize,
    workload: Workload,
    target: SharedSignal<bool>,
}

struct PopulationState {
    target: Signal<bool>,
}

impl StatefulView for Population {
    type State = PopulationState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        PopulationState {
            target: self.target.bind(ctx),
        }
    }
}

/// Fixture populations are at most 1000, so both indices fit exactly in f64.
#[expect(
    clippy::cast_precision_loss,
    reason = "bounded visible fixture indices"
)]
fn cell_bounds(index: usize) -> Rect {
    Rect::from_ltwh(
        (index % 40) as f64 * 12.0,
        (index / 40) as f64 * 12.0,
        10.0,
        10.0,
    )
}

impl ViewState<Population> for PopulationState {
    fn build(&self, view: &Population, ctx: &dyn BuildContext) -> impl IntoView {
        let target = self.target.get(ctx);
        let children = (0..view.count)
            .map(|index| {
                let cell = if view.workload.changes_color() {
                    AnimatedContainer::new()
                        .child(SizedBox::square(10.0))
                        .color(view.workload.color(target))
                        .duration(RUN)
                        .curve(Untold)
                        .boxed()
                } else {
                    ColoredBox::new(Color::BLUE)
                        .child(SizedBox::square(10.0))
                        .boxed()
                };
                let cell = if view.workload.changes_opacity() {
                    AnimatedOpacity::new(if target { 0.85 } else { 0.25 })
                        .child(cell)
                        .duration(RUN)
                        .curve(Untold)
                        .boxed()
                } else {
                    cell
                };
                let bounds = cell_bounds(index);
                Positioned::new(
                    Semantics::new()
                        .container(true)
                        .label(format!("Cell {index}"))
                        .child(cell),
                )
                .left(bounds.min.x)
                .top(bounds.min.y)
                .width(10.0)
                .height(10.0)
                .boxed()
            })
            .collect::<Vec<_>>();
        Stack::new(children)
    }
}

#[derive(Debug)]
pub(super) struct CellSample {
    bounds: Rect,
    color: [f32; 4],
    opacity: f64,
}

/// What the tree and the pipeline did over some frames.
#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct FrameWork {
    pub(super) submitted: u64,
    pub(super) builds: usize,
    pub(super) layout_roots: u64,
}

impl FrameWork {
    /// Run one frame of `host` and count what it did. The reading itself asks the heap: an
    /// allocation or timing window runs `host.pump` alone.
    pub(super) fn of_next_frame(host: &mut HeadlessHost) -> Self {
        let submits = host.sink().submits();
        let report = host.pump_reported(FRAME);
        Self {
            submitted: host.sink().submits() - submits,
            builds: report.build.elements_built,
            layout_roots: report.pipeline.layout_roots,
        }
    }

    pub(super) fn add(&mut self, other: Self) {
        self.submitted += other.submitted;
        self.builds += other.builds;
        self.layout_roots += other.layout_roots;
    }
}

/// A window of 800 by 600 that shows `root` and collects semantics, its first frames presented.
fn mounted(root: &(impl View + Clone)) -> HeadlessHost {
    let mut host = HeadlessHost::new(HeadlessWindow::new(800, 600));
    host.attach(root).expect("a fresh window takes a root");
    host.enable_semantics();
    for _ in 0..2 {
        let _outcome = host.pump(FRAME);
    }
    host
}

pub(super) struct MountedMotion {
    pub(super) host: HeadlessHost,
    target: SharedSignal<bool>,
}

impl MountedMotion {
    pub(super) fn new(count: usize, workload: Workload) -> Self {
        assert!((1..=1000).contains(&count));
        let target = SharedSignal::new(false);
        let host = mounted(&Population {
            count,
            workload,
            target: target.clone(),
        });
        Self { host, target }
    }

    /// The author's update, which the next frame admits.
    pub(super) fn flip_target(&self) {
        self.target.update(|target| *target = !*target);
    }

    /// Author update plus its admission frame. A newly admitted generation can
    /// establish its time origin on the following frame; steady setup primes it.
    pub(super) fn retarget(&mut self) {
        self.flip_target();
        let _outcome = self.host.pump(FRAME);
    }

    /// Identical fresh interior runs: settle old motion, admit the next target,
    /// establish its origin, then advance 400 ms before measuring 32 x 17 ms.
    /// Setup and completion belong outside the steady-frame interval.
    pub(super) fn prepare_active(&mut self) {
        self.finish_run();
        self.retarget();
        let _outcome = self.host.pump(FRAME);
        let _outcome = self.host.pump(Duration::from_millis(400));
    }

    /// Jump past the end of the run under way, in one frame.
    pub(super) fn finish_run(&mut self) {
        let _outcome = self.host.pump(RUN + Duration::from_secs(1));
    }

    /// Fixture transforms are translations. Apply picture and ancestor offsets
    /// to inspect actual committed screen bounds, rather than authored positions.
    pub(super) fn scene(&self) -> Vec<CellSample> {
        painted_cells(&self.host)
    }
}

fn painted_cells(host: &HeadlessHost) -> Vec<CellSample> {
    let tree = host.sink().layer_tree().expect("submitted scene");
    let mut cells = Vec::new();
    for (id, node) in tree.iter() {
        let Layer::Picture(picture) = node.layer() else {
            continue;
        };
        for command in picture.picture() {
            let DrawOp::Rect { rect, paint } = &command.op else {
                continue;
            };
            if rect.width() != 10.0 || rect.height() != 10.0 {
                continue;
            }
            let mut bounds = command.transform.transform_rect(rect);
            let mut opacity = 1.0;
            let mut parent = tree.parent(id);
            while let Some(id) = parent {
                let layer = tree.layer(id).expect("live scene ancestor");
                let transform = match layer {
                    Layer::Offset(offset) => Some(Matrix4::translation(
                        offset.offset().dx,
                        offset.offset().dy,
                        0.0,
                    )),
                    Layer::Transform(transform) => Some(transform.transform()),
                    Layer::Opacity(layer) => {
                        opacity *= layer.alpha();
                        Some(Matrix4::translation(
                            layer.offset().dx,
                            layer.offset().dy,
                            0.0,
                        ))
                    }
                    _ => None,
                };
                if let Some(transform) = transform {
                    bounds = transform.transform_rect(&bounds);
                }
                parent = tree.parent(id);
            }
            cells.push(CellSample {
                bounds,
                color: paint.color.to_rgba_f32_array(),
                opacity,
            });
        }
    }
    cells.sort_by(|a, b| {
        a.bounds
            .min
            .y
            .total_cmp(&b.bounds.min.y)
            .then(a.bounds.min.x.total_cmp(&b.bounds.min.x))
    });
    cells
}

/// Real controller commands, cancellation hook and viewport publication.
/// A marker stays visible throughout the measured 20%..47.2% scroll interval.
pub(super) struct MountedScroll {
    pub(super) host: HeadlessHost,
    controller: ScrollController,
}

impl MountedScroll {
    pub(super) fn new() -> Self {
        let controller = ScrollController::new();
        let marker = Positioned::new(
            Semantics::new()
                .container(true)
                .label("Scroll marker")
                .child(ColoredBox::new(Color::RED).child(SizedBox::square(10.0))),
        )
        .left(0.0)
        .top(500.0)
        .width(10.0)
        .height(10.0);
        let host = mounted(
            &SingleChildScrollView::new()
                .controller(controller.clone())
                .child(SizedBox::new(800.0, 5000.0).child(Stack::new(vec![marker.boxed()]))),
        );
        Self { host, controller }
    }

    pub(super) fn prepare_active(&mut self) {
        self.controller.jump_to(0.0).expect("no build is running");
        let _outcome = self.host.pump(FRAME);
        self.animate();
        let _outcome = self.host.pump(FRAME);
        let _outcome = self.host.pump(Duration::from_millis(400));
    }

    pub(super) fn pixels(&self) -> f64 {
        self.controller.pixels()
    }

    pub(super) fn animate(&mut self) {
        self.controller
            .animate_to(1000.0, RUN, SharedCurve::new(curves::LINEAR))
            .expect("no build is running");
        let _outcome = self.host.pump(FRAME);
    }

    pub(super) fn interrupt(&mut self) {
        self.controller
            .jump_to(self.pixels())
            .expect("no build is running");
        let _outcome = self.host.pump(FRAME);
    }

    pub(super) fn assert_marker(&self) {
        let cells = painted_cells(&self.host);
        assert_eq!(cells.len(), 1, "one painted scroll marker");
        // A scroll position is drawn on a whole pixel (ADR-0425).
        let expected = Rect::from_ltwh(0.0, 500.0 - self.pixels().round(), 10.0, 10.0);
        assert_eq!(
            cells[0].bounds, expected,
            "controller position reaches committed paint"
        );
        assert_eq!(cells[0].color, Color::RED.to_rgba_f32_array());
        assert!(
            expected.min.y >= 0.0 && expected.max.y <= 600.0,
            "marker is visible"
        );
    }
}

pub(super) fn verify_scroll() {
    let mut scroll = MountedScroll::new();
    let mut submitted = 0;
    for _ in 0..3 {
        scroll.prepare_active();
        scroll.assert_marker();
        for _ in 0..BATCH {
            let pixels = scroll.pixels();
            let work = FrameWork::of_next_frame(&mut scroll.host);
            assert!(scroll.pixels() > pixels, "active scroll advances");
            assert_eq!(work.submitted, 1, "every active frame submits a scene");
            submitted += work.submitted;
            scroll.assert_marker();
        }
    }
    scroll.prepare_active();
    let before = scroll.pixels();
    scroll.animate();
    assert_eq!(
        scroll.pixels(),
        before,
        "admission preserves the accepted position"
    );
    for _ in 0..3 {
        let _outcome = scroll.host.pump(FRAME);
    }
    assert!(
        scroll.pixels() > before,
        "replacement animate command progresses"
    );
    scroll.assert_marker();
    scroll.prepare_active();
    let stopped = scroll.pixels();
    scroll.interrupt();
    scroll.assert_marker();
    let mut idle = FrameWork::default();
    for _ in 0..8 {
        idle.add(FrameWork::of_next_frame(&mut scroll.host));
        assert_eq!(
            scroll.pixels(),
            stopped,
            "equal-position jump cancels the actual run"
        );
        scroll.assert_marker();
    }
    assert_eq!(
        idle,
        FrameWork::default(),
        "a cancelled run asks for nothing"
    );
    scroll.prepare_active();
    let before = scroll.pixels();
    let _outcome = scroll.host.pump(FRAME);
    assert!(
        scroll.pixels() > before,
        "new command recovers after cancellation"
    );
    scroll.assert_marker();
    println!(
        "Scroll: active96 submitted={submitted}; equal-position cancellation idle8 has no paint/build/layout; next command advances"
    );
}

pub(super) fn assert_population(cells: &[CellSample], count: usize) {
    assert_eq!(cells.len(), count, "exact visible painted population");
    for (index, cell) in cells.iter().enumerate() {
        assert_eq!(
            cell.bounds,
            cell_bounds(index),
            "cell {index} screen geometry"
        );
        assert!(cell.color.iter().all(|value| value.is_finite()));
        assert!(cell.opacity.is_finite() && cell.opacity > 0.0 && cell.opacity <= 1.0);
    }
}

pub(super) fn assert_progress(before: &[CellSample], after: &[CellSample], workload: Workload) {
    assert_eq!(before.len(), after.len());
    for (index, (before, after)) in before.iter().zip(after).enumerate() {
        if workload.changes_color() {
            assert_ne!(before.color, after.color, "cell {index} color must advance");
        }
        if workload.changes_opacity() {
            assert_ne!(
                before.opacity, after.opacity,
                "cell {index} opacity must advance"
            );
        }
        if matches!(workload, Workload::FractionalAlpha) {
            assert!(
                after.color[3] > 0.0 && after.color[3] < 0.0019,
                "fractional control stays in the alpha byte-zero interval"
            );
        }
    }
}
