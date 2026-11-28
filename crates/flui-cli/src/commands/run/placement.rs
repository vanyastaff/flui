//! Placing an edit at a reload tier by its shape, and minting the version of
//! each staged build (ADR-0393 §2).
//!
//! The placer compares each edited source of a reloadable crate with its
//! shape in the build staged before ([`shape`](super::shape)). Bodies alone
//! reassemble; a changed shape, or a file the build read that the placer
//! does not parse, restarts; anything else the build depends on replaces the
//! process. What it cannot place takes the higher tier, and the author may
//! ask for a higher one than it chose, never a lower one.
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

/// One file an edit changed, as the build's dependency information names
/// it.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Changed<'a> {
    /// A `.rs` source of a reloadable crate, with its text now; `None` when
    /// it was removed.
    Source {
        path: &'a Path,
        text: Option<&'a str>,
    },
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

/// One source's shape, or that it does not parse.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SourceShape {
    Parsed(FileShape),
    Unparsed,
}

impl SourceShape {
    fn of(text: &str) -> Self {
        FileShape::of(text).map_or(Self::Unparsed, Self::Parsed)
    }
}

impl Shapes {
    /// Adds the source at `path` with its `text`.
    pub(crate) fn insert(&mut self, path: PathBuf, text: &str) {
        self.files.insert(path, SourceShape::of(text));
    }

    /// The shapes of every `.rs` file under `root`. A file that cannot be
    /// read is left out, so an edit that makes it readable is a file added.
    pub(crate) fn read(root: &Path) -> Self {
        let mut shapes = Self::default();
        let mut pending = vec![root.to_path_buf()];
        while let Some(dir) = pending.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    pending.push(path);
                } else if path.extension().is_some_and(|ext| ext == "rs")
                    && let Ok(text) = std::fs::read_to_string(&path)
                {
                    shapes.insert(path, &text);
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
    /// The shapes the edit leaves, by path; `None` for a removed source.
    shapes: Vec<(PathBuf, Option<SourceShape>)>,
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

    /// Places `changed` against the build staged last, at `requested` when
    /// the author asked for a higher tier.
    pub(crate) fn place(&self, changed: &[Changed<'_>], requested: Option<Tier>) -> Placed {
        let mut placement = Placement {
            tier: Tier::Reassemble,
            reason: Reason::Bodies,
        };
        let mut raise = |tier: Tier, reason: Reason| {
            if tier > placement.tier {
                placement = Placement { tier, reason };
            }
        };
        let mut shapes = Vec::new();
        for change in changed {
            match *change {
                Changed::Source { path, text } => {
                    let after = text.map(SourceShape::of);
                    match (self.staged.files.get(path), &after) {
                        (Some(SourceShape::Parsed(before)), Some(SourceShape::Parsed(after))) => {
                            if let Some(item) = after.first_change(before) {
                                raise(
                                    Tier::Restart,
                                    Reason::Shape {
                                        file: path.to_path_buf(),
                                        item: item.to_owned(),
                                    },
                                );
                            }
                        }
                        (_, Some(SourceShape::Unparsed)) | (Some(SourceShape::Unparsed), _) => {
                            raise(
                                Tier::Restart,
                                Reason::Unplaced {
                                    file: path.to_path_buf(),
                                },
                            );
                        }
                        (None, None) => {}
                        (None, Some(SourceShape::Parsed(_)))
                        | (Some(SourceShape::Parsed(_)), None) => raise(
                            Tier::Restart,
                            Reason::File {
                                file: path.to_path_buf(),
                            },
                        ),
                    }
                    shapes.push((path.to_path_buf(), after));
                }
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
        Placed { placement, shapes }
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
        for (path, shape) in placed.shapes {
            match shape {
                Some(shape) => {
                    self.staged.files.insert(path, shape);
                }
                None => {
                    self.staged.files.remove(&path);
                }
            }
        }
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
/// A counter.
pub struct Counter {
    count: u32,
}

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
}

declare_items!(Counter);
"#;

    /// One row: the edit applied to the counter, or the files it changed.
    enum Edit {
        /// Replace `from` by `to` in the counter's source.
        Source(&'static str, &'static str),
        /// A file the build read that the placer does not parse.
        Read,
        /// A file the build depends on outside the reloadable crate.
        Dependency(&'static str),
        /// An edit to bodies alone, with the author asking for `tier`.
        Requested(Tier),
    }

    fn place(edit: &Edit) -> Placement {
        let path = Path::new("src/counter.rs");
        let mut staged = Shapes::default();
        staged.insert(path.to_path_buf(), COUNTER);
        let placer = Placer::new(staged);
        let edited;
        let changed = match edit {
            Edit::Source(from, to) => {
                assert!(COUNTER.contains(from), "the row edits the counter: {from}");
                edited = COUNTER.replacen(from, to, 1);
                vec![Changed::Source {
                    path,
                    text: Some(&edited),
                }]
            }
            Edit::Read => vec![Changed::Read {
                path: Path::new("assets/strings.txt"),
            }],
            Edit::Dependency(file) => vec![Changed::Dependency {
                path: Path::new(file),
            }],
            Edit::Requested(tier) => {
                edited = COUNTER.replacen("+= 1", "+= 2", 1);
                let changed = [Changed::Source {
                    path,
                    text: Some(&edited),
                }];
                return placer.place(&changed, Some(*tier)).placement;
            }
        };
        placer.place(&changed, None).placement
    }

    /// Each kind of edit ADR-0393 §2 places, against the counter above. Fails
    /// if a row takes another tier than the ADR's table gives it.
    #[test]
    fn an_edit_is_placed_by_its_shape() {
        use Tier::{ProcessRestart, Reassemble, Restart};

        let rows: [(&str, Edit, Tier); 17] = [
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
        let unparsed = place(&Edit::Source(
            "pub struct Counter {",
            "pub struct Counter {{",
        ));
        if unparsed.tier != Restart {
            failed.push(format!("a source that does not parse: {unparsed:?}"));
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
                file: PathBuf::from("src/counter.rs"),
                item: "struct Counter".to_owned(),
            }
        );
        let path = Path::new("src/counter.rs");
        let mut staged = Shapes::default();
        staged.insert(path.to_path_buf(), COUNTER);
        let edited = COUNTER.replacen("count: u32,", "count: u64,", 1);
        let changed = [Changed::Source {
            path,
            text: Some(&edited),
        }];
        let placed = Placer::new(staged).place(&changed, Some(Tier::Reassemble));
        assert_eq!(placed.placement.tier, Tier::Restart, "never a lower tier");
    }

    /// A restart-tier build gets a new layout, a reassemble keeps the one
    /// before, and every staged build gets a new revision. A build that
    /// failed is never staged, so the next edit is compared with the build
    /// staged before it. Fails if a reassemble moves the layout, a restart
    /// keeps it, or a failed build's shapes are kept.
    #[test]
    fn a_restart_tier_build_gets_a_new_layout_and_a_reassemble_keeps_it() {
        let path = Path::new("src/counter.rs");
        let mut staged = Shapes::default();
        staged.insert(path.to_path_buf(), COUNTER);
        let mut placer = Placer::new(staged);
        let first = placer
            .stage(placer.place(&[], None))
            .expect("the first version");
        assert_eq!((first.layout, first.revision), (1, 1));

        let body = COUNTER.replacen("+= 1", "+= 2", 1);
        let reassembled = placer
            .stage(placer.place(
                &[Changed::Source {
                    path,
                    text: Some(&body),
                }],
                None,
            ))
            .expect("a version");
        assert_eq!((reassembled.layout, reassembled.revision), (1, 2));

        let field = body.replacen("count: u32,", "count: u64,", 1);
        let failed_build = placer.place(
            &[Changed::Source {
                path,
                text: Some(&field),
            }],
            None,
        );
        assert_eq!(failed_build.placement.tier, Tier::Restart);
        drop(failed_build);

        let field_and_body = field.replacen("+= 2", "+= 3", 1);
        let restarted = placer.place(
            &[Changed::Source {
                path,
                text: Some(&field_and_body),
            }],
            None,
        );
        assert_eq!(
            restarted.placement.tier,
            Tier::Restart,
            "the failed build's field change is still to place"
        );
        let restarted = placer.stage(restarted).expect("a version");
        assert_eq!((restarted.layout, restarted.revision), (2, 3));

        let after = placer.place(
            &[Changed::Source {
                path,
                text: Some(&field_and_body.replacen("+= 3", "+= 4", 1)),
            }],
            None,
        );
        assert_eq!(after.placement.tier, Tier::Reassemble);
    }
}
