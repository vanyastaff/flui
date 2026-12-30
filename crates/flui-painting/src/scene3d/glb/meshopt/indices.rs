//! Modes 1 and 2 of the extension: the corners of triangles, by the edges and vertices of those before, and
//! any other indices, by how they differ.

use super::Stream;

const TRIANGLES: u8 = 0xE1;
const SEQUENCE: u8 = 0xD1;

/// The last sixteen of what the triangles went through, by their age. One that was never pushed is `None`.
struct Recent<T> {
    items: [Option<T>; 16],
    next: usize,
}

impl<T: Copy> Recent<T> {
    fn new() -> Self {
        Self {
            items: [None; 16],
            next: 0,
        }
    }

    fn push(&mut self, item: T) {
        self.items[self.next] = Some(item);
        self.next = (self.next + 1) % 16;
    }

    /// The one with `age` others pushed after it.
    fn get(&self, age: u8) -> Option<T> {
        self.items[(self.next + 15 - usize::from(age)) % 16]
    }
}

/// Where the triangles have come to.
struct Corners<'a> {
    /// What does not fit the code of a triangle.
    data: Stream<'a>,
    /// The index no triangle had yet.
    next: u32,
    /// The index stated last.
    last: u32,
    vertices: Recent<u32>,
}

impl Corners<'_> {
    fn next(&mut self) -> u32 {
        let next = self.next;
        self.next = next.wrapping_add(1);
        self.vertices.push(next);
        next
    }

    fn stated(&mut self) -> Option<u32> {
        let difference = self.data.varint()?;
        self.last = self.last.wrapping_add(signed(difference));
        self.vertices.push(self.last);
        Some(self.last)
    }
}

/// The difference `stored` is, whose sign is its lowest bit.
fn signed(stored: u32) -> u32 {
    (stored >> 1) ^ 0_u32.wrapping_sub(stored & 1)
}

/// Where the second or the third corner of a triangle that shares no edge comes from.
#[derive(Clone, Copy)]
enum Corner {
    Next,
    Recent(u32),
    Stated,
}

/// The `count` corners of a list of triangles.
pub(super) fn unpack_triangles(mut stream: Stream<'_>, count: usize) -> Option<Vec<u32>> {
    if stream.byte()? != TRIANGLES || !count.is_multiple_of(3) {
        return None;
    }
    let codes = stream.take(count / 3)?;
    let common = stream.take_tail(16)?;
    let mut corners = Corners {
        data: stream,
        next: 0,
        last: 0,
        vertices: Recent::new(),
    };
    let mut edges = Recent::new();
    let mut indices = Vec::with_capacity(count);
    for code in codes {
        let (high, low) = (code >> 4, code & 0xF);
        let triangle = if high < 0xF {
            let (a, b) = edges.get(high)?;
            let c = match low {
                0 => corners.next(),
                0xD | 0xE => {
                    let step = if low == 0xD { u32::MAX } else { 1 };
                    corners.last = corners.last.wrapping_add(step);
                    corners.vertices.push(corners.last);
                    corners.last
                }
                0xF => corners.stated()?,
                age => corners.vertices.get(age)?,
            };
            [a, b, c]
        } else {
            let triangle = unshared(low, common, &mut corners)?;
            let [a, b, _] = triangle;
            edges.push((b, a));
            triangle
        };
        let [a, b, c] = triangle;
        edges.push((c, b));
        edges.push((a, c));
        indices.extend(triangle);
    }
    corners.data.is_read().then_some(indices)
}

/// The triangle that shares no edge with those before, by the low half of its code.
fn unshared(code: u8, common: &[u8], corners: &mut Corners<'_>) -> Option<[u32; 3]> {
    let is_common = code < 0xE;
    let from = if is_common {
        common[usize::from(code)]
    } else {
        corners.data.byte()?
    };
    if !is_common && from == 0 {
        corners.next = 0;
    }
    // Which ones they are is settled before the triangle adds its own.
    let corner = |from: u8| {
        Some(match from {
            0 => Corner::Next,
            0xF if is_common => return None,
            0xF => Corner::Stated,
            age => Corner::Recent(corners.vertices.get(age - 1)?),
        })
    };
    let (second, third) = (corner(from >> 4)?, corner(from & 0xF)?);
    let mut index = |corner| match corner {
        Corner::Next => Some(corners.next()),
        Corner::Recent(index) => Some(index),
        Corner::Stated => corners.stated(),
    };
    let first = if code == 0xF {
        Corner::Stated
    } else {
        Corner::Next
    };
    Some([index(first)?, index(second)?, index(third)?])
}

/// `count` indices of no order.
pub(super) fn unpack_sequence(mut stream: Stream<'_>, count: usize) -> Option<Vec<u32>> {
    if stream.byte()? != SEQUENCE {
        return None;
    }
    stream.take_tail(4)?;
    let mut last = [0_u32; 2];
    // Each has a byte at least.
    let mut indices = Vec::with_capacity(count.min(stream.0.len()));
    for _ in 0..count {
        let stored = stream.varint()?;
        let last = &mut last[(stored & 1) as usize];
        *last = last.wrapping_add(signed(stored >> 1));
        indices.push(*last);
    }
    stream.is_read().then_some(indices)
}

/// `indices` in `stride` bytes each, two or four.
pub(super) fn stored(indices: &[u32], stride: usize) -> Vec<u8> {
    let bytes = indices.iter().map(|index| index.to_le_bytes());
    bytes
        .flat_map(|index| index.into_iter().take(stride))
        .collect()
}
