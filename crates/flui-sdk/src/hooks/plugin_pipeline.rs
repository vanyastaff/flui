//! A self-contained widget pipeline for a scene plugin (ADR-0311 §6).
//!
//! [`PluginPipeline`] runs the three trees (view, element, render) inside a
//! plugin image and produces a [`Scene`] per frame, which `flui-hot-reload`'s
//! `app_plugin!` hands back across the `dlopen` boundary. The plugin owns its
//! own `WidgetsBinding` and `PipelineOwner`, so it never shares mutable UI
//! state with the host's UI runtime.
//!
//! Text is no exception: the pipeline measures through the
//! [`TextContextHandle`] it is mounted with, and `app_plugin!` passes a
//! [`TextContextHandle::standalone`] one, a context over the plugin image's
//! own font collection. The host's context does not cross the boundary.
//!
//! The pipeline is here, not in the package, because mounting and framing a
//! binding goes through `flui_view::__runtime`, the composition roots' seam,
//! which is not SDK surface (ADR-0081 §4): the package names only this type.
//! It stays while the scene plugin does (ADR-0311 §7).

use std::fmt;
use std::num::NonZeroUsize;
use std::sync::Arc;

use flui_foundation::TreeError;
use flui_foundation::generation::SealRefused;
use flui_foundation::geometry::Size;
use flui_foundation::panic::{CaughtPanic, FirstPanic, PanicLocation};
use flui_layer::{BoundaryContent, SceneOp, SceneOwner, SurfaceKey};
use flui_layer::{Scene, SceneError};
use flui_rendering::RenderError;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner, TakenPaintPanics, TextContextHandle};
use flui_view::__runtime::WidgetsBinding;
use flui_view::{__runtime::BindingRuntime as _, StatelessView, View};

/// Why [`PluginPipeline::draw_frame`] produced no scene.
///
/// The plugin image has no tracing subscriber of its own, so the caller logs
/// it, with its [`source`](std::error::Error::source) chain, where its
/// platform shows it and hands the host an empty scene.
#[derive(Debug)]
#[non_exhaustive]
pub enum PluginFrameError {
    /// The host asked for a frame at a size that is not finite or is
    /// negative. Nothing was laid out: the size would have reached the root's
    /// constraints as it came.
    InvalidSize(Size),
    /// The render pipeline refused the frame.
    Pipeline(TreeError<RenderError>),
    /// The scene refused the pipeline's patch: a defect in the pipeline.
    PatchRefused(SceneError),
    /// The frame painted nothing: the pipeline has no root, or produced no
    /// layer tree.
    NothingPainted,
}

impl fmt::Display for PluginFrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSize(size) => write!(
                f,
                "the host asked for a plugin frame at {} x {}, which is not a finite, \
                 non-negative size",
                size.width, size.height
            ),
            Self::Pipeline(_) => f.write_str("the plugin's pipeline failed"),
            Self::PatchRefused(_) => {
                f.write_str("BUG: the plugin's scene refused its pipeline's patch")
            }
            Self::NothingPainted => f.write_str("the plugin's frame painted nothing"),
        }
    }
}

impl std::error::Error for PluginFrameError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Pipeline(error) => Some(error),
            Self::PatchRefused(error) => Some(error),
            Self::InvalidSize(_) | Self::NothingPainted => None,
        }
    }
}

/// The destructor of a view or render object that a plugin frame removed, and that panicked.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DestructorPanic {
    /// The type of the view, or the kind of the render object.
    pub destroyed: &'static str,
    /// The panic's text, when its payload is a string.
    pub payload_text: Option<String>,
    /// Where it was raised, when that is known (ADR-0537).
    pub panic_location: Option<PanicLocation>,
    /// How many more destructors panicked before this one was taken.
    pub unreported: u32,
}

/// A widget pipeline of its own inside a scene plugin.
///
/// Mount a root with [`mount`](Self::mount), then call
/// [`draw_frame`](Self::draw_frame) once per host frame at that frame's
/// surface size. Dropping it tears both trees down.
///
/// **Evolving** (ADR-0088 §4): a hook of the dlopen reload path, which
/// `flui-hot-reload` alone uses.
#[expect(
    missing_debug_implementations,
    reason = "the bindings it holds have no Debug of their own"
)]
pub struct PluginPipeline {
    widgets: WidgetsBinding,
    pipeline_owner: PipelineCell,
    destructor_panic: Option<DestructorPanic>,
    #[cfg(test)]
    frame_boundary_probe: Option<Box<dyn FnMut()>>,
}

impl PluginPipeline {
    /// Mounts `root` on a binding of its own, measuring text through `text`.
    /// Each frame's size comes from [`draw_frame`](Self::draw_frame).
    ///
    /// # Errors
    ///
    /// [`SealRefused`] when the render id domain's table of the plugin image leases its owner
    /// no seal (ADR-0565 §3); nothing is mounted then.
    pub fn mount<V>(root: V, text: TextContextHandle) -> Result<Self, SealRefused>
    where
        V: View + StatelessView + Clone + 'static,
    {
        Self::mount_with_boundary(&root, text, |_| {})
    }

    fn mount_with_boundary<V>(
        root: &V,
        text: TextContextHandle,
        mount_boundary: impl FnOnce(&WidgetsBinding),
    ) -> Result<Self, SealRefused>
    where
        V: View + StatelessView + Clone + 'static,
    {
        let pipeline_owner = PipelineCell::new(PipelineOwner::try_new(text)?);
        let widgets = WidgetsBinding::new();
        widgets.set_pipeline_owner(pipeline_owner.clone());

        widgets.with_global_key_registry(|| {
            widgets
                .attach_root_widget(root)
                .expect("BUG: a fresh plugin binding accepts its root widget");
            // `attach_root_widget` has released its binding lock,
            // while the registry activation still encloses this boundary. The
            // production closure does nothing; tests observe it here.
            mount_boundary(&widgets);
        });

        Ok(Self {
            widgets,
            pipeline_owner,
            destructor_panic: None,
            #[cfg(test)]
            frame_boundary_probe: None,
        })
    }

    /// Builds, lays out and paints a frame at `size` and returns its scene.
    ///
    /// The root is laid out tight to the size passed with each frame, so a
    /// resized surface is laid out at its new size on the next one. Every
    /// call repaints from the root into a scene of its own: the host draws
    /// the version whole and nothing is retained across the plugin boundary.
    ///
    /// # Errors
    ///
    /// [`PluginFrameError::InvalidSize`] for a size that is not finite or is
    /// negative, before anything is built; otherwise [`PluginFrameError`] when
    /// the frame produced no scene. Either way the pipeline is still usable
    /// and the next call draws again.
    ///
    /// What the frame took out of the trees is destroyed before this returns, whatever the
    /// outcome; [`take_destructor_panic`](Self::take_destructor_panic) hands over a panic of it.
    pub fn draw_frame(&mut self, size: Size) -> Result<Scene, PluginFrameError> {
        let mut failure = FirstPanic::new();
        let scene = failure.contain(|| self.draw_scene(size));
        failure.contain(|| self.free_retired());
        failure.resume();
        scene.expect("BUG: a frame that did not finish holds its panic")
    }

    /// Destroys what the frame took out of the trees, with neither borrowed.
    fn free_retired(&mut self) {
        let Self {
            widgets,
            pipeline_owner,
            destructor_panic,
            ..
        } = self;
        let on_panic = &mut |destroyed, panic: CaughtPanic| {
            if let Some(first) = destructor_panic {
                first.unreported = first.unreported.saturating_add(1);
            } else {
                *destructor_panic = Some(DestructorPanic {
                    destroyed,
                    payload_text: panic.text().map(str::to_owned),
                    panic_location: panic.location().cloned(),
                    unreported: 0,
                });
            }
        };
        widgets.with_global_key_registry(|| {
            widgets.free_retired(NonZeroUsize::MAX, on_panic);
            pipeline_owner.free_retired(NonZeroUsize::MAX, on_panic);
        });
    }

    fn draw_scene(&mut self, size: Size) -> Result<Scene, PluginFrameError> {
        if !size.is_finite() || size.width < 0.0 || size.height < 0.0 {
            return Err(PluginFrameError::InvalidSize(size));
        }
        let widgets = &self.widgets;
        let pipeline_owner = &self.pipeline_owner;
        widgets.with_global_key_registry(|| {
            if self.widgets.has_pending_builds() {
                self.widgets.draw_frame();
            }

            // A frame boundary: build has released its binding lock, while
            // the plugin's GlobalKey activation is still in scope.
            #[cfg(test)]
            if let Some(probe) = self.frame_boundary_probe.as_mut() {
                probe();
            }

            // A scene of its own each frame. It drops after the pipeline's
            // borrow ends, as does the version the pipeline replaces: an
            // annotation's `Drop` is user code.
            let mut scene = SceneOwner::new();
            let mut applied = None;
            let version = pipeline_owner.with_mut(|guard| {
                let Some(root_id) = guard.root_id() else {
                    return Err(PluginFrameError::NothingPainted);
                };
                guard.mark_needs_paint(root_id);
                guard.set_root_constraints(Some(BoxConstraints::tight(size)));
                let mut writer = scene.writer();
                let painted = guard
                    .run_frame(&mut writer)
                    .map_err(PluginFrameError::Pipeline)?;
                if !painted {
                    return Err(PluginFrameError::NothingPainted);
                }
                // The scene's root slots the frame, as a presentation's does:
                // a node no slot reaches is unattached, and its leaders are
                // invisible to followers and to the pipeline's leader watches.
                if let Some(frame) = guard.scene_frame_node() {
                    let mut root = BoundaryContent::builder();
                    root.slot(frame);
                    let node = writer.current().root();
                    writer.push(SceneOp::Publish {
                        node,
                        content: Arc::new(root.finish()),
                    });
                }
                let surface = SurfaceKey::new(
                    (whole_pixels(size.width), whole_pixels(size.height)),
                    flui_foundation::SurfaceGeneration::ZERO,
                );
                scene
                    .apply(surface)
                    .map_err(PluginFrameError::PatchRefused)?;
                applied = guard.scene_applied(&scene);
                Ok(guard.scene_frame_node().map(|_| scene.current().clone()))
            });
            if let Some(applied) = applied {
                applied.announce();
            }
            version?
                .map(Scene::from_version)
                .ok_or(PluginFrameError::NothingPainted)
        })
    }

    /// The paint panics of the frames drawn since the last call, oldest
    /// first, with a count of those past
    /// [`PAINT_PANIC_REPORT_BOUND`](super::PAINT_PANIC_REPORT_BOUND)
    /// (ADR-0478 §5).
    ///
    /// A render object whose paint panics fails no frame: [`draw_frame`]
    /// returns the scene with the object's box filled, and the panic waits
    /// here. The plugin is the host of its own pipeline, so it takes them
    /// after each frame, as the UI runtime does for its windows, and reports
    /// them where its platform shows them.
    ///
    /// [`draw_frame`]: Self::draw_frame
    #[must_use]
    pub fn take_paint_panics(&mut self) -> TakenPaintPanics {
        self.pipeline_owner
            .with_mut(PipelineOwner::take_paint_panics)
    }

    /// The first destructor that panicked since the last call as a frame's removed views and
    /// render objects were destroyed (ADR-0541 §4). It fails no frame, so the plugin takes it
    /// after each one and reports it where its platform shows it.
    #[must_use]
    pub fn take_destructor_panic(&mut self) -> Option<DestructorPanic> {
        self.destructor_panic.take()
    }
}

/// A surface extent as whole pixels for the surface key, which only tells a
/// resize apart: clamped to what `u32` holds, a non-finite extent as zero.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to 0..=u32::MAX before the cast"
)]
fn whole_pixels(extent: f64) -> u32 {
    if extent.is_finite() {
        extent.ceil().clamp(0.0, f64::from(u32::MAX)) as u32
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use flui_view::{BuildContext, GlobalKey, IntoView, KeyLookup};

    use super::*;

    #[derive(Clone, StatelessView)]
    struct KeyedRoot {
        #[view(key)]
        key: GlobalKey<()>,
    }

    impl StatelessView for KeyedRoot {
        fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
            flui_view::ErrorView::new("plugin probe")
        }
    }

    #[test]
    fn mount_and_draw_frame_activate_plugin_registry_at_frame_boundary() {
        let key = GlobalKey::<()>::new();
        let root = KeyedRoot { key: key.clone() };
        let mount_observed = Rc::new(Cell::new(false));
        let mount_observed_in_probe = Rc::clone(&mount_observed);
        let mount_probe_key = GlobalKey::<()>::new();
        let key_at_mount = mount_probe_key.clone();
        let mut pipeline = PluginPipeline::mount_with_boundary(
            &root,
            TextContextHandle::standalone(),
            move |widgets| {
                // The user root is built on the first draw, so mount uses a
                // registry entry of its own, installed after attach released
                // its binding lock.
                let root_id = widgets.root_element().expect("root element mounted");
                widgets.with_build_owner_mut(|owner| {
                    owner.register_global_key(&key_at_mount, root_id);
                });
                mount_observed_in_probe.set(matches!(
                    key_at_mount.current_element(),
                    KeyLookup::Mounted(_)
                ));
            },
        )
        .expect("a test mounts one plugin pipeline");
        assert!(
            mount_observed.get(),
            "the mount path keeps the plugin registry active after attach releases its lock"
        );
        assert_eq!(
            mount_probe_key.current_element(),
            KeyLookup::NoActiveRuntime,
            "the mount scope does not leak"
        );

        let observed = Rc::new(Cell::new(false));
        let observed_in_probe = Rc::clone(&observed);
        let key_in_probe = key.clone();
        pipeline.frame_boundary_probe = Some(Box::new(move || {
            observed_in_probe.set(matches!(
                key_in_probe.current_element(),
                KeyLookup::Mounted(_)
            ));
        }));

        let _scene = pipeline.draw_frame(Size::new(320.0, 240.0));
        assert!(
            observed.get(),
            "draw_frame keeps the plugin registry active after build releases its lock"
        );
        assert_eq!(
            key.current_element(),
            KeyLookup::NoActiveRuntime,
            "the plugin scope does not leak"
        );
    }

    /// The plugin's scene root slots the frame, so a leader the frame
    /// publishes is attached: the pipeline's leader watches see it.
    ///
    /// Red-check: apply the patch without republishing the root (the watch reads
    /// no leader).
    /// ```diff
    /// src/hooks/plugin_pipeline.rs
    /// -                if let Some(frame) = guard.scene_frame_node() {
    /// +                if let Some(frame) = guard.scene_frame_node().filter(|_| false) {
    /// ```
    #[test]
    fn a_plugin_frame_publishes_its_leaders_attached() {
        use flui_foundation::Listenable as _;
        use flui_layer::LayerLink;
        use flui_objects::{RenderLeaderLayer, RenderSizedBox};
        use flui_rendering::layout::Mounted;
        use flui_rendering::testing::{box_node, tree};
        use flui_scheduler::__runtime::DriveFrame as _;

        let root = KeyedRoot {
            key: GlobalKey::<()>::new(),
        };
        let mut pipeline = PluginPipeline::mount(root, TextContextHandle::standalone())
            .expect("a test mounts one plugin pipeline");
        let _built = pipeline.draw_frame(Size::new(100.0, 100.0));
        let link = LayerLink::new();
        pipeline.pipeline_owner.with_mut(|owner| {
            let (leader, _) = tree::mount(
                owner,
                box_node(Mounted::new(RenderLeaderLayer::new(link)))
                    .child(box_node(RenderSizedBox::fixed(10.0, 20.0))),
            );
            owner.set_root_id(Some(leader));
        });
        let scheduler = flui_scheduler::UpdateScheduler::new();
        let frame = flui_scheduler::OwnerFrame::try_new(&scheduler)
            .expect("the scheduler has no live owner frame");
        let watch = pipeline
            .pipeline_owner
            .watch_leader(link, frame.post_frame_handle());

        let heard = Rc::new(std::cell::Cell::new(false));
        let told = Rc::clone(&heard);
        let _listening = watch.listen(Rc::new(move || told.set(true)));

        let _scene = pipeline.draw_frame(Size::new(100.0, 100.0));
        assert!(
            watch.geometry().is_some(),
            "the leader the plugin frame painted is attached"
        );
        frame
            .drive_frame(std::time::Instant::now(), || {}, || {})
            .expect("live owner frame");
        assert!(heard.get(), "and the watch is told of it");
    }

    /// A frame that ends with an error destroys what left its trees all the same.
    #[test]
    fn a_plugin_frame_that_fails_destroys_what_it_removed() {
        use flui_objects::RenderCustomSingleChildLayoutBox;
        use flui_rendering::delegates::SingleChildLayoutDelegate;

        #[derive(Debug)]
        struct HeldPlugin;

        impl SingleChildLayoutDelegate for HeldPlugin {
            fn should_relayout(&self, _: &dyn SingleChildLayoutDelegate) -> bool {
                false
            }
        }

        let root = KeyedRoot {
            key: GlobalKey::<()>::new(),
        };
        let mut pipeline = PluginPipeline::mount(root, TextContextHandle::standalone())
            .expect("a test mounts one plugin pipeline");
        let held_plugin: Rc<dyn SingleChildLayoutDelegate> = Rc::new(HeldPlugin);
        let node = RenderCustomSingleChildLayoutBox::new(Rc::clone(&held_plugin));
        let cell = pipeline.pipeline_owner.clone();
        let shown = cell.with_mut(|owner| {
            let shown = owner.insert(Box::new(node));
            owner.set_root_id(Some(shown));
            shown
        });
        pipeline.frame_boundary_probe = Some(Box::new(move || {
            assert_eq!(cell.remove_render_object(shown), 1);
            cell.with_mut(|owner| owner.set_root_id(None));
        }));

        assert_eq!(Rc::strong_count(&held_plugin), 2);
        let failed = pipeline.draw_frame(Size::new(10.0, 10.0));
        assert!(matches!(failed, Err(PluginFrameError::NothingPainted)));
        assert_eq!(Rc::strong_count(&held_plugin), 1);
    }

    #[test]
    fn whole_pixels_table() {
        let cases = [
            (0.0, 0),
            (99.2, 100),
            (-5.0, 0),
            (f64::NAN, 0),
            (f64::INFINITY, 0),
            (1e300, u32::MAX),
        ];
        for (extent, expected) in cases {
            assert_eq!(whole_pixels(extent), expected, "{extent}");
        }
    }

    /// A size the host sends that is not finite or is negative is refused
    /// before the root is built, and the pipeline draws the next valid frame.
    ///
    /// Red-check: drop the size check in `draw_frame` (the refused draws
    /// build the root and reach layout).
    /// ```diff
    /// src/hooks/plugin_pipeline.rs
    /// -        if !size.is_finite() || size.width < 0.0 || size.height < 0.0 {
    /// -            return Err(PluginFrameError::InvalidSize(size));
    /// -        }
    /// ```
    #[test]
    fn a_frame_at_an_invalid_size_is_refused_before_anything_is_built() {
        let mut pipeline = PluginPipeline::mount(
            KeyedRoot {
                key: GlobalKey::<()>::new(),
            },
            TextContextHandle::standalone(),
        )
        .expect("a test mounts one plugin pipeline");
        let refused = [
            Size::new(f64::NAN, 100.0),
            Size::new(100.0, f64::INFINITY),
            Size::new(f64::NEG_INFINITY, 100.0),
            Size::new(-1.0, 100.0),
            Size::new(100.0, -0.5),
        ];
        for size in refused {
            let result = pipeline.draw_frame(size);
            assert!(
                matches!(result, Err(PluginFrameError::InvalidSize(refused)) if refused.width.to_bits() == size.width.to_bits()
                    && refused.height.to_bits() == size.height.to_bits()),
                "{size:?} is refused as an invalid size, got {result:?}"
            );
            assert!(
                pipeline.widgets.has_pending_builds(),
                "{size:?} is refused before the root is built"
            );
        }

        let accepted = pipeline.draw_frame(Size::new(0.0, 0.0));
        assert!(
            !matches!(accepted, Err(PluginFrameError::InvalidSize(_))),
            "a zero size is a valid frame, got {accepted:?}"
        );
        assert!(
            !pipeline.widgets.has_pending_builds(),
            "the first valid frame builds the root"
        );
    }
}
