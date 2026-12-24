//! The layouts, shader modules and render pipelines of one device, each created once
//! (ADR-0513 §1).

use std::{num::NonZeroU32, ops::Deref};

use crate::device::{
    built_once::{Found, Interned},
    shader_modules::ShaderModules,
};

/// What the pipelines of one device are found in, whichever painter, format or thread asked
/// for them first. A clone names the same table.
///
/// A pipeline is found by its descriptor, whose modules and layout are handles, and a handle
/// is equal to itself alone. So a pipeline takes its layout from this table by type
/// ([`PipelineLayout`]) and its modules from [`ShaderModules`].
///
/// An object stays until the device goes, and the table with it, or until [`Self::forget`].
#[derive(Clone, Debug, Default)]
pub(crate) struct PipelineTable {
    modules: ShaderModules,
    group_layouts: Interned<Box<[wgpu::BindGroupLayoutEntry]>, GroupLayout>,
    pipeline_layouts: Interned<Box<[Option<GroupLayout>]>, PipelineLayout>,
    pipelines: Interned<PipelineState, wgpu::RenderPipeline>,
    #[cfg(all(test, feature = "testing"))]
    pub(crate) watch: watch::Watch,
}

/// The layout of a bind group, one object a device for equal entries:
/// `PipelineDevice::bind_group_layout` makes it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct GroupLayout(wgpu::BindGroupLayout);

impl Deref for GroupLayout {
    type Target = wgpu::BindGroupLayout;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// The layout of a pipeline, one object a device for equal groups:
/// `PipelineDevice::pipeline_layout` makes it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PipelineLayout(pub(super) wgpu::PipelineLayout);

impl PipelineTable {
    /// The engine's shader modules compiled so far.
    pub(crate) fn modules(&self) -> &ShaderModules {
        &self.modules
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
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            });
            GroupLayout(layout)
        });
        layout
    }

    pub(super) fn pipeline_layout(
        &self,
        device: &wgpu::Device,
        label: &str,
        groups: &[Option<&GroupLayout>],
    ) -> PipelineLayout {
        let key = groups.iter().map(|group| group.cloned()).collect();
        let (layout, _) = self.pipeline_layouts.get_or_build(key, || {
            let groups: Vec<_> = groups.iter().map(|group| group.map(Deref::deref)).collect();
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0513 §1: the one site that creates a pipeline layout"
            )]
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &groups,
                immediate_size: 0,
            });
            PipelineLayout(layout)
        });
        layout
    }

    /// The pipeline `descriptor` describes over `layout`, created by `create` where the table
    /// has none.
    pub(super) fn render_pipeline(
        &self,
        layout: &PipelineLayout,
        descriptor: &wgpu::RenderPipelineDescriptor<'_>,
        create: impl FnOnce() -> wgpu::RenderPipeline,
    ) -> (wgpu::RenderPipeline, Found) {
        self.pipelines
            .get_or_build(PipelineState::of(layout, descriptor), create)
    }

    /// Lets every object go, for a browser's WebGPU alone: it answers whether it refused one
    /// after the frame, so an invalid object may be held here (ADR-0513, Failure paths).
    pub(crate) fn forget(&self) {
        self.modules.forget();
        self.group_layouts.forget();
        self.pipeline_layouts.forget();
        self.pipelines.forget();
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
    primitive: wgpu::PrimitiveState,
    depth_stencil: Option<wgpu::DepthStencilState>,
    multisample: wgpu::MultisampleState,
    fragment: Option<(StageState, Box<[Option<wgpu::ColorTargetState>]>)>,
    multiview_mask: Option<NonZeroU32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct StageState {
    module: wgpu::ShaderModule,
    entry_point: Option<Box<str>>,
    /// Each override by its bits: a constant that compares unequal to itself is still one key.
    constants: Box<[(Box<str>, u64)]>,
    zero_initialize_workgroup_memory: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct BufferState {
    array_stride: wgpu::BufferAddress,
    step_mode: wgpu::VertexStepMode,
    attributes: Box<[wgpu::VertexAttribute]>,
}

impl PipelineState {
    /// Every struct of wgpu's is taken apart by name, so a field a later wgpu adds is part of
    /// the key or does not compile.
    fn of(layout: &PipelineLayout, descriptor: &wgpu::RenderPipelineDescriptor<'_>) -> Self {
        let wgpu::RenderPipelineDescriptor {
            label: _,
            // The seam's to name: `layout` and the driver's cache.
            layout: _,
            cache: _,
            vertex,
            primitive,
            depth_stencil,
            multisample,
            fragment,
            multiview_mask,
        } = descriptor;
        let wgpu::VertexState {
            module,
            entry_point,
            compilation_options,
            buffers,
        } = vertex;
        Self {
            layout: layout.clone(),
            vertex: StageState::of(module, *entry_point, compilation_options),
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
            primitive: *primitive,
            depth_stencil: depth_stencil.clone(),
            multisample: *multisample,
            fragment: fragment.as_ref().map(|fragment| {
                let wgpu::FragmentState {
                    module,
                    entry_point,
                    compilation_options,
                    targets,
                } = fragment;
                (
                    StageState::of(module, *entry_point, compilation_options),
                    (*targets).into(),
                )
            }),
            multiview_mask: *multiview_mask,
        }
    }
}

impl StageState {
    fn of(
        module: &wgpu::ShaderModule,
        entry_point: Option<&str>,
        options: &wgpu::PipelineCompilationOptions<'_>,
    ) -> Self {
        let wgpu::PipelineCompilationOptions {
            constants,
            zero_initialize_workgroup_memory,
        } = options;
        Self {
            module: module.clone(),
            entry_point: entry_point.map(Into::into),
            constants: constants
                .iter()
                .map(|(name, value)| ((*name).into(), value.to_bits()))
                .collect(),
            zero_initialize_workgroup_memory: *zero_initialize_workgroup_memory,
        }
    }
}

/// What a test sees and holds of the pipelines a table creates.
#[cfg(all(test, feature = "testing"))]
pub(crate) mod watch {
    use std::sync::{Arc, mpsc};

    use flui_foundation::sync::CrossThreadMutex;

    #[derive(Clone, Debug, Default)]
    pub(crate) struct Watch(Arc<CrossThreadMutex<Watched>>);

    #[derive(Debug, Default)]
    struct Watched {
        begun: Vec<String>,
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

        pub(in crate::device) fn begins(&self, device: &wgpu::Device, label: Option<&str>) {
            let (hold, refused) = {
                let mut watched = self.0.lock();
                let label = label.unwrap_or_default();
                watched.begun.push(label.to_owned());
                (
                    watched.hold.take_if(|hold| hold.label == label),
                    watched.refused.take_if(|refused| *refused == label),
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
    use super::{PipelineState, PipelineTable};
    use crate::{device::pipeline_device::PipelineSource, record::vertex::Vertex, tests::support};

    /// A pipeline is found by everything that makes it another pipeline, and by nothing else:
    /// two descriptors that differ in one state are two keys, and two that differ in their
    /// labels are one, an override that is no number included.
    ///
    /// Red-check: leave any field out of `PipelineState::of` and the change of that field finds
    /// the first pipeline; hash the labels and the last two descriptors are two keys.
    #[test]
    fn each_state_of_a_pipeline_is_part_of_its_key() {
        let device = support::noop_device();
        let source = PipelineSource::default();
        let gpu = source.ahead(&device);
        let module = gpu.shader_module("one", crate::shaders::BLIT);
        let other = gpu.shader_module("other", crate::shaders::CLIP_MASK);
        let layout = gpu.pipeline_layout("none", &[]);
        let group = gpu.bind_group_layout("empty", &[]);
        let with_group = gpu.pipeline_layout("one", &[Some(&group)]);

        let options = |zeroed, constants| wgpu::PipelineCompilationOptions {
            constants,
            zero_initialize_workgroup_memory: zeroed,
        };
        let not_a_number = [("gain", f64::NAN)];
        let vertex = |module, entry_point, options| wgpu::VertexState {
            module,
            entry_point,
            compilation_options: options,
            buffers: &[],
        };
        let targets = [Some(wgpu::ColorTargetState::from(
            wgpu::TextureFormat::Rgba8Unorm,
        ))];
        let other_targets = [Some(wgpu::ColorTargetState::from(
            wgpu::TextureFormat::Bgra8Unorm,
        ))];
        let fragment = |module, entry_point, targets| wgpu::FragmentState {
            module,
            entry_point,
            compilation_options: options(true, &[]),
            targets,
        };
        let plain = wgpu::RenderPipelineDescriptor {
            label: Some("plain"),
            layout: None,
            vertex: vertex(&module, Some("vs_main"), options(true, &[])),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(fragment(&module, Some("fs_main"), &targets)),
            multiview_mask: None,
            cache: None,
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
        let with_buffers = |buffers| {
            let mut descriptor = plain.clone();
            descriptor.vertex.buffers = buffers;
            descriptor
        };
        let with_vertex = |vertex| wgpu::RenderPipelineDescriptor {
            vertex,
            ..plain.clone()
        };
        let with_fragment = |fragment| wgpu::RenderPipelineDescriptor {
            fragment,
            ..plain.clone()
        };
        let descriptors = [
            plain.clone(),
            with_buffers(&buffers),
            with_buffers(&by_instance),
            with_buffers(&wider),
            with_buffers(&fewer),
            with_vertex(vertex(&other, Some("vs_main"), options(true, &[]))),
            with_vertex(vertex(&module, Some("vs_other"), options(true, &[]))),
            with_vertex(vertex(&module, None, options(true, &[]))),
            with_vertex(vertex(&module, Some("vs_main"), options(false, &[]))),
            with_vertex(vertex(
                &module,
                Some("vs_main"),
                options(true, &[("gain", 1.0)]),
            )),
            with_vertex(vertex(
                &module,
                Some("vs_main"),
                options(true, &not_a_number),
            )),
            with_fragment(None),
            with_fragment(Some(fragment(&other, Some("fs_main"), &targets))),
            with_fragment(Some(fragment(&module, Some("fs_other"), &targets))),
            with_fragment(Some(fragment(&module, Some("fs_main"), &other_targets))),
            wgpu::RenderPipelineDescriptor {
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                ..plain.clone()
            },
            wgpu::RenderPipelineDescriptor {
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth16Unorm,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                ..plain.clone()
            },
            wgpu::RenderPipelineDescriptor {
                multisample: wgpu::MultisampleState {
                    count: 4,
                    ..Default::default()
                },
                ..plain.clone()
            },
            wgpu::RenderPipelineDescriptor {
                multiview_mask: std::num::NonZeroU32::new(3),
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
            let renamed = wgpu::RenderPipelineDescriptor {
                label: Some("renamed"),
                ..descriptor.clone()
            };
            assert_eq!(&PipelineState::of(&layout, &renamed), key);
        }
    }

    /// Layouts are found by their entries and their groups, so that two pipelines of one state
    /// that name them apart are one key; and what was let go is made anew.
    ///
    /// Red-check: leave `pipeline_layouts` out of `PipelineTable::forget` and the layout after it
    /// is the one before; make a layout without asking `Interned` and two of equal groups differ.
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
        let layout = table.pipeline_layout(&device, "one", &[Some(&group)]);
        let again = table.pipeline_layout(&device, "again", &[Some(&group)]);
        assert_eq!(layout, again);
        assert_ne!(
            layout,
            table.pipeline_layout(&device, "twice", &[Some(&group), Some(&group)])
        );

        table.forget();
        // The driver's side of wgpu hands an equal group layout out again while one lives; a
        // pipeline layout it makes anew.
        let group = table.group_layout(&device, "one", &[entry]);
        assert_ne!(
            layout,
            table.pipeline_layout(&device, "one", &[Some(&group)])
        );
    }
}
