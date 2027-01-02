//! Views of a file packed as `KHR_meshopt_compression` and the `EXT_meshopt_compression` before it say,
//! which `gltfpack -c` writes. [The extension][khr] states the format; the names of its parts are kept here.
//!
//! [khr]: https://github.com/KhronosGroup/glTF/blob/748284ce8a88a147e7369ac404963d561a80b44f/extensions/2.0/Khronos/KHR_meshopt_compression/README.md

mod attributes;
mod filters;
mod indices;

use super::{
    GlbError,
    json::{JsonObject, JsonValue, extension, whole_number},
};
use filters::Filter;

/// The names a file may give the extension.
pub(super) const EXTENSIONS: [&str; 2] = ["KHR_meshopt_compression", "EXT_meshopt_compression"];

/// The elements of a view as the file packs them.
pub(super) struct PackedElements {
    /// The buffer that holds them.
    buffer: usize,
    offset: usize,
    length: usize,
    stride: usize,
    count: usize,
    /// `None` for one this reader does not know.
    codec: Option<Codec>,
}

/// What packed the elements: a `mode` of the extension, with its `filter`.
#[derive(Clone, Copy)]
enum Codec {
    Attributes(Option<Filter>),
    Triangles,
    Indices,
}

impl PackedElements {
    /// How `view` is packed, and `None` for one that is not.
    pub(super) fn read(view: &JsonObject) -> Result<Option<Self>, GlbError> {
        let stated = EXTENSIONS.iter().find_map(|name| extension(view, name));
        let Some(stated) = stated else {
            return Ok(None);
        };
        let needed = |name| whole_number(stated, name)?.ok_or(GlbError::MalformedChunk);
        let mode = stated.get("mode").and_then(JsonValue::as_str);
        let filter = stated.get("filter").map_or(Some("NONE"), JsonValue::as_str);
        let stride = needed("byteStride")?;
        Ok(Some(Self {
            buffer: needed("buffer")?,
            offset: whole_number(stated, "byteOffset")?.unwrap_or(0),
            length: needed("byteLength")?,
            stride,
            count: needed("count")?,
            codec: mode
                .zip(filter)
                .and_then(|(mode, filter)| Codec::try_new(mode, filter, stride)),
        }))
    }

    /// The buffer that holds them.
    pub(super) fn buffer(&self) -> usize {
        self.buffer
    }

    /// Whether they are packed in a way this reader knows.
    pub(super) fn is_readable(&self) -> bool {
        self.codec.is_some()
    }

    /// How many bytes its elements have, and `None` for more than this target can address.
    pub(super) fn unpacked_bytes(&self) -> Option<usize> {
        self.count.checked_mul(self.stride)
    }

    /// Its elements out of `bytes`, the buffer that holds them. `None` where they are not packed as the extension
    /// says.
    pub(super) fn unpack(&self, bytes: &[u8]) -> Option<Vec<u8>> {
        let end = self.offset.checked_add(self.length)?;
        let stream = Stream(bytes.get(self.offset..end)?);
        match self.codec? {
            Codec::Attributes(filter) => {
                let mut elements = attributes::unpack(stream, self.count, self.stride)?;
                if let Some(filter) = filter {
                    filter.apply(&mut elements, self.stride);
                }
                Some(elements)
            }
            Codec::Triangles => indices::unpack_triangles(stream, self.count, self.stride),
            Codec::Indices => indices::unpack_sequence(stream, self.count, self.stride),
        }
    }
}

impl Codec {
    /// The codec `mode` and `filter` name where it takes elements of `stride` bytes.
    fn try_new(mode: &str, filter: &str, stride: usize) -> Option<Self> {
        let filter = match filter {
            "NONE" => None,
            name => Some(Filter::try_new(name, stride)?),
        };
        match (mode, filter, stride) {
            ("ATTRIBUTES", filter, 4..=256) if stride.is_multiple_of(4) => {
                Some(Self::Attributes(filter))
            }
            ("TRIANGLES", None, 2 | 4) => Some(Self::Triangles),
            ("INDICES", None, 2 | 4) => Some(Self::Indices),
            _ => None,
        }
    }
}

/// The bytes of a packed view that are not read yet.
#[derive(Clone, Copy)]
struct Stream<'a>(&'a [u8]);

impl<'a> Stream<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|byte| byte[0])
    }

    /// The last `count` bytes, which are read no more after it.
    fn take_tail(&mut self, count: usize) -> Option<&'a [u8]> {
        let (rest, tail) = self.0.split_at_checked(self.0.len().checked_sub(count)?)?;
        self.0 = rest;
        Some(tail)
    }

    /// A number of seven bits a byte, the lowest first, the high bit of each saying that another follows.
    fn varint(&mut self) -> Option<u32> {
        let mut number = 0;
        for place in 0..5 {
            let byte = self.byte()?;
            number |= u32::from(byte & 0x7F) << (7 * place);
            if byte & 0x80 == 0 {
                return Some(number);
            }
        }
        None
    }

    fn is_read(&self) -> bool {
        self.0.is_empty()
    }
}
