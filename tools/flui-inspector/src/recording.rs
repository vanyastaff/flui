//! A trace as the player holds it: its steps in words, and the window as each of them met it and left
//! it.

use std::ops::RangeInclusive;
use std::path::Path;
use std::time::Duration;

use flui::painting::paint::Image as PixelImage;
use flui_driver::pixels::Image as Pixels;
use flui_driver::protocol::geometry::LogicalSize;
use flui_driver::protocol::tree::{ElementId, ElementRef, Node, Tree as Snapshot, WindowId};
use flui_driver::trace::{Difference, Trace, WindowEvidence};
use rustc_hash::FxHashMap;

use crate::facts::Property;
use crate::facts::step::{answer, cut};
use crate::subject::Scene;
use crate::tree::{Refusal, Stage, Tree};

/// The trace of a driver session, opened to be looked at with [`Player`](crate::Player).
#[derive(Debug)]
pub struct Recording {
    trace: Trace,
    steps: Vec<Step>,
    /// How many of them did not do what they were sent for.
    failed: usize,
    /// Whether it has a picture of any moment.
    has_pictures: bool,
}

/// A command of the trace and what it came to.
#[derive(Debug)]
pub(crate) struct Step {
    /// Its number in the trace.
    pub(crate) seq: u64,
    /// When it was sent, from the trace's start.
    pub(crate) at: Duration,
    /// How long it took to answer; none where the trace ends before it did.
    pub(crate) took: Option<Duration>,
    /// What it was.
    pub(crate) words: String,
    /// Why it did not do what it was sent for.
    pub(crate) failure: Option<String>,
    /// Whether it read the app and did no more.
    pub(crate) only_reads: bool,
    /// The element it was about.
    pub(crate) element: Option<ElementRef>,
    /// What the app answered.
    pub(crate) answer: Vec<Property>,
    before: Option<WindowEvidence>,
    after: Option<WindowEvidence>,
}

impl Step {
    /// The window as the trace shows it on `side` of the step.
    fn window_evidence(&self, side: Side) -> Option<&WindowEvidence> {
        match side {
            Side::Before => self.before.as_ref(),
            Side::After => self.after.as_ref(),
        }
    }

    /// The sides of it that there is something to see of, or else the one before it: every step can
    /// be gone to.
    pub(crate) fn sides(&self) -> impl DoubleEndedIterator<Item = Side> + use<> {
        let after = self.after.as_ref().map(|_| Side::After);
        let before = (self.before.is_some() || after.is_none()).then_some(Side::Before);
        [before, after].into_iter().flatten()
    }
}

/// Which of the two looks at a window around a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Side {
    /// As the command was sent.
    Before,
    /// Once it had come to something.
    After,
}

impl Side {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Before => "Before",
            Self::After => "After",
        }
    }
}

/// Where a person is in the trace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Place {
    /// Which of the steps, counted from none.
    pub(crate) step: usize,
    pub(crate) side: Side,
}

/// The window at one place of the trace.
#[derive(Debug)]
pub(crate) struct Moment {
    pub(crate) place: Place,
    /// The window that is shown, where the trace has it.
    pub(crate) window: Option<WindowId>,
    /// None where the trace does not say what the window showed.
    pub(crate) scene: Option<Scene>,
    /// What each element of the window said about itself; none where the trace does not say which
    /// there were.
    pub(crate) nodes: Option<FxHashMap<ElementId, Node>>,
    /// What the step changed, where the trace holds both sides of it.
    pub(crate) difference: Option<Difference>,
    /// What of it does not read: a trace is a directory, which a copy may lack files of.
    pub(crate) unread: Vec<String>,
}

impl Recording {
    /// The trace in the directory `dir`.
    ///
    /// # Errors
    ///
    /// As [`Trace::open`].
    pub fn open(dir: impl AsRef<Path>) -> flui_driver::Result<Self> {
        let trace = Trace::open(dir.as_ref())?;
        let steps = trace.steps();
        let steps = steps.iter().map(|step| Step {
            seq: step.command.seq,
            at: Duration::from_millis(step.command.t_ms),
            took: step.took(),
            words: cut(trace.in_words(step.command)),
            failure: step.failure().map(cut),
            only_reads: step.only_reads(),
            element: trace.element_of(step),
            answer: step
                .result
                .and_then(|result| result.ok.as_ref())
                .map_or_default(answer),
            before: step.before.cloned(),
            after: step.after().cloned(),
        });
        let steps: Vec<Step> = steps.collect();
        let failed = steps.iter().filter(|step| step.failure.is_some()).count();
        let has_picture = |step: &Step| {
            let mut window_evidences = [&step.before, &step.after].into_iter().flatten();
            window_evidences.any(|window_evidence| window_evidence.picture.is_some())
        };
        let has_pictures = steps.iter().any(has_picture);
        Ok(Self {
            trace,
            steps,
            failed,
            has_pictures,
        })
    }

    /// The app, as it introduced itself, or else the name of the trace's directory.
    #[must_use]
    pub fn name(&self) -> String {
        if let Some(app) = &self.trace.header().target.app {
            return app.clone();
        }
        let dir = self.trace.dir();
        let name = dir.file_name().unwrap_or(dir.as_os_str());
        name.display().to_string()
    }

    /// The trace itself.
    pub(crate) const fn trace(&self) -> &Trace {
        &self.trace
    }

    pub(crate) fn steps(&self) -> &[Step] {
        &self.steps
    }

    /// How many of the steps failed.
    pub(crate) const fn failed(&self) -> usize {
        self.failed
    }

    /// The place at `step` on `side`, or on its other one where the trace holds that one alone.
    pub(crate) fn place(&self, step: usize, side: Side) -> Place {
        let sides = || self.steps.get(step).into_iter().flat_map(Step::sides);
        let has_side = sides().any(|has| has == side);
        let other = sides().next().filter(|_| !has_side);
        Place {
            step,
            side: other.unwrap_or(side),
        }
    }

    /// The window at `place`, read from the trace's files; none past the last step.
    pub(crate) fn moment(&self, place: Place) -> Option<Moment> {
        let step = self.steps.get(place.step)?;
        let mut unread = Vec::new();
        let mut tree = |window_evidence: Option<&WindowEvidence>| -> Option<Snapshot> {
            self.trace.tree(window_evidence?).unwrap_or_else(|why| {
                unread.push(cut(why.to_string()));
                None
            })
        };
        let (before, after) = (
            tree(step.window_evidence(Side::Before)),
            tree(step.window_evidence(Side::After)),
        );
        let was = step.window_evidence(Side::Before).zip(before.as_ref());
        let is = step.window_evidence(Side::After).zip(after.as_ref());
        let difference = was
            .zip(is)
            .and_then(|(was, is)| Difference::between(was, is));
        let elements = match place.side {
            Side::Before => before,
            Side::After => after,
        };
        let nodes = elements.as_ref().map(|tree| {
            let nodes = tree.nodes.iter();
            nodes.map(|node| (node.id, node.node().clone())).collect()
        });
        let scene = step.window_evidence(place.side).map(|window_evidence| {
            let picture = match self.trace.picture(window_evidence) {
                Ok(Some(picture)) => Ok(picture),
                Ok(None) if self.has_pictures => Err("the trace holds none of it here".to_owned()),
                Ok(None) => {
                    Err("the trace holds none. Record it with --keep-captures to see one".into())
                }
                Err(why) => {
                    unread.push(cut(why.to_string()));
                    Err("it does not read".into())
                }
            };
            self.scene(window_evidence.window, elements, picture)
        });
        Some(Moment {
            place,
            window: step
                .window_evidence(place.side)
                .map(|window_evidence| window_evidence.window),
            scene,
            nodes,
            difference,
            unread,
        })
    }

    /// `window` with its `elements` and its `picture`, or why there is none.
    fn scene(
        &self,
        window: WindowId,
        elements: Option<Snapshot>,
        picture: Result<Pixels, String>,
    ) -> Scene {
        let stage = Stage { run: None, window };
        let main = self.trace.header().window;
        // Another window of the app is most often on the same display.
        let scale = main.map(|main| main.scale);
        let scale = scale.filter(|scale| SCALES.contains(scale)).unwrap_or(1.0);
        let in_window =
            |(width, height)| LogicalSize::new(f64::from(width) / scale, f64::from(height) / scale);
        // The elements are where they are in the window itself, whatever size its picture has.
        let root = elements.as_ref().and_then(|tree| tree.nodes.iter().next());
        let root = root.and_then(|root| root.surface_rect);
        let root = root.map(|root| (root.width, root.height));
        let pixels = picture.as_ref().ok();
        let pixels = pixels.map(|pixels| (pixels.width(), pixels.height()));
        let main = main.map(|main| LogicalSize::new(main.width, main.height));
        let size = [root.map(in_window), pixels.map(in_window), main]
            .into_iter()
            .flatten()
            .find(|size| is_length(size.width) && is_length(size.height))
            .unwrap_or_default();
        let picture = picture.and_then(|pixels| {
            let (width, height) = (pixels.width(), pixels.height());
            PixelImage::try_from_rgba8(width, height, pixels.into_rgba())
                .map_err(|error| error.to_string())
        });
        let tree = match elements {
            Some(elements) => Tree::recorded(stage, elements, size, scale),
            None => Tree::empty(stage),
        };
        let picture = picture.map_err(|why| Refusal {
            why: why.into(),
            cure: None,
        });
        Scene::recorded(size, tree, picture)
    }
}

/// The pixels a display may have for a logical one, far past any there is. A trace may say anything,
/// and one of another scale is read as if it said none.
const SCALES: RangeInclusive<f64> = 0.1..=100.0;

/// Whether something can be as long as `length`.
fn is_length(length: f64) -> bool {
    length.is_finite() && length > 0.0
}
