//! The two meshes an instanced draw is made of: a quad, and the ring and the middle of a box.
//!
//! One vertex buffer and one index buffer hold both, so a draw chooses between them by its range of
//! indices and binds nothing.

use std::ops::Range;

use wgpu::util::DeviceExt as _;

use crate::{device::encoder::CountedPass, record::command_ir::GradientForm};

/// The unit square, clockwise from its top left, once for a quad and once for each part of a box:
/// the outside of its ring, the two points at each corner where the ring meets the middle, the
/// one on the horizontal side first, and the same two points of the middle. Twice the part added
/// to a corner is how `include/box_parts.wgsl` tells them.
#[rustfmt::skip]
const VERTICES: [[f32; 2]; 24] = [
    [0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0],
    [0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0],
    [2.0, 2.0], [3.0, 2.0], [3.0, 3.0], [2.0, 3.0],
    [4.0, 4.0], [5.0, 4.0], [5.0, 5.0], [4.0, 5.0],
    [6.0, 6.0], [7.0, 6.0], [7.0, 7.0], [6.0, 7.0],
    [8.0, 8.0], [9.0, 8.0], [9.0, 9.0], [8.0, 9.0],
];

#[rustfmt::skip]
const INDICES: [u16; 60] = [
    // The quad.
    0, 1, 2,  0, 2, 3,
    // The ring: its top, right, bottom and left side, each before the corner that follows it.
    4, 5, 9,  4, 9, 8,  5, 13, 9,
    5, 6, 14,  5, 14, 13,  6, 10, 14,
    6, 7, 11,  6, 11, 10,  7, 15, 11,
    7, 4, 12,  7, 12, 15,  4, 8, 12,
    // The middle: between the horizontal sides and the corners' chords, and the rest.
    20, 16, 17,  20, 17, 21,
    20, 21, 22,  20, 22, 23,
    23, 22, 18,  23, 18, 19,
];

/// The indices of a quad.
pub(super) const QUAD: Range<u32> = 0..6;

/// The indices of a box in two parts.
const BOX: Range<u32> = 6..60;

/// The buffers of the two meshes.
#[derive(Debug)]
pub(crate) struct QuadMeshes {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    /// Draw a box by the quad, edge formula and all, which is what its two parts are compared with.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) draws_boxes_whole: bool,
}

impl QuadMeshes {
    pub(super) fn new(device: &wgpu::Device) -> Self {
        let buffer = |label, contents, usage| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage,
            })
        };
        Self {
            vertices: buffer(
                "Quad Vertices",
                bytemuck::cast_slice(&VERTICES),
                wgpu::BufferUsages::VERTEX,
            ),
            indices: buffer(
                "Quad Indices",
                bytemuck::cast_slice(&INDICES),
                wgpu::BufferUsages::INDEX,
            ),
            #[cfg(all(test, feature = "testing"))]
            draws_boxes_whole: false,
        }
    }

    /// The indices a shader with `include/box_parts.wgsl` draws a box by.
    #[cfg_attr(
        not(all(test, feature = "testing")),
        expect(
            clippy::unused_self,
            reason = "a test asks its meshes for the box drawn whole"
        )
    )]
    pub(super) const fn of_box(&self) -> Range<u32> {
        #[cfg(all(test, feature = "testing"))]
        if self.draws_boxes_whole {
            return QUAD;
        }
        BOX
    }

    /// The indices the instances of a gradient of `form` are drawn by, where they are no mesh.
    pub(super) fn of_gradient(&self, form: &GradientForm) -> Range<u32> {
        match form {
            GradientForm::WholePixels => QUAD,
            GradientForm::Box | GradientForm::Mesh(_) => self.of_box(),
        }
    }

    /// Binds the vertices at slot 0, and the indices.
    pub(super) fn bind(&self, pass: &mut CountedPass<'_>) {
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint16);
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use bytemuck::Zeroable as _;
    use wgpu::util::DeviceExt as _;

    use super::{BOX, QuadMeshes};
    use crate::{
        record::instancing::RectInstance,
        tests::support::{create_target, readback_bytes, test_device_and_queue},
    };

    const SIZE: (u32, u32) = (320, 320);
    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    /// How often `rect_instanced.wgsl` shades each pixel for `rect`: in the ring, and in the middle.
    fn shaded(rect: RectInstance) -> Vec<[u8; 2]> {
        let (device, queue) = test_device_and_queue("Box Parts");
        let counted = "
            @fragment
            fn fs_counted(in: VertexOutput) -> @location(0) vec4<f32> {
                let is_middle = (in.shape_flags & BOX_FLAG_MIDDLE) != 0u;
                let part = select(vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0), is_middle);
                return vec4<f32>(part / 255.0, 0.0, 0.0);
            }";
        let text = crate::shaders::RECT_INSTANCED_UNCLIPPED.wgsl() + counted;
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0513 §1: the test draws with a pipeline of its own"
        )]
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(text),
        });
        let once_more = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0513 §1: the test draws with a pipeline of its own"
        )]
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[
                    Some(wgpu::VertexBufferLayout {
                        array_stride: 8,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x2],
                    }),
                    Some(RectInstance::layout()),
                ],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_counted"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: FORMAT,
                    blend: Some(wgpu::BlendState {
                        color: once_more,
                        alpha: once_more,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let buffer = |contents: &[u8], usage| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents,
                usage,
            })
        };
        let viewport = [SIZE.0 as f32, SIZE.1 as f32, 0.0, 0.0];
        let viewport = buffer(bytemuck::cast_slice(&viewport), wgpu::BufferUsages::UNIFORM);
        let instance = buffer(bytemuck::bytes_of(&rect), wgpu::BufferUsages::VERTEX);
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: viewport.as_entire_binding(),
            }],
        });
        let (target, view) = create_target(
            &device,
            "Box Parts",
            SIZE.0,
            SIZE.1,
            FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
        {
            let mut pass = encoder.begin_render_pass(
                "Test Pass",
                &wgpu::RenderPassDescriptor {
                    label: None,
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                },
            );
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            QuadMeshes::new(&device).bind(&mut pass);
            pass.set_vertex_buffer(1, instance.slice(..));
            pass.draw_indexed(BOX, 0, 0..1);
        }
        queue.submit(encoder.finish());
        readback_bytes(&device, &queue, &target, SIZE.0, SIZE.1)
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| [pixel[0], pixel[1]])
            .collect()
    }

    /// A box of 300 by 240 whose corners have a radius of 16, in 0.2 radians or upright.
    fn card(turn: f32, stroke_width: f32) -> RectInstance {
        let (sin, cos) = turn.sin_cos();
        let scale = 0.8;
        RectInstance {
            bounds: [-150.0, -120.0, 300.0, 240.0],
            corner_radii: [16.0; 4],
            transform: [scale * cos, scale * sin, -scale * sin, scale * cos],
            transform_translate: [160.0, 160.0],
            stroke_width,
            ..RectInstance::zeroed()
        }
    }

    /// The two parts of a box meet without a seam: each pixel is shaded once, and most of a card
    /// is its middle. The middle of a frame is not shaded.
    ///
    /// Red-check: name a wrong corner in a triangle of the middle and pixels are shaded twice.
    /// ```diff
    /// src/replay/quad.rs
    /// -    20, 16, 17,  20, 17, 21,
    /// +    20, 16, 18,  20, 17, 21,
    /// ```
    #[test]
    fn a_box_shades_each_pixel_once_and_the_edge_of_few() {
        for turn in [0.0, 0.2, 0.785] {
            let filled = shaded(card(turn, 0.0));
            let framed = shaded(card(turn, 1.0));
            let whole = filled
                .iter()
                .filter(|[ring, middle]| ring + middle > 0)
                .count();
            assert!(
                filled.iter().all(|[ring, middle]| ring + middle <= 1),
                "{turn}"
            );
            // What a quad of the box and its fringe covers, by its area.
            let quad = (300.0 * 0.8 + 3.0) * (240.0 * 0.8 + 3.0);
            assert!(
                (whole as f32 - quad).abs() < 300.0,
                "{turn}: {whole} of {quad}"
            );
            let edge = filled.iter().filter(|[ring, _]| *ring > 0).count();
            assert!(
                edge * 12 < whole,
                "{turn}: {edge} of {whole} pay for the edge"
            );
            for (filled, framed) in filled.iter().zip(&framed) {
                assert_eq!(framed[1], 0, "{turn}: the middle of a frame");
                assert!(
                    framed[0] >= filled[0],
                    "{turn}: the ring of a frame is the wider"
                );
            }
            let edge = framed.iter().filter(|[ring, _]| *ring > 0).count();
            assert!(
                edge * 10 < whole,
                "{turn}: {edge} of {whole} pay for a frame"
            );
        }
    }

    /// Which boxes are divided: a filled one whose middle is 1024 pixels
    /// or more, a frame from 512, and none whose middle is less than 8 pixels across.
    ///
    /// Red-check: change `BOX_MIDDLE_AREA` or `BAND_MIDDLE_AREA` twofold, or `BOX_MIDDLE_SIDE` to 6.
    /// ```diff
    /// src/shaders/include/box_parts.wgsl
    /// -const BOX_MIDDLE_AREA: f32 = 1024.0;
    /// +const BOX_MIDDLE_AREA: f32 = 2048.0;
    /// ```
    /// ```diff
    /// src/shaders/include/box_parts.wgsl
    /// -const BAND_MIDDLE_AREA: f32 = 512.0;
    /// +const BAND_MIDDLE_AREA: f32 = 1024.0;
    /// ```
    /// ```diff
    /// src/shaders/include/box_parts.wgsl
    /// -const BOX_MIDDLE_SIDE: f32 = 8.0;
    /// +const BOX_MIDDLE_SIDE: f32 = 6.0;
    /// ```
    #[test]
    fn a_small_or_narrow_box_is_drawn_whole() {
        for (width, height, stroke_width, is_divided) in [
            (40.0, 24.0, 0.0, false),
            (36.0, 36.0, 0.0, true),
            (40.0, 24.0, 1.0, true),
            (28.0, 24.0, 1.0, false),
            (300.0, 10.0, 0.0, false),
            (300.0, 12.0, 0.0, true),
        ] {
            let pixels = shaded(RectInstance {
                bounds: [10.0, 10.0, width, height],
                transform: [1.0, 0.0, 0.0, 1.0],
                stroke_width,
                ..RectInstance::zeroed()
            });
            let ring = pixels.iter().filter(|[ring, _]| *ring == 1).count();
            let whole = (width + 3.0) as usize * (height + 3.0) as usize;
            assert_eq!(
                ring < whole,
                is_divided,
                "{width} by {height}, {stroke_width} wide: {ring} of {whole}"
            );
        }
    }
}
