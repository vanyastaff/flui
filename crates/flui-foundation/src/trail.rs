//! The code of an application that ran, in the order it ran (ADR-0496).
//!
//! A [`Trail`] is a bounded journal the development agent reads: the handlers the framework
//! called, whether a key was taken, the signals written, the views built again for a cause of
//! their own, and the marks a developer put in the code ([`mark!`](crate::mark!)). Whoever serves
//! an agent makes one and gives it to what records; with none, nothing is recorded.
//!
//! No code of an application runs under the trail's lock: an entry is made of names, numbers and
//! text already written before it is added.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::fmt::{self, Write as _};
use std::panic::Location;
use std::sync::Arc;

use rustc_hash::FxHashMap;

use crate::sync::CrossThreadMutex;
use crate::{CreationSite, PresentationId};

/// The `tracing` target of the trail's entries other than marks, for a terminal.
pub const TRAIL_TARGET: &str = "flui.trail";

/// The `tracing` target of the marks [`mark!`](crate::mark!) makes.
pub const MARK_TARGET: &str = "flui.mark";

/// The most entries a trail holds; the oldest goes when another is added past it.
pub const ENTRIES_HELD: usize = 4096;

/// The most bytes of text a mark keeps.
pub const MARK_TEXT_BYTES: usize = 512;

/// Where in the source an entry points.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Place {
    /// The file, as the compiler names it.
    pub file: Cow<'static, str>,
    /// The line, from 1.
    pub line: u32,
    /// The column, from 1.
    pub column: u32,
}

impl Place {
    /// The place `site` recorded, when this build keeps sites and it has one.
    #[must_use]
    pub fn of(site: CreationSite) -> Option<Self> {
        site.location().map(Self::from)
    }

    /// Whether the place is in a crate of the framework, not in the application's code.
    #[must_use]
    pub fn is_framework(&self) -> bool {
        // `…/flui-widgets/src/…` in a checkout, `…/flui-widgets-0.1.0/src/…` from a registry.
        let mut parts = self.file.split(['/', '\\']);
        let mut before = parts.next().unwrap_or_default();
        parts.any(|part| {
            let held = std::mem::replace(&mut before, part);
            part == "src" && is_framework_dir(held)
        })
    }

    /// The place `text` names as `file:line:column`, as [`Location`] displays it.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let (rest, column) = text.rsplit_once(':')?;
        let (file, line) = rest.rsplit_once(':')?;
        Some(Self {
            file: Cow::Owned(file.to_owned()),
            line: line.parse().ok()?,
            column: column.parse().ok()?,
        })
    }
}

impl From<&'static Location<'static>> for Place {
    fn from(location: &'static Location<'static>) -> Self {
        Self {
            file: Cow::Borrowed(location.file()),
            line: location.line(),
            column: location.column(),
        }
    }
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}", self.file, self.line, self.column)
    }
}

/// Whether the directory `dir` holds a crate of the framework, with or without its version.
fn is_framework_dir(dir: &str) -> bool {
    let Some(own) = dir.strip_prefix("flui-") else {
        return false;
    };
    FRAMEWORK_CRATES.iter().any(|name| {
        own.strip_prefix(name).is_some_and(|rest| {
            rest.is_empty()
                || rest
                    .strip_prefix('-')
                    .is_some_and(|rest| rest.starts_with(|first: char| first.is_ascii_digit()))
        })
    })
}

/// The framework's crates, by the name of their package after `flui-`: what a
/// [`type_name`](std::any::type_name) and a path are compared with, so an application named `flui-notes` is an application.
const FRAMEWORK_CRATES: [&str; 33] = [
    "animation",
    "app",
    "assets",
    "cli",
    "cupertino",
    "devtools",
    "driver",
    "embed",
    "engine",
    "foundation",
    "hot-reload",
    "interaction",
    "layer",
    "log",
    "macros",
    "map",
    "material",
    "native",
    "objects",
    "painting",
    "platform",
    "protocol",
    "rendering",
    "runtime",
    "scheduler",
    "sdk",
    "semantics",
    "system",
    "testing",
    "video",
    "view",
    "webview",
    "widgets",
];

/// Whether `name`, a [`type_name`](std::any::type_name), is of a type or a closure written in a
/// crate of the framework.
#[must_use]
pub fn is_framework_type(name: &str) -> bool {
    // A test build asks it of every callback a widget is given: the names are compared once the prefix
    // they share is seen.
    let path = name.trim_start_matches(['<', '&']);
    let Some(own) = path.strip_prefix("flui_") else {
        return false;
    };
    let own = own.split(':').next().unwrap_or_default();
    FRAMEWORK_CRATES
        .iter()
        .any(|name| name.len() == own.len() && name.bytes().map(underscored).eq(own.bytes()))
}

/// A byte of a package's name as its crate spells it.
const fn underscored(byte: u8) -> u8 {
    if byte == b'-' { b'_' } else { byte }
}

/// What ran.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TrailStep {
    /// A callback given to a widget, or a closure the application opened a write with, was about to
    /// run.
    Handler {
        /// The callback's [`type_name`](std::any::type_name): for a closure, the function it is
        /// written in.
        function: &'static str,
    },
    /// A key other than a modifier went down and was offered to whoever listens.
    Key {
        /// Whether one of them took it.
        taken: bool,
    },
    /// A signal took a value.
    Write {
        /// How many elements hold an edge to the written source, whatever field each reads
        /// (ADR-0549 §4).
        readers: usize,
    },
    /// A view was built again for a cause of its own.
    Build {
        /// The view's [`type_name`](std::any::type_name).
        view: &'static str,
    },
    /// A [`mark!`](crate::mark!) ran.
    Mark {
        /// What it says.
        text: Arc<str>,
    },
}

impl TrailStep {
    /// Whether what ran at `place` is the framework's own code, not the application's.
    #[must_use]
    pub fn is_framework(&self, place: Option<&Place>) -> bool {
        match self {
            Self::Handler { function: name } | Self::Build { view: name } => {
                is_framework_type(name)
            }
            Self::Write { .. } => place.is_some_and(Place::is_framework),
            Self::Key { .. } | Self::Mark { .. } => false,
        }
    }
}

/// As a line for a person: `handler marks::Counter::build::{{closure}}`, `write, 1 reader`.
impl fmt::Display for TrailStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Handler { function } => write!(f, "handler {function}"),
            Self::Key { taken: true } => f.write_str("key, taken"),
            Self::Key { taken: false } => f.write_str("key, not taken"),
            Self::Write { readers: 1 } => f.write_str("write, 1 reader"),
            Self::Write { readers } => write!(f, "write, {readers} readers"),
            Self::Build { view } => write!(f, "build {view}"),
            Self::Mark { text } => write!(f, "mark {text}"),
        }
    }
}

/// One entry of a trail, or several alike read as one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Its number, from 1; of several alike, the last one's.
    pub seq: u64,
    /// How many alike it stands for.
    pub times: u64,
    /// The window it ran in; `None` where none is known, as for a mark.
    pub window: Option<PresentationId>,
    /// Where in the source.
    pub place: Option<Place>,
    /// What ran.
    pub trail_step: TrailStep,
}

impl Entry {
    /// Whether what ran is the framework's own code, not the application's.
    #[must_use]
    pub fn is_framework(&self) -> bool {
        self.trail_step.is_framework(self.place.as_ref())
    }
}

/// Which entries of a trail are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Query {
    /// After the entry of this number; 0 for the first.
    pub since: u64,
    /// Up to the entry of this number itself; up to the last one when `None`.
    pub until: Option<u64>,
    /// Those of this window and those of none; every one when `None`.
    pub window: Option<PresentationId>,
    /// Those of the framework's own code too, which are counted and left out otherwise.
    pub framework: bool,
    /// At most this many, entries that are alike counted once.
    pub max_entries: usize,
}

/// What a trail answers a [`Query`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Reading {
    /// The entries, in the order each last ran; the last one's number is the next `since`.
    pub entries: Vec<Entry>,
    /// How many after `since` the trail no longer holds, of any window.
    pub dropped: u64,
    /// How many of the framework's own code ran before the last one here, or at all when there is none,
    /// and were left out by [`Query::framework`].
    pub framework: u64,
    /// How many ran after the last one here and were left out by `max_entries`.
    pub omitted: u64,
}

/// The journal of what ran for an application. Clones share it.
#[derive(Clone)]
pub struct Trail(Arc<Shared>);

struct Shared {
    journal: CrossThreadMutex<Journal>,
    takes_marks: bool,
}

#[derive(Default)]
struct Journal {
    held: VecDeque<Entry>,
    /// The number the last entry took; 0 before the first.
    last: u64,
}

impl Journal {
    /// The entries held after `query.since`, of the window it names and of none, and how many
    /// after it are gone.
    fn asked(&self, query: &Query) -> (Vec<Entry>, u64) {
        let first_held = self
            .held
            .front()
            .map_or(self.last.saturating_add(1), |entry| entry.seq);
        let asked = self.held.iter();
        let asked = asked
            .skip_while(|entry| entry.seq <= query.since)
            .take_while(|entry| query.until.is_none_or(|until| entry.seq <= until))
            .filter(|entry| match (query.window, entry.window) {
                (Some(asked), Some(ran_in)) => asked == ran_in,
                _ => true,
            })
            .cloned()
            .collect();
        let first_asked = query.since.saturating_add(1);
        let gone_to = query
            .until
            .map_or(first_held, |until| first_held.min(until.saturating_add(1)));
        (asked, gone_to.saturating_sub(first_asked))
    }
}

impl Trail {
    /// An empty trail no [`mark!`](crate::mark!) reaches.
    #[must_use]
    pub fn new() -> Self {
        Self::with_marks(false)
    }

    /// An empty trail for the `tracing` layer that adds marks to it.
    #[must_use]
    pub fn taking_marks() -> Self {
        Self::with_marks(true)
    }

    fn with_marks(takes_marks: bool) -> Self {
        Self(Arc::new(Shared {
            journal: CrossThreadMutex::default(),
            takes_marks,
        }))
    }

    /// Whether marks reach it: a layer that adds them made it.
    #[must_use]
    pub fn takes_marks(&self) -> bool {
        self.0.takes_marks
    }

    /// Add what `trail_step` at `place`, in `window` where one is known.
    pub fn add(&self, window: Option<PresentationId>, place: Option<Place>, trail_step: TrailStep) {
        let mut journal = self.0.journal.lock();
        journal.last = journal.last.saturating_add(1);
        let entry = Entry {
            seq: journal.last,
            times: 1,
            window,
            place,
            trail_step,
        };
        if journal.held.len() == ENTRIES_HELD {
            journal.held.pop_front();
        }
        journal.held.push_back(entry);
    }

    /// The number of the last entry; 0 before the first.
    #[must_use]
    pub fn last_seq(&self) -> u64 {
        self.0.journal.lock().last
    }

    /// The entries `query` asks for, those alike as one.
    #[must_use]
    pub fn read(&self, query: &Query) -> Reading {
        // Copied out, so that whoever adds an entry meanwhile waits for no more than the copy.
        let (asked, dropped) = self.0.journal.lock().asked(query);
        // Those alike, by what makes them so: the last one's number and how many there are.
        let mut read: FxHashMap<_, (u64, u64)> = FxHashMap::default();
        // The framework's after the last entry read are the next read's to count.
        let (mut framework, mut since_last): (u64, u64) = (0, 0);
        let mut omitted: u64 = 0;
        for entry in &asked {
            let alike = (entry.window, &entry.place, &entry.trail_step);
            if omitted > 0 {
                omitted =
                    omitted.saturating_add(u64::from(query.framework || !entry.is_framework()));
                continue;
            }
            if !query.framework && entry.is_framework() {
                since_last = since_last.saturating_add(1);
                continue;
            }
            if let Some((seq, times)) = read.get_mut(&alike) {
                *seq = entry.seq;
                *times = times.saturating_add(1);
            } else if read.len() < query.max_entries {
                read.insert(alike, (entry.seq, 1));
            } else {
                omitted = 1;
                continue;
            }
            framework = framework.saturating_add(std::mem::take(&mut since_last));
        }
        if read.is_empty() {
            framework = since_last;
        }
        let read = read.into_iter();
        let mut entries: Vec<Entry> = read
            .map(|((window, place, trail_step), (seq, times))| Entry {
                seq,
                times,
                window,
                place: place.clone(),
                trail_step: trail_step.clone(),
            })
            .collect();
        // Each stands where it last ran, so the last entry's number is the last one read.
        entries.sort_unstable_by_key(|entry| entry.seq);
        Reading {
            entries,
            dropped,
            framework,
            omitted,
        }
    }
}

impl Default for Trail {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Trail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Trail")
            .field("last_seq", &self.last_seq())
            .field("takes_marks", &self.takes_marks())
            .finish()
    }
}

/// A trail as one window adds to it.
#[derive(Debug, Clone)]
pub struct WindowTrail {
    trail: Trail,
    window: PresentationId,
}

impl WindowTrail {
    /// `trail`, for what runs in `window`.
    #[must_use]
    pub const fn new(trail: Trail, window: PresentationId) -> Self {
        Self { trail, window }
    }

    /// Add what `trail_step` in the window at `site`.
    pub fn add(&self, site: CreationSite, trail_step: TrailStep) {
        self.trail
            .add(Some(self.window), Place::of(site), trail_step);
    }

    /// What ran of the application's own code in the window, and in none, after the entry numbered
    /// `since`: at most `max_entries`.
    #[must_use]
    pub fn read(&self, since: u64, max_entries: usize) -> Reading {
        self.trail.read(&Query {
            since,
            until: None,
            window: Some(self.window),
            framework: false,
            max_entries,
        })
    }

    /// The trail it adds to.
    #[must_use]
    pub const fn trail(&self) -> &Trail {
        &self.trail
    }
}

/// Says that the code reached this line, and what the values here are: a line a developer or an
/// agent adds, and takes out again (ADR-0496 §3).
///
/// ```
/// # let (count, name, rows) = (4, "Ann", [1, 2]);
/// flui_foundation::mark!(); // reached
/// flui_foundation::mark!(count, name); // count = 4, name = "Ann"
/// flui_foundation::mark!("loaded {} rows", rows.len());
/// ```
///
/// It takes any [`Debug`] value, by reference, and works wherever code runs: a plain function,
/// another thread. It is an `INFO` event of `tracing` on the target `flui.mark`, so it is in the
/// terminal and the platform's log, and the answer an agent gets to the act that reached it has it
/// too. Its text is cut at [`MARK_TEXT_BYTES`].
///
/// In a build without debug assertions nothing runs, and the values are not evaluated.
#[macro_export]
macro_rules! mark {
    () => {
        $crate::mark!("reached")
    };
    ($text:literal $(, $($value:tt)*)?) => {
        if ::core::cfg!(debug_assertions) {
            $crate::trail::__mark(::core::format_args!($text $(, $($value)*)?));
        }
    };
    ($($value:expr),+ $(,)?) => {
        if ::core::cfg!(debug_assertions) {
            $crate::trail::__mark_values(&[
                $((::core::stringify!($value), &$value as &dyn ::core::fmt::Debug)),+
            ]);
        }
    };
}

/// [`mark!`](crate::mark!) with a text.
#[doc(hidden)]
#[track_caller]
pub fn __mark(text: fmt::Arguments<'_>) {
    let place = Location::caller();
    // Written before the event: a subscriber takes text, and no value's `Debug` runs inside it.
    let text = BoundedText::write(|out| out.write_fmt(text));
    tracing::info!(target: MARK_TARGET, at = %place, "{text}");
}

/// [`mark!`](crate::mark!) with values, each under the source it was written as.
#[doc(hidden)]
#[track_caller]
pub fn __mark_values(values: &[(&str, &dyn fmt::Debug)]) {
    let place = Location::caller();
    let text = BoundedText::write(|out| {
        for (at, (name, value)) in values.iter().enumerate() {
            let comma = if at == 0 { "" } else { ", " };
            write!(out, "{comma}{name} = {value:?}")?;
        }
        Ok(())
    });
    tracing::info!(target: MARK_TARGET, at = %place, "{text}");
}

/// Text cut at [`MARK_TEXT_BYTES`]: past it the writer refuses, so a value as large as a document
/// is not written out to be thrown away.
struct BoundedText(String);

impl BoundedText {
    fn write(text: impl FnOnce(&mut Self) -> fmt::Result) -> String {
        let mut out = Self(String::new());
        // The one refusal is the bound's, said by the mark after the text; a value whose `Debug`
        // answers an error of its own is shown as far as it got.
        if text(&mut out).is_err() {
            out.0.push('…');
        }
        out.0
    }
}

impl fmt::Write for BoundedText {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let room = MARK_TEXT_BYTES.saturating_sub(self.0.len());
        if text.len() <= room {
            self.0.push_str(text);
            return Ok(());
        }
        self.0.push_str(&text[..text.floor_char_boundary(room)]);
        Err(fmt::Error)
    }
}

/// `text` as a mark keeps it: whole, or cut at [`MARK_TEXT_BYTES`].
#[must_use]
pub fn mark_text(text: fmt::Arguments<'_>) -> String {
    BoundedText::write(|out| out.write_fmt(text))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn handler(function: &'static str) -> TrailStep {
        TrailStep::Handler { function }
    }

    fn all(since: u64, max_entries: usize) -> Query {
        Query {
            since,
            until: None,
            window: None,
            framework: true,
            max_entries,
        }
    }

    fn seen(reading: &Reading) -> Vec<(u64, u64, &TrailStep)> {
        let entries = reading.entries.iter();
        entries
            .map(|one| (one.seq, one.times, &one.trail_step))
            .collect()
    }

    #[test]
    fn alike_entries_are_one_where_they_last_ran_and_the_last_number_is_the_next_since() {
        let trail = Trail::new();
        let (start, step, end) = (handler("start"), handler("step"), handler("end"));
        let write = TrailStep::Write { readers: 1 };
        for trail_step in [&start, &step, &write, &step, &write, &end] {
            trail.add(None, None, trail_step.clone());
        }

        let whole = trail.read(&all(0, 10));
        assert_eq!(
            seen(&whole),
            [(1, 1, &start), (4, 2, &step), (5, 2, &write), (6, 1, &end)]
        );
        assert_eq!((whole.dropped, whole.omitted), (0, 0));

        // Cut before `end`, whose number is past the last one read: it is the next read's.
        let part = trail.read(&all(0, 3));
        assert_eq!(part.omitted, 1);
        let next = part.entries.last().expect("three entries").seq;
        assert_eq!(seen(&trail.read(&all(next, 3))), [(6, 1, &end)]);
        assert_eq!(trail.read(&all(6, 3)), Reading::default());
    }

    #[test]
    fn a_cut_counts_every_entry_after_it_and_a_limit_of_none_reads_none() {
        let trail = Trail::new();
        for function in ["a", "b", "a", "c"] {
            trail.add(None, None, handler(function));
        }
        let one = trail.read(&all(0, 1));
        assert_eq!(seen(&one), [(1, 1, &handler("a"))]);
        assert_eq!(one.omitted, 3);
        let none = trail.read(&all(0, 0));
        assert_eq!((none.entries.len(), none.omitted), (0, 4));
    }

    #[test]
    fn a_window_reads_its_own_entries_and_those_of_none() {
        let trail = Trail::new();
        let (first, second) = (PresentationId::new(1), PresentationId::new(2));
        let mark = TrailStep::Mark {
            text: "here".into(),
        };
        trail.add(Some(first), None, handler("first"));
        trail.add(Some(second), None, handler("second"));
        trail.add(None, None, mark.clone());

        let window = WindowTrail::new(trail, second);
        let reading = window.read(0, 10);
        assert_eq!(seen(&reading), [(2, 1, &handler("second")), (3, 1, &mark)]);
    }

    #[test]
    fn the_frameworks_entries_are_counted_apart_and_by_one_read() {
        let trail = Trail::new();
        let own = handler("flui_material::button::Button::build::{{closure}}");
        for trail_step in [
            &own,
            &handler("a"),
            &own,
            &handler("b"),
            &own,
            &handler("c"),
        ] {
            trail.add(None, None, trail_step.clone());
        }
        let asked = Query {
            framework: false,
            ..all(0, 10)
        };
        let whole = trail.read(&asked);
        assert_eq!(
            seen(&whole),
            [
                (2, 1, &handler("a")),
                (4, 1, &handler("b")),
                (6, 1, &handler("c"))
            ]
        );
        assert_eq!((whole.framework, whole.omitted), (3, 0));

        let cut = trail.read(&Query {
            max_entries: 1,
            ..asked
        });
        assert_eq!(seen(&cut), [(2, 1, &handler("a"))]);
        assert_eq!((cut.framework, cut.omitted), (1, 2));

        // The next read has the rest, and none twice.
        trail.add(None, None, own);
        let rest = trail.read(&Query { since: 2, ..asked });
        assert_eq!((rest.framework, rest.omitted), (2, 0));
        let last = trail.read(&Query { since: 6, ..asked });
        assert_eq!((seen(&last).len(), last.framework), (0, 1));
        assert_eq!(trail.read(&all(0, 10)).entries.len(), 4, "alike as one");
    }

    #[test]
    fn the_oldest_entries_go_and_a_reader_is_told_how_many() {
        let trail = Trail::new();
        let held = u64::try_from(ENTRIES_HELD).expect("fits");
        for _ in 0..held + 3 {
            trail.add(None, None, handler("again"));
        }
        assert_eq!(trail.last_seq(), held + 3);
        let reading = trail.read(&all(0, 1));
        assert_eq!(reading.dropped, 3);
        assert_eq!(
            seen(&reading),
            [(held + 3, held, &handler("again"))],
            "what it holds, no more"
        );
        assert_eq!(trail.read(&all(5, 1)).dropped, 0);
    }

    #[test]
    fn a_place_reads_back_as_a_location_displays_it() {
        let place = Place::from(Location::caller());
        assert_eq!(Place::parse(&place.to_string()), Some(place));
        let windows = Place::parse(r"C:\app\src\lib.rs:46:26").expect("a drive has a colon");
        assert_eq!((&*windows.file, windows.line), (r"C:\app\src\lib.rs", 46));
        assert_eq!(Place::parse("nowhere"), None);
        assert_eq!(Place::parse("src/lib.rs:4"), None);
    }

    #[test]
    fn the_frameworks_code_is_told_from_an_applications() {
        for framework in [
            "flui_widgets::text::field::Field::build::{{closure}}",
            "<flui_material::button::Button as flui_view::View>::build::{{closure}}",
            "&flui_view::root::Root",
        ] {
            assert!(is_framework_type(framework), "{framework}");
        }
        for application in [
            "flui_notes::Home::build::{{closure}}",
            "alloc::rc::Rc<dyn flui_view::View>",
            "fn(&mut flui_view::EventContext)",
            "marks::CounterView",
        ] {
            assert!(!is_framework_type(application), "{application}");
        }
        for (file, is_framework) in [
            ("crates/flui-widgets/src/text/field.rs", true),
            (
                "/home/ann/.cargo/registry/src/x/flui-widgets-0.1.0/src/lib.rs",
                true,
            ),
            (r"C:\flui\crates\flui-material\src\button.rs", true),
            ("crates/flui-widgets/tests/main.rs", false),
            ("/home/ann/flui-widgets-demo/src/lib.rs", false),
            ("src/lib.rs", false),
        ] {
            let place = Place {
                file: file.into(),
                line: 1,
                column: 1,
            };
            assert_eq!(place.is_framework(), is_framework, "{file}");
        }
    }

    #[test]
    fn the_list_of_crates_is_the_workspaces() {
        // Read as the test compiles: Miri, which runs it too, opens no file.
        let found: BTreeSet<&str> = include_str!("../../../Cargo.toml")
            .lines()
            .filter_map(|line| {
                let member = line.trim_start().strip_prefix('"')?;
                let name = member.strip_prefix("crates/flui-")?;
                name.split('"').next()
            })
            .collect();
        assert_eq!(BTreeSet::from(FRAMEWORK_CRATES), found);
    }

    #[test]
    fn a_marks_text_is_cut_at_its_bound_and_not_inside_a_character() {
        assert_eq!(mark_text(format_args!("count = {}", 4)), "count = 4");
        let whole = "x".repeat(MARK_TEXT_BYTES);
        assert_eq!(mark_text(format_args!("{whole}")), whole);
        let cut = mark_text(format_args!("a{}", "ж".repeat(MARK_TEXT_BYTES)));
        assert_eq!(cut.len(), MARK_TEXT_BYTES - 1 + '…'.len_utf8());
        assert!(cut.ends_with("ж…"));
    }
}
