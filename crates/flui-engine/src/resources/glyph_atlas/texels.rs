//! The CPU copy of a tile's texels, and which of them the texture lacks.

/// The texels of one tile, clear where no glyph was written, with the
/// rectangles written since they were last sent.
pub(super) struct Texels {
    /// The side of the tile in bytes: its texels a row.
    stride: usize,
    bytes_per_texel: usize,
    data: Vec<u8>,
    unsent: DirtyRects,
}

/// A rectangle of a tile to write to its texture.
pub(super) struct Patch<'a> {
    /// Its corner in the tile.
    pub(super) at: [u32; 2],
    pub(super) size: [u32; 2],
    /// Its texels, from the first of its first row to the last of its last,
    /// `stride` bytes from row to row.
    pub(super) data: &'a [u8],
    pub(super) stride: u32,
}

impl Texels {
    pub(super) fn clear([width, height]: [u32; 2], bytes_per_texel: u32) -> Self {
        let bytes_per_texel = bytes_per_texel as usize;
        let stride = width as usize * bytes_per_texel;
        Self {
            stride,
            bytes_per_texel,
            data: vec![0; stride * height as usize],
            unsent: DirtyRects::default(),
        }
    }

    /// Writes a glyph's rows with its corner at `at`. The `border` texels
    /// around it, which nothing else is written to, are sent with it.
    pub(super) fn write(&mut self, at: [u32; 2], size: [u32; 2], border: u32, glyph: &[u8]) {
        let row_bytes = size[0] as usize * self.bytes_per_texel;
        let left = at[0] as usize * self.bytes_per_texel;
        for (row, texels) in glyph.chunks_exact(row_bytes).enumerate() {
            let start = (at[1] as usize + row) * self.stride + left;
            self.data[start..start + row_bytes].copy_from_slice(texels);
        }
        self.unsent.insert([
            at[0] - border,
            at[1] - border,
            at[0] + size[0] + border,
            at[1] + size[1] + border,
        ]);
    }

    /// Owes every texel: the texture holds others where the tile lies.
    pub(super) fn owe_all(&mut self) {
        let width = self.stride / self.bytes_per_texel;
        let height = self.data.len() / self.stride;
        self.unsent.rects.clear();
        self.unsent.insert([0, 0, width as u32, height as u32]);
    }

    /// What the texture lacks, which it has once the caller wrote it.
    pub(super) fn send(&mut self) -> impl Iterator<Item = Patch<'_>> {
        let Self {
            stride,
            bytes_per_texel,
            data,
            unsent,
        } = self;
        let (stride, bytes_per_texel, data) = (*stride, *bytes_per_texel, &*data);
        unsent.drain().map(move |[left, top, right, bottom]| {
            let first = top as usize * stride + left as usize * bytes_per_texel;
            let last = (bottom as usize - 1) * stride + right as usize * bytes_per_texel;
            Patch {
                at: [left, top],
                size: [right - left, bottom - top],
                data: &data[first..last],
                stride: stride as u32,
            }
        })
    }

    /// The texels of `size` from `at` on, row by row.
    #[cfg(test)]
    pub(super) fn read(&self, at: [u32; 2], size: [u32; 2]) -> Vec<u8> {
        let row_bytes = size[0] as usize * self.bytes_per_texel;
        (at[1] as usize..(at[1] + size[1]) as usize)
            .flat_map(|row| {
                let start = row * self.stride + at[0] as usize * self.bytes_per_texel;
                &self.data[start..start + row_bytes]
            })
            .copied()
            .collect()
    }
}

/// Bounded list of rectangles `[x0, y0, x1, y1]` written to a tile since it
/// was last sent.
///
/// Nearby glyphs coalesce into one rectangle when merging adds at most
/// `MERGE_WASTE_TEXELS` of untouched texels; distant glyphs stay separate (up
/// to `MAX_RECTS`) so two glyphs at opposite ends of a tile do not send all
/// of it.
#[derive(Default)]
struct DirtyRects {
    rects: smallvec::SmallVec<[[u32; 4]; Self::MAX_RECTS]>,
}

impl DirtyRects {
    const MAX_RECTS: usize = 8;
    const MERGE_WASTE_TEXELS: u64 = 4_096;

    fn rect_area(r: [u32; 4]) -> u64 {
        u64::from(r[2].saturating_sub(r[0])) * u64::from(r[3].saturating_sub(r[1]))
    }

    fn union(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    }

    fn merge_waste(a: [u32; 4], b: [u32; 4]) -> u64 {
        let u = Self::union(a, b);
        Self::rect_area(u).saturating_sub(Self::rect_area(a) + Self::rect_area(b))
    }

    fn insert(&mut self, rect: [u32; 4]) {
        if rect[2] <= rect[0] || rect[3] <= rect[1] {
            return;
        }
        let mut best_idx = None;
        let mut best_waste = Self::MERGE_WASTE_TEXELS;
        for (idx, &existing) in self.rects.iter().enumerate() {
            let waste = Self::merge_waste(existing, rect);
            if waste <= best_waste {
                best_waste = waste;
                best_idx = Some(idx);
            }
        }
        if let Some(idx) = best_idx {
            self.rects[idx] = Self::union(self.rects[idx], rect);
            return;
        }
        if self.rects.len() < Self::MAX_RECTS {
            self.rects.push(rect);
            return;
        }
        let mut min_waste = u64::MAX;
        let mut merge_into_new = None;
        for (idx, &existing) in self.rects.iter().enumerate() {
            let waste = Self::merge_waste(existing, rect);
            if waste < min_waste {
                min_waste = waste;
                merge_into_new = Some(idx);
            }
        }
        let mut merge_pair = None;
        for i in 0..self.rects.len() {
            for j in (i + 1)..self.rects.len() {
                let waste = Self::merge_waste(self.rects[i], self.rects[j]);
                if waste < min_waste {
                    min_waste = waste;
                    merge_pair = Some((i, j));
                }
            }
        }
        if let Some((i, j)) = merge_pair {
            self.rects[i] = Self::union(self.rects[i], self.rects[j]);
            self.rects[j] = rect;
        } else if let Some(idx) = merge_into_new {
            self.rects[idx] = Self::union(self.rects[idx], rect);
        }
    }

    fn drain(&mut self) -> smallvec::Drain<'_, [[u32; 4]; Self::MAX_RECTS]> {
        self.rects.drain(..)
    }
}

#[cfg(test)]
mod tests {
    use super::{DirtyRects, Texels};

    #[test]
    fn dirty_rects_keep_distant_glyphs_separate_and_coalesce_neighbors() {
        let mut dirty = DirtyRects::default();
        dirty.insert([0, 0, 24, 24]);
        dirty.insert([24, 0, 48, 24]);
        assert_eq!(dirty.rects.as_slice(), &[[0, 0, 48, 24]]);

        dirty.insert([4000, 4000, 4024, 4024]);
        assert_eq!(dirty.rects.len(), 2);
        let uploaded_texels: u64 = dirty.rects.iter().map(|&r| DirtyRects::rect_area(r)).sum();
        assert_eq!(uploaded_texels, 48 * 24 + 24 * 24);
    }

    #[test]
    fn dirty_rects_stay_bounded_at_max_rects() {
        let mut dirty = DirtyRects::default();
        for i in 0..16u32 {
            let o = i * 256;
            dirty.insert([o, o, o + 16, o + 16]);
        }
        assert_eq!(dirty.rects.len(), DirtyRects::MAX_RECTS);
        for i in 0..16u32 {
            let o = i * 256;
            assert!(
                dirty
                    .rects
                    .iter()
                    .any(|&r| r[0] <= o && r[1] <= o && r[2] >= o + 16 && r[3] >= o + 16),
                "rect {i} must remain covered after bounded merge"
            );
        }
    }

    /// A glyph is sent with its clear border, once, and a tile laid on texels
    /// of another is sent whole.
    #[test]
    fn a_glyph_is_sent_once_and_with_its_border() {
        for bytes_per_texel in [1, 4] {
            let mut texels = Texels::clear([32, 16], bytes_per_texel);
            let glyph = vec![7; (3 * 2 * bytes_per_texel) as usize];
            texels.write([5, 9], [3, 2], 1, &glyph);
            let sent: Vec<_> = texels
                .send()
                .map(|patch| {
                    let ink: usize = patch.data.iter().map(|&byte| usize::from(byte == 7)).sum();
                    (patch.at, patch.size, patch.stride, patch.data.len(), ink)
                })
                .collect();
            let bytes = |texels: u32| (texels * bytes_per_texel) as usize;
            assert_eq!(
                sent,
                [(
                    [4, 8],
                    [5, 4],
                    32 * bytes_per_texel,
                    bytes(3 * 32 + 5),
                    glyph.len()
                )]
            );
            assert_eq!(texels.read([5, 9], [3, 2]), glyph);
            assert_eq!(texels.send().count(), 0, "it was sent");

            texels.owe_all();
            texels.write([5, 12], [3, 2], 1, &glyph);
            let sent: Vec<_> = texels.send().map(|patch| (patch.at, patch.size)).collect();
            assert_eq!(sent, [([0, 0], [32, 16])]);
        }
    }
}
