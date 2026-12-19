//! The fragment programs an application registers with a context, whose
//! pipelines the context builds ahead of the frames and keeps through a
//! memory trim and a device rebuild (ADR-0456 §1).

use std::sync::Arc;

use flui_painting::paint::{BlendMode, FragmentProgram};
use smallvec::SmallVec;

use crate::pipelines::fragment_program::{ProgramGeometry, shader_fill_draw_mode};

/// A fragment program and the draws of it a context builds pipelines for
/// ahead of the frames: the blend modes it is drawn under and whether it
/// fills a rectangle, a mesh or both.
///
/// The context builds one pipeline for each blend mode a draw of the
/// program uses: a mode the frame composites through an isolated layer (an
/// advanced mode, or one whose coverage does not fold into its alpha) draws
/// the program under `SrcOver`, so it shares that pipeline.
#[derive(Clone, Debug)]
pub struct ProgramPrecompileSpec {
    program: FragmentProgram,
    blend_modes: SmallVec<[BlendMode; 2]>,
    quad: bool,
    mesh: bool,
}

impl ProgramPrecompileSpec {
    /// `program` drawn under `SrcOver` over a rectangle, the draw of a
    /// `Shader::fragment` paint.
    #[must_use]
    pub fn new(program: FragmentProgram) -> Self {
        Self {
            program,
            blend_modes: smallvec::smallvec![BlendMode::SrcOver],
            quad: true,
            mesh: false,
        }
    }

    /// The blend modes the program is drawn under, in place of `SrcOver`.
    #[must_use]
    pub fn blend_modes(mut self, modes: impl IntoIterator<Item = BlendMode>) -> Self {
        self.blend_modes.clear();
        for mode in modes {
            if !self.blend_modes.contains(&mode) {
                self.blend_modes.push(mode);
            }
        }
        self
    }

    /// Whether the program fills a rectangle (a `draw_rect`, a rounded rect
    /// or a path's bounds); `true` unless set.
    #[must_use]
    pub fn quad(mut self, quad: bool) -> Self {
        self.quad = quad;
        self
    }

    /// Whether the program fills a mesh (`draw_vertices`); `false` unless
    /// set.
    #[must_use]
    pub fn mesh(mut self, mesh: bool) -> Self {
        self.mesh = mesh;
        self
    }

    /// The program the spec builds pipelines for.
    #[must_use]
    pub fn program(&self) -> &FragmentProgram {
        &self.program
    }

    /// Every pipeline key of the program the spec asks for: each blend mode
    /// as a frame draws it, under each geometry, without repeats.
    pub(crate) fn pipelines(&self) -> SmallVec<[(BlendMode, ProgramGeometry); 4]> {
        let geometries = [
            (self.quad, ProgramGeometry::Quad),
            (self.mesh, ProgramGeometry::Mesh),
        ];
        let mut keys = SmallVec::new();
        for mode in self.blend_modes.iter().copied().map(shader_fill_draw_mode) {
            for (wanted, geometry) in geometries {
                if wanted && !keys.contains(&(mode, geometry)) {
                    keys.push((mode, geometry));
                }
            }
        }
        keys
    }
}

/// The specs a context holds, shared with every set it builds and with the
/// warm-up's copies of them, which outlive a memory trim and a device
/// rebuild: the context keeps the list, and a set built after either takes
/// it again.
pub(crate) type RegisteredPrograms = Arc<[ProgramPrecompileSpec]>;

/// The registered list with `spec` in it, in place of an earlier spec of the
/// same program.
pub(crate) fn with_program(
    registered: &RegisteredPrograms,
    spec: ProgramPrecompileSpec,
) -> RegisteredPrograms {
    let id = spec.program.id();
    registered
        .iter()
        .filter(|held| held.program.id() != id)
        .cloned()
        .chain(std::iter::once(spec))
        .collect()
}

/// The registered list without the spec of the program `id` names.
pub(crate) fn without_program(
    registered: &RegisteredPrograms,
    id: std::num::NonZeroU64,
) -> RegisteredPrograms {
    registered
        .iter()
        .filter(|held| held.program.id() != id)
        .cloned()
        .collect()
}
