//! Values of a proptest strategy drawn from bytes somebody else chose.
//!
//! The models beside this file (`editing_model`, `router_model`, `branches_model`) draw their steps at
//! random where their crate's tests run, and from a fuzzer's input in the nightly fuzz run
//! (docs/testing.md, "Fuzzing"), which keeps the inputs that reached new code.

use flui_foundation::testing::goals::Goals;
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};

/// The bytes one step is drawn from. A fuzzer puts another step in place of one, takes it out or
/// repeats it, and the steps around it stay.
pub(crate) const STEP: usize = 8;

/// What `strategy` makes of a random source seeded by `bytes`; `None` when it refuses that. The
/// bytes are not the random source themselves: proptest halves such a source for each nested
/// strategy, and draws from the zeros after its end until a value fits, which may be never.
pub(crate) fn drawn<S: Strategy>(strategy: &S, bytes: &[u8]) -> Option<S::Value> {
    let mut seed = [0; 32];
    for (seed, byte) in seed.iter_mut().zip(bytes) {
        *seed = *byte;
    }
    let rng = TestRng::from_seed(RngAlgorithm::ChaCha, &seed);
    let mut runner = TestRunner::new_with_rng(Config::default(), rng);
    let tree = strategy.new_tree(&mut runner).ok()?;
    Some(tree.current())
}

/// A step of `strategy` for every [`STEP`] bytes, at most `most`.
pub(crate) fn steps<S: Strategy>(strategy: &S, bytes: &[u8], most: usize) -> Vec<S::Value> {
    let steps = bytes.chunks(STEP).take(most);
    steps.filter_map(|bytes| drawn(strategy, bytes)).collect()
}

/// Runs one input past `goals`, which many inputs reach together and no single one has to.
pub(crate) fn beside(check: impl FnOnce(&Goals)) {
    let goals = Goals::new();
    check(&goals);
    goals.let_go();
}

/// The inputs the fuzz targets start from hold where the crate's tests run.
#[test]
fn the_seeds_of_the_fuzz_targets_hold() {
    let targets: [(&str, fn(&[u8])); 3] = [
        ("editing_model", crate::editing_model::follow_bytes),
        ("router_model", crate::router_model::follow_bytes),
        ("branches_model", crate::branches_model::follow_bytes),
    ];
    for (target, follow) in targets {
        let seeds = format!("{}/fuzz/seeds/{target}", env!("CARGO_MANIFEST_DIR"));
        let seeds: Vec<_> = std::fs::read_dir(seeds).expect("the seeds").collect();
        assert!(!seeds.is_empty(), "{target} starts from some");
        for seed in seeds {
            let seed = seed.expect("a seed").path();
            follow(&std::fs::read(seed).expect("a seed"));
        }
    }
}
