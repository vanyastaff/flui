//! The buffers of a glTF file as its accessors describe it: runs of elements at a stride, every
//! one read inside the view that holds it.

use std::{borrow::Cow, ops::Range};

use flui_foundation::geometry::Matrix4;

use super::super::{mesh::MAX_MESH_INDICES, morph::unit, vertex_color::VertexColor3d};
use super::{
    GlbError, MAX_GLB_BYTES,
    files::Files,
    json::{JsonObject, JsonValue, whole_number},
    meshopt::PackedElements,
};

pub(super) const BYTE: u32 = 5120;
pub(super) const UNSIGNED_BYTE: u32 = 5121;
pub(super) const SHORT: u32 = 5122;
pub(super) const UNSIGNED_SHORT: u32 = 5123;
pub(super) const UNSIGNED_INT: u32 = 5125;
pub(super) const FLOAT: u32 = 5126;

/// The most vectors one accessor is read for: four times what a mesh may have vertices. One that names no
/// bytes, or only a few, may state any number of them.
pub(super) const MAX_VECTORS: usize = 4_194_304;

/// How the bytes of one component are its number.
type Component = fn(&[u8]) -> f32;

/// The most bytes what is packed in a file may unpack to, together: as many as a file may have. A few bytes
/// may stand for thousands of zeros, and many views or primitives may name them.
const MAX_UNPACKED_BYTES: usize = MAX_GLB_BYTES;

/// The bytes of a view, and how far apart its elements stand where that is not side by side.
struct View {
    /// `None` for elements that are packed otherwise than they say, and a range no buffer has. One that is not at
    /// hand, or is shorter than that range, is met by [`Buffers::view`].
    bytes: Option<ViewBytes>,
    stride: Option<usize>,
}

/// Where the bytes of a view are.
enum ViewBytes {
    /// In the buffer `buffer` as they are.
    Stated { buffer: usize, range: Range<usize> },
    /// In a buffer packed, and here as they were before.
    Unpacked(Vec<u8>),
}

/// `count` elements of `components` numbers in a view.
struct Accessor {
    /// `None` for zeros.
    view: Option<usize>,
    sparse: Option<Sparse>,
    offset: usize,
    component_type: u32,
    /// Whether its integers are shares of the largest.
    normalized: bool,
    components: usize,
    count: usize,
}

/// The elements an accessor states apart from its view, each by its index, ascending.
struct Sparse {
    count: usize,
    /// The view of the indices and the offset in it.
    indices: (usize, usize),
    index_type: u32,
    /// The view of the elements and the offset in it.
    values: (usize, usize),
}

/// Elements an extension packed, side by side as they were before.
#[cfg(feature = "draco")]
pub(super) struct UnpackedElements {
    pub(super) bytes: Vec<u8>,
    pub(super) component_type: u32,
    pub(super) components: usize,
    pub(super) count: usize,
}

/// What the accessors of a file read.
pub(super) struct Buffers<'a> {
    /// The bytes of each buffer, and `None` for one that is not at hand.
    held: Vec<Option<Cow<'a, [u8]>>>,
    files: Files<'a>,
    views: Vec<View>,
    accessors: Vec<Accessor>,
    /// How many bytes more what is packed may unpack to, of [`MAX_UNPACKED_BYTES`].
    #[cfg(feature = "draco")]
    unpacked: usize,
}

impl<'a> Buffers<'a> {
    /// The views and accessors `root` lists over `files`. A view the file does not hold is refused by the read
    /// that meets it, so a file may state one that nothing names.
    pub(super) fn read(root: &JsonObject, files: Files<'a>) -> Result<Self, GlbError> {
        let list = |name| root.get(name).and_then(JsonValue::as_arr).unwrap_or(&[]);
        let buffers = files.buffers(root);
        let mut unpacked = MAX_UNPACKED_BYTES;
        let views = list("bufferViews").iter();
        let views = views.map(|item| View::read(item, &buffers, &mut unpacked));
        Ok(Self {
            views: views.collect::<Result<_, _>>()?,
            held: buffers,
            files,
            accessors: list("accessors")
                .iter()
                .map(Accessor::read)
                .collect::<Result<_, _>>()?,
            #[cfg(feature = "draco")]
            unpacked,
        })
    }

    /// The bytes of the view `view`.
    pub(super) fn view(&self, view: usize) -> Option<&[u8]> {
        match self.views.get(view)?.bytes.as_ref()? {
            ViewBytes::Stated { buffer, range } => {
                self.held.get(*buffer)?.as_deref()?.get(range.clone())
            }
            ViewBytes::Unpacked(bytes) => Some(bytes),
        }
    }

    /// How many bytes more what is packed may unpack to.
    #[cfg(feature = "draco")]
    pub(super) fn unpacked_room(&self) -> usize {
        self.unpacked
    }

    /// Whether the integers of the accessor `at` are shares of the largest.
    #[cfg(feature = "draco")]
    pub(super) fn is_normalized(&self, at: usize) -> bool {
        self.accessor(at).is_ok_and(|accessor| accessor.normalized)
    }

    /// Whether the file holds elements of the accessor `at`: in a view, or apart from one over zeros.
    #[cfg(feature = "draco")]
    pub(super) fn holds(&self, at: usize) -> bool {
        self.accessor(at)
            .is_ok_and(|accessor| accessor.view.is_some() || accessor.sparse.is_some())
    }

    /// Takes `bytes` of what may still be unpacked, `None` for more than this target can address.
    #[cfg(feature = "draco")]
    pub(super) fn take_room(&mut self, bytes: Option<usize>) -> Result<(), GlbError> {
        let left = bytes.and_then(|bytes| self.unpacked.checked_sub(bytes));
        self.unpacked = left.ok_or(GlbError::InvalidAccessor)?;
        Ok(())
    }

    /// How many views and accessors there are.
    #[cfg(feature = "draco")]
    pub(super) fn held(&self) -> [usize; 2] {
        [self.views.len(), self.accessors.len()]
    }

    /// Drops what was [added](Self::add) since there were `held` views and accessors, so that no number of the file
    /// means it.
    #[cfg(feature = "draco")]
    pub(super) fn keep(&mut self, held: [usize; 2]) {
        self.views.truncate(held[0]);
        self.accessors.truncate(held[1]);
    }

    /// Holds `elements`, and answers the accessor that reads them.
    #[cfg(feature = "draco")]
    pub(super) fn add(
        &mut self,
        elements: UnpackedElements,
        normalized: bool,
    ) -> Result<usize, GlbError> {
        self.take_room(Some(elements.bytes.len()))?;
        self.views.push(View {
            bytes: Some(ViewBytes::Unpacked(elements.bytes)),
            stride: None,
        });
        self.accessors.push(Accessor {
            view: Some(self.views.len() - 1),
            sparse: None,
            offset: 0,
            component_type: elements.component_type,
            normalized,
            components: elements.components,
            count: elements.count,
        });
        Ok(self.accessors.len() - 1)
    }

    /// The files the buffers are in, which hold images as well.
    pub(super) fn files(&self) -> Files<'a> {
        self.files
    }

    /// How many elements the accessor `at` has.
    pub(super) fn count(&self, at: usize) -> Result<usize, GlbError> {
        Ok(self.accessor(at)?.count)
    }

    /// Vectors of `N` floats.
    pub(super) fn floats<const N: usize>(&self, at: usize) -> Result<Vec<[f32; N]>, GlbError> {
        let accessor = self.vectors(at, N)?;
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
        self.elements(accessor, 4, accessor.count, read)
    }

    /// Vectors of `N` parts of a vertex: floats, or the integers `KHR_mesh_quantization` lets them be, whose
    /// largest is `1` where the accessor is `normalized` and which stand for themselves where it is not.
    pub(super) fn quantized<const N: usize>(&self, at: usize) -> Result<Vec<[f32; N]>, GlbError> {
        self.parts(at, self.accessor(at)?.normalized)
    }

    /// Vectors of `N` parts between `-1` and `1`: floats, which may leave that range, or normalized integers
    /// with a sign.
    pub(super) fn signed_shares<const N: usize>(
        &self,
        at: usize,
    ) -> Result<Vec<[f32; N]>, GlbError> {
        let accessor = self.accessor(at)?;
        match accessor.component_type {
            FLOAT => self.floats(at),
            BYTE | SHORT if accessor.normalized => self.normalized(at),
            _ => Err(GlbError::InvalidAccessor),
        }
    }

    /// The normals or the tangents of vertices, the first three parts at a length of one again where integers
    /// rounded them.
    pub(super) fn directions<const N: usize>(&self, at: usize) -> Result<Vec<[f32; N]>, GlbError> {
        let mut directions = self.signed_shares::<N>(at)?;
        if self.accessor(at)?.component_type != FLOAT {
            for direction in &mut directions {
                if let Some(axes) = direction.first_chunk_mut::<3>() {
                    *axes = unit(axes.map(f64::from), *axes);
                }
            }
        }
        Ok(directions)
    }

    /// The shares in a row of four joints for each vertex: floats, or integers without a sign.
    pub(super) fn shares(&self, at: usize) -> Result<Vec<[f32; 4]>, GlbError> {
        if matches!(self.accessor(at)?.component_type, BYTE | SHORT) {
            return Err(GlbError::InvalidAccessor);
        }
        self.normalized(at)
    }

    /// The colours of vertices, of four shares or of three with all of its alpha: floats, or integers without a
    /// sign.
    pub(super) fn colors(&self, at: usize) -> Result<Vec<VertexColor3d>, GlbError> {
        let accessor = self.accessor(at)?;
        if matches!(accessor.component_type, BYTE | SHORT) {
            return Err(GlbError::InvalidAccessor);
        }
        if accessor.components == 3 {
            let colors = self.normalized(at)?.into_iter();
            return Ok(colors
                .map(|[red, green, blue]| VertexColor3d::linear([red, green, blue, 1.0]))
                .collect());
        }
        let colors = self.normalized(at)?.into_iter();
        Ok(colors.map(VertexColor3d::linear).collect())
    }

    /// Vectors of `N` parts, each a float or an integer whose largest is `1`: rotations, weights.
    pub(super) fn normalized<const N: usize>(&self, at: usize) -> Result<Vec<[f32; N]>, GlbError> {
        self.parts(at, true)
    }

    /// Vectors of `N` parts, each a float or an integer, whose largest is `1` where it is a `share` of it.
    fn parts<const N: usize>(&self, at: usize, share: bool) -> Result<Vec<[f32; N]>, GlbError> {
        let accessor = self.vectors(at, N)?;
        let (size, whole, largest): (usize, Component, f32) = match accessor.component_type {
            FLOAT => return self.floats(at),
            BYTE => (1, |part| f32::from(part[0].cast_signed()), 127.0),
            UNSIGNED_BYTE => (1, |part| f32::from(part[0]), 255.0),
            SHORT => (
                2,
                |part| f32::from(i16::from_le_bytes([part[0], part[1]])),
                32_767.0,
            ),
            UNSIGNED_SHORT => (
                2,
                |part| f32::from(u16::from_le_bytes([part[0], part[1]])),
                65_535.0,
            ),
            _ => return Err(GlbError::InvalidAccessor),
        };
        let read = |vector: &[u8]| {
            std::array::from_fn(|at| {
                let whole = whole(&vector[at * size..]);
                // The least of a signed one is a step past `-1`.
                if share {
                    (whole / largest).max(-1.0)
                } else {
                    whole
                }
            })
        };
        self.elements(accessor, size, accessor.count, read)
    }

    /// The numbers in a row of four joints for each vertex.
    pub(super) fn joints(&self, at: usize) -> Result<Vec<[u16; 4]>, GlbError> {
        let accessor = self.vectors(at, 4)?;
        let (size, number): (usize, fn(&[u8]) -> u16) = match accessor.component_type {
            UNSIGNED_BYTE => (1, |number| u16::from(number[0])),
            UNSIGNED_SHORT => (2, |number| u16::from_le_bytes([number[0], number[1]])),
            _ => return Err(GlbError::InvalidAccessor),
        };
        let read = |vertex: &[u8]| std::array::from_fn(|at| number(&vertex[at * size..]));
        self.elements(accessor, size, accessor.count, read)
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
        self.elements(accessor, 4, count, read)
    }

    /// The indices of a mesh. Ones that name no view draw nothing, and may be any number of zeros.
    pub(super) fn indices(&self, at: usize) -> Result<Vec<u32>, GlbError> {
        let accessor = self.accessor(at)?;
        if accessor.components != 1 || accessor.count > MAX_MESH_INDICES || accessor.view.is_none()
        {
            return Err(GlbError::InvalidAccessor);
        }
        let size = index_bytes(accessor.component_type)?;
        self.elements(accessor, size, accessor.count, whole)
    }

    fn accessor(&self, at: usize) -> Result<&Accessor, GlbError> {
        self.accessors.get(at).ok_or(GlbError::InvalidAccessor)
    }

    /// The accessor `at` where it holds vectors of `components` numbers.
    fn vectors(&self, at: usize, components: usize) -> Result<&Accessor, GlbError> {
        let accessor = self.accessor(at)?;
        if accessor.components == components && accessor.count <= MAX_VECTORS {
            Ok(accessor)
        } else {
            Err(GlbError::InvalidAccessor)
        }
    }

    /// The first `count` elements of `accessor`, whose components have `component_bytes` each, as `read`
    /// takes them: those of its view, zeros where it names none, and over them the ones it states apart.
    fn elements<T: Clone>(
        &self,
        accessor: &Accessor,
        component_bytes: usize,
        count: usize,
        read: impl Fn(&[u8]) -> T,
    ) -> Result<Vec<T>, GlbError> {
        let size = component_bytes * accessor.components;
        let mut elements = match accessor.view {
            Some(view) => {
                let bytes = self.run(view, accessor.offset, size, accessor.count)?;
                bytes.take(count).map(&read).collect()
            }
            None => vec![read(&vec![0; size]); count],
        };
        if let Some(sparse) = &accessor.sparse {
            let width = index_bytes(sparse.index_type)?;
            let (view, offset) = sparse.indices;
            let indices = self.run(view, offset, width, sparse.count)?;
            let (view, offset) = sparse.values;
            let values = self.run(view, offset, size, sparse.count)?;
            let mut next = 0;
            for (index, value) in indices.map(whole).zip(values) {
                let index = index as usize;
                if index < next || index >= accessor.count {
                    return Err(GlbError::InvalidAccessor);
                }
                next = index + 1;
                // Those after it are past the elements asked for as well, and none of them is read: many a skin
                // may ask for the first matrices of one long accessor.
                let Some(element) = elements.get_mut(index) else {
                    break;
                };
                *element = read(value);
            }
        }
        Ok(elements)
    }

    /// The bytes of `count` elements of `size` each in the view `view`, from `offset` in it. All of them lie
    /// in the view before the first is answered.
    fn run(
        &self,
        view: usize,
        offset: usize,
        size: usize,
        count: usize,
    ) -> Result<impl Iterator<Item = &[u8]>, GlbError> {
        let run = || {
            let bytes = self.view(view)?;
            let stride = self.views[view].stride.unwrap_or(size);
            if stride < size {
                return None;
            }
            let Some(last) = count.checked_sub(1) else {
                return Some((&bytes[..0], stride));
            };
            let length = last.checked_mul(stride)?.checked_add(size)?;
            let end = offset.checked_add(length)?;
            Some((bytes.get(offset..end)?, stride))
        };
        let (bytes, stride) = run().ok_or(GlbError::InvalidAccessor)?;
        Ok(bytes.chunks(stride).map(move |element| &element[..size]))
    }
}

/// How many bytes an index of `component_type` has.
fn index_bytes(component_type: u32) -> Result<usize, GlbError> {
    match component_type {
        UNSIGNED_BYTE => Ok(1),
        UNSIGNED_SHORT => Ok(2),
        UNSIGNED_INT => Ok(4),
        _ => Err(GlbError::InvalidAccessor),
    }
}

/// The index `bytes` are, four of them at most.
fn whole(bytes: &[u8]) -> u32 {
    let mut whole = [0; 4];
    whole[..bytes.len()].copy_from_slice(bytes);
    u32::from_le_bytes(whole)
}

impl View {
    /// The view `item` states over `buffers`, which takes what it unpacks to from `unpacked`.
    fn read(
        item: &JsonValue,
        buffers: &[Option<Cow<'_, [u8]>>],
        unpacked: &mut usize,
    ) -> Result<Self, GlbError> {
        let view = item.as_obj().ok_or(GlbError::MalformedChunk)?;
        let number = |name| whole_number(view, name);
        let offset = number("byteOffset")?.unwrap_or(0);
        let length = number("byteLength")?.ok_or(GlbError::MalformedChunk)?;
        let stride = number("byteStride")?;
        let held = |buffer: usize| buffers.get(buffer)?.as_deref();
        // The view may state its elements as they are as well.
        let packed_elements = PackedElements::read(view)?.filter(PackedElements::is_readable);
        let packed_elements = packed_elements
            .and_then(|packed_elements| Some((held(packed_elements.buffer())?, packed_elements)));
        let bytes = if let Some((stream, packed_elements)) = packed_elements {
            let left = packed_elements
                .unpacked_bytes()
                .filter(|&bytes| bytes == length);
            let left = left.and_then(|bytes| unpacked.checked_sub(bytes));
            left.and_then(|left| {
                *unpacked = left;
                packed_elements.unpack(stream).map(ViewBytes::Unpacked)
            })
        } else {
            let buffer = number("buffer")?.unwrap_or(0);
            let end = offset.checked_add(length);
            let range = end.map(|end| offset..end);
            range.map(|range| ViewBytes::Stated { buffer, range })
        };
        Ok(Self { bytes, stride })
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
            view: number("bufferView")?,
            sparse: Sparse::read(accessor)?,
            offset: number("byteOffset")?.unwrap_or(0),
            component_type: component_type.ok_or(GlbError::InvalidAccessor)?,
            normalized: accessor.get("normalized").and_then(JsonValue::as_bool) == Some(true),
            components,
            count: number("count")?.ok_or(GlbError::InvalidAccessor)?,
        })
    }
}

impl Sparse {
    /// Those `accessor` states, where it does.
    fn read(accessor: &JsonObject) -> Result<Option<Self>, GlbError> {
        let Some(sparse) = accessor.get("sparse") else {
            return Ok(None);
        };
        let sparse = sparse.as_obj().ok_or(GlbError::InvalidAccessor)?;
        let place = |name| {
            let run = sparse.get(name).and_then(JsonValue::as_obj);
            let run = run.ok_or(GlbError::InvalidAccessor)?;
            let view = whole_number(run, "bufferView")?.ok_or(GlbError::InvalidAccessor)?;
            let offset = whole_number(run, "byteOffset")?.unwrap_or(0);
            Ok((run, (view, offset)))
        };
        let (indices, at) = place("indices")?;
        let index_type = indices.get("componentType").and_then(JsonValue::as_u32);
        Ok(Some(Self {
            count: whole_number(sparse, "count")?.ok_or(GlbError::InvalidAccessor)?,
            indices: at,
            index_type: index_type.ok_or(GlbError::InvalidAccessor)?,
            values: place("values")?.1,
        }))
    }
}
