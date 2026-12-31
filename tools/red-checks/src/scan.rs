//! Reads the breaks out of a source file, and finds the code each one changes.

use std::ops::Range;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context as _, Result, bail, ensure};

/// What opens the comment that names a break.
const RED_CHECK: &str = "Red-check:";
/// What opens the diff of a break. The name of a system after it says that only there the test and
/// the code it breaks are built.
const DIFF: &str = "```diff";
/// The systems a break can name, as [`std::env::consts::OS`] calls them.
const SYSTEMS: [&str; 3] = ["linux", "macos", "windows"];

/// One break a test's comment names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Break {
    /// The function under the comment: a test, or a case that a test of its package runs.
    pub site: Site,
    /// The file it changes, from the root of the test's package, or from the checkout's.
    file: PathBuf,
    is_from_checkout: bool,
    /// The places of the file it changes, all at once: two guards that answer alike fall together.
    hunks: Vec<Hunk>,
    /// The one system that builds it, where not every one does.
    system: Option<&'static str>,
}

/// One place of a file, as it is and as a break leaves it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Hunk {
    /// The lines the code has, without their indentation.
    before: Vec<String>,
    /// The lines the break puts there.
    after: Vec<String>,
}

/// The break as a reader finds it in its comment: the file, what goes and what comes in its place.
/// A line that stays is on both sides.
impl std::fmt::Display for Break {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.file.display())?;
        for (at, hunk) in self.hunks.iter().enumerate() {
            if at > 0 {
                write!(f, "\n@@")?;
            }
            for line in &hunk.before {
                write!(f, "\n- {line}")?;
            }
            for line in &hunk.after {
                write!(f, "\n+ {line}")?;
            }
        }
        Ok(())
    }
}

/// A function that a comment stands over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    /// Its source file, from the root of the package.
    pub file: PathBuf,
    /// Its name.
    pub function: String,
    /// Its lines in the file, from 1.
    pub lines: Range<usize>,
}

impl Break {
    /// The breaks that the comments of `text`, the package's file `file`, name.
    ///
    /// # Errors
    ///
    /// A diff that is not closed, names no file, takes nothing away or stands over no function.
    pub fn all_in(file: &Path, text: &str) -> Result<Vec<Self>> {
        let lines: Vec<&str> = text.lines().collect();
        let mut breaks = Vec::new();
        let mut at = 0;
        while at < lines.len() {
            let said = lines[at..].iter().map_while(|line| comment(line));
            let end = at + said.clone().count();
            let holds_a_diff = said.clone().any(|said| opened(said).is_some());
            ensure!(
                !(holds_a_diff && said.clone().any(is_misspelled)),
                "{}:{}: a comment with a break's diff says `{RED_CHECK}`",
                file.display(),
                at + 1
            );
            if !said.clone().any(|said| said.contains(RED_CHECK)) {
                at = end + 1;
                continue;
            }
            at += said.take_while(|said| !said.contains(RED_CHECK)).count();
            let diffs =
                diffs(&lines[at..end]).with_context(|| format!("{}:{}", file.display(), at + 1))?;
            if !diffs.is_empty() {
                let site = Site::under(file, &lines, end).with_context(|| {
                    format!(
                        "{}:{}: no function follows the break",
                        file.display(),
                        at + 1
                    )
                })?;
                for (system, diff) in diffs {
                    breaks.push(
                        Self::of(&diff, system, site.clone())
                            .with_context(|| format!("{}:{}", file.display(), at + 1))?,
                    );
                }
            }
            at = end;
        }
        Ok(breaks)
    }

    fn of(diff: &[&str], system: &str, site: Site) -> Result<Self> {
        let system = SYSTEMS.into_iter().find(|known| *known == system);
        let (file, hunks) = diff
            .split_first()
            .filter(|(file, _)| {
                Path::new(file)
                    .extension()
                    .is_some_and(|kind| kind == "rs" || kind == "wgsl")
            })
            .context("the first line of a break's diff is the file it changes")?;
        let file = file.trim();
        let from_checkout = file.strip_prefix('/');
        let is_from_checkout = from_checkout.is_some();
        let file = PathBuf::from(from_checkout.unwrap_or(file));
        // A run writes to the file: it is one of the worktree's.
        ensure!(
            file.components()
                .all(|part| matches!(part, Component::Normal(_))),
            "a break changes a file of the checkout, not {}",
            file.display()
        );
        let hunks = hunks
            .split(|line| line.starts_with("@@"))
            .map(Hunk::of)
            .collect::<Result<_>>()?;
        Ok(Self {
            site,
            file,
            is_from_checkout,
            hunks,
            system,
        })
    }

    /// The one system whose build holds the test and the code, by its name in
    /// [`std::env::consts::OS`]; `None` where every system's does.
    #[must_use]
    pub fn system(&self) -> Option<&'static str> {
        self.system
    }

    /// The file it changes, from the root of the checkout, where its test is one of `package`'s.
    #[must_use]
    pub fn file_from_checkout(&self, package: &Path) -> PathBuf {
        if self.is_from_checkout {
            self.file.clone()
        } else {
            package.join(&self.file)
        }
    }

    /// Whether `other` breaks the same code for the same function, wherever either stands.
    #[must_use]
    pub fn is_the_break_of(&self, other: &Self) -> bool {
        self.site.function == other.site.function
            && (&self.file, self.is_from_checkout) == (&other.file, other.is_from_checkout)
            && (&self.hunks, self.system) == (&other.hunks, other.system)
    }

    /// `text`, the file it changes, broken.
    ///
    /// # Errors
    ///
    /// The lines it changes are not in `text`, or are there more than once.
    pub fn apply(&self, text: &str) -> Result<String> {
        self.hunks.iter().try_fold(text.to_owned(), |text, hunk| {
            hunk.apply(&text)
                .with_context(|| self.file.display().to_string())
        })
    }
}

impl Hunk {
    fn of(lines: &[&str]) -> Result<Self> {
        let side = |own: char, other: char| -> Vec<String> {
            lines
                .iter()
                .filter(|line| !line.starts_with(other))
                .map(|line| line.strip_prefix(own).unwrap_or(line).trim().to_owned())
                .filter(|line| !line.is_empty())
                .collect()
        };
        let (before, after) = (side('-', '+'), side('+', '-'));
        ensure!(!before.is_empty(), "a break's diff has a line of the code");
        ensure!(before != after, "a break's diff changes something");
        Ok(Self { before, after })
    }

    fn apply(&self, text: &str) -> Result<String> {
        let lines: Vec<&str> = text.lines().collect();
        let mut found = (0..lines.len()).filter_map(|start| self.stands_at(&lines, start));
        let Some(place) = found.next() else {
            bail!(
                "the file no longer has the lines:\n{}",
                self.before.join("\n")
            );
        };
        ensure!(
            found.next().is_none(),
            "the file has these lines more than once; a line around them tells which:\n{}",
            self.before.join("\n")
        );
        let broken = lines[..place.start]
            .iter()
            .copied()
            .chain(self.after.iter().map(String::as_str))
            .chain(lines[place.end..].iter().copied());
        Ok(broken.flat_map(|line| [line, "\n"]).collect())
    }

    /// The lines from `start` that are the ones it changes. Empty lines do not count.
    fn stands_at(&self, lines: &[&str], start: usize) -> Option<Range<usize>> {
        if lines[start].trim() != self.before[0] {
            return None;
        }
        let mut at = start;
        for wanted in &self.before {
            while lines.get(at).is_some_and(|line| line.trim().is_empty()) {
                at += 1;
            }
            if lines.get(at)?.trim() != wanted {
                return None;
            }
            at += 1;
        }
        Some(start..at)
    }
}

impl Site {
    /// The function whose attributes or first line stand at `at`.
    fn under(file: &Path, lines: &[&str], at: usize) -> Option<Self> {
        let next = at
            + lines[at..]
                .iter()
                .position(|line| function(line).is_some())?;
        // Only attributes and comments may stand between the comment and its function.
        let mut depth = 0_i32;
        for line in &lines[at..next] {
            let line = line.trim();
            if line.starts_with("//") {
                continue;
            }
            if depth == 0 && !line.starts_with("#[") {
                return None;
            }
            // Every other part stands between quotes, where a bracket is a word's own.
            for sign in line.split('"').step_by(2).flat_map(str::chars) {
                depth += match sign {
                    '[' | '(' => 1,
                    ']' | ')' => -1,
                    _ => 0,
                };
            }
        }
        Self::at(file, lines, next)
    }

    fn at(file: &Path, lines: &[&str], start: usize) -> Option<Self> {
        let indent = lines[start].len() - lines[start].trim_start().len();
        let close = format!("{}}}", &lines[start][..indent]);
        let is_one_line = lines[start].contains('{') && lines[start].trim_end().ends_with('}');
        let length = if is_one_line {
            0
        } else {
            lines[start..].iter().position(|line| {
                let after = line.strip_prefix(&close).map(str::trim);
                after.is_some_and(|after| after.is_empty() || after.starts_with("//"))
            })?
        };
        Some(Self {
            file: file.to_owned(),
            function: function(lines[start])?.to_owned(),
            lines: start + 1..start + length + 2,
        })
    }

    /// The tests of `text`, the package's file `file`: the functions under `#[test]`.
    #[must_use]
    pub fn tests_in(file: &Path, text: &str) -> Vec<Self> {
        let lines: Vec<&str> = text.lines().collect();
        (0..lines.len())
            .filter(|&at| lines[at].trim() == "#[test]")
            .filter_map(|at| Self::under(file, &lines, at))
            .collect()
    }

    /// Whether the function's own lines in `text` name `function`.
    #[must_use]
    pub fn names(&self, text: &str, function: &str) -> bool {
        let is_word = |sign: char| sign.is_alphanumeric() || sign == '_';
        text.lines()
            .skip(self.lines.start)
            .take(self.lines.len() - 1)
            .any(|line| {
                line.split(|sign| !is_word(sign))
                    .any(|word| word == function)
            })
    }
}

/// The lines of `text`, from 1, where a comment names a break in words alone: no machine tries it.
#[must_use]
pub fn in_words(text: &str) -> Vec<usize> {
    let mut found = Vec::new();
    let mut unread = None;
    for (at, line) in text.lines().enumerate() {
        let said = comment(line);
        if said.is_none() || line.contains("Red-check") {
            found.extend(unread.take());
        }
        if line.contains("Red-check") {
            if said.is_some() {
                unread = Some(at + 1);
            } else if line.trim_start().starts_with("//") {
                // No diff under it is its own: a break is read from documentation alone.
                found.push(at + 1);
            }
        } else if said.is_some_and(|said| opened(said).is_some()) {
            unread = None;
        }
    }
    found.extend(unread);
    found
}

/// Whether the words that open a break stand in `said` in another form.
fn is_misspelled(said: &str) -> bool {
    said.matches("Red-check").count() != said.matches(RED_CHECK).count()
}

/// What a line of a doc comment says.
fn comment(line: &str) -> Option<&str> {
    let said = line.trim_start().strip_prefix("///")?;
    Some(said.strip_prefix(' ').unwrap_or(said))
}

/// The function a line opens.
pub(crate) fn function(line: &str) -> Option<&str> {
    let mut words = line.trim_start();
    while let Some((word, rest)) = words.split_once(' ') {
        match word {
            "fn" => {
                let end = rest.find(|sign: char| !(sign.is_alphanumeric() || sign == '_'));
                return Some(&rest[..end.unwrap_or(rest.len())]);
            }
            "pub" | "pub(crate)" | "pub(super)" | "async" | "const" | "unsafe" => words = rest,
            _ => return None,
        }
    }
    None
}

/// What stands after the opening of a diff, where `said` opens one: a system, or nothing.
fn opened(said: &str) -> Option<&str> {
    let after = said.strip_prefix(DIFF)?;
    (after.is_empty() || after.starts_with(' ')).then(|| after.trim())
}

/// The lines inside each `diff` block of a comment, with what its opening says after the word.
fn diffs<'a>(comment_lines: &[&'a str]) -> Result<Vec<(&'a str, Vec<&'a str>)>> {
    let mut diffs = Vec::new();
    let mut open: Option<(&str, Vec<&str>)> = None;
    for said in comment_lines.iter().filter_map(|line| comment(line)) {
        match (&mut open, said.trim_end()) {
            (None, line) => {
                if let Some(system) = opened(line) {
                    ensure!(
                        system.is_empty() || SYSTEMS.contains(&system),
                        "a diff names one of {SYSTEMS:?} or no system, not `{system}`"
                    );
                    open = Some((system, Vec::new()));
                }
            }
            (Some(_), "```") => diffs.extend(open.take()),
            (Some((_, diff)), line) => diff.push(line),
        }
    }
    ensure!(open.is_none(), "the diff of a break is not closed");
    Ok(diffs)
}
