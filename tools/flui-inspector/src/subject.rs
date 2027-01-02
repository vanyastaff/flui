//! The app that is looked into, as the thread that reads it holds it: one connection, moved into
//! each reading and back.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use flui::painting::paint::Image as PixelImage;
use flui_driver::protocol::error::Retry;
use flui_driver::protocol::events::{
    Event, EventFilter, EventName, GapEvent, SubscribeParams, Subscription,
};
use flui_driver::protocol::geometry::LogicalSize;
use flui_driver::protocol::inspect::{InspectHandle, InspectLevel, InspectParams, InspectReading};
use flui_driver::protocol::method::{
    AppTrail, EventsSubscribe, EventsUnsubscribe, InspectLayerTree, InspectRenderTree,
    InspectWidgetTree, Method, PerfStart, PerfStop, RecordingStart, RecordingStop,
    WindowScreenshot,
};
use flui_driver::protocol::perf::PerfStartParams;
use flui_driver::protocol::record::{RecordParams, RecordStopParams, RecordingNumber};
use flui_driver::protocol::session::WindowParams;
use flui_driver::protocol::trail::{TrailEntry, TrailParams};
use flui_driver::protocol::tree::{ReadQuery, TreeRevision, WindowId};
use flui_driver::protocol::window::ScreenshotParams;
use flui_driver::time_line::TimeLine;
use flui_driver::{Driver, Endpoint, Error};
use tokio::sync::{mpsc, watch};

use crate::facts::{Facts, Property, announced, properties};
use crate::timeline::{ChosenFrame, Timeline};
use crate::tree::{Cure, Forest, Handle, Pick, Refusal, Stage, Tree, TreeKind};
use crate::work::{Sheet, Take};

/// How long the app has for an answer.
const ANSWER: Duration = Duration::from_secs(10);

/// How many inputs and frames the app may tell between two readings of a time line: what comes past
/// them is not on it.
const TOLD: usize = 8192;

/// How long the app has to show the frame its layers are read from. A window that is covered shows
/// none, and the rest of it is worth the look.
const FRAME: Duration = Duration::from_secs(2);

/// What is looked at, which says what is read of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Sight {
    /// The window; the app's first when it has not this one.
    pub(crate) window: Option<Stage>,
    /// The tree that is listed.
    pub(crate) tree: TreeKind,
}

/// A window of the app as one reading found it.
#[derive(Debug, Clone)]
pub(crate) struct Scene {
    /// The app's windows, the oldest first.
    pub(crate) windows: Vec<WindowId>,
    /// The size of the one that was read.
    pub(crate) size: LogicalSize,
    /// Its trees.
    pub(crate) forest: Forest,
    /// What each layer says about itself, in the order of their tree; empty where the layers were
    /// not read. A layer is not asked again when it is selected: the app shows a frame for it.
    layers: Arc<Vec<Vec<Property>>>,
    /// Its picture, or why the app gave none.
    pub(crate) picture: Result<PixelImage, Refusal>,
}

impl Scene {
    /// The scene of a window that a trace holds: its `elements`, and its `picture` or why there is
    /// none.
    pub(crate) fn recorded(
        size: LogicalSize,
        elements: Tree,
        picture: Result<PixelImage, Refusal>,
    ) -> Self {
        let forest = Forest::recorded(elements);
        Self {
            windows: vec![forest.stage().window],
            size,
            forest,
            layers: Arc::default(),
            picture,
        }
    }

    /// The window that was read.
    pub(crate) fn window(&self) -> WindowId {
        self.forest.stage().window
    }

    /// What may have the app give what it refused of it.
    fn cure(&self) -> Option<Cure> {
        let tree = self.forest.other.as_ref();
        let tree = tree.and_then(|(_, tree)| tree.as_ref().err());
        let refused = tree.into_iter().chain(self.picture.as_ref().err());
        refused.filter_map(|refusal| refusal.cure).max()
    }

    /// Whether `other` shows the same: the parts of a scene are kept from the one before it where
    /// they did not change.
    fn is_same(&self, other: &Self) -> bool {
        let same_picture = match (&self.picture, &other.picture) {
            (Ok(one), Ok(other)) => one == other,
            (Err(one), Err(other)) => one == other,
            _ => false,
        };
        same_picture
            && self.windows == other.windows
            && self.size == other.size
            && self.forest.is_same(&other.forest)
    }
}

/// What a reading of the window answered.
#[derive(Debug)]
pub(crate) struct Reading {
    /// The window; `None` when nothing of it changed since the last reading.
    pub(crate) scene: Option<Scene>,
    /// Which of the window's frames were read.
    pub(crate) seen: WindowCoverage,
}

/// How much of a window a reading holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowCoverage {
    window: WindowId,
    /// The last frame in it.
    frame: u64,
    /// The revision of the accessibility tree that was told before it was read. The app may have
    /// published a later one by then: that one is read a second time.
    semantics: Option<TreeRevision>,
    /// What may bring the parts that the app refused.
    cure: Option<Cure>,
}

impl WindowCoverage {
    /// Whether the window is to be read again, now that the app told `news`: for what is new where
    /// that is `followed`, and in any case for what a person asked for and may now get.
    pub(crate) fn is_owed_more(self, news: News, followed: bool) -> bool {
        self.wants_a_moment() || self.has_its_frame(news) || (followed && news.is_later_than(self))
    }

    /// Whether the window showed the frame that a part of it waits for, now that the app told
    /// `news`.
    pub(crate) fn has_its_frame(self, news: News) -> bool {
        self.cure == Some(Cure::AFrame) && news.has_frame_after(self)
    }

    /// Whether the app is to be given a moment for a part it was too busy for.
    pub(crate) fn wants_a_moment(self) -> bool {
        self.cure == Some(Cure::AMoment)
    }

    /// `self`, read again for the frame a part of it waited for: what is refused still, another
    /// frame does not bring. A plugin may draw the window, whose picture nobody has.
    pub(crate) fn after_its_frame(mut self) -> Self {
        self.cure = self.cure.filter(|cure| *cure != Cure::AFrame);
        self
    }
}

/// What an app told last, unasked, of the window that is followed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct News {
    /// The number of the frame it showed.
    frame: Option<(WindowId, u64)>,
    /// The revision of the accessibility tree it published, which needs no frame.
    semantics: Option<(WindowId, TreeRevision)>,
    /// The window that closed.
    closed: Option<WindowId>,
}

impl News {
    /// Whether it is of something that happened after `seen` was read. What a window tells after
    /// another one is looked at is not.
    fn is_later_than(self, seen: WindowCoverage) -> bool {
        let has_semantics = self.semantics_of(seen.window) != seen.semantics;
        self.has_frame_after(seen) || has_semantics || self.closed == Some(seen.window)
    }

    /// Whether the window of `seen` showed a frame since.
    fn has_frame_after(self, seen: WindowCoverage) -> bool {
        self.frame_of(seen.window) > seen.frame
    }

    /// The number of the last frame that `window` told; zero, which no frame has, before the first.
    fn frame_of(self, window: WindowId) -> u64 {
        match self.frame {
            Some((told, frame)) if told == window => frame,
            _ => 0,
        }
    }

    /// The revision that `window` told last.
    fn semantics_of(self, window: WindowId) -> Option<TreeRevision> {
        let (told, revision) = self.semantics?;
        (told == window).then_some(revision)
    }
}

/// The app's code that led to a frame, as its trail holds it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Code {
    /// What ran, in the order each last ran, several alike as one.
    pub(crate) entries: Vec<TrailEntry>,
    /// How many of any window came before these and are held no longer.
    pub(crate) dropped: u64,
    /// How many came after these and were too many for one answer.
    pub(crate) omitted: u64,
    /// How many of this window's and of none's were FLUI's own code, which `entries` leaves out.
    pub(crate) framework: u64,
}

impl Code {
    /// Whether none of the app's own code ran, as far as the app knows.
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.dropped == 0 && self.omitted == 0
    }
}

/// Why a reading failed.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ReadError {
    /// The app has no window with content.
    #[error("the app shows no window")]
    NoWindow,
    /// The conversation with the app is over, and nothing more will be read.
    #[error("the app is gone: {0}")]
    Ended(Error),
    /// The app answered that it cannot: the next reading may succeed.
    #[error("the app did not answer: {0}")]
    Refused(Error),
}

/// An app and the connection it is read through.
#[derive(Debug)]
pub struct Subject {
    driver: Driver,
    name: Arc<str>,
    news: watch::Receiver<News>,
    timeline: Arc<watch::Sender<Timeline>>,
    followed_window: Option<FollowedWindow>,
    /// The last scene read.
    last: Option<Scene>,
    /// The time line the app records for this conversation, and the window it is of.
    recorded: Option<(Take, TimeLine)>,
    /// The inputs and the frames the app told, which a time line that is recorded takes in.
    told: mpsc::Receiver<Event>,
    /// How many of those found no room since the last reading.
    refused: Arc<AtomicU64>,
}

/// What the app was asked to tell unasked of one window.
#[derive(Debug, Clone, Copy)]
struct FollowedWindow {
    window: WindowId,
    /// Its frames, what they came from, and its end.
    frames: Subscription,
    /// What comes of its gestures, where the app records them.
    gestures: Option<RecordingNumber>,
    /// Its accessibility tree, which the app keeps for whoever asks.
    semantics: Option<Subscription>,
}

impl Subject {
    /// The app that serves its agent at `endpoint`, watched beside the client that drives it.
    ///
    /// # Errors
    ///
    /// As [`Driver::observe_events`].
    pub fn connect(endpoint: &Endpoint, token: &str) -> flui_driver::Result<Self> {
        let (tell, news) = watch::channel(News::default());
        let timeline = Arc::new(watch::Sender::new(Timeline::default()));
        let frames = Arc::clone(&timeline);
        let (telling, told) = mpsc::channel(TOLD);
        let refused = Arc::<AtomicU64>::default();
        let refusing = Arc::clone(&refused);
        let mut driver = Driver::observe_events(endpoint, token, ANSWER, move |event| {
            frames.send_if_modified(|timeline| timeline.hear(&event));
            let is_told = matches!(
                event,
                Event::InputEntryAdded(_) | Event::WindowFrame(_) | Event::EventsGap(_)
            );
            // Refused also where no time line is recorded and nothing takes them.
            if is_told && telling.try_send(event.clone()).is_err() {
                let missed = match &event {
                    Event::EventsGap(gap) => gap.missed,
                    _ => 1,
                };
                refusing.fetch_add(missed, Ordering::Relaxed);
            }
            tell.send_if_modified(|news| {
                match event {
                    Event::WindowFrame(told) if told.presented => {
                        news.frame = Some((told.window, told.frame));
                    }
                    Event::WindowSnapshotChanged(told) => {
                        news.semantics = Some((told.window, told.revision));
                    }
                    Event::WindowClosed(told) => news.closed = Some(told.window),
                    _ => return false,
                }
                true
            });
        })?;
        driver.set_reply_budget(ANSWER);
        let name = driver
            .app()
            .map_or_else(|| "app".into(), |app| app.name.as_str().into());
        Ok(Self {
            driver,
            name,
            news,
            timeline,
            followed_window: None,
            last: None,
            recorded: None,
            told,
            refused,
        })
    }

    /// The name the app introduced itself with.
    pub(crate) fn name(&self) -> &Arc<str> {
        &self.name
    }

    /// What the app tells of the window that was read last. Its sender is gone once the
    /// conversation is over.
    pub(crate) fn news(&self) -> watch::Receiver<News> {
        self.news.clone()
    }

    /// The last frames of the window that was read last, as the app tells them.
    pub(crate) fn timeline(&self) -> watch::Receiver<Timeline> {
        self.timeline.subscribe()
    }

    /// Why the conversation with the app is over, once it is.
    pub(crate) fn ended(&mut self) -> Option<Error> {
        self.driver.ended()
    }

    /// Reads what `sight` names.
    ///
    /// The trees are read one after another, so an app that is changing may answer with the trees
    /// of two frames: a node one of them names and the other lost has no counterpart until the
    /// next reading.
    ///
    /// # Errors
    ///
    /// [`ReadError`], as each case says.
    pub(crate) fn read(&mut self, sight: Sight) -> Result<Reading, ReadError> {
        let (scene, seen) = match self.read_window(sight) {
            Ok(read) => read.ok_or(ReadError::NoWindow)?,
            Err(error) => return Err(self.failed(error)),
        };
        let is_news = self.last.as_ref().is_none_or(|last| !last.is_same(&scene));
        self.last = Some(scene.clone());
        Ok(Reading {
            scene: is_news.then_some(scene),
            seen,
        })
    }

    /// What `node` of the last scene and its counterparts say about themselves, in the order of
    /// their trees. One that has gone since is left out.
    ///
    /// # Errors
    ///
    /// [`ReadError::Ended`] when the conversation is over.
    pub(crate) fn read_facts(&mut self, node: &Pick) -> Result<Vec<Facts>, ReadError> {
        let Some(scene) = &self.last else {
            return Ok(Vec::new());
        };
        let (forest, layers) = (scene.forest.clone(), Arc::clone(&scene.layers));
        let mut facts = Vec::new();
        for kind in TreeKind::ALL {
            let (Some(tree), Some(at)) = (forest.tree(kind), forest.counterpart(node, kind)) else {
                continue;
            };
            let item = tree.item(at);
            let properties = if kind == TreeKind::Layers {
                layers.get(at).cloned()
            } else {
                let answer = self.read_node(forest.stage().window, kind, &item.handle);
                let answer = self.or_why(answer).map_err(|error| self.failed(error))?;
                answer.ok().flatten()
            };
            facts.extend(properties.map(|properties| Facts {
                tree: kind,
                node: tree.pick(item),
                kind: item.kind.clone(),
                properties,
            }));
        }
        Ok(facts)
    }

    /// The app's code that led to `chosen`, or why the app does not say. Code that ran in another
    /// window is left out.
    ///
    /// # Errors
    ///
    /// [`ReadError::Ended`] when the conversation is over.
    pub(crate) fn read_code(
        &mut self,
        chosen: &ChosenFrame,
    ) -> Result<Result<Code, Refusal>, ReadError> {
        let Some(span) = chosen.frame.trail else {
            return Ok(Ok(Code::default()));
        };
        if chosen.stage.run != Some(self.driver.hello().epoch) {
            return Ok(Err(Refusal {
                why: "another run of the app showed this frame".into(),
                cure: None,
            }));
        }
        let asked = TrailParams::new()
            .within(span)
            .of_window(chosen.stage.window);
        let answer = self.driver.call::<AppTrail>(asked);
        let answer = self.or_why(answer).map_err(|error| self.failed(error))?;
        Ok(answer.map(|trail| Code {
            entries: trail.entries,
            dropped: trail.dropped,
            omitted: trail.omitted,
            framework: trail.framework,
        }))
    }

    /// Has the app record the time line of the window that was read last while it is `wanted`,
    /// and answers what it recorded so far, or why it records none. One that is wanted no longer is
    /// read a last time. `None` where none was, or no window was read yet.
    ///
    /// The app keeps a time line for as long as a span of this conversation asks, so one that is
    /// wanted no longer costs the app nothing more.
    ///
    /// # Errors
    ///
    /// [`ReadError::Ended`] once the conversation is over.
    pub(crate) fn record(
        &mut self,
        wanted: bool,
    ) -> Result<Option<Result<Sheet, Refusal>>, ReadError> {
        let run = Some(self.driver.hello().epoch);
        let window = self
            .followed_window
            .map(|followed_window| followed_window.window);
        let wanted = window
            .filter(|_| wanted)
            .map(|window| Stage { run, window });
        if let Some((take, mut line)) = self
            .recorded
            .take_if(|(take, _)| wanted != Some(take.stage))
        {
            // What the app did since the last reading, unless it is another window that is wanted.
            let last = wanted.is_none().then(|| line.read(&mut self.driver));
            // The window may have closed, and its span with it.
            let _ = self
                .driver
                .call::<PerfStop>(WindowParams::new(take.stage.window));
            if let Some(read) = last {
                self.hear_out(&mut line);
                return match self.or_why(read) {
                    Ok(Ok(_)) => Ok(Some(Ok(Sheet::of(take, &line)))),
                    Ok(Err(_)) => Ok(None),
                    Err(error) => Err(self.failed(error)),
                };
            }
        }
        let Some(stage) = wanted else {
            return Ok(None);
        };
        let (take, mut line) = if let Some(recorded) = self.recorded.take() {
            recorded
        } else {
            // Those from before it are none of its own.
            while self.told.try_recv().is_ok() {}
            self.refused.store(0, Ordering::Relaxed);
            let mut start = PerfStartParams::new(stage.window);
            start.timeline = Some(true);
            let started = self.driver.call::<PerfStart>(start);
            match self.or_why(started) {
                Ok(Ok(_)) => (Take::next(stage), TimeLine::of(stage.window)),
                Ok(Err(refusal)) => return Ok(Some(Err(refusal))),
                Err(error) => return Err(self.failed(error)),
            }
        };
        let read = line.read(&mut self.driver);
        self.hear_out(&mut line);
        let sheet = Sheet::of(take, &line);
        self.recorded = Some((take, line));
        match self.or_why(read) {
            Ok(Ok(_)) => Ok(Some(Ok(sheet))),
            // The app was busy: what was read stays, and the next reading goes on from it.
            Ok(Err(refusal)) if refusal.cure == Some(Cure::AMoment) => Ok(Some(Err(refusal))),
            Ok(Err(refusal)) => {
                // The span may have gone with its window: the next reading asks for one anew.
                let _ = self
                    .driver
                    .call::<PerfStop>(WindowParams::new(stage.window));
                self.recorded = None;
                Ok(Some(Err(refusal)))
            }
            Err(error) => Err(self.failed(error)),
        }
    }

    /// Tells `line` what the app told unasked since the last reading.
    fn hear_out(&mut self, line: &mut TimeLine) {
        while let Ok(event) = self.told.try_recv() {
            line.tell(&event);
        }
        let refused = self.refused.swap(0, Ordering::Relaxed);
        line.tell(&Event::EventsGap(GapEvent::new(refused)));
    }

    /// `error`, which a call answered with, by what it means for the next reading.
    fn failed(&mut self, error: Error) -> ReadError {
        match self.driver.ended() {
            Some(why) => ReadError::Ended(why),
            None => ReadError::Refused(error),
        }
    }

    /// `answer`, or why the app gave none; the error of a conversation that is over.
    fn or_why<T>(
        &mut self,
        answer: flui_driver::Result<T>,
    ) -> flui_driver::Result<Result<T, Refusal>> {
        match answer {
            Ok(answer) => Ok(Ok(answer)),
            Err(error) if self.driver.is_connected() => Ok(Err(Refusal {
                why: error.to_string().into(),
                cure: Some(if error.retry() == Retry::Soon {
                    Cure::AMoment
                } else {
                    Cure::AFrame
                }),
            })),
            Err(error) => Err(error),
        }
    }

    /// The window `sight` names; `None` while the app has none.
    fn read_window(
        &mut self,
        sight: Sight,
    ) -> flui_driver::Result<Option<(Scene, WindowCoverage)>> {
        let run = Some(self.driver.hello().epoch);
        let windows = self.driver.windows()?;
        let window = sight
            .window
            .filter(|wanted| wanted.run == run && windows.contains(&wanted.window))
            .map(|wanted| wanted.window)
            .or_else(|| windows.first().copied());
        let Some(window) = window else {
            return Ok(None);
        };
        self.follow(Stage { run, window }, sight.tree)?;
        let told = *self.news.borrow();
        let semantics = told.semantics_of(window);
        // The layers first: they are of a frame the reading asks for, which the rest then holds.
        let layers = match sight.tree {
            TreeKind::Layers => Some(self.read_layers(window)?),
            TreeKind::Widgets | TreeKind::Render | TreeKind::Semantics => None,
        };
        let render = self.inspect::<InspectRenderTree>(window, None, InspectLevel::Summary)?;
        // The line a widget was made at is a debug field.
        let widgets = self.inspect::<InspectWidgetTree>(window, None, InspectLevel::Debug)?;
        let layers_frame = layers.as_ref().and_then(|read| match read {
            Ok(read) => read.frame,
            // The frame they waited for may have been shown since, and the other trees be of it.
            Err(_) => Some(told.frame_of(window)),
        });
        let frames = [layers_frame, render.frame, widgets.frame];
        let frame = frames.into_iter().flatten().min().unwrap_or_default();
        let render = Tree::of_render_objects(Stage { run, window }, render);
        let widgets = Tree::of_widgets(widgets, &render);
        let mut described = Vec::new();

        let other = match sight.tree {
            TreeKind::Widgets | TreeKind::Render => None,
            TreeKind::Layers => layers.map(|read| {
                read.map(|read| {
                    described = read.nodes.iter().map(|node| properties(&node)).collect();
                    Tree::of_layers(read, &render)
                })
            }),
            // Read last, so it is no older than `frame`.
            TreeKind::Semantics => {
                let read = self.driver.window(window).read();
                let read = self.or_why(read)?;
                Some(read.map(|read| Tree::of_semantics(read, &render)))
            }
        };
        let picture = self.read_picture(window)?;
        let size = self.driver.window(window).placement()?.size;
        let last = self.last.as_ref().map(|last| &last.forest);
        let kept = |kind, read| kept(last.and_then(|last| last.tree(kind)), read);
        let scene = Scene {
            size,
            windows,
            forest: Forest {
                widgets: kept(TreeKind::Widgets, widgets),
                render: kept(TreeKind::Render, render),
                other: other.map(|tree| (sight.tree, tree.map(|tree| kept(sight.tree, tree)))),
            },
            layers: Arc::new(described),
            picture,
        };
        let seen = WindowCoverage {
            window,
            frame,
            semantics,
            cure: scene.cure(),
        };
        Ok(Some((scene, seen)))
    }

    /// The layers of the next frame of `window`, or why the app gave none.
    fn read_layers(
        &mut self,
        window: WindowId,
    ) -> flui_driver::Result<Result<InspectReading, Refusal>> {
        self.driver.set_reply_budget(FRAME);
        let layers = self.inspect::<InspectLayerTree>(window, None, InspectLevel::Debug);
        self.driver.set_reply_budget(ANSWER);
        let has_no_frame = matches!(layers, Err(Error::Timeout { .. }));
        Ok(self.or_why(layers)?.map_err(|refusal| Refusal {
            cure: if has_no_frame {
                Some(Cure::AFrame)
            } else {
                refusal.cure
            },
            ..refusal
        }))
    }

    /// The window's picture; the last scene's where not a pixel changed, or why the app gives none.
    fn read_picture(
        &mut self,
        window: WindowId,
    ) -> flui_driver::Result<Result<PixelImage, Refusal>> {
        let shot = self
            .driver
            .call::<WindowScreenshot>(ScreenshotParams::new(window));
        Ok(self.or_why(shot)?.and_then(|shot| {
            if let Some(Ok(last)) = self.last.as_ref().map(|last| &last.picture)
                && (last.width(), last.height()) == (shot.width, shot.height)
                && last.srgb8_pixels().as_deref() == Some(shot.pixels.as_rgba8())
            {
                return Ok(last.clone());
            }
            PixelImage::try_from_rgba8(shot.width, shot.height, shot.pixels.into_rgba8()).map_err(
                |error| Refusal {
                    why: error.to_string().into(),
                    cure: None,
                },
            )
        }))
    }

    /// All that `node` of the tree `kind` says about itself now, a layer aside.
    fn read_node(
        &mut self,
        window: WindowId,
        kind: TreeKind,
        node: &Handle,
    ) -> flui_driver::Result<Option<Vec<Property>>> {
        let read = match (kind, node) {
            (TreeKind::Widgets, Handle::Inspected(node)) => {
                self.inspect::<InspectWidgetTree>(window, Some(node), InspectLevel::Debug)?
            }
            (TreeKind::Render, Handle::Inspected(node)) => {
                self.inspect::<InspectRenderTree>(window, Some(node), InspectLevel::Debug)?
            }
            (_, Handle::Element(element)) => {
                let alone = ReadQuery::new().root(*element).max_depth(0);
                let read = self.driver.window(window).read_with(alone)?;
                return Ok(read.nodes.into_nodes().next().as_ref().map(announced));
            }
            (TreeKind::Layers | TreeKind::Semantics, Handle::Inspected(_)) => return Ok(None),
        };
        Ok(read.nodes.into_nodes().next().as_ref().map(properties))
    }

    /// The tree `M` of `window` at `level`; `node` alone when it is named.
    fn inspect<M>(
        &mut self,
        window: WindowId,
        node: Option<&InspectHandle>,
        level: InspectLevel,
    ) -> flui_driver::Result<InspectReading>
    where
        M: Method<Params = InspectParams, Output = InspectReading>,
    {
        let mut params = InspectParams::new(window);
        params.level = level;
        if let Some(node) = node {
            params.root = Some(node.clone());
            params.max_depth = Some(0);
        }
        self.driver.call::<M>(params)
    }

    /// Has the app tell the frames of the window of `stage`, what they came from and its end, and
    /// nothing of another window; of its accessibility tree where `tree` is that one.
    fn follow(&mut self, stage: Stage, tree: TreeKind) -> flui_driver::Result<()> {
        let followed_window = match self.followed_window {
            Some(followed_window) if followed_window.window == stage.window => followed_window,
            before => {
                self.followed_window = None;
                if let Some(before) = before {
                    self.leave(before);
                }
                self.follow_frames(stage)?
            }
        };
        self.followed_window = Some(followed_window);
        let semantics = match (tree == TreeKind::Semantics, followed_window.semantics) {
            (true, None) => {
                Some(self.subscribe(stage.window, &[EventName::WindowSnapshotChanged])?)
            }
            (false, Some(before)) => {
                self.unsubscribe(before);
                None
            }
            (_, kept) => kept,
        };
        self.followed_window = Some(FollowedWindow {
            semantics,
            ..followed_window
        });
        Ok(())
    }

    /// Begins the timeline of the window of `stage`.
    fn follow_frames(&mut self, stage: Stage) -> flui_driver::Result<FollowedWindow> {
        let Stage { window, .. } = stage;
        self.timeline.send_replace(Timeline::of(stage));
        let frames = self.subscribe(
            window,
            &[
                EventName::WindowFrame,
                EventName::WindowClosed,
                EventName::InputEntryAdded,
            ],
        )?;
        let recording = self
            .driver
            .call::<RecordingStart>(RecordParams::input(Some(window)));
        // An app records for so many observers at a time: the rest of the timeline needs none.
        let recording = self.or_why(recording)?.map_err(|refusal| refusal.why);
        let gestures = recording.as_ref().ok().map(|recording| recording.recording);
        self.timeline.send_modify(|timeline| {
            timeline.record_gestures(recording.as_ref().map_err(Arc::clone));
        });
        Ok(FollowedWindow {
            window,
            frames,
            gestures,
            semantics: None,
        })
    }

    /// Has the app tell no more of the window that was `followed_window`.
    fn leave(&mut self, followed_window: FollowedWindow) {
        let FollowedWindow {
            window,
            frames,
            gestures,
            semantics,
        } = followed_window;
        self.unsubscribe(frames);
        if let Some(semantics) = semantics {
            self.unsubscribe(semantics);
        }
        if let Some(gestures) = gestures {
            // The window may have closed, and its recording with it.
            let _ = self
                .driver
                .call::<RecordingStop>(RecordStopParams::new(window, gestures));
        }
    }

    fn subscribe(
        &mut self,
        window: WindowId,
        events: &[EventName],
    ) -> flui_driver::Result<Subscription> {
        let filters = events.iter().map(|&event| {
            let mut told = EventFilter::new(event);
            told.window = Some(window);
            told
        });
        self.driver
            .call::<EventsSubscribe>(SubscribeParams::new(filters.collect()))
    }

    fn unsubscribe(&mut self, subscription: Subscription) {
        // The window may have closed, and its subscriptions with it.
        let _ = self.driver.call::<EventsUnsubscribe>(subscription);
    }
}

/// `read` as the last scene holds it where it holds the same, so what is drawn from it stays.
fn kept(last: Option<&Arc<Tree>>, read: Tree) -> Arc<Tree> {
    match last {
        Some(last) if **last == read => Arc::clone(last),
        _ => Arc::new(read),
    }
}
