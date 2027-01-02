//! A frame's internals, read in process through types (ADR-0400 §4): [`Frame`], what
//! [`Tester::frame`] lends a test of a [`Headless`] connection, and the owned values its reads
//! copy out, [`RenderGeometry`], [`DrawList`], [`LayerOutline`] and, for the whole frame as the
//! text of each of its seams, [`FrameCapture`] (ADR-0406 §1).
//!
//! A typed read selects render objects by `TypeId` (`downcast_ref::<R>`), in the whole frame or
//! at and under the element a [`Find`] names, requires exactly one where it reads one, and copies
//! an owned value out inside the pipeline's closure-scoped access: no borrow of a render object
//! leaves the frame. The counterparts in Flutter 3.50.1's `flutter_test` are
//! `tester.renderObject<T>(finder)` (`controller.dart:987`) for a field, `getRect` for geometry
//! and the `paints` matcher (`mock_canvas.dart:54`) for drawing, which FLUI reads as an owned
//! list instead of a pattern language.
//!
//! A `Frame` exists only on `Tester<Headless<_>>`, so a scenario over a generic
//! [`Connection`](flui_protocol::client::Connection) that reads one does not compile: a device
//! has no frame to lend, so nothing to capture (`scenario_ui`'s `frame_on_a_connection`).
//!
//! ```
//! use flui_objects::RenderParagraph;
//! use flui_testing::scenario::{Tester, find};
//! use flui_widgets::{Center, Text};
//!
//! let mut t = Tester::mount(Center::new().child(Text::new("Hello")));
//! let mut frame = t.frame();
//! let shown = frame
//!     .read::<RenderParagraph, String>(&find::text("Hello"), |paragraph| {
//!         paragraph.painter().text().map_or_default(|text| text.to_plain_text().to_string())
//!     })
//!     .expect("one paragraph shows the text");
//! assert_eq!(shown, "Hello");
//! ```

mod capture;
mod layers;
mod recompute;

use std::any::{Any, TypeId, type_name};
use std::panic::Location;

use flui_foundation::generation::SlotName;
use flui_foundation::geometry::{Matrix4, RRect, Rect};
use flui_foundation::{ElementId, PopupId, RenderId};
use flui_layer::{Layer, LayerTree, SceneBackground, TrackTime};
use flui_painting::paint::{Clip, ImageFilter};
use flui_painting::styling::Color;
use flui_protocol::locator::Match;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner, SemanticsAssembly};
use flui_rendering::testing::frame as reads;
pub use flui_rendering::testing::frame::{DrawList, RenderGeometry, ShownCommand};
use flui_view::InheritedView;

pub(crate) use self::capture::CapturedImage;
pub use self::capture::{CaptureHeader, CapturedRenderer, FrameCapture, NotComparable};
#[cfg(not(target_arch = "wasm32"))]
pub use self::capture::{CaptureReadError, CaptureWriteError};
pub use self::layers::LayerOutline;
pub use self::recompute::Recomputation;
use crate::FrameReport;
use crate::scenario::{Find, Headless, ObservedWindow, Target, TestError, Tester, is_under_test};
pub use crate::seam::{Divergence, Divergences, Seam};
pub use flui_layer::testing::{Present, RasterAdapter, RasterImage, RasterizeError, WindowFrame};

/// One presented frame of a [`Headless`] connection, lent by [`Tester::frame`]: nothing acts or
/// pumps while it lives, so every read through it reads the same frame.
///
/// The reads of the whole frame ([`only`](Self::only), [`render_all`](Self::render_all),
/// [`read_all`](Self::read_all), [`layers`](Self::layers), [`transforms`](Self::transforms), [`clip_rects`](Self::clip_rects),
/// [`shown_at`](Self::shown_at),
/// [`draw_list`](Self::draw_list),
/// [`report`](Self::report), [`capture`](Self::capture), [`element_count`](Self::element_count),
/// [`inherited_dependents`](Self::inherited_dependents),
/// [`render_object_count`](Self::render_object_count),
/// [`semantics_assembly`](Self::semantics_assembly))
/// exist on both depths; the reads at an element a [`Find`] names ([`geometry`](Self::geometry),
/// [`read`](Self::read), [`draw_commands`](Self::draw_commands)) need the window's agent to
/// resolve the find, and so exist on [`ObservedWindow`] alone.
pub struct Frame<'t, S>
where
    Headless<S>: Target,
{
    tester: &'t mut Tester<Headless<S>>,
}

impl<S> std::fmt::Debug for Frame<'_, S>
where
    Headless<S>: Target,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Frame")
            .field("window", &self.tester.window())
            .finish_non_exhaustive()
    }
}

impl<S> Tester<Headless<S>>
where
    Headless<S>: Target,
{
    /// The frame the window presented last, for reads in process (ADR-0400 §4). Lending it is
    /// one owner turn with no frame: the commands queued since the last turn are applied and
    /// nothing is presented. Since that turn may change the trees, a [`Tester::measure`] window
    /// lets go of the step it held, as it does for [`Tester::connection_mut`].
    pub fn frame(&mut self) -> Frame<'_, S> {
        if let Ok(host) = self.connection_mut().host_mut() {
            host.owner_turn();
        }
        Frame { tester: self }
    }
}

impl<S> Frame<'_, S>
where
    Headless<S>: Target,
{
    /// The geometry of the one render object of type `R` in the frame.
    ///
    /// # Errors
    ///
    /// [`TestError::RenderObjectCount`] unless the frame holds exactly one.
    #[track_caller]
    pub fn only<R: Any>(&mut self) -> Result<RenderGeometry, TestError> {
        let (step, _running) = self.tester.begin("frame.only", Location::caller());
        let found = self.with_pipeline(|owner| reads::of_type::<R>(owner));
        match <[RenderGeometry; 1]>::try_from(found) {
            Ok([one]) => Ok(self.tester.returned(&step, one)),
            Err(found) => Err(TestError::RenderObjectCount {
                render_type: type_name::<R>(),
                find: None,
                found: found.len(),
                diagnosis: Box::new(self.tester.diagnosis(&step, Vec::new(), Vec::new())),
            }),
        }
    }

    /// The geometry of every render object of type `R` in the frame, in tree order.
    #[track_caller]
    #[must_use]
    pub fn render_all<R: Any>(&mut self) -> Vec<RenderGeometry> {
        let (step, _running) = self.tester.begin("frame.render_all", Location::caller());
        let all = self.with_pipeline(|owner| reads::of_type::<R>(owner));
        self.tester.returned(&step, all)
    }

    /// Every render object of type `R` in the frame, in tree order, each with its geometry and the
    /// value `read` copies out of it: how a test with no agent tells apart the render objects of
    /// one type (the paragraph that shows a label, the one switch that is on) and aims a gesture
    /// at the one it picks, since nothing resolves a [`Find`] there (ADR-0400 §4).
    #[track_caller]
    #[must_use]
    pub fn read_all<R: Any, T>(&mut self, read: fn(&R) -> T) -> Vec<(RenderGeometry, T)> {
        let (step, _running) = self.tester.begin("frame.read_all", Location::caller());
        let all = self.with_pipeline(|owner| {
            reads::ids_of_type::<R>(owner, None)
                .into_iter()
                .map(|id| {
                    (
                        RenderGeometry::of(owner, id),
                        reads::read_at::<R, T>(owner, id, read),
                    )
                })
                .collect::<Vec<(RenderGeometry, T)>>()
        });
        self.tester.returned(&step, all)
    }

    /// The layers of the scene the window presented last, depth first.
    #[must_use]
    pub fn layers(&self) -> LayerOutline {
        LayerOutline::of(
            self.tester
                .connection()
                .host()
                .and_then(|host| host.sink().layer_tree()),
        )
    }

    /// The layer tree of the scene the window presented last, rooted at its device-pixel-ratio layer:
    /// for what depends on where a layer stands among the others, such as the place a follower
    /// resolves to. [`read_layers`](Self::read_layers) is the read of each layer alone. None when no
    /// scene was presented.
    #[must_use]
    pub fn layer_tree(&self) -> Option<&LayerTree> {
        self.tester.connection().host()?.sink().layer_tree()
    }

    /// What `read` takes of each layer of the scene the window presented last, depth first: for what a
    /// layer holds that has no read of its own here. A layer is read as it was composited; where one is
    /// on a track, its own read ([`transforms`](Self::transforms), [`opacities`](Self::opacities))
    /// says where that stands. Empty when no scene was presented.
    #[must_use]
    pub fn read_layers<T>(&self, mut read: impl FnMut(&Layer) -> Option<T>) -> Vec<T> {
        self.layer_tree().map_or_default(|tree| {
            let mut taken = Vec::new();
            let mut left = vec![tree.root()];
            while let Some(id) = left.pop() {
                taken.extend(tree.layer(id).and_then(&mut read));
                left.extend(tree.children(id).unwrap_or_default().iter().rev());
            }
            taken
        })
    }

    /// The matrix of every transform layer of the scene the window presented last, depth first,
    /// each in its parent layer's space, as the raster side draws it at [`shown_at`](Self::shown_at):
    /// what a transform painted, a tracked layer's track included (ADR-0439 §2), where a render
    /// object's own field is what it was asked to paint. Empty when no scene was presented.
    #[must_use]
    pub fn transforms(&self) -> Vec<Matrix4> {
        let at = self.shown_at().unwrap_or(TrackTime::REST);
        self.tester
            .connection()
            .host()
            .and_then(|host| host.sink().layer_tree())
            .map_or_default(|tree| {
                flui_rendering::testing::inspect::transform_matrices_at(tree, at)
            })
    }

    /// The alpha of every opacity layer of the scene the window presented last, depth first, as
    /// the raster side draws it at [`shown_at`](Self::shown_at): a tracked fade is read where its
    /// track stands (ADR-0439 §2). Empty when no scene was presented.
    #[must_use]
    pub fn opacities(&self) -> Vec<f64> {
        let at = self.shown_at().unwrap_or(TrackTime::REST);
        self.tester
            .connection()
            .host()
            .and_then(|host| host.sink().layer_tree())
            .map_or_default(|tree| flui_rendering::testing::inspect::opacity_alphas_at(tree, at))
    }

    /// The filter of every image filter layer of the scene the window presented last, depth first,
    /// as the raster side draws it at [`shown_at`](Self::shown_at): a tracked blur is read where
    /// its track stands (ADR-0439 §2). Empty when no scene was presented.
    #[must_use]
    pub fn image_filters(&self) -> Vec<ImageFilter> {
        let at = self.shown_at().unwrap_or(TrackTime::REST);
        self.tester
            .connection()
            .host()
            .and_then(|host| host.sink().layer_tree())
            .map_or_default(|tree| flui_rendering::testing::inspect::image_filters_at(tree, at))
    }

    /// The filter of every backdrop filter layer of the scene the window presented last, depth first,
    /// as the raster side draws it at [`shown_at`](Self::shown_at): a tracked blur is read where
    /// its track stands (ADR-0439 §2). Empty when no scene was presented.
    #[must_use]
    pub fn backdrop_filters(&self) -> Vec<ImageFilter> {
        let at = self.shown_at().unwrap_or(TrackTime::REST);
        self.tester
            .connection()
            .host()
            .and_then(|host| host.sink().layer_tree())
            .map_or_default(|tree| flui_rendering::testing::inspect::backdrop_filters_at(tree, at))
    }

    /// Every rectangular clip of the scene the window presented last, depth first: how it clips
    /// and its rectangle, moved by the translations above it. A box that clips only what overflows
    /// it has one here exactly while something does. Empty when no scene was presented.
    #[must_use]
    pub fn clip_rects(&self) -> Vec<(Clip, Rect)> {
        self.tester
            .connection()
            .host()
            .and_then(|host| host.sink().layer_tree())
            .map_or_default(flui_rendering::testing::inspect::clipping_rects)
    }

    /// The shape of every rounded clip layer of the scene the window presented last, depth first, as
    /// the raster side draws it at [`shown_at`](Self::shown_at): corners on a track are read where
    /// it stands (ADR-0439 §2). Empty when no scene was presented.
    #[must_use]
    pub fn clip_rrects(&self) -> Vec<RRect> {
        let at = self.shown_at().unwrap_or(TrackTime::REST);
        self.tester
            .connection()
            .host()
            .and_then(|host| host.sink().layer_tree())
            .map_or_default(|tree| flui_rendering::testing::inspect::clip_rrects_at(tree, at))
    }

    /// The colour of every tint of the scene the window presented last, depth first, as the raster
    /// side draws it at [`shown_at`](Self::shown_at): what a painter or a fill draws in a moving
    /// colour is recorded in white, inside a tint (ADR-0439 §2). Empty when no scene was presented.
    #[must_use]
    pub fn tints(&self) -> Vec<Color> {
        let at = self.shown_at().unwrap_or(TrackTime::REST);
        self.tester
            .connection()
            .host()
            .and_then(|host| host.sink().layer_tree())
            .map_or_default(|tree| flui_rendering::testing::inspect::tints_at(tree, at))
    }

    /// The time the raster side samples the scene presented last at the clock's reading now: the
    /// tick of the cadence the window stated with that scene that is drawn then (ADR-0439 §4), the
    /// time a pointer event dispatched now hits the scene's tracks at. `None` before a scene
    /// stated a cadence, when every track is drawn at rest.
    #[must_use]
    pub fn shown_at(&self) -> Option<TrackTime> {
        self.tester.connection().host()?.shown_at()
    }

    /// What the frame clears the window to before it draws; `None` before a frame was submitted.
    #[must_use]
    pub fn background(&self) -> Option<SceneBackground> {
        let version = self.tester.connection().host()?.sink().version()?;
        Some(version.background())
    }

    /// The layers the surface of `popup` shows over its page, in the order the window paints them:
    /// each as the map from the space the layer holds to the page's own pixels, from the corner of
    /// the page. Empty where no such layer meets the page.
    #[must_use]
    pub fn over_popup(&self, popup: PopupId) -> Vec<Matrix4> {
        self.tester
            .connection()
            .host()
            .and_then(|host| host.sink().version())
            .map_or_default(|version| version.over_popup(popup).map(|(_, map)| map).collect())
    }

    /// Every draw command of the scene the window presented last, in paint order, each placed in
    /// the window.
    #[must_use]
    pub fn draw_list(&self) -> DrawList {
        DrawList::of_scene(
            self.tester
                .connection()
                .host()
                .and_then(|host| host.sink().version()),
            |_| true,
        )
    }

    /// Every draw command of the scene the window presented last, in paint order, with the place,
    /// the opacity, the tint and the clip its layers give it at [`shown_at`](Self::shown_at): how
    /// a test reads a drawing the raster side moves with no frame of the tree (ADR-0439 §2).
    #[must_use]
    pub fn shown_commands(&self) -> Vec<ShownCommand> {
        let at = self.shown_at().unwrap_or(TrackTime::REST);
        let host = self.tester.connection().host();
        let Some(version) = host.and_then(|host| host.sink().version()) else {
            return Vec::new();
        };
        let root = version.node(version.root());
        let frame = root.and_then(|root| root.content().slots().next());
        frame.map_or_default(|frame| reads::shown_commands(version, frame, at, |_| true))
    }

    /// What the frames of the tester's last move of its clock did ([`pump`](Tester::pump),
    /// [`pump_for`](Tester::pump_for) or [`freeze_at`](Tester::freeze_at)) or the frame of its last
    /// [`replace_root`](Tester::replace_root), phase by phase: the counts a perf scenario holds to
    /// its baseline (ADR-0396). Empty before the clock first moves, and after a move on a window
    /// that has closed. A step that runs frames without moving the clock by a duration it names
    /// (an action, an `expect`, the end's settle) leaves it as it was: what such steps cost is
    /// [`Tester::measure`]'s.
    #[must_use]
    pub fn report(&self) -> &FrameReport {
        self.tester.connection().advanced()
    }

    /// How many elements the window's tree holds: every one, the runtime's root scopes above the
    /// mounted view and the tester's root slot among them, as `tester.allElements` walks from
    /// the binding's root element in Flutter 3.50.1. Two mounts in windows of one spec hold the
    /// same elements above the view, so their counts differ by what their views build. Zero
    /// once the test has ended.
    #[must_use]
    pub fn element_count(&self) -> usize {
        self.tester
            .connection()
            .host()
            .and_then(|host| host.try_ui_runtime())
            .map_or(0, |runtime| {
                runtime
                    .widgets()
                    .with_element_tree(flui_view::__runtime::ElementTree::len)
            })
    }

    /// How many elements read each inherited view of type `V` the view under test mounts, the
    /// shallowest first: whether a widget took a dependency. A count of rebuilds cannot tell it,
    /// since to change the value is to rebuild the view that provides it and all below. An empty
    /// answer means that no `V` is mounted, which a count of zero would hide.
    #[must_use]
    pub fn inherited_dependents<V: InheritedView>(&self) -> Vec<usize> {
        let host = self.tester.connection().host();
        let Some(runtime) = host.and_then(|host| host.try_ui_runtime()) else {
            return Vec::new();
        };
        let widgets = runtime.widgets();
        let mut providers: Vec<(usize, ElementId)> = widgets.with_element_tree(|tree| {
            tree.iter_nodes()
                .filter(|(id, node)| {
                    node.element().view_type_id() == TypeId::of::<V>() && is_under_test(tree, *id)
                })
                .map(|(id, node)| (node.depth(), id))
                .collect()
        });
        providers.sort_by_key(|(depth, _)| *depth);
        widgets.with_build_owner(|owner| {
            providers
                .iter()
                .map(|(_, id)| owner.inherited_dependents(*id).len())
                .collect()
        })
    }

    /// How many render objects the window's pipeline holds: every one, the presentation's own
    /// among them, as `tester.allRenderObjects` walks from the root in Flutter 3.50.1. Two mounts
    /// in windows of one spec hold the same render objects above the view, so their counts
    /// differ by what their views lay out. Zero once the test has ended.
    #[must_use]
    pub fn render_object_count(&self) -> usize {
        self.with_pipeline(|owner| owner.render_tree().len())
    }

    /// What the last semantics pass of the window did: how many render nodes it described and how
    /// much of the last tree it kept (ADR-0483 §2). `None` when it had nothing to assemble, and once
    /// the test has ended.
    #[must_use]
    pub fn semantics_assembly(&self) -> Option<SemanticsAssembly> {
        self.with_pipeline(PipelineOwner::last_semantics_assembly)
    }

    /// `read` over the window's pipeline; nothing when the test has ended.
    fn with_pipeline<T: Default>(&self, read: impl FnOnce(&PipelineOwner) -> T) -> T {
        self.pipeline()
            .map_or_else(T::default, |pipeline| pipeline.with(read))
    }

    fn pipeline(&self) -> Option<PipelineCell> {
        self.tester
            .connection()
            .host()?
            .try_ui_runtime()?
            .widgets()
            .pipeline_owner()
    }
}

impl Frame<'_, ObservedWindow> {
    /// The geometry of the one render object of type `R` at or under the element `at` names.
    ///
    /// # Errors
    ///
    /// As [`Tester::try_read`] resolves `at`; [`TestError::NoRenderObject`] when no render
    /// object forms the element; [`TestError::RenderObjectCount`] unless exactly one of type `R`
    /// is at or under it.
    #[track_caller]
    pub fn geometry<R: Any>(&mut self, at: &Find) -> Result<RenderGeometry, TestError> {
        self.one_at::<R, RenderGeometry>("frame.geometry", Location::caller(), at, |owner, id| {
            RenderGeometry::of(owner, id)
        })
    }

    /// `read` of the one render object of type `R` at or under the element `at` names: the value
    /// it copies out, never a borrow.
    ///
    /// # Errors
    ///
    /// As [`Self::geometry`].
    #[track_caller]
    pub fn read<R: Any, T>(&mut self, at: &Find, read: fn(&R) -> T) -> Result<T, TestError> {
        self.one_at::<R, T>("frame.read", Location::caller(), at, |owner, id| {
            reads::read_at::<R, T>(owner, id, read)
        })
    }

    /// The draw commands the element `at` names painted in the scene the window presented last,
    /// in paint order: the render object that forms the element and every render object below it,
    /// as `flutter_test`'s `paints` matcher reads one render object's painting. A painter that
    /// draws outside its own bounds is read whole, and a sibling's drawing is left out, even
    /// where it overlaps.
    ///
    /// Each command's `transform` places it in the window, its canvas transform composed with
    /// every offset and transform of the layers above it; a command under a follower its leader
    /// does not place is left out, as it is not painted.
    ///
    /// # Errors
    ///
    /// As [`Tester::try_read`] resolves `at`; [`TestError::NoRenderObject`] when no render
    /// object forms the element.
    #[track_caller]
    pub fn draw_commands(&mut self, at: &Find) -> Result<DrawList, TestError> {
        let (step, _running) = self.tester.begin("frame.draw_commands", Location::caller());
        let found = self.tester.resolve(&step, at)?;
        let render = self.render_of(&step, at, &found)?;
        let painters: flui_foundation::SlotSet<RenderId> = self
            .with_pipeline(|owner| reads::subtree(owner, render))
            .into_iter()
            .collect();
        let commands = DrawList::of_scene(
            self.tester
                .connection()
                .host()
                .and_then(|host| host.sink().version()),
            |painter| painters.contains(painter),
        );
        Ok(self.tester.returned(&step, commands))
    }

    /// The one render object of type `R` at or under the element `at` names, as `copy` reads it.
    fn one_at<R: Any, T>(
        &mut self,
        verb: &'static str,
        caller: &'static Location<'static>,
        at: &Find,
        copy: impl Fn(&PipelineOwner, RenderId) -> T,
    ) -> Result<T, TestError> {
        let (step, _running) = self.tester.begin(verb, caller);
        let found = self.tester.resolve(&step, at)?;
        let render = self.render_of(&step, at, &found)?;
        let copied = self.pipeline().map_or(Err(0), |pipeline| {
            pipeline.with(|owner| {
                reads::one_of_type::<R>(owner, Some(render))
                    .map(|id| copy(owner, id))
                    .map_err(|count| count.found)
            })
        });
        copied
            .map_err(|count| TestError::RenderObjectCount {
                render_type: type_name::<R>(),
                find: Some(Box::new(at.locator().clone())),
                found: count,
                diagnosis: Box::new(self.tester.diagnosis(&step, Vec::new(), Vec::new())),
            })
            .map(|copied| self.tester.returned(&step, copied))
    }

    /// The render object that forms the element `found` is, which the read starts at.
    fn render_of(
        &mut self,
        step: &crate::scenario::Step,
        at: &Find,
        found: &Match,
    ) -> Result<RenderId, TestError> {
        // A render-formed node's id is its render object's packed name, which the window's owner
        // resolves; an authored region's carries a domain bit no name has.
        let render = SlotName::from_u64(found.element.element.as_u64())
            .and_then(|name| self.with_pipeline(|owner| owner.render_id_named(name)));
        render.ok_or_else(|| TestError::NoRenderObject {
            find: Box::new(at.locator().clone()),
            diagnosis: Box::new(self.tester.diagnosis(step, Vec::new(), Vec::new())),
        })
    }
}
