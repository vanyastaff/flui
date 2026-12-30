//! Mode 0 of the extension: elements of any kind, by how each of their bytes differs from the element before.

use super::Stream;

const VERSION_0: u8 = 0xA0;
const VERSION_1: u8 = 0xA1;

/// How many elements a group has, whose differences are stored in one width.
const GROUP: usize = 16;
/// The most elements of a block, and the most bytes.
const BLOCK: usize = 256;
const BLOCK_BYTES: usize = 8192;
/// The most bytes of an element.
const STRIDE: usize = 256;

/// The widths in bits a group may choose from: of version 0, and of the control modes 0 and 1 of version 1.
const WIDTHS: [u32; 4] = [0, 2, 4, 8];
const NARROW_WIDTHS: [u32; 4] = [0, 1, 2, 4];
const WIDE_WIDTHS: [u32; 4] = [1, 2, 4, 8];

/// How the four bytes of a channel differ from those of the element before: its channel mode.
#[derive(Clone, Copy)]
enum Difference {
    Bytes,
    Halves,
    /// The bits that differ, turned left by so many when they were stored.
    Bits {
        turned: u32,
    },
}

impl Difference {
    fn try_new(mode: u8) -> Option<Self> {
        match (mode & 0xF, mode >> 4) {
            (0, 0) => Some(Self::Bytes),
            (1, 0) => Some(Self::Halves),
            (2, turned) => Some(Self::Bits {
                turned: u32::from(turned),
            }),
            _ => None,
        }
    }

    /// The channel that comes after `last` by `stored`.
    fn after(self, last: [u8; 4], stored: [u8; 4]) -> [u8; 4] {
        match self {
            Self::Bytes => std::array::from_fn(|at| {
                let difference = (stored[at] >> 1) ^ 0_u8.wrapping_sub(stored[at] & 1);
                last[at].wrapping_add(difference)
            }),
            Self::Halves => {
                let half = |of: [u8; 4], at: usize| u16::from_le_bytes([of[at], of[at + 1]]);
                let [low, high] = [0, 2].map(|at| {
                    let stored = half(stored, at);
                    let difference = (stored >> 1) ^ 0_u16.wrapping_sub(stored & 1);
                    half(last, at).wrapping_add(difference).to_le_bytes()
                });
                [low[0], low[1], high[0], high[1]]
            }
            Self::Bits { turned } => {
                let differing = u32::from_le_bytes(stored).rotate_right(turned);
                (differing ^ u32::from_le_bytes(last)).to_le_bytes()
            }
        }
    }
}

/// The bytes of `count` elements of `stride` each, a multiple of four up to [`STRIDE`].
pub(super) fn unpack(mut stream: Stream<'_>, count: usize, stride: usize) -> Option<Vec<u8>> {
    let channels = stride / 4;
    let (is_version_1, least_tail) = match stream.byte()? {
        VERSION_0 => (false, 32),
        VERSION_1 => (true, 24),
        _ => return None,
    };
    let tail_bytes = if is_version_1 {
        stride + channels
    } else {
        stride
    };
    // Zeros stand before a short tail.
    let tail = stream.take_tail(tail_bytes.max(least_tail))?;
    let (first, modes) = tail[tail.len() - tail_bytes..].split_at(stride);
    let mut last = [0; STRIDE];
    last[..stride].copy_from_slice(first);
    let differences: Vec<Difference> = if is_version_1 {
        modes
            .iter()
            .map(|&mode| Difference::try_new(mode))
            .collect::<Option<_>>()?
    } else {
        vec![Difference::Bytes; channels]
    };

    let mut elements = vec![0; count.checked_mul(stride)?];
    let block = (BLOCK_BYTES / stride / GROUP * GROUP).min(BLOCK);
    for block in elements.chunks_mut(block * stride) {
        let count = block.len() / stride;
        let controls = if is_version_1 {
            stream.take(channels)?
        } else {
            &[]
        };
        for (channel, difference) in differences.iter().enumerate() {
            let mut stored = [[0; BLOCK]; 4];
            for (at, bytes) in stored.iter_mut().enumerate() {
                let control = controls
                    .get(channel)
                    .map(|control| (control >> (2 * at)) & 3);
                read_bytes(&mut stream, control, &mut bytes[..count])?;
            }
            let at = channel * 4;
            let mut before: [u8; 4] = std::array::from_fn(|byte| last[at + byte]);
            for (element, bytes) in block.chunks_exact_mut(stride).enumerate() {
                before = difference.after(before, stored.map(|bytes| bytes[element]));
                bytes[at..at + 4].copy_from_slice(&before);
            }
            last[at..at + 4].copy_from_slice(&before);
        }
    }
    stream.is_read().then_some(elements)
}

/// Reads one byte of each element of a block into `bytes`, which are zeros. `control` says how they are
/// stored, and version 0 has none.
fn read_bytes(stream: &mut Stream<'_>, control: Option<u8>, bytes: &mut [u8]) -> Option<()> {
    let widths = match control {
        None => WIDTHS,
        Some(0) => NARROW_WIDTHS,
        Some(1) => WIDE_WIDTHS,
        Some(2) => return Some(()),
        Some(_) => {
            bytes.copy_from_slice(stream.take(bytes.len())?);
            return Some(());
        }
    };
    let groups = bytes.len().div_ceil(GROUP);
    let header = stream.take(groups.div_ceil(4))?;
    for (at, group) in bytes.chunks_mut(GROUP).enumerate() {
        let width = widths[usize::from((header[at / 4] >> (at % 4 * 2)) & 3)];
        let stored = read_group(stream, width)?;
        group.copy_from_slice(&stored[..group.len()]);
    }
    Some(())
}

/// The bytes of a group in `width` bits each. One with all of these set stands for a whole byte, which
/// follows the group.
fn read_group(stream: &mut Stream<'_>, width: u32) -> Option<[u8; GROUP]> {
    let packed = stream.take(GROUP * width as usize / 8)?;
    let mut bytes = [0; GROUP];
    if width == 0 {
        return Some(bytes);
    }
    let in_byte = 8 / width;
    let largest = u8::MAX >> (8 - width);
    for (at, byte) in (0..).zip(&mut bytes) {
        let place = at % in_byte;
        // The first of a byte is its lowest bit where they are of one, and its highest bits otherwise.
        let place = if width == 1 {
            place
        } else {
            in_byte - 1 - place
        };
        let stored = (packed[(at / in_byte) as usize] >> (place * width)) & largest;
        *byte = if stored == largest && width < 8 {
            stream.byte()?
        } else {
            stored
        };
    }
    Some(bytes)
}
