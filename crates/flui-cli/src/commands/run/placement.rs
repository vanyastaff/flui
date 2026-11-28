//! Placing an edit at a reload tier by its shape, and minting the version of
//! each staged build (ADR-0393 §2).
//!
//! The placer compares the shapes of every source of the reloadable crate,
//! as they are after a build, with their shapes in the build staged before
//! ([`shape`](super::shape)): the whole crate, not the files one save named,
//! so an edit whose build failed is still placed by the build that follows
//! it. Bodies alone reassemble; a changed shape, or another file the build
//! read, restarts; anything else the build depends on replaces the process.
//! What it cannot place takes the higher tier, and the author may ask for a
//! higher one than it chose, never a lower one.
//!
//! A placement is staged only when its build succeeds: a build that failed
//! leaves the shapes the next edit is compared with as they were.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::shape::FileShape;

/// What a staged build asks of the running process, cheapest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Tier {
    /// Every UI runtime rebuilds with the new code; state is kept.
    Reassemble,
    /// The application retires and its entry runs again in the process.
    Restart,
    /// The process is replaced.
    ProcessRestart,
}

/// Why an edit took its tier: the first edit that asked for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Reason {
    /// Only function bodies changed.
    Bodies,
    /// `item`'s shape changed in `file`; an item added or removed is a change.
    Shape { file: PathBuf, item: String },
    /// A source was added or removed.
    File { file: PathBuf },
    /// `file` does not parse as Rust, or is not a Rust source the placer
    /// reads.
    Unplaced { file: PathBuf },
    /// `file` is a manifest, the lock file, a build script or a source of a
    /// crate that is not reloadable.
    Dependency { file: PathBuf },
    /// The author asked for this tier.
    Requested,
}

/// An edit's tier and the reason for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Placement {
    pub(crate) tier: Tier,
    pub(crate) reason: Reason,
}

/// A file an edit changed that is not a source of the reloadable crate.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Changed<'a> {
    /// Another file a reloadable crate's build read (`include_str!`, a
    /// generated source).
    Read { path: &'a Path },
    /// A manifest, the lock file, a build script, or a file of a crate that
    /// is not reloadable.
    Dependency { path: &'a Path },
}

/// The shapes of a reloadable crate's sources, by path.
#[derive(Debug, Clone, Default)]
pub(crate) struct Shapes {
    files: BTreeMap<PathBuf, SourceShape>,
}

/// One source's shape, or that it does not parse or cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SourceShape {
    Parsed(FileShape),
    Unplaced,
}

impl Shapes {
    /// Adds the source at `path` with its `text`.
    pub(crate) fn insert(&mut self, path: PathBuf, text: &str) {
        let shape = FileShape::of(text).map_or(SourceShape::Unplaced, SourceShape::Parsed);
        self.files.insert(path, shape);
    }

    /// The shapes of every `.rs` file under `root`, each keyed by its
    /// canonical path. A symbolic link to a directory is not followed, so a
    /// cycle ends the walk; a source that cannot be read is unplaced.
    pub(crate) fn read(root: &Path) -> Self {
        let mut shapes = Self::default();
        let mut pending = vec![root.to_path_buf()];
        while let Some(dir) = pending.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    pending.push(path);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    let key = path.canonicalize().unwrap_or_else(|_| path.clone());
                    match std::fs::read_to_string(&path) {
                        Ok(text) => shapes.insert(key, &text),
                        Err(_) => {
                            shapes.files.insert(key, SourceShape::Unplaced);
                        }
                    }
                }
            }
        }
        shapes
    }
}

/// One staged build's version: a layout epoch and a revision, both non-zero,
/// as `flui_view::dev_reload::CodeVersion` holds them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Version {
    pub(crate) layout: u64,
    pub(crate) revision: u64,
}

/// An edit placed against the build staged before, waiting for its own
/// build to succeed.
#[derive(Debug)]
#[must_use = "a placement is staged only once its build succeeds"]
pub(crate) struct Placed {
    pub(crate) placement: Placement,
    /// The crate's shapes the edit leaves.
    shapes: Shapes,
}

/// The one placer of a `flui run` session: the shapes of the build staged
/// last, and the versions minted so far.
#[derive(Debug)]
pub(crate) struct Placer {
    staged: Shapes,
    last: Option<Version>,
}

impl Placer {
    /// A placer whose first staged build has `staged`'s shapes.
    pub(crate) fn new(staged: Shapes) -> Self {
        Self { staged, last: None }
    }

    /// Places the reloadable crate's sources, now `sources`, and the other
    /// files the edit changed, against the build staged last, at `requested`
    /// when the author asked for a higher tier.
    pub(crate) fn place(
        &self,
        sources: Shapes,
        changed: &[Changed<'_>],
        requested: Option<Tier>,
    ) -> Placed {
        let mut placement = Placement {
            tier: Tier::Reassemble,
            reason: Reason::Bodies,
        };
        let mut raise = |tier: Tier, reason: Reason| {
            if tier > placement.tier {
                placement = Placement { tier, reason };
            }
        };
        let paths: std::collections::BTreeSet<&PathBuf> = self
            .staged
            .files
            .keys()
            .chain(sources.files.keys())
            .collect();
        for path in paths {
            let file = path.clone();
            match (self.staged.files.get(path), sources.files.get(path)) {
                (Some(SourceShape::Parsed(before)), Some(SourceShape::Parsed(after))) => {
                    if let Some(item) = after.first_change(before) {
                        let item = item.to_owned();
                        raise(Tier::Restart, Reason::Shape { file, item });
                    }
                }
                (_, Some(SourceShape::Unplaced)) | (Some(SourceShape::Unplaced), _) => {
                    raise(Tier::Restart, Reason::Unplaced { file });
                }
                (None, Some(SourceShape::Parsed(_))) | (Some(SourceShape::Parsed(_)), None) => {
                    raise(Tier::Restart, Reason::File { file });
                }
                (None, None) => {}
            }
        }
        for change in changed {
            match *change {
                Changed::Read { path } => raise(
                    Tier::Restart,
                    Reason::Unplaced {
                        file: path.to_path_buf(),
                    },
                ),
                Changed::Dependency { path } => raise(
                    Tier::ProcessRestart,
                    Reason::Dependency {
                        file: path.to_path_buf(),
                    },
                ),
            }
        }
        if let Some(requested) = requested {
            raise(requested, Reason::Requested);
        }
        Placed {
            placement,
            shapes: sources,
        }
    }

    /// Stages `placed`, whose build succeeded: its shapes are what the next
    /// edit is compared with, and its version is minted. A build gets a new
    /// layout exactly when it is placed at [`Tier::Restart`].
    ///
    /// # Errors
    ///
    /// The session staged more builds, or more restarts, than a version can
    /// count.
    pub(crate) fn stage(&mut self, placed: Placed) -> Result<Version, VersionsExhausted> {
        let version = match self.last {
            None => Version {
                layout: 1,
                revision: 1,
            },
            Some(last) => Version {
                layout: if placed.placement.tier == Tier::Restart {
                    last.layout.checked_add(1).ok_or(VersionsExhausted)?
                } else {
                    last.layout
                },
                revision: last.revision.checked_add(1).ok_or(VersionsExhausted)?,
            },
        };
        self.staged = placed.shapes;
        self.last = Some(version);
        Ok(version)
    }
}

/// A session staged more builds than a [`Version`] can count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("this session staged more builds than a version can count")]
pub(crate) struct VersionsExhausted;

#[cfg(test)]
mod tests {
    use super::*;

    const COUNTER: &str = r#"
#![allow(dead_code)]

/// A counter.
#[derive(Default)]
pub struct Counter {
    count: u32,
}

#[doc(hidden)]
pub struct Hidden;

impl Counter {
    pub fn bump(&mut self) {
        self.count += 1;
    }

    pub const fn limit() -> u32 {
        10
    }

    pub async fn load(&self) -> u32 {
        let value = self.count;
        value
    }

    pub fn spawn(&self) -> impl std::future::Future<Output = u32> {
        let count = self.count;
        async move { count }
    }

    pub fn nested(&self) -> u32 {
        struct Local {
            value: u32,
        }
        Local { value: self.count }.value
    }

    pub fn logs(&self) {
        println!("{}", self.count);
    }

    pub fn declares(&self) {
        make_item!(struct Made;);
    }

    pub fn mapped(&self) -> Vec<u32> {
        let step = 1;
        vec![self.count].into_iter().map(|count| count + step).collect()
    }

    pub fn deferred(&self) -> impl Fn() -> u32 {
        let count = self.count;
        async move || count
    }
}

pub trait Step {
    fn step(&self) -> u32 {
        1
    }
}

declare_items!(Counter);
"#;

    const PATH: &str = "src/counter.rs";

    fn counter_shapes(text: &str) -> Shapes {
        let mut shapes = Shapes::default();
        shapes.insert(PathBuf::from(PATH), text);
        shapes
    }

    /// One row: the edit applied to the counter, or the files it changed.
    enum Edit {
        /// Replace `from` by `to` in the counter's source.
        Source(&'static str, &'static str),
        /// Add a second source beside the counter.
        Added,
        /// Remove the counter's source.
        Removed,
        /// A file the build read that the placer does not parse.
        Read,
        /// A file the build depends on outside the reloadable crate.
        Dependency(&'static str),
        /// An edit to bodies alone, with the author asking for `tier`.
        Requested(Tier),
    }

    fn place(edit: &Edit) -> Placement {
        let placer = Placer::new(counter_shapes(COUNTER));
        let body = || counter_shapes(&COUNTER.replacen("+= 1", "+= 2", 1));
        let placed = match edit {
            Edit::Source(from, to) => {
                assert!(COUNTER.contains(from), "the row edits the counter: {from}");
                placer.place(counter_shapes(&COUNTER.replacen(from, to, 1)), &[], None)
            }
            Edit::Added => {
                let mut shapes = counter_shapes(COUNTER);
                shapes.insert(PathBuf::from("src/more.rs"), "pub fn more() {}\n");
                placer.place(shapes, &[], None)
            }
            Edit::Removed => placer.place(Shapes::default(), &[], None),
            Edit::Read => placer.place(
                body(),
                &[Changed::Read {
                    path: Path::new("assets/strings.txt"),
                }],
                None,
            ),
            Edit::Dependency(file) => placer.place(
                body(),
                &[Changed::Dependency {
                    path: Path::new(file),
                }],
                None,
            ),
            Edit::Requested(tier) => placer.place(body(), &[], Some(*tier)),
        };
        placed.placement
    }

    /// Each kind of edit ADR-0393 §2 places, against the counter above. Fails
    /// if a row takes another tier than the ADR's table gives it.
    #[test]
    fn an_edit_is_placed_by_its_shape() {
        use Tier::{ProcessRestart, Reassemble, Restart};

        let rows: [(&str, Edit, Tier); 28] = [
            ("a body edit", Edit::Source("+= 1", "+= 2"), Reassemble),
            (
                "a field added",
                Edit::Source("count: u32,", "count: u32, step: u32,"),
                Restart,
            ),
            (
                "a field's type changed",
                Edit::Source("count: u32,", "count: u64,"),
                Restart,
            ),
            (
                "a doc comment",
                Edit::Source("/// A counter.", "/// A counter that counts."),
                Reassemble,
            ),
            (
                "an attribute",
                Edit::Source("#[derive(Default)]", "#[derive(Default, Clone)]"),
                Restart,
            ),
            (
                "a doc attribute that is not a comment",
                Edit::Source("#[doc(hidden)]", "#[doc(inline)]"),
                Restart,
            ),
            (
                "the file's inner attribute",
                Edit::Source("#![allow(dead_code)]", "#![allow(unused)]"),
                Restart,
            ),
            ("a const fn body", Edit::Source("10\n", "20\n"), Restart),
            (
                "an async fn body",
                Edit::Source("let value = self.count;", "let value = self.count + 1;"),
                Restart,
            ),
            (
                "an async block in a body",
                Edit::Source("async move { count }", "async move { count + 1 }"),
                Restart,
            ),
            (
                "an async closure in a body",
                Edit::Source("async move || count", "async move || count + 1"),
                Restart,
            ),
            (
                "a closure in a body",
                Edit::Source("count + step", "count * step"),
                Reassemble,
            ),
            (
                "a trait's default body",
                Edit::Source("        1\n    }\n}", "        2\n    }\n}"),
                Reassemble,
            ),
            (
                "an item declared inside a body",
                Edit::Source("value: u32,\n        }", "value: u64,\n        }"),
                Restart,
            ),
            (
                "an item macro",
                Edit::Source(
                    "declare_items!(Counter);",
                    "declare_items!(Counter, Other);",
                ),
                Restart,
            ),
            (
                "a body macro without an item keyword",
                Edit::Source(
                    "println!(\"{}\", self.count);",
                    "println!(\"{:?}\", self.count);",
                ),
                Reassemble,
            ),
            (
                "a body macro with an item keyword",
                Edit::Source("struct Made;", "struct Made(u8);"),
                Restart,
            ),
            (
                "an item added",
                Edit::Source(
                    "declare_items!(Counter);",
                    "declare_items!(Counter);\npub struct Two;",
                ),
                Restart,
            ),
            (
                "an item removed",
                Edit::Source("declare_items!(Counter);", ""),
                Restart,
            ),
            ("a source added", Edit::Added, Restart),
            ("a source removed", Edit::Removed, Restart),
            (
                "a source that does not parse",
                Edit::Source("pub struct Counter {", "pub struct Counter {{"),
                Restart,
            ),
            (
                "a file the build read and the tool does not parse",
                Edit::Read,
                Restart,
            ),
            ("a manifest", Edit::Dependency("Cargo.toml"), ProcessRestart),
            (
                "the lock file",
                Edit::Dependency("Cargo.lock"),
                ProcessRestart,
            ),
            (
                "a build script",
                Edit::Dependency("build.rs"),
                ProcessRestart,
            ),
            (
                "a crate that is not reloadable",
                Edit::Dependency("types/src/lib.rs"),
                ProcessRestart,
            ),
            (
                "the author asks for a restart",
                Edit::Requested(Restart),
                Restart,
            ),
        ];
        let mut failed = Vec::new();
        for (row, edit, tier) in &rows {
            let placed = place(edit);
            if placed.tier != *tier {
                failed.push(format!("{row}: {placed:?}, expected {tier:?}"));
            }
        }
        let process = place(&Edit::Requested(ProcessRestart));
        if process.tier != ProcessRestart || process.reason != Reason::Requested {
            failed.push(format!(
                "the author asks for a process restart: {process:?}"
            ));
        }
        assert!(failed.is_empty(), "misplaced edits:\n{}", failed.join("\n"));
    }

    /// The reason names the item whose shape changed, and a request below
    /// the tool's tier leaves the tool's.
    #[test]
    fn a_restart_names_the_item_whose_shape_changed() {
        let placed = place(&Edit::Source("count: u32,", "count: u64,"));
        assert_eq!(
            placed.reason,
            Reason::Shape {
                file: PathBuf::from(PATH),
                item: "struct Counter".to_owned(),
            }
        );
        let placed = Placer::new(counter_shapes(COUNTER)).place(
            counter_shapes(&COUNTER.replacen("count: u32,", "count: u64,", 1)),
            &[],
            Some(Tier::Reassemble),
        );
        assert_eq!(placed.placement.tier, Tier::Restart, "never a lower tier");
    }

    /// A restart-tier build gets a new layout, a reassemble and a process
    /// restart keep the one before, and every staged build gets a new
    /// revision. A build that failed is never staged, so the build after it
    /// is placed with the failed one's change, though that build's own save
    /// touched another file. Fails if a reassemble or a process restart
    /// moves the layout, a restart keeps it, or a failed build's change is
    /// lost.
    #[test]
    fn a_restart_tier_build_gets_a_new_layout_and_a_reassemble_keeps_it() {
        let other = PathBuf::from("src/other.rs");
        let with_other = |counter: &str, other_text: &str| {
            let mut shapes = counter_shapes(counter);
            shapes.insert(other.clone(), other_text);
            shapes
        };
        let mut placer = Placer::new(with_other(COUNTER, "pub fn other() {}\n"));
        let first = placer
            .stage(placer.place(with_other(COUNTER, "pub fn other() {}\n"), &[], None))
            .expect("the first version");
        assert_eq!((first.layout, first.revision), (1, 1));

        let body = COUNTER.replacen("+= 1", "+= 2", 1);
        let reassembled = placer
            .stage(placer.place(with_other(&body, "pub fn other() {}\n"), &[], None))
            .expect("a version");
        assert_eq!((reassembled.layout, reassembled.revision), (1, 2));

        let field = body.replacen("count: u32,", "count: u64,", 1);
        let failed_build = placer.place(with_other(&field, "pub fn other() {}\n"), &[], None);
        assert_eq!(failed_build.placement.tier, Tier::Restart);
        drop(failed_build);

        let other_body = placer.place(
            with_other(&field, "pub fn other() { let _ = 1; }\n"),
            &[],
            None,
        );
        assert_eq!(
            other_body.placement.tier,
            Tier::Restart,
            "the failed build's field change is still to place"
        );
        let restarted = placer.stage(other_body).expect("a version");
        assert_eq!((restarted.layout, restarted.revision), (2, 3));

        let after = placer.place(
            with_other(
                &field.replacen("+= 2", "+= 3", 1),
                "pub fn other() { let _ = 1; }\n",
            ),
            &[],
            None,
        );
        assert_eq!(after.placement.tier, Tier::Reassemble);
        let process = placer
            .stage(placer.place(
                with_other(&field, "pub fn other() { let _ = 1; }\n"),
                &[],
                Some(Tier::ProcessRestart),
            ))
            .expect("a version");
        assert_eq!((process.layout, process.revision), (2, 4));
    }
}
