//! The binary chunk of a `.glb` as its accessors describe it: runs of elements at a stride, every
//! one read inside the view that holds it.

use flui_foundation::geometry::Matrix4;

use super::super::mesh::{MAX_MESH_INDICES, MAX_MESH_VERTICES};
use super::{
    GlbError,
    json::{JsonObject, JsonValue, whole_number},
};

const BYTE: u32 = 5120;
const UNSIGNED_BYTE: u32 = 5121;
const SHORT: u32 = 5122;
const UNSIGNED_SHORT: u32 = 5123;
const UNSIGNED_INT: u32 = 5125;
const FLOAT: u32 = 5126;

/// A range of the binary chunk, and how far apart its elements stand where they are not packed.
struct View {
    offset: usize,
    length: usize,
    stride: Option<usize>,
}

/// `count` elements of `components` numbers in a view.
struct Accessor {
    /// `None` where the file names no view, or puts other values over some of its elements (`sparse`): no
    /// reader here takes either.
    view: Option<usize>,
    offset: usize,
    component_type: u32,
    components: usize,
    count: usize,
}

/// What the accessors of a file read.
pub(super) struct Buffers<'a> {
    binary: &'a [u8],
    views: Vec<View>,
    accessors: Vec<Accessor>,
}

impl<'a> Buffers<'a> {
    /// The views and accessors `root` lists over `binary`. A range past its end is refused by the read
    /// that meets it, so a file may hold one that nothing names.
    pub(super) fn read(root: &JsonObject, binary: &'a [u8]) -> Result<Self, GlbError> {
        let list = |name| root.get(name).and_then(JsonValue::as_arr).unwrap_or(&[]);
        Ok(Self {
            binary,
            views: list("bufferViews")
                .iter()
                .map(View::read)
                .collect::<Result<_, _>>()?,
            accessors: list("accessors")
                .iter()
                .map(Accessor::read)
                .collect::<Result<_, _>>()?,
        })
    }

    /// The bytes of the view `view`.
    pub(super) fn view(&self, view: usize) -> Option<&'a [u8]> {
        let view = self.views.get(view)?;
        let end = view.offset.checked_add(view.length)?;
        self.binary.get(view.offset..end)
    }

    /// How many elements the accessor `at` has.
    pub(super) fn count(&self, at: usize) -> Result<usize, GlbError> {
        Ok(self.accessor(at)?.count)
    }

    /// Vectors of `N` floats, as many as a mesh may have vertices.
    pub(super) fn floats<const N: usize>(&self, at: usize) -> Result<Vec<[f32; N]>, GlbError> {
        let accessor = self.vertices(at, N)?;
        if accessor.component_type != FLOAT {
            return Err(GlbError::InvalidAccessor);
        }
        let read = |element: &[u8]| {
            let mut vector = [0.0; N];
            for (number, bytes) in vector.iter_mut().zip(element.as_chunks::<4>().0) {
                *number = f32::from_le_bytes(*bytes);
            }
            vector
        };
        Ok(self.elements(accessor, 4)?.map(read).collect())
    }

    /// Texture coordinates: floats, or integers whose largest is `1`.
    pub(super) fn texture_coordinates(&self, at: usize) -> Result<Vec<[f32; 2]>, GlbError> {
        let accessor = self.vertices(at, 2)?;
        match accessor.component_type {
            FLOAT => self.floats(at),
            UNSIGNED_BYTE => {
                let read = |uv: &[u8]| [uv[0], uv[1]].map(|part| f32::from(part) / 255.0);
                Ok(self.elements(accessor, 1)?.map(read).collect())
            }
            UNSIGNED_SHORT => {
                let read = |uv: &[u8]| {
                    [[uv[0], uv[1]], [uv[2], uv[3]]]
                        .map(|part| f32::from(u16::from_le_bytes(part)) / 65_535.0)
                };
                Ok(self.elements(accessor, 2)?.map(read).collect())
            }
            _ => Err(GlbError::InvalidAccessor),
        }
    }

    /// The shares of the four joints each vertex follows: floats, or integers without a sign.
    pub(super) fn shares(&self, at: usize) -> Result<Vec<[f32; 4]>, GlbError> {
        if matches!(self.accessor(at)?.component_type, BYTE | SHORT) {
            return Err(GlbError::InvalidAccessor);
        }
        self.normalized(at)
    }

    /// Vectors of four parts, each a float or an integer whose largest is `1`: rotations, joint weights.
    pub(super) fn normalized(&self, at: usize) -> Result<Vec<[f32; 4]>, GlbError> {
        let accessor = self.vertices(at, 4)?;
        let (size, part): (usize, fn(&[u8]) -> f32) = match accessor.component_type {
            FLOAT => return self.floats(at),
            BYTE => (1, |part| {
                (f32::from(part[0].cast_signed()) / 127.0).max(-1.0)
            }),
            UNSIGNED_BYTE => (1, |part| f32::from(part[0]) / 255.0),
            SHORT => (2, |part| {
                (f32::from(i16::from_le_bytes([part[0], part[1]])) / 32_767.0).max(-1.0)
            }),
            UNSIGNED_SHORT => (2, |part| {
                f32::from(u16::from_le_bytes([part[0], part[1]])) / 65_535.0
            }),
            _ => return Err(GlbError::InvalidAccessor),
        };
        let read = |vector: &[u8]| std::array::from_fn(|at| part(&vector[at * size..]));
        Ok(self.elements(accessor, size)?.map(read).collect())
    }

    /// The numbers of the four joints each vertex follows.
    pub(super) fn joints(&self, at: usize) -> Result<Vec<[u16; 4]>, GlbError> {
        let accessor = self.vertices(at, 4)?;
        let (size, number): (usize, fn(&[u8]) -> u16) = match accessor.component_type {
            UNSIGNED_BYTE => (1, |number| u16::from(number[0])),
            UNSIGNED_SHORT => (2, |number| u16::from_le_bytes([number[0], number[1]])),
            _ => return Err(GlbError::InvalidAccessor),
        };
        let read = |vertex: &[u8]| std::array::from_fn(|at| number(&vertex[at * size..]));
        Ok(self.elements(accessor, size)?.map(read).collect())
    }

    /// The first `count` matrices, by their columns.
    pub(super) fn matrices(&self, at: usize, count: usize) -> Result<Vec<Matrix4>, GlbError> {
        let accessor = self.accessor(at)?;
        let is_matrices = accessor.component_type == FLOAT && accessor.components == 16;
        if !is_matrices || accessor.count < count {
            return Err(GlbError::InvalidAccessor);
        }
        let read = |matrix: &[u8]| {
            let mut parts = [0.0; 16];
            for (part, bytes) in parts.iter_mut().zip(matrix.as_chunks::<4>().0) {
                *part = f64::from(f32::from_le_bytes(*bytes));
            }
            Matrix4::from(parts)
        };
        let matrices = self.elements(accessor, 4)?.take(count);
        Ok(matrices.map(read).collect())
    }

    /// The indices of a mesh.
    pub(super) fn indices(&self, at: usize) -> Result<Vec<u32>, GlbError> {
        let accessor = self.accessor(at)?;
        if accessor.components != 1 || accessor.count > MAX_MESH_INDICES {
            return Err(GlbError::InvalidAccessor);
        }
        let size = match accessor.component_type {
            UNSIGNED_BYTE => 1,
            UNSIGNED_SHORT => 2,
            UNSIGNED_INT => 4,
            _ => return Err(GlbError::InvalidAccessor),
        };
        let read = |index: &[u8]| {
            let mut bytes = [0; 4];
            bytes[..size].copy_from_slice(index);
            u32::from_le_bytes(bytes)
        };
        Ok(self.elements(accessor, size)?.map(read).collect())
    }

    fn accessor(&self, at: usize) -> Result<&Accessor, GlbError> {
        self.accessors.get(at).ok_or(GlbError::InvalidAccessor)
    }

    /// The accessor `at` where it holds `components` numbers for each vertex of a mesh.
    fn vertices(&self, at: usize, components: usize) -> Result<&Accessor, GlbError> {
        let accessor = self.accessor(at)?;
        if accessor.components == components && accessor.count <= MAX_MESH_VERTICES {
            Ok(accessor)
        } else {
            Err(GlbError::InvalidAccessor)
        }
    }

    /// The bytes of each element of `accessor`, whose components have `component_bytes` each. All of
    /// them lie in the view before the first is answered.
    fn elements(
        &self,
        accessor: &Accessor,
        component_bytes: usize,
    ) -> Result<impl Iterator<Item = &'a [u8]> + use<'a>, GlbError> {
        let size = component_bytes * accessor.components;
        let run = || {
            let view = accessor.view?;
            let bytes = self.view(view)?;
            let stride = self.views[view].stride.unwrap_or(size);
            if stride < size {
                return None;
            }
            let Some(last) = accessor.count.checked_sub(1) else {
                return Some((&bytes[..0], stride));
            };
            let length = last.checked_mul(stride)?.checked_add(size)?;
            let end = accessor.offset.checked_add(length)?;
            Some((bytes.get(accessor.offset..end)?, stride))
        };
        let (bytes, stride) = run().ok_or(GlbError::InvalidAccessor)?;
        Ok(bytes.chunks(stride).map(move |element| &element[..size]))
    }
}

impl View {
    fn read(item: &JsonValue) -> Result<Self, GlbError> {
        let view = item.as_obj().ok_or(GlbError::MalformedChunk)?;
        let number = |name| whole_number(view, name);
        Ok(Self {
            offset: number("byteOffset")?.unwrap_or(0),
            length: number("byteLength")?.ok_or(GlbError::MalformedChunk)?,
            stride: number("byteStride")?,
        })
    }
}

impl Accessor {
    fn read(item: &JsonValue) -> Result<Self, GlbError> {
        let accessor = item.as_obj().ok_or(GlbError::InvalidAccessor)?;
        let number = |name| whole_number(accessor, name);
        let component_type = accessor.get("componentType").and_then(JsonValue::as_u32);
        let components = match accessor.get("type").and_then(JsonValue::as_str) {
            Some("SCALAR") => 1,
            Some("VEC2") => 2,
            Some("VEC3") => 3,
            Some("VEC4") => 4,
            Some("MAT4") => 16,
            _ => return Err(GlbError::InvalidAccessor),
        };
        Ok(Self {
            view: number("bufferView")?.filter(|_| !accessor.contains_key("sparse")),
            offset: number("byteOffset")?.unwrap_or(0),
            component_type: component_type.ok_or(GlbError::InvalidAccessor)?,
            components,
            count: number("count")?.ok_or(GlbError::InvalidAccessor)?,
        })
    }
}
