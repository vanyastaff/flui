//! What was made once, remembered by its hash until it is asked for again.

/// How many hashes a set holds: what a cache line of 64 bytes does.
const WAYS: usize = 16;

/// How many a set holds on average where the sets are as many as may be and hold what is asked
/// of them: half, so that one seldom has more than it holds.
const FILLED: usize = WAYS / 2;

/// Hashes met once and not again since, the last ones first: each stands in the set its bits
/// name, which forgets the oldest of its own for one more.
///
/// It grows as hashes come, from a line of 64 bytes for a context that lays out a few
/// paragraphs, and an answer reads one line at any size. A hash is known by 32 bits: two that
/// share them are taken for one, which has a text kept the first time it is made.
#[derive(Debug)]
pub(super) struct Sightings {
    /// As many as a power of two; a zero is no hash.
    sets: Vec<[u32; WAYS]>,
    most_sets: usize,
}

impl Sightings {
    /// None yet, and about `most` at a time.
    pub(super) fn at_most(most: usize) -> Self {
        Self {
            sets: Vec::new(),
            most_sets: (most / FILLED).next_power_of_two(),
        }
    }

    /// Whether `hash` was met since it was last forgotten. It is forgotten if so, and
    /// remembered otherwise.
    pub(super) fn meet(&mut self, hash: u64) -> bool {
        let hash = mixed(hash);
        if self.sets.is_empty() {
            self.sets.push([0; WAYS]);
        }
        let set = self.set_of(hash);
        if let Some(at) = set.iter().position(|&met| met == hash) {
            set.copy_within(at + 1.., at);
            set[WAYS - 1] = 0;
            return true;
        }
        let is_full = set[WAYS - 1] != 0;
        if is_full && self.sets.len() < self.most_sets {
            self.grow();
        }
        put_first(self.set_of(hash), hash);
        false
    }

    /// Forgets them all.
    pub(super) fn clear(&mut self) {
        self.sets = Vec::new();
    }

    fn set_of(&mut self, hash: u32) -> &mut [u32; WAYS] {
        let at = hash as usize & (self.sets.len() - 1);
        &mut self.sets[at]
    }

    /// Twice the sets: each parts into two by one bit more.
    fn grow(&mut self) {
        let sets = vec![[0; WAYS]; 2 * self.sets.len()];
        let before = std::mem::replace(&mut self.sets, sets);
        // The oldest first, so that each comes before those older than it.
        for hash in before.iter().flat_map(|set| set.iter().rev()) {
            if *hash != 0 {
                put_first(self.set_of(*hash), *hash);
            }
        }
    }
}

/// Puts `hash` before the others of `set`, the last of which goes for it where there are as many
/// as it holds.
fn put_first(set: &mut [u32; WAYS], hash: u32) {
    set.copy_within(..WAYS - 1, 1);
    set[0] = hash;
}

/// 32 bits that all of `hash` counts in, and not zero. The hasher of a text ends in the same
/// words for every label of one style, which leaves labels numbered in a row close to each other:
/// the product's two halves over one another do not.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the high half of the product is folded into the low one, which stays"
)]
fn mixed(hash: u64) -> u32 {
    let product = u128::from(hash) * 0x9E37_79B9_7F4A_7C15;
    ((product ^ (product >> 64)) as u32).max(1)
}

#[cfg(test)]
mod tests {
    use super::{Sightings, WAYS};

    /// Hashes as a hasher gives them: spread over their bits.
    fn spread(number: u64) -> u64 {
        number.wrapping_mul(0x9E37_79B9_7F4A_7C15)
    }

    #[test]
    fn a_hash_is_known_the_second_time_and_new_the_third() {
        let mut sightings = Sightings::at_most(1024);
        for round in 0..3 {
            for number in 0..600 {
                assert_eq!(
                    sightings.meet(spread(number)),
                    round == 1,
                    "round {round}, hash {number}"
                );
            }
        }
    }

    #[test]
    fn the_first_forgotten_is_the_one_met_longest_ago() {
        let mut sightings = Sightings::at_most(1);
        let more = WAYS as u64 + 3;
        for number in 1..=more {
            assert!(!sightings.meet(spread(number)));
        }
        // The last first: one found leaves its room, and one not found takes another's.
        let known: Vec<_> = (1..=more)
            .rev()
            .filter(|&number| sightings.meet(spread(number)))
            .collect();
        assert_eq!(known, (4..=more).rev().collect::<Vec<_>>());
    }

    #[test]
    fn one_found_again_leaves_its_room_to_the_next() {
        let mut sightings = Sightings::at_most(1);
        let full = WAYS as u64;
        for number in 1..=full {
            assert!(!sightings.meet(spread(number)));
        }
        assert!(sightings.meet(spread(7)));
        assert!(!sightings.meet(spread(full + 1)));
        assert!(
            sightings.meet(spread(1)),
            "the oldest was not forgotten for it"
        );
        assert!(!sightings.meet(spread(7)), "found, it was forgotten");
    }

    #[test]
    fn it_grows_with_what_it_holds_to_its_bound() {
        let mut sightings = Sightings::at_most(4096);
        let mut sizes = Vec::new();
        for number in 0..40_000 {
            sightings.meet(spread(number));
            if sizes.last() != Some(&sightings.sets.len()) {
                sizes.push(sightings.sets.len());
            }
        }
        assert_eq!(sizes, [1, 2, 4, 8, 16, 32, 64, 128, 256, 512]);
        // What it can hold of the last ones is there.
        let known = (36_000..40_000)
            .rev()
            .filter(|&number| sightings.meet(spread(number)))
            .count();
        assert!(known > 3_900, "{known} of the last 4000");
    }
}
