//! The layouts, shaders and render pipelines of one device, each created once
//! (ADR-0513 §1).

use std::{
    hash::{Hash, Hasher},
    ops::Deref,
    sync::Arc,
};

#[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
use crate::device::bytecode::hlsl::Group;
use crate::device::{
    built_once::{BuiltOnce, InternTable, ObjectOrigin},
    pipeline_descriptor::{PipelineDescriptor, Stage},
    shader::{Shader, Shaders},
};

/// What the pipelines of one device are found in, whichever painter, format or thread asked
/// for them first. A clone names the same table.
///
/// A pipeline is found by its descriptor, whose shaders and layout are handles, and a handle
/// is equal to itself alone. So a pipeline takes its layout from this table by type
/// ([`PipelineLayout`]) and its shaders from [`Shaders`].
///
/// An object stays until the device goes, and the table with it, or until [`Self::forget`].
#[derive(Clone, Debug, Default)]
pub(crate) struct PipelineTable {
    shaders: Shaders,
    group_layouts: InternTable<Box<[wgpu::BindGroupLayoutEntry]>, GroupLayout>,
    pipeline_layouts: InternTable<Box<[Option<GroupLayout>]>, PipelineLayout>,
    pipelines: InternTable<PipelineState, wgpu::RenderPipeline>,
    #[cfg(all(test, feature = "testing"))]
    pub(crate) watch: watch::Watch,
}

/// The layout of a bind group, one object a device for equal entries:
/// `PipelineDevice::bind_group_layout` makes it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct GroupLayout {
    handle: wgpu::BindGroupLayout,
    /// What it binds, which wgpu does not tell.
    #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
    entries: Arc<[wgpu::BindGroupLayoutEntry]>,
}

impl Deref for GroupLayout {
    type Target = wgpu::BindGroupLayout;

    fn deref(&self) -> &Self::Target {
        &self.handle
    }
}

/// The layout of a pipeline, one a device for equal groups: `PipelineDevice::pipeline_layout`
/// names it, and wgpu makes it with the first pipeline over it.
///
/// A clone names the same layout, and a layout is equal to itself alone.
#[derive(Clone, Debug)]
pub(crate) struct PipelineLayout(Arc<LaidOut>);

#[derive(Debug)]
struct LaidOut {
    label: Box<str>,
    groups: Box<[Option<GroupLayout>]>,
    /// A driver may take a fifth of a second for each it has not seen before, so the thread that
    /// lays out what a window may draw with does not make them, one after another: each is made
    /// by whichever thread builds a pipeline over it.
    made: BuiltOnce<wgpu::PipelineLayout>,
}

impl PartialEq for PipelineLayout {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for PipelineLayout {}

impl Hash for PipelineLayout {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.0).hash(state);
    }
}

impl PipelineLayout {
    /// What each group binds.
    #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
    pub(super) fn groups(&self) -> Vec<Group<'_>> {
        let groups = self.0.groups.iter();
        groups
            .map(|group| group.as_ref().map(|group| &*group.entries))
            .collect()
    }

    /// Whether wgpu's object is there.
    #[cfg(all(test, feature = "testing"))]
    pub(super) fn is_made(&self) -> bool {
        self.0.made.get().is_some()
    }

    /// wgpu's object on `device`, the one the layout is of, made the first time any thread asks;
    /// and whether the device refused it, so that the next that asks makes it again.
    fn make(&self, device: &wgpu::Device) -> (wgpu::PipelineLayout, bool) {
        let LaidOut {
            label,
            groups,
            made,
        } = &*self.0;
        let (object, object_origin) = made.get_or_build(|| {
            let groups: Vec<_> = groups.iter().map(|group| group.as_deref()).collect();
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0513 §1: the one site that creates a pipeline layout"
            )]
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &groups,
                immediate_size: 0,
            })
        });
        (
            object,
            object_origin == ObjectOrigin::Built && made.is_empty(),
        )
    }
}

impl PipelineTable {
    /// The engine's own shaders.
    pub(crate) fn shaders(&self) -> &Shaders {
        &self.shaders
    }

    pub(super) fn group_layout(
        &self,
        device: &wgpu::Device,
        label: &str,
        entries: &[wgpu::BindGroupLayoutEntry],
    ) -> GroupLayout {
        let (layout, _) = self.group_layouts.get_or_build(entries.into(), || {
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0513 §1: the one site that creates a bind group layout"
            )]
            let handle = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            });
            GroupLayout {
                handle,
                #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
                entries: entries.into(),
            }
        });
        layout
    }

    pub(super) fn pipeline_layout(
        &self,
        label: &str,
        groups: &[Option<&GroupLayout>],
    ) -> PipelineLayout {
        let groups: Box<[_]> = groups.iter().map(|group| group.cloned()).collect();
        let (layout, _) = self.pipeline_layouts.get_or_build(groups.clone(), || {
            PipelineLayout(Arc::new(LaidOut {
                label: label.into(),
                groups,
                made: BuiltOnce::default(),
            }))
        });
        layout
    }

    /// wgpu's object of `layout` on `device`, made the first time any thread asks.
    ///
    /// A layout the device refused leaves the table: a group of it may be what was refused, and
    /// each try makes another group.
    pub(super) fn made(
        &self,
        layout: &PipelineLayout,
        device: &wgpu::Device,
    ) -> wgpu::PipelineLayout {
        let (made, refused) = layout.make(device);
        if refused {
            self.pipeline_layouts
                .let_go(&layout.0.groups, |held| held == layout);
        }
        made
    }

    /// The pipeline `descriptor` describes over `layout`, created by `create` where the table
    /// has none.
    pub(super) fn render_pipeline(
        &self,
        layout: &PipelineLayout,
        descriptor: &PipelineDescriptor<'_>,
        create: impl FnOnce() -> wgpu::RenderPipeline,
    ) -> (wgpu::RenderPipeline, ObjectOrigin) {
        self.pipelines
            .get_or_build(PipelineState::of(layout, descriptor), create)
    }

    /// Lets every object go, for a browser's WebGPU alone: it answers whether it refused one
    /// after the frame, so an invalid object may be held here (ADR-0513, Failure paths).
    pub(crate) fn forget(&self) {
        self.shaders.forget();
        self.group_layouts.forget();
        self.pipeline_layouts.forget();
        self.pipelines.forget();
    }

    /// How many of the pipeline layouts asked for are made.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn layouts_made(&self) -> usize {
        let layouts = self.pipeline_layouts.built().into_iter();
        layouts.filter(|(_, layout)| layout.is_made()).count()
    }

    /// How many pipeline layouts the table holds, made or not.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn layouts(&self) -> usize {
        self.pipeline_layouts.keys().len()
    }

    /// How many pipelines the table holds.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn pipelines(&self) -> usize {
        self.pipelines.keys().len()
    }
}

/// What a render pipeline is made from, its labels apart: the key it is found by.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct PipelineState {
    layout: PipelineLayout,
    vertex: StageState,
    buffers: Box<[Option<BufferState>]>,
    fragment: Option<(StageState, Box<[Option<wgpu::ColorTargetState>]>)>,
    primitive: wgpu::PrimitiveState,
    depth_stencil: Option<wgpu::DepthStencilState>,
    multisample: wgpu::MultisampleState,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct StageState {
    shader: Shader,
    entry_point: Box<str>,
    /// Each override by its bits: a constant that compares unequal to itself is still one key.
    constants: Box<[(Box<str>, u64)]>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct BufferState {
    array_stride: wgpu::BufferAddress,
    step_mode: wgpu::VertexStepMode,
    attributes: Box<[wgpu::VertexAttribute]>,
}

impl PipelineState {
    /// Every struct is taken apart by name, so a field added to one is part of the key or does
    /// not compile.
    fn of(layout: &PipelineLayout, descriptor: &PipelineDescriptor<'_>) -> Self {
        let PipelineDescriptor {
            label: _,
            vertex,
            buffers,
            fragment,
            primitive,
            depth_stencil,
            multisample,
        } = descriptor;
        Self {
            layout: layout.clone(),
            vertex: StageState::of(*vertex),
            buffers: buffers
                .iter()
                .map(|buffer| {
                    buffer.as_ref().map(|buffer| {
                        let wgpu::VertexBufferLayout {
                            array_stride,
                            step_mode,
                            attributes,
                        } = buffer;
                        BufferState {
                            array_stride: *array_stride,
                            step_mode: *step_mode,
                            attributes: (*attributes).into(),
                        }
                    })
                })
                .collect(),
            fragment: fragment.map(|(stage, targets)| (StageState::of(stage), targets.into())),
            primitive: *primitive,
            depth_stencil: depth_stencil.clone(),
            multisample: *multisample,
        }
    }
}

impl StageState {
    fn of(stage: Stage<'_>) -> Self {
        let Stage {
            shader,
            entry_point,
            constants,
        } = stage;
        Self {
            shader: shader.clone(),
            entry_point: entry_point.into(),
            constants: constants
                .iter()
                .map(|(name, value)| ((*name).into(), value.to_bits()))
                .collect(),
        }
    }
}

/// What a test sees and holds of the pipelines a table creates.
#[cfg(all(test, feature = "testing"))]
pub(crate) mod watch {
    use std::sync::{Arc, mpsc};

    use flui_foundation::sync::CrossThreadMutex;

    #[derive(Clone, Debug, Default)]
    pub(crate) struct Watch(Arc<CrossThreadMutex<WatchLog>>);

    #[derive(Debug, Default)]
    struct WatchLog {
        begun: Vec<String>,
        compiled: Vec<String>,
        /// The labels of the pipelines whose shaders were not written as HLSL.
        without_hlsl: Vec<String>,
        hold: Option<Hold>,
        refused: Option<&'static str>,
    }

    #[derive(Debug)]
    struct Hold {
        label: &'static str,
        reached: mpsc::Sender<()>,
        released: mpsc::Receiver<()>,
    }

    /// A build that stands still once a thread has begun it.
    pub(crate) struct HeldBuild {
        reached: mpsc::Receiver<()>,
        release: mpsc::Sender<()>,
    }

    impl HeldBuild {
        /// Waits until a thread has begun the build.
        pub(crate) fn reached(&self) {
            self.reached
                .recv()
                .expect("BUG: a held build reports that a thread began it");
        }

        /// Lets the build go on, as dropping this does.
        pub(crate) fn release(self) {
            let _ = self.release.send(());
        }
    }

    impl Watch {
        /// Holds the next build of the pipeline labelled `label`, on whichever thread it runs.
        pub(crate) fn hold(&self, label: &'static str) -> HeldBuild {
            let (reached, seen) = mpsc::channel();
            let (release, released) = mpsc::channel();
            self.0.lock().hold = Some(Hold {
                label,
                reached,
                released,
            });
            HeldBuild {
                reached: seen,
                release,
            }
        }

        /// Has the device refuse something in the next build of the pipeline labelled `label`,
        /// as it refuses the pipeline itself.
        pub(crate) fn refuse(&self, label: &'static str) {
            self.0.lock().refused = Some(label);
        }

        /// The labels of the pipelines created so far, in the order their builds began.
        pub(crate) fn begun(&self) -> Vec<String> {
            self.0.lock().begun.clone()
        }

        /// The texts of the shaders compiled since the last call, one for each time.
        pub(crate) fn take_compiled(&self) -> Vec<String> {
            std::mem::take(&mut self.0.lock().compiled)
        }

        /// The labels of the pipelines whose shaders were to be written as HLSL and were not.
        pub(crate) fn without_hlsl(&self) -> Vec<String> {
            self.0.lock().without_hlsl.clone()
        }

        pub(in crate::device) fn record_missing_hlsl(&self, label: &str) {
            self.0.lock().without_hlsl.push(label.to_owned());
        }

        pub(in crate::device) fn compiled(&self, wgsl: &str) {
            self.0.lock().compiled.push(wgsl.to_owned());
        }

        pub(in crate::device) fn on_build_started(&self, device: &wgpu::Device, label: &str) {
            let (hold, refused) = {
                let mut watch_log = self.0.lock();
                watch_log.begun.push(label.to_owned());
                (
                    watch_log.hold.take_if(|hold| hold.label == label),
                    watch_log.refused.take_if(|refused| *refused == label),
                )
            };
            if let Some(hold) = hold {
                let _ = hold.reached.send(());
                // An error is the test letting go of its end.
                let _ = hold.released.recv();
            }
            if refused.is_some() {
                crate::tests::support::refused_allocation(device);
            }
        }
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::{PipelineDescriptor, PipelineState, PipelineTable, Stage};
    use crate::{device::pipeline_device::PipelineSource, record::vertex::Vertex, tests::support};

    /// A pipeline is found by everything that makes it another pipeline, and by nothing else:
    /// two descriptors that differ in one state are two keys, and two that differ in their
    /// labels are one, an override that is no number included.
    ///
    /// Red-check: leave a field such as `primitive` or `multisample` out of
    /// `PipelineState::of` and the change of that field finds the first pipeline.
    /// ```diff
    /// src/device/pipeline_table.rs
    /// -            primitive: *primitive,
    /// +            primitive: wgpu::PrimitiveState::default(),
    /// ```
    /// ```diff
    /// src/device/pipeline_table.rs
    /// -            multisample: *multisample,
    /// +            multisample: wgpu::MultisampleState::default(),
    /// ```
    /// Hash the labels and the last two descriptors are two keys.
    /// ```diff
    /// src/device/pipeline_table.rs
    ///  struct PipelineState {
    /// +    label: String,
    ///  layout: PipelineLayout,
    /// @@
    /// +            label: descriptor.label.to_string(),
    ///  layout: layout.clone(),
    /// ```
    #[test]
    fn each_state_of_a_pipeline_is_part_of_its_key() {
        let device = support::noop_device();
        let source = PipelineSource::default();
        let gpu = source.ahead(&device);
        let shader = gpu.shader("one", crate::shaders::BLIT);
        let other = gpu.shader("other", crate::shaders::CLIP_MASK);
        let layout = gpu.pipeline_layout("none", &[]);
        let group = gpu.bind_group_layout("empty", &[]);
        let with_group = gpu.pipeline_layout("one", &[Some(&group)]);

        let not_a_number = [("gain", f64::NAN)];
        let targets = [Some(wgpu::ColorTargetState::from(
            wgpu::TextureFormat::Rgba8Unorm,
        ))];
        let other_targets = [Some(wgpu::ColorTargetState::from(
            wgpu::TextureFormat::Bgra8Unorm,
        ))];
        let plain = PipelineDescriptor {
            label: "plain",
            vertex: Stage::new(&shader, "vs_main"),
            buffers: &[],
            fragment: Some((Stage::new(&shader, "fs_main"), &targets)),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
        };
        let buffers = [Some(Vertex::layout())];
        let mut by_instance = Vertex::layout();
        by_instance.step_mode = wgpu::VertexStepMode::Instance;
        let by_instance = [Some(by_instance)];
        let mut wider = Vertex::layout();
        wider.array_stride += 4;
        let wider = [Some(wider)];
        let mut fewer = Vertex::layout();
        fewer.attributes = &fewer.attributes[1..];
        let fewer = [Some(fewer)];
        let with_buffers = |buffers| PipelineDescriptor {
            buffers,
            ..plain.clone()
        };
        let with_vertex = |vertex| PipelineDescriptor {
            vertex,
            ..plain.clone()
        };
        let with_fragment = |fragment| PipelineDescriptor {
            fragment,
            ..plain.clone()
        };
        let descriptors = [
            plain.clone(),
            with_buffers(&buffers),
            with_buffers(&by_instance),
            with_buffers(&wider),
            with_buffers(&fewer),
            with_vertex(Stage::new(&other, "vs_main")),
            with_vertex(Stage::new(&shader, "vs_other")),
            with_vertex(Stage::new(&shader, "vs_main").with_constants(&[("gain", 1.0)])),
            with_vertex(Stage::new(&shader, "vs_main").with_constants(&not_a_number)),
            with_fragment(None),
            with_fragment(Some((Stage::new(&other, "fs_main"), &targets))),
            with_fragment(Some((Stage::new(&shader, "fs_other"), &targets))),
            with_fragment(Some((Stage::new(&shader, "fs_main"), &other_targets))),
            PipelineDescriptor {
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                ..plain.clone()
            },
            PipelineDescriptor {
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth16Unorm,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                ..plain.clone()
            },
            PipelineDescriptor {
                multisample: wgpu::MultisampleState {
                    count: 4,
                    ..Default::default()
                },
                ..plain.clone()
            },
        ];
        let mut keys: Vec<PipelineState> = descriptors
            .iter()
            .map(|descriptor| PipelineState::of(&layout, descriptor))
            .collect();
        keys.push(PipelineState::of(&with_group, &plain));
        for (index, key) in keys.iter().enumerate() {
            let same = keys.iter().position(|other| other == key);
            assert_eq!(same, Some(index), "a key of its own");
        }
        for (descriptor, key) in descriptors.iter().zip(&keys) {
            let renamed = PipelineDescriptor {
                label: "renamed",
                ..descriptor.clone()
            };
            assert_eq!(&PipelineState::of(&layout, &renamed), key);
        }
    }

    /// Layouts are found by their entries and their groups, so that two pipelines of one state
    /// that name them apart are one key; and what was let go is made anew.
    ///
    /// Red-check: leave `pipeline_layouts` out of `PipelineTable::forget` and the layout after it
    /// is the one before.
    /// ```diff
    /// src/device/pipeline_table.rs
    /// -        self.pipeline_layouts.forget();
    /// ```
    /// Make a layout without asking `InternTable` and two of equal groups differ.
    /// ```diff
    /// src/device/pipeline_table.rs
    /// +        self.pipeline_layouts.forget();
    ///  let groups: Box<[_]> = groups.iter().map(|group| group.cloned()).collect();
    /// ```
    #[test]
    fn equal_layouts_are_one_object_until_the_table_is_emptied() {
        let device = support::noop_device();
        let table = PipelineTable::default();
        let entry = wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let group = table.group_layout(&device, "one", &[entry]);
        assert_eq!(group, table.group_layout(&device, "again", &[entry]));
        assert_ne!(group, table.group_layout(&device, "empty", &[]));
        let layout = table.pipeline_layout("one", &[Some(&group)]);
        let again = table.pipeline_layout("again", &[Some(&group)]);
        assert_eq!(layout, again);
        assert_ne!(
            layout,
            table.pipeline_layout("twice", &[Some(&group), Some(&group)])
        );

        table.forget();
        // The driver's side of wgpu hands an equal group layout out again while one lives; a
        // pipeline layout it makes anew.
        let group = table.group_layout(&device, "one", &[entry]);
        assert_ne!(layout, table.pipeline_layout("one", &[Some(&group)]));
    }
}
