//! A golden run's policy: whether it blesses, whether a frame it cannot
//! verify fails it, and where the images of a failure go (ADR-0400 §6).
//!
//! Every holder of goldens (the engine's own `golden` target, the test kit's
//! `StillFrame::golden`) reads the run's environment here, so a variable means
//! the same in each:
//!
//! - `FLUI_BLESS` set: a frame becomes its reference, on the named adapter
//!   only; a frame that differs writes nothing when it is unset;
//! - `FLUI_REQUIRE_GOLDENS` set: a frame drawn on another adapter, or no
//!   renderer at all, fails, whatever it looks like; unset, the frame is held to
//!   look alike where the record says how (ADR-0598), and skipped otherwise;
//! - `FLUI_READBACK_DUMP_DIR`: where a frame that differs writes its actual,
//!   expected and diff images, and a frame that cannot be verified its
//!   actual;
//! - `FLUI_GOLDENS_LOG`: a file each hold adds a line to, what it came to and
//!   its reference, from which `flui test` says what changed;
//! - `FLUI_PENDING_REFERENCES`: the directory in which a frame that differs on the named adapter waits
//!   for `flui test --review` to take it (ADR-0610);
//! - `LP_NUM_THREADS`: the rasteriser thread count, part of the adapter's
//!   identity (lavapipe draws the same bytes only with one thread).
//!
//! `flui test --goldens` and `flui test --bless` say which of the first two they mean in one
//! variable, `FLUI_GOLDENS` (`required` or `blessed`), whatever the shell they are run in has set.

use std::path::{Path, PathBuf};

use flui_foundation::testing::references::{BLESS, Candidate, HoldOutcome, REQUIRE, ReferenceRun};

use super::golden::{
    AdapterIdentity, GoldenError, GoldenFrame, GoldenOutcome, GoldenStore, Mismatch,
};

/// The variable naming where a failure's images go.
const DUMP_DIR: &str = "FLUI_READBACK_DUMP_DIR";
/// The variable that fixes lavapipe's rasteriser thread count.
const RASTERIZER_THREADS: &str = "LP_NUM_THREADS";

/// What one hold of a frame came to, when it did not fail.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum GoldenMatch {
    /// The frame is within the tolerance of its reference.
    Matches,
    /// Drawn on another adapter than the named one, the frame is as like its reference as the
    /// record asks: the report says how like. A run that requires goldens fails instead, as one
    /// that cannot verify the frame.
    Alike(String),
    /// The frame was written as its reference.
    Blessed(PathBuf),
    /// A bless found the reference equal to the frame and left it.
    Unchanged,
    /// The run could not verify the frame (another adapter, or no renderer)
    /// and does not require goldens: the report says why, and where the
    /// candidate was written.
    Skipped(String),
}

/// A hold that fails its test: the frame differs, or the run requires what
/// it could not verify, with the images written for a reader named.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct HoldFailure(String);

/// The policy of one golden run, read from its environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoldenRun {
    run: ReferenceRun,
    failures: PathBuf,
    rasterizer_threads: Option<u32>,
}

impl GoldenRun {
    /// The run's policy from its environment; a failure's images go to
    /// `FLUI_READBACK_DUMP_DIR`, or to `default_failures` when it is unset.
    #[must_use]
    pub fn from_env(default_failures: impl Into<PathBuf>) -> Self {
        Self::from_vars(|name| std::env::var_os(name), default_failures)
    }

    /// The policy `var` gives, as [`Self::from_env`] reads it from the environment.
    fn from_vars(
        var: impl Fn(&str) -> Option<std::ffi::OsString>,
        default_failures: impl Into<PathBuf>,
    ) -> Self {
        Self {
            run: ReferenceRun::from_vars(&var),
            failures: var(DUMP_DIR).map_or_else(|| default_failures.into(), PathBuf::from),
            rasterizer_threads: var(RASTERIZER_THREADS)
                .and_then(|value| value.to_str()?.parse::<u32>().ok()),
        }
    }

    /// The adapter of a renderer that reports `name`, `driver_info` and
    /// `backend`, with the rasteriser thread count the run fixed.
    #[must_use]
    pub fn adapter(&self, name: &str, driver_info: &str, backend: &str) -> AdapterIdentity {
        AdapterIdentity::new(name, driver_info, backend).rasterizer_threads(self.rasterizer_threads)
    }

    /// The references in `dir`, to hold frames `adapter` drew against: a run
    /// that blesses begins a store where there is none.
    ///
    /// # Errors
    ///
    /// As [`GoldenStore::open`], and [`GoldenStore::open_or_begin`] when the
    /// run blesses.
    pub fn store(
        &self,
        dir: impl Into<PathBuf>,
        adapter: &AdapterIdentity,
    ) -> Result<GoldenStore, GoldenError> {
        if self.run.bless {
            GoldenStore::open_or_begin(dir, adapter)
        } else {
            GoldenStore::open(dir)
        }
    }

    /// What a run with no renderer does with a frame it was to hold against
    /// `name` in `dir`: skip, or fail when it requires goldens or blesses.
    ///
    /// # Errors
    ///
    /// When the run requires goldens or blesses.
    pub fn without_renderer(
        &self,
        dir: &Path,
        name: &str,
        reason: &str,
    ) -> Result<GoldenMatch, HoldFailure> {
        self.run
            .settled(HoldOutcome::Unverified, &dir.join(format!("{name}.png")));
        let report = format!("{name}: no renderer draws the frame: {reason}");
        if self.run.require || self.run.bless {
            return Err(HoldFailure(format!(
                "{report}\nThe run requires goldens ({REQUIRE} or {BLESS} is set)."
            )));
        }
        Ok(GoldenMatch::Skipped(report))
    }

    /// Holds `frame`, drawn on `adapter`, against its reference in `store`,
    /// or blesses it when the run blesses.
    ///
    /// # Errors
    ///
    /// When the frame differs from its reference (its actual, expected and
    /// diff images written), when the run cannot verify it and requires
    /// goldens or blesses, and when the store cannot be read or written.
    pub fn hold(
        &self,
        store: &GoldenStore,
        adapter: &AdapterIdentity,
        frame: &GoldenFrame<'_>,
    ) -> Result<GoldenMatch, HoldFailure> {
        let name = frame.name();
        let outcome = if self.run.bless {
            store.bless(adapter, frame)
        } else if self.run.require && adapter != store.adapter() {
            // A likeness would not be enough, and the new references are drawn from this report.
            Ok(store.cannot_verify(adapter))
        } else {
            store.compare(adapter, frame)
        }
        .map_err(|error| HoldFailure(format!("{name}: {error}")))?;
        // What differs is told where it is known whether the frame can be taken.
        if !matches!(outcome, GoldenOutcome::Differs(_)) {
            self.run
                .settled(told(&outcome), &store.reference_path(name));
        }
        match outcome {
            GoldenOutcome::Matches { .. } => Ok(GoldenMatch::Matches),
            GoldenOutcome::Alike { likeness } => Ok(GoldenMatch::Alike(format!(
                "{name}: like its reference of another adapter: {likeness}"
            ))),
            GoldenOutcome::Unchanged => Ok(GoldenMatch::Unchanged),
            GoldenOutcome::Blessed { path } => Ok(GoldenMatch::Blessed(path)),
            GoldenOutcome::Differs(mismatch) => {
                let written = mismatch
                    .write_images(&self.failures)
                    .map_or_else(|error| error.to_string(), |paths| format!("{paths:#?}"));
                let waits = if adapter == store.adapter() {
                    self.leave(store, &mismatch)
                } else {
                    // A bless writes nothing there either.
                    self.run.settled(HoldOutcome::Differs, mismatch.reference());
                    None
                };
                let waits = waits.map_or_else(String::new, |waits| format!("\n{waits}"));
                Err(HoldFailure(format!(
                    "{mismatch}\nimages: {written}\nIf the new frame is right, bless it on the \
                     named adapter: `flui test --bless`, or {BLESS}=1.{waits}"
                )))
            }
            GoldenOutcome::CannotVerify { named, run } => {
                let written = frame
                    .write_actual(&self.failures)
                    .map_or_else(|error| error.to_string(), |path| path.display().to_string());
                let report = format!(
                    "{name}: drawn on an adapter other than the one {} names, so it cannot be \
                     verified.\nnamed:\n{named}\nthis run:\n{run}\ncandidate: {written}",
                    store.record_path().display()
                );
                if self.run.bless {
                    return Err(HoldFailure(format!(
                        "{report}\nA bless writes nothing off the named adapter."
                    )));
                }
                if self.run.require {
                    return Err(HoldFailure(report));
                }
                Ok(GoldenMatch::Skipped(report))
            }
        }
    }

    /// Leaves the frame of `mismatch`, drawn on the adapter `store` names, for a reader to take as
    /// its reference: what the failure says of that.
    fn leave(&self, store: &GoldenStore, mismatch: &Mismatch) -> Option<String> {
        let (bytes, difference) = match mismatch.as_pngs() {
            Ok(pngs) => pngs,
            Err(why) => {
                self.run.settled(HoldOutcome::Differs, mismatch.reference());
                return Some(format!("The frame is not kept to be taken: {why}."));
            }
        };
        self.run.differs(&Candidate {
            kind: "golden",
            reference: mismatch.reference(),
            before: mismatch.before(),
            bytes: &bytes,
            difference: difference.as_deref(),
            summary: &mismatch.to_string(),
            depends_on: &[(&store.record_path(), store.record_text().as_bytes())],
        })
    }
}

fn told(outcome: &GoldenOutcome) -> HoldOutcome {
    match outcome {
        GoldenOutcome::Matches { .. } => HoldOutcome::Matches,
        GoldenOutcome::Unchanged => HoldOutcome::Unchanged,
        GoldenOutcome::Blessed { .. } => HoldOutcome::Blessed,
        GoldenOutcome::Differs(_) => HoldOutcome::Differs,
        GoldenOutcome::Alike { .. } => HoldOutcome::Alike,
        GoldenOutcome::CannotVerify { .. } => HoldOutcome::Unverified,
    }
}

impl HoldFailure {
    /// A failure that reads `message`, for a holder that fails before the store is reached (a
    /// frame its renderer could not draw).
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    use flui_foundation::testing::references::{BLESS, LOG, PENDING, POLICY, REQUIRE};

    use super::{DUMP_DIR, GoldenMatch, GoldenRun, RASTERIZER_THREADS};
    use crate::pixels::{AdapterIdentity, GoldenFrame, GoldenStore};

    const NAMED: &str = "llvmpipe (LLVM 22.1.2, 256 bits)";

    fn adapter(name: &str) -> AdapterIdentity {
        AdapterIdentity::new(name, "Mesa 26.2.4", "vulkan").rasterizer_threads(Some(1))
    }

    fn store_in(dir: &Path) -> GoldenStore {
        std::fs::write(
            dir.join("goldens.toml"),
            format!(
                "[adapter]\nname = {NAMED:?}\ndriver_info = \"Mesa 26.2.4\"\nbackend = \
                 \"vulkan\"\nrasterizer_threads = 1\n\n[tolerance]\nmax_channel_diff = 0\n"
            ),
        )
        .expect("the scratch record is written");
        GoldenStore::open(dir).expect("the scratch record opens")
    }

    /// A run whose environment sets `set`, its failures under `dir/failures`.
    fn run(set: &[&str], dir: &Path) -> GoldenRun {
        GoldenRun::from_vars(
            |name| set.contains(&name).then(|| OsString::from("1")),
            dir.join("failures"),
        )
    }

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    fn frame(rgba: &[u8; 4]) -> GoldenFrame<'_> {
        GoldenFrame::try_new("dot", 1, 1, rgba).expect("a valid frame")
    }

    #[test]
    fn the_environment_names_the_policy() {
        let dir = Path::new("/scratch");
        let plain = run(&[], dir);
        assert!(!plain.run.bless && !plain.run.require);
        assert_eq!(plain.failures, dir.join("failures"));
        assert!(run(&[BLESS], dir).run.bless && !run(&[BLESS], dir).run.require);
        assert!(run(&[REQUIRE], dir).run.require && !run(&[REQUIRE], dir).run.bless);
        // The word of `flui test` stands, whatever the shell left set.
        for (policy, blesses) in [("blessed", true), ("required", false)] {
            let told = GoldenRun::from_vars(
                |name| match name {
                    POLICY => Some(OsString::from(policy)),
                    BLESS | REQUIRE => Some(OsString::from("1")),
                    _ => None,
                },
                dir,
            );
            assert_eq!(
                (told.run.bless, told.run.require),
                (blesses, !blesses),
                "{policy}"
            );
        }
        let set = |value: &'static str| {
            GoldenRun::from_vars(
                move |name| match name {
                    DUMP_DIR => Some(OsString::from("/dump")),
                    RASTERIZER_THREADS => Some(OsString::from(value)),
                    _ => None,
                },
                dir,
            )
        };
        assert_eq!(set("1").failures, Path::new("/dump"));
        assert_eq!(
            set("1").adapter(NAMED, "Mesa 26.2.4", "vulkan"),
            adapter(NAMED),
            "the thread count the run fixed is part of the adapter"
        );
        assert_ne!(
            set("x").adapter(NAMED, "Mesa 26.2.4", "vulkan"),
            adapter(NAMED),
            "a thread count that does not parse fixes none"
        );
    }

    #[test]
    fn a_frame_held_on_the_named_adapter_matches_blesses_or_fails_with_its_images() {
        let dir = tempfile::tempdir().expect("scratch directory");
        let store = store_in(dir.path());
        let named = adapter(NAMED);

        let missing = run(&[], dir.path())
            .hold(&store, &named, &frame(&RED))
            .expect_err("a frame with no reference fails");
        assert!(missing.to_string().contains("no reference"), "{missing}");

        let blessed = run(&[BLESS], dir.path()).hold(&store, &named, &frame(&RED));
        assert!(
            matches!(blessed, Ok(GoldenMatch::Blessed(_))),
            "{blessed:?}"
        );
        assert_eq!(
            run(&[BLESS], dir.path()).hold(&store, &named, &frame(&RED)),
            Ok(GoldenMatch::Unchanged)
        );
        assert_eq!(
            run(&[], dir.path()).hold(&store, &named, &frame(&RED)),
            Ok(GoldenMatch::Matches)
        );

        let differs = run(&[], dir.path())
            .hold(&store, &named, &frame(&BLUE))
            .expect_err("a frame that differs fails");
        assert!(differs.to_string().contains("differs"), "{differs}");
        for image in ["dot.actual.png", "dot.expected.png", "dot.diff.png"] {
            assert!(
                dir.path().join("failures").join(image).is_file(),
                "{image} is written for the reader"
            );
        }
    }

    #[test]
    fn a_frame_off_the_named_adapter_skips_unless_the_run_requires_or_blesses() {
        let dir = tempfile::tempdir().expect("scratch directory");
        let store = store_in(dir.path());
        let other = adapter("llvmpipe (LLVM 21.1.0, 128 bits)");

        let skipped = run(&[], dir.path()).hold(&store, &other, &frame(&RED));
        assert!(
            matches!(&skipped, Ok(GoldenMatch::Skipped(report))
                if report.contains("128 bits") && report.contains(NAMED)
                    && report.contains("goldens.toml")),
            "a run that requires nothing skips and names both adapters: {skipped:?}"
        );
        assert!(dir.path().join("failures/dot.actual.png").is_file());

        for policy in [REQUIRE, BLESS] {
            let failed = run(&[policy], dir.path()).hold(&store, &other, &frame(&RED));
            assert!(failed.is_err(), "{policy}: {failed:?}");
        }
        assert!(
            !dir.path().join("dot.png").exists(),
            "a bless off the named adapter writes no reference"
        );
    }

    /// Red-check: compare the frame whatever the run requires.
    /// ```diff
    /// src/pixels/run.rs
    /// -        } else if self.run.require && adapter != store.adapter() {
    /// +        } else if false && adapter != store.adapter() {
    /// ```
    #[test]
    fn a_frame_alike_on_another_adapter_verifies_nothing_where_goldens_are_required() {
        let dir = tempfile::tempdir().expect("scratch directory");
        store_in(dir.path())
            .bless(&adapter(NAMED), &frame(&RED))
            .expect("blesses");
        let record = dir.path().join("goldens.toml");
        let text = std::fs::read_to_string(&record).expect("the record");
        std::fs::write(
            &record,
            format!("{text}\n[likeness]\nbeyond = 4\ndrift = 4.0\n"),
        )
        .expect("the record is written");
        let store = GoldenStore::open(dir.path()).expect("the record opens");
        let other = adapter("another card");

        let alike = run(&[], dir.path()).hold(&store, &other, &frame(&RED));
        assert!(matches!(alike, Ok(GoldenMatch::Alike(_))), "{alike:?}");
        let unlike = run(&[], dir.path()).hold(&store, &other, &frame(&BLUE));
        assert!(unlike.is_err(), "{unlike:?}");
        let failed = run(&[REQUIRE], dir.path())
            .hold(&store, &other, &frame(&RED))
            .expect_err("the run requires a verified frame");
        assert!(failed.to_string().contains("another card"), "{failed}");
        assert!(dir.path().join("failures/dot.actual.png").is_file());
    }

    #[test]
    fn a_run_that_blesses_begins_the_store_and_any_other_names_the_remedy() {
        let dir = tempfile::tempdir().expect("scratch directory");
        let goldens = dir.path().join("goldens");
        let named = adapter(NAMED);
        for policy in [&[][..], &[REQUIRE]] {
            let refused = run(policy, dir.path())
                .store(&goldens, &named)
                .expect_err("a run that verifies takes no first golden");
            assert!(
                refused.to_string().contains("flui test --bless"),
                "{refused}"
            );
            assert!(!goldens.exists());
        }
        let store = run(&[BLESS], dir.path())
            .store(&goldens, &named)
            .expect("the store begins");
        assert_eq!(store.adapter(), &named);
    }

    #[test]
    fn the_log_holds_a_line_per_frame() {
        let dir = tempfile::tempdir().expect("scratch directory");
        let store = store_in(dir.path());
        let named = adapter(NAMED);
        let log = dir.path().join("log");
        let logged = |policy: &'static str| {
            GoldenRun::from_vars(
                |name| match name {
                    LOG => Some(log.clone().into_os_string()),
                    name if name == policy => Some(OsString::from("1")),
                    _ => None,
                },
                dir.path().join("failures"),
            )
        };
        let hold = |policy, drawn_on: &AdapterIdentity, rgba| {
            // What the hold answers is another test's: here, that each answer is logged.
            let _ = logged(policy).hold(&store, drawn_on, &frame(rgba));
        };
        hold(BLESS, &named, &RED);
        hold(BLESS, &named, &RED);
        hold(REQUIRE, &named, &RED);
        hold(REQUIRE, &named, &BLUE);
        hold(REQUIRE, &adapter("another"), &RED);
        let _ = logged(REQUIRE).without_renderer(dir.path(), "dot", "no adapter");

        let reference = dir.path().join("dot.png");
        let lines: Vec<_> = [
            "blessed",
            "unchanged",
            "matches",
            "differs",
            "unverified",
            "unverified",
        ]
        .iter()
        .map(|word| format!("{word}\t{}", reference.display()))
        .collect();
        let text = std::fs::read_to_string(&log).expect("the log is written");
        assert_eq!(text.lines().collect::<Vec<_>>(), lines);
    }

    #[test]
    fn a_run_without_a_renderer_skips_unless_it_requires_or_blesses() {
        let dir = Path::new("/scratch");
        let skipped = run(&[], dir).without_renderer(dir, "dot", "no adapter");
        assert!(
            matches!(&skipped, Ok(GoldenMatch::Skipped(report))
                if report.starts_with("dot:") && report.contains("no adapter")),
            "{skipped:?}"
        );
        assert!(
            run(&[REQUIRE], dir)
                .without_renderer(dir, "dot", "no adapter")
                .is_err()
        );
        assert!(
            run(&[BLESS], dir)
                .without_renderer(dir, "dot", "no adapter")
                .is_err()
        );
    }

    /// The directories in which the holds of `store` wait.
    fn waiting(store: &Path) -> Vec<PathBuf> {
        let entries = |directory: &Path| -> Vec<PathBuf> {
            let entries = std::fs::read_dir(directory).into_iter().flatten();
            entries
                .map(|entry| entry.expect("an entry").path())
                .collect()
        };
        entries(store).iter().flat_map(|of| entries(of)).collect()
    }

    /// A run that sets `set`, in which what differs waits in `dir/pending`.
    fn run_that_keeps(set: &'static [&str], dir: &Path) -> GoldenRun {
        GoldenRun::from_vars(
            |name| match name {
                PENDING => Some(dir.join("pending").into_os_string()),
                name => set.contains(&name).then(|| OsString::from("1")),
            },
            dir.join("failures"),
        )
    }

    /// A reader takes the candidate byte for byte, so the golden taken is the golden blessed; the three
    /// pictures of a failure are written beside it as ever.
    #[test]
    fn a_frame_that_differs_leaves_the_file_a_bless_writes() {
        let named = adapter(NAMED);
        let blessed = tempfile::tempdir().expect("scratch directory");
        let written = store_in(blessed.path()).bless(&named, &frame(&BLUE));
        written.expect("blesses");
        let blessed = std::fs::read(blessed.path().join("dot.png")).expect("the golden");

        let dir = tempfile::tempdir().expect("scratch directory");
        let store = store_in(dir.path());
        let run = run_that_keeps(&[], dir.path());
        for (is_there, before) in [(false, "before\tnone"), (true, "before\t")] {
            if is_there {
                store.bless(&named, &frame(&RED)).expect("blesses");
            }
            let failed = run
                .hold(&store, &named, &frame(&BLUE))
                .expect_err("it differs");
            assert!(
                failed.to_string().contains("flui test --review"),
                "{failed}"
            );
            let slots = waiting(&dir.path().join("pending"));
            assert_eq!(slots.len(), 1, "one waits: {slots:?}");
            let slot = &slots[0];
            let candidate = std::fs::read(slot.join("candidate.png")).expect("a candidate");
            assert!(candidate == blessed, "other bytes than a bless writes");
            assert_eq!(slot.join("difference.png").is_file(), is_there);
            let record = std::fs::read_to_string(slot.join("change")).expect("a record");
            assert!(record.contains(before), "{record}");
            assert!(record.contains("\ndepends_on\t"), "{record}");
            assert!(record.contains("goldens.toml\n"), "{record}");
            let summary = std::fs::read_to_string(slot.join("summary.txt")).expect("the numbers");
            let numbers = if is_there {
                "1 of 1 pixels"
            } else {
                "no reference"
            };
            assert!(summary.contains(numbers), "{summary}");
            assert!(dir.path().join("failures/dot.actual.png").is_file());
        }
        assert!(run.hold(&store, &named, &frame(&RED)).is_ok());
        assert_eq!(waiting(&dir.path().join("pending")), [] as [PathBuf; 0]);
    }

    /// A bless writes nothing off the named adapter, so nothing drawn there is to be taken; and it says
    /// nothing of what the named adapter drew.
    #[test]
    fn a_frame_off_the_named_adapter_leaves_nothing_to_take() {
        let dir = tempfile::tempdir().expect("scratch directory");
        let named = adapter(NAMED);
        let store = store_in(dir.path());
        store.bless(&named, &frame(&RED)).expect("blesses");
        let record = dir.path().join("goldens.toml");
        let text = std::fs::read_to_string(&record).expect("the record");
        std::fs::write(
            &record,
            format!("{text}\n[likeness]\nbeyond = 4\ndrift = 4.0\n"),
        )
        .expect("the record is written");
        let store = GoldenStore::open(dir.path()).expect("the record opens");
        let other = adapter("another card");
        let pending = dir.path().join("pending");
        let run = run_that_keeps(&[], dir.path());

        let unlike = run.hold(&store, &other, &frame(&BLUE));
        let unlike = unlike.expect_err("it is not like its reference");
        assert!(!unlike.to_string().contains("--review"), "{unlike}");
        assert_eq!(waiting(&pending), [] as [PathBuf; 0]);

        run.hold(&store, &named, &frame(&BLUE))
            .expect_err("it differs");
        let waits = waiting(&pending);
        assert_eq!(waits.len(), 1);
        run.hold(&store, &other, &frame(&RED)).expect("it is alike");
        run.hold(&store, &other, &frame(&BLUE))
            .expect_err("it is not");
        run_that_keeps(&[REQUIRE], dir.path())
            .hold(&store, &other, &frame(&RED))
            .expect_err("it is not verified");
        run.without_renderer(dir.path(), "dot", "no adapter")
            .expect("it is skipped");
        assert_eq!(waiting(&pending), waits);
    }
}
