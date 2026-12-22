//! The history of a pointer message, in the shape Win32 fills it: one flat
//! buffer of rows, the newest first, each of one packet per pointer.

#![forbid(unsafe_code)]

/// Packets of up to several pointers over their latest samples. The buffer is
/// kept from one read to the next, so a read allocates only while it grows.
#[derive(Debug)]
pub(super) struct History<T> {
    packets: Vec<T>,
    /// Packets in a row.
    pointers: usize,
}

impl<T> Default for History<T> {
    fn default() -> Self {
        Self {
            packets: Vec::new(),
            pointers: 0,
        }
    }
}

impl<T: Copy + Default> History<T> {
    /// Read up to `rows` rows of `pointers` packets. `query` is handed a
    /// buffer of exactly that many and both counts, which it rewrites to what
    /// it filled. `false`, holding nothing, when the query fails, the buffer
    /// cannot be had, or the counts name packets the buffer does not hold.
    pub(super) fn read<E>(
        &mut self,
        rows: u32,
        pointers: u32,
        query: impl FnOnce(&mut u32, &mut u32, &mut [T]) -> Result<(), E>,
    ) -> bool {
        self.packets.clear();
        self.pointers = 0;
        let Some(len) = rows
            .checked_mul(pointers)
            .and_then(|len| usize::try_from(len).ok())
        else {
            return false;
        };
        if self.packets.try_reserve(len).is_err() {
            return false;
        }
        self.packets.resize(len, T::default());
        let (mut filled_rows, mut filled_pointers) = (rows, pointers);
        let answered = query(&mut filled_rows, &mut filled_pointers, &mut self.packets).is_ok();
        if !answered || filled_rows > rows || filled_pointers != pointers {
            self.packets.clear();
            return false;
        }
        self.pointers = pointers as usize;
        self.packets.truncate(filled_rows as usize * self.pointers);
        true
    }

    /// How many rows were read.
    pub(super) fn rows(&self) -> usize {
        self.packets.len().checked_div(self.pointers).unwrap_or(0)
    }

    /// How many pointers a row holds.
    pub(super) fn pointers(&self) -> usize {
        self.pointers
    }

    /// The packet of `pointer` in `row`, `None` outside what was read.
    pub(super) fn packet(&self, row: usize, pointer: usize) -> Option<T> {
        if pointer >= self.pointers {
            return None;
        }
        self.packets.get(row * self.pointers + pointer).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::History;

    /// Fill `buffer` as the system does: `rows` rows of `pointers` packets,
    /// each `10 * row + pointer`.
    fn fill(rows: u32, pointers: u32, buffer: &mut [u32]) {
        for row in 0..rows {
            for pointer in 0..pointers {
                buffer[(row * pointers + pointer) as usize] = 10 * row + pointer;
            }
        }
    }

    #[test]
    fn a_pointers_packets_are_a_column_of_the_flat_buffer() {
        let mut history = History::default();
        // The system holds fewer rows than it was asked for.
        assert!(history.read(4, 2, |rows, pointers, buffer: &mut [u32]| {
            assert_eq!((*rows, *pointers, buffer.len()), (4, 2, 8));
            *rows = 3;
            fill(*rows, *pointers, buffer);
            Ok::<(), ()>(())
        }));
        assert_eq!((history.rows(), history.pointers()), (3, 2));
        let column = |pointer| {
            (0..history.rows())
                .map(|row| history.packet(row, pointer))
                .collect::<Option<Vec<u32>>>()
        };
        assert_eq!(column(0), Some(vec![0, 10, 20]));
        assert_eq!(column(1), Some(vec![1, 11, 21]));
        assert_eq!(history.packet(0, 2), None, "no third pointer");
        assert_eq!(history.packet(3, 0), None, "no fourth row");
    }

    /// A read that fails holds nothing of the one before it, and counts past
    /// the buffer are refused before anything is indexed by them.
    #[test]
    fn a_refused_read_holds_nothing() {
        type Answer = (Result<(), ()>, u32, u32);
        let refused: [(&str, Answer); 4] = [
            ("the query failed", (Err(()), 2, 2)),
            ("more rows than asked", (Ok(()), 3, 2)),
            ("more pointers than asked", (Ok(()), 1, 4)),
            ("fewer pointers than asked", (Ok(()), 2, 1)),
        ];
        for (case, (answer, rows, pointers)) in refused {
            let mut history = History::default();
            assert!(history.read(2, 2, |_, _, buffer: &mut [u32]| {
                fill(2, 2, buffer);
                Ok::<(), ()>(())
            }));
            assert!(
                !history.read(2, 2, |filled_rows, filled_pointers, _| {
                    (*filled_rows, *filled_pointers) = (rows, pointers);
                    answer
                }),
                "{case}"
            );
            assert_eq!((history.rows(), history.packet(0, 0)), (0, None), "{case}");
        }
        let mut history = History::<u32>::default();
        assert!(!history.read(u32::MAX, 2, |_, _, _| Ok::<(), ()>(())));
    }

    #[test]
    fn a_later_read_reuses_the_buffer() {
        let mut history = History::<u32>::default();
        assert!(history.read(8, 2, |_, _, _| Ok::<(), ()>(())));
        let buffer = history.packets.as_ptr();
        for rows in [1, 8, 3] {
            assert!(history.read(rows, 2, |_, _, _| Ok::<(), ()>(())));
            assert_eq!(history.packets.as_ptr(), buffer, "{rows} rows");
        }
    }
}
