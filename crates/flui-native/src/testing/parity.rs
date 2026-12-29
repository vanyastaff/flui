//! `docs/platform-parity.md`, rendered from `crates/flui-native/platform-parity.toml`.
//!
//! The source holds every cell, note and paragraph of the document, and the
//! quality bar's tally is computed from it. What the rows add up to on each
//! environment is printed by `the_totals_count_every_row` and stays out of the
//! document, where every changed row would rewrite it. The
//! test `parity_document_matches_its_source` holds the committed document to
//! the render, and `FLUI_OVERWRITE=1` restates it (ADR-0303 §2). A host that
//! fills a position with `Absent<position::X>` claims no support in a row of
//! that position: `absent_positions_claim_no_support` checks each host this
//! target builds. In a section marked `held_nightly` each cell a nightly
//! runner could check names the test that does, or says why none does, and
//! `every_nightly_test_is_one_test_of_the_sources` finds each test named.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde::Deserialize;

/// The source, beside this crate's manifest.
const SOURCE: &str = include_str!("../../platform-parity.toml");

/// The committed render.
const DOCUMENT: &str = include_str!("../../../../docs/platform-parity.md");

/// The mark after ✅ or 🟡 on a cell a nightly runner checks.
const NIGHTLY: &str = "ᴺ";

/// The parsed `platform-parity.toml`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Parity {
    /// The title, the note and the paragraphs above the legend.
    preamble: String,
    /// The paragraphs between the overall score and the summary.
    rules: String,
    /// The paragraph under the summary's heading.
    summary: String,
    /// The meaning of each mark, in the legend's order.
    legend: Vec<LegendEntry>,
    /// The environment columns, in the table's order.
    host: Vec<Host>,
    /// The row groups (`Core`, `System services`, `Distribution`).
    group: Vec<Group>,
    /// The qualities every environment must have at once.
    quality: Quality,
    /// The capability packages that do not decide readiness.
    capabilities: Capabilities,
}

/// A cell's mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mark {
    /// Implemented and passed an executed run on that environment.
    Yes,
    /// Implemented but never run there, or partial.
    Partial,
    /// Missing: no code path, a stub, a mock, or a default that pretends.
    Missing,
    /// Not applicable: the environment has no such concept.
    Na,
    /// Not audited yet.
    Unaudited,
}

impl Mark {
    const ALL: [Self; 5] = [
        Self::Yes,
        Self::Partial,
        Self::Missing,
        Self::Na,
        Self::Unaudited,
    ];

    fn glyph(self) -> &'static str {
        match self {
            Self::Yes => "✅",
            Self::Partial => "🟡",
            Self::Missing => "❌",
            Self::Na => "–",
            Self::Unaudited => "❔",
        }
    }
}

/// A host position a row is the parity of (`crate::host::position`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Position {
    Window,
    Displays,
    Input,
    Text,
    Accessibility,
    Clipboard,
    PrimarySelection,
    Drag,
    Haptics,
    Preferences,
    Lifecycle,
    Chrome,
    Storage,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LegendEntry {
    mark: Mark,
    meaning: String,
}

/// One environment column.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Host {
    /// The key of the column in each row's `status`.
    id: String,
    /// The column header.
    environment: String,
    /// The host that runs there.
    runner: String,
    /// The hosted runner the nightly platform workflow
    /// (`.github/workflows/nightly-platforms.yml`) runs this environment on,
    /// where it does.
    #[serde(default)]
    nightly: Option<String>,
    /// The test double: no user runs there, so it has no readiness and no
    /// share of the overall score.
    #[serde(default)]
    test_double: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Group {
    name: String,
    /// Whether a ready platform needs every row of the group.
    #[serde(default)]
    decides_readiness: bool,
    #[serde(default)]
    intro: Option<String>,
    section: Vec<Section>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Section {
    /// The section's heading; a group's only table has none.
    #[serde(default)]
    name: Option<String>,
    /// Whether every ✅ and 🟡 cell of an environment with a nightly runner
    /// is in its row's `nightly` or `unheld`.
    #[serde(default)]
    held_nightly: bool,
    row: Vec<Row>,
}

/// One feature row.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    /// The row's stable identifier.
    id: String,
    feature: String,
    /// The host position the row is the parity of, where it is one.
    #[serde(default)]
    position: Option<Position>,
    /// The mark on each host, by its id.
    status: BTreeMap<String, Mark>,
    #[serde(default)]
    note: String,
    /// The run evidence under the section's table.
    #[serde(default)]
    evidence: Option<String>,
    /// The test a hosted runner passes for this row, by the host's id: every
    /// night, or on every pull request and on main for the hosts of Linux. On
    /// a 🟡 cell it holds the part of the row that runs there.
    #[serde(default)]
    nightly: BTreeMap<String, String>,
    /// Why no test of a nightly runner holds this row, by the host's id.
    #[serde(default)]
    unheld: BTreeMap<String, String>,
}

impl Row {
    /// Whether the row has code on `host` for a run to check.
    fn runs_on(&self, host: &str) -> bool {
        matches!(self.status.get(host), Some(Mark::Yes | Mark::Partial))
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Quality {
    intro: String,
    row: Vec<QualityRow>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct QualityRow {
    quality: String,
    /// How the summary names the quality.
    #[serde(default)]
    short: Option<String>,
    status: Mark,
    enforced_by: String,
    #[serde(default)]
    note: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Capabilities {
    intro: String,
    row: Vec<CapabilityRow>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CapabilityRow {
    capability: String,
    environments: String,
}

/// How many cells of a column carry each mark, in [`Mark::ALL`]'s order.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Tally([usize; 5]);

impl Tally {
    fn slot(mark: Mark) -> usize {
        Mark::ALL
            .iter()
            .position(|m| *m == mark)
            .expect("BUG: Mark::ALL lists every mark")
    }

    fn add(&mut self, mark: Mark) {
        self.0[Self::slot(mark)] += 1;
    }

    fn get(self, mark: Mark) -> usize {
        self.0[Self::slot(mark)]
    }

    fn total(self) -> usize {
        self.0.iter().sum()
    }

    /// ✅ counted as 2 and 🟡 as 1, with the scored cells: neither – nor ❔.
    fn halves_and_applicable(self) -> (usize, usize) {
        let halves = 2 * self.get(Mark::Yes) + self.get(Mark::Partial);
        let scored = self.total() - self.get(Mark::Na) - self.get(Mark::Unaudited);
        (halves, scored)
    }
}

/// `halves / 2` out of `applicable`, as a percentage rounded half up.
fn percent(halves: usize, applicable: usize) -> usize {
    if applicable == 0 {
        return 0;
    }
    (100 * halves + applicable) / (2 * applicable)
}

impl Parity {
    fn parse(source: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(source)
    }

    fn rows(&self) -> impl Iterator<Item = (&Group, &Row)> {
        self.group
            .iter()
            .flat_map(|group| group.section.iter().map(move |section| (group, section)))
            .flat_map(|(group, section)| section.row.iter().map(move |row| (group, row)))
    }

    /// The mark `row` claims on `host`.
    fn mark(row: &Row, host: &Host) -> Mark {
        *row.status
            .get(&host.id)
            .expect("BUG: check_shape proved every row marks every host")
    }

    /// Every row marks exactly the declared hosts, row ids are unique, and
    /// every quality the summary names has its short name.
    fn check_shape(&self) -> Result<(), String> {
        let mut hosts: Vec<&str> = self.host.iter().map(|h| h.id.as_str()).collect();
        hosts.sort_unstable();
        let mut ids = BTreeMap::new();
        for (_, row) in self.rows() {
            let marked: Vec<&str> = row.status.keys().map(String::as_str).collect();
            if marked != hosts {
                return Err(format!(
                    "row `{}` marks {marked:?}, the hosts are {hosts:?}",
                    row.id
                ));
            }
            self.check_nightly(row)?;
            if let Some(earlier) = ids.insert(row.id.as_str(), row.feature.as_str()) {
                return Err(format!(
                    "row `{}` ({}) reuses the id of `{earlier}`",
                    row.id, row.feature
                ));
            }
        }
        self.check_held()?;
        for row in &self.quality.row {
            let named = matches!(row.status, Mark::Yes | Mark::Missing | Mark::Unaudited);
            if named && row.short.is_none() {
                return Err(format!(
                    "quality `{}` is named in the summary and has no `short`",
                    row.quality
                ));
            }
        }
        Ok(())
    }

    /// Every nightly run and every reason for having none names an
    /// environment with a nightly runner where the row has code, never both,
    /// and is not empty.
    fn check_nightly(&self, row: &Row) -> Result<(), String> {
        for (kind, named) in [("nightly", &row.nightly), ("unheld", &row.unheld)] {
            for (column, text) in named {
                let host = self.host.iter().find(|host| host.id == *column);
                if host.is_none_or(|host| host.nightly.is_none()) {
                    return Err(format!(
                        "row `{}` has `{kind}` for `{column}`, which no nightly runner runs",
                        row.id
                    ));
                }
                if text.trim().is_empty() {
                    return Err(format!(
                        "row `{}` has an empty `{kind}` for `{column}`",
                        row.id
                    ));
                }
                if !row.runs_on(column) {
                    return Err(format!(
                        "row `{}` has `{kind}` for `{column}` and is neither ✅ nor 🟡 there",
                        row.id
                    ));
                }
            }
        }
        match row
            .nightly
            .keys()
            .find(|host| row.unheld.contains_key(*host))
        {
            Some(both) => Err(format!(
                "row `{}` names a nightly run on `{both}` and a reason for having none",
                row.id
            )),
            None => Ok(()),
        }
    }

    /// The cells of a `held_nightly` section that name neither a nightly run
    /// nor a reason for having none.
    fn check_held(&self) -> Result<(), String> {
        let sections = self.group.iter().flat_map(|group| &group.section);
        for row in sections
            .filter(|section| section.held_nightly)
            .flat_map(|section| &section.row)
        {
            for host in self.host.iter().filter(|host| host.nightly.is_some()) {
                let answered =
                    row.nightly.contains_key(&host.id) || row.unheld.contains_key(&host.id);
                if row.runs_on(&host.id) && !answered {
                    return Err(format!(
                        "row `{}` names no nightly run on `{}`: put the test that passes there in \
                         `nightly`, or why there is none in `unheld`",
                        row.id, host.id
                    ));
                }
            }
        }
        Ok(())
    }

    fn tally(&self, host: &Host, readiness_only: bool) -> Tally {
        let mut tally = Tally::default();
        for (group, row) in self.rows() {
            if !readiness_only || group.decides_readiness {
                tally.add(Self::mark(row, host));
            }
        }
        tally
    }

    /// How many rows a nightly runner checks on `host`, and how many say why
    /// none does.
    fn nightly_rows(&self, host: &Host) -> (usize, usize) {
        self.rows().fold((0, 0), |(held, unheld), (_, row)| {
            (
                held + usize::from(row.nightly.contains_key(&host.id)),
                unheld + usize::from(row.unheld.contains_key(&host.id)),
            )
        })
    }

    /// `row`'s cell on `host`: its mark, with [`NIGHTLY`] where a nightly
    /// runner checks it.
    fn cell(row: &Row, host: &Host) -> String {
        let glyph = Self::mark(row, host).glyph();
        if row.nightly.contains_key(&host.id) {
            format!("{glyph}{NIGHTLY}")
        } else {
            glyph.to_owned()
        }
    }

    /// `row`'s run evidence, then each nightly run that checks it and each
    /// reason for having none, in the table's column order; `None` when it
    /// has none of them.
    fn evidence(&self, row: &Row) -> Option<String> {
        let nightly: Vec<String> = self
            .host
            .iter()
            .filter_map(|host| {
                let test = row.nightly.get(&host.id)?;
                Some(format!("{} `{test}`", host.environment))
            })
            .collect();
        let mut unheld: Vec<(&str, Vec<&str>)> = Vec::new();
        for host in &self.host {
            let Some(reason) = row.unheld.get(&host.id) else {
                continue;
            };
            match unheld.iter_mut().find(|(said, _)| said == reason) {
                Some((_, hosts)) => hosts.push(&host.environment),
                None => unheld.push((reason, vec![&host.environment])),
            }
        }
        let unheld: Vec<String> = unheld
            .into_iter()
            .map(|(reason, hosts)| format!("{} ({reason})", hosts.join(", ")))
            .collect();
        let parts: Vec<String> = [
            row.evidence
                .as_deref()
                .map(|text| text.trim_end().to_owned()),
            (!nightly.is_empty()).then(|| format!("Nightly{NIGHTLY}: {}.", nightly.join("; "))),
            (!unheld.is_empty()).then(|| format!("No nightly run: {}.", unheld.join("; "))),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!parts.is_empty()).then(|| parts.join(" "))
    }

    /// The document `docs/platform-parity.md` is kept equal to.
    fn render(&self) -> String {
        let mut out = String::new();
        self.render_head(&mut out);
        self.render_summary(&mut out);
        for group in &self.group {
            self.render_group(&mut out, group);
        }
        self.render_quality(&mut out);
        self.render_capabilities(&mut out);
        out
    }

    fn render_head(&self, out: &mut String) {
        line(out, format_args!("{}\n", self.preamble.trim_end()));
        out.push_str("| Mark | Meaning |\n|:-:|:--|\n");
        for entry in &self.legend {
            line(
                out,
                format_args!("| {} | {} |", entry.mark.glyph(), entry.meaning),
            );
        }
        line(
            out,
            format_args!(
                "\n{NIGHTLY} after a mark: a test of the row passes on that environment's hosted runner, \
                 every night ([`nightly-platforms.yml`](../.github/workflows/nightly-platforms.yml)) \
                 or, on Linux, on every pull request and on main ([`ci.yml`](../.github/workflows/ci.yml)); \
                 the row's run evidence names it. After 🟡 it \
                 holds the part that runs there, and the note says what is owed."
            ),
        );
        line(out, format_args!("\n{}\n", self.rules.trim_end()));
    }

    fn render_summary(&self, out: &mut String) {
        line(
            out,
            format_args!("## Summary\n\n{}\n", self.summary.trim_end()),
        );
        out.push_str("| Environment | Host | Ready | Nightly runner |\n|:--|:--|:-:|:--|\n");
        for host in &self.host {
            let needed = self.tally(host, true);
            let ready = if host.test_double {
                "–"
            } else if needed.get(Mark::Yes) + needed.get(Mark::Na) == needed.total() {
                "yes"
            } else {
                "no"
            };
            line(
                out,
                format_args!(
                    "| {} | {} | {ready} | {} |",
                    host.environment,
                    host.runner,
                    host.nightly.as_deref().unwrap_or("–"),
                ),
            );
        }
        let qualities = &self.quality.row;
        let named = |mark: Mark| -> (usize, String) {
            let shorts: Vec<&str> = qualities
                .iter()
                .filter(|row| row.status == mark)
                .filter_map(|row| row.short.as_deref())
                .collect();
            (shorts.len(), shorts.join(", "))
        };
        let partly = qualities
            .iter()
            .filter(|row| row.status == Mark::Partial)
            .count();
        let (met, met_names) = named(Mark::Yes);
        let (unmet, unmet_names) = named(Mark::Missing);
        let (unaudited, unaudited_names) = named(Mark::Unaudited);
        line(
            out,
            format_args!(
                "\nQuality bar: {met} of {} met ({met_names}); {partly} partly; {unmet} not met \
                 ({unmet_names}); {unaudited} not audited ({unaudited_names}).\n",
                qualities.len()
            ),
        );
    }

    /// What the rows add up to on each environment. The document leaves it out: a line every
    /// changed row rewrites makes any two platform changes conflict.
    fn render_totals(&self) -> String {
        let mut out = String::from(
            "| Environment | ✅ | 🟡 | ❌ | – | ❔ | Score | Held nightly | Not held |\n\
             |:--|--:|--:|--:|--:|--:|--:|--:|--:|\n",
        );
        let mut users = (0, 0);
        for host in &self.host {
            let tally = self.tally(host, false);
            let (halves, applicable) = tally.halves_and_applicable();
            if !host.test_double {
                users = (users.0 + halves, users.1 + applicable);
            }
            let (held, unheld) = self.nightly_rows(host);
            line(
                &mut out,
                format_args!(
                    "| {} | {} | {} | {} | {} | {} | {}% | {held} | {unheld} |",
                    host.environment,
                    tally.get(Mark::Yes),
                    tally.get(Mark::Partial),
                    tally.get(Mark::Missing),
                    tally.get(Mark::Na),
                    tally.get(Mark::Unaudited),
                    percent(halves, applicable),
                ),
            );
        }
        line(
            &mut out,
            format_args!(
                "\nAll user environments: {}% (✅ = 1, 🟡 = ½, over applicable cells)",
                percent(users.0, users.1)
            ),
        );
        out
    }

    fn render_group(&self, out: &mut String, group: &Group) {
        line(out, format_args!("## {}\n", group.name));
        if let Some(intro) = &group.intro {
            line(out, format_args!("{}\n", intro.trim_end()));
        }
        for section in &group.section {
            if let Some(name) = &section.name {
                line(out, format_args!("### {name}\n"));
            }
            out.push_str("| Feature |");
            for host in &self.host {
                let _ = write!(out, " {} |", host.environment);
            }
            out.push_str(" Notes |\n|:--|");
            for _ in &self.host {
                out.push_str(":-:|");
            }
            out.push_str(":--|\n");
            for row in &section.row {
                let _ = write!(out, "| {} |", row.feature);
                for host in &self.host {
                    let _ = write!(out, " {} |", Self::cell(row, host));
                }
                line(out, format_args!(" {} |", row.note));
            }
            out.push('\n');
            let evidence: Vec<(&str, String)> = section
                .row
                .iter()
                .filter_map(|row| Some((row.feature.as_str(), self.evidence(row)?)))
                .collect();
            if !evidence.is_empty() {
                out.push_str("<details>\n<summary>Run evidence</summary>\n\n");
                for (feature, text) in evidence {
                    line(out, format_args!("- **{feature}**: {text}"));
                }
                out.push_str("\n</details>\n\n");
            }
        }
    }

    fn render_quality(&self, out: &mut String) {
        line(
            out,
            format_args!("## Quality bar\n\n{}\n", self.quality.intro.trim_end()),
        );
        out.push_str("| Quality | Status | Enforced by | Notes |\n|---|---|---|---|\n");
        for row in &self.quality.row {
            line(
                out,
                format_args!(
                    "| {} | {} | {} | {} |",
                    row.quality,
                    row.status.glyph(),
                    row.enforced_by,
                    row.note
                ),
            );
        }
        out.push('\n');
    }

    fn render_capabilities(&self, out: &mut String) {
        line(
            out,
            format_args!(
                "## Capabilities\n\n{}\n",
                self.capabilities.intro.trim_end()
            ),
        );
        out.push_str("| Capability | Environments |\n|---|---|\n");
        for row in &self.capabilities.row {
            line(
                out,
                format_args!("| {} | {} |", row.capability, row.environments),
            );
        }
    }
}

/// Append `args` and a newline.
fn line(out: &mut String, args: std::fmt::Arguments<'_>) {
    let _ = out.write_fmt(args);
    out.push('\n');
}

/// The positions host `H` fills with [`Absent`](crate::host::Absent).
fn absent_positions<H: crate::host::Host>() -> Vec<Position> {
    use std::any::TypeId;

    use crate::host::{Absent, position};

    fn same<A: 'static, B: 'static>() -> bool {
        TypeId::of::<A>() == TypeId::of::<B>()
    }

    [
        (
            same::<H::Window, Absent<position::Window>>(),
            Position::Window,
        ),
        (
            same::<H::Displays, Absent<position::Displays>>(),
            Position::Displays,
        ),
        (same::<H::Input, Absent<position::Input>>(), Position::Input),
        (same::<H::Text, Absent<position::Text>>(), Position::Text),
        (
            same::<H::Accessibility, Absent<position::Accessibility>>(),
            Position::Accessibility,
        ),
        (
            same::<H::Clipboard, Absent<position::Clipboard>>(),
            Position::Clipboard,
        ),
        (
            same::<H::PrimarySelection, Absent<position::PrimarySelection>>(),
            Position::PrimarySelection,
        ),
        (same::<H::Drag, Absent<position::Drag>>(), Position::Drag),
        (
            same::<H::Haptics, Absent<position::Haptics>>(),
            Position::Haptics,
        ),
        (
            same::<H::Preferences, Absent<position::Preferences>>(),
            Position::Preferences,
        ),
        (
            same::<H::Lifecycle, Absent<position::Lifecycle>>(),
            Position::Lifecycle,
        ),
        (
            same::<H::Chrome, Absent<position::Chrome>>(),
            Position::Chrome,
        ),
        (
            same::<H::Storage, Absent<position::Storage>>(),
            Position::Storage,
        ),
    ]
    .into_iter()
    .filter_map(|(absent, position)| absent.then_some(position))
    .collect()
}

/// The rows that claim ✅ or 🟡 in `column` for a position `absent` names.
fn absent_claims(parity: &Parity, column: &str, absent: &[Position]) -> Vec<String> {
    let host = parity
        .host
        .iter()
        .find(|host| host.id == column)
        .unwrap_or_else(|| panic!("the parity table has no host `{column}`"));
    parity
        .rows()
        .filter_map(|(_, row)| {
            let position = row.position.filter(|p| absent.contains(p))?;
            let mark = Parity::mark(row, host);
            matches!(mark, Mark::Yes | Mark::Partial).then(|| {
                format!(
                    "row `{}` claims {} on `{column}`, whose host fills {position:?} with Absent",
                    row.id,
                    mark.glyph()
                )
            })
        })
        .collect()
}

/// The mark the committed source gives the row `row_id` on the environment
/// `column`, for a table test that holds a host's code to what its column
/// says; `None` when there is no such row or column. The accessibility table
/// that reads it holds AccessKit adapters, which wasm32 has none of.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn source_mark(row_id: &str, column: &str) -> Option<Mark> {
    let parity = parse_checked(SOURCE);
    let (_, row) = parity.rows().find(|(_, row)| row.id == row_id)?;
    row.status.get(column).copied()
}

fn parse_checked(source: &str) -> Parity {
    let parity = Parity::parse(source).expect("platform-parity.toml parses");
    if let Err(shape) = parity.check_shape() {
        panic!("platform-parity.toml: {shape}");
    }
    parity
}

#[test]
fn parity_document_matches_its_source() {
    let rendered = parse_checked(SOURCE).render();
    if std::env::var_os("FLUI_OVERWRITE").is_some_and(|v| v == "1") {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/platform-parity.md");
        std::fs::write(path, &rendered).expect("write docs/platform-parity.md");
        return;
    }
    assert!(
        rendered == DOCUMENT,
        "docs/platform-parity.md is not the render of crates/flui-native/platform-parity.toml: \
         edit the source, then restate the document with \
         `FLUI_OVERWRITE=1 cargo test -p flui-native --lib parity_document_matches_its_source`"
    );
}

/// Two changes to different rows merge cleanly only while no line of the document sums the rows.
#[test]
fn a_changed_row_changes_only_its_own_lines() {
    let before = parse_checked(SOURCE);
    let (row, host) = before
        .rows()
        .find_map(|(_, row)| {
            let host = before.host.iter().find(|host| {
                Parity::mark(row, host) == Mark::Partial && row.nightly.contains_key(&host.id)
            })?;
            Some((row, host))
        })
        .expect("a partial cell a nightly test holds");

    let mut after = parse_checked(SOURCE);
    let changed = after
        .group
        .iter_mut()
        .flat_map(|group| &mut group.section)
        .flat_map(|section| &mut section.row)
        .find(|changed| changed.id == row.id)
        .expect("the same row");
    changed.status.insert(host.id.clone(), Mark::Missing);
    changed.nightly.remove(&host.id);

    let (before_text, after_text) = (before.render(), after.render());
    let changed: Vec<&str> = before_text
        .lines()
        .zip(after_text.lines())
        .filter_map(|(old, new)| (old != new).then_some(old))
        .collect();
    assert_eq!(before_text.lines().count(), after_text.lines().count());
    assert_eq!(
        changed.len(),
        2,
        "its cells and its run evidence: {changed:#?}"
    );
    assert!(changed[0].starts_with(&format!("| {} |", row.feature)));
    assert!(changed[1].starts_with(&format!("- **{}**", row.feature)));
}

/// Prints what the rows add up to: `cargo test -p flui-native --lib the_totals_count_every_row --
/// --nocapture`.
#[test]
fn the_totals_count_every_row() {
    let parity = parse_checked(SOURCE);
    println!("{}", parity.render_totals());
    let rows = parity.rows().count();
    for host in &parity.host {
        assert_eq!(parity.tally(host, false).total(), rows, "{}", host.id);
    }
}

#[test]
fn absent_positions_claim_no_support() {
    let parity = parse_checked(SOURCE);
    let mut claims = absent_claims(
        &parity,
        "headless",
        &absent_positions::<crate::hosts::headless::Headless>(),
    );
    #[cfg(windows)]
    claims.extend(absent_claims(
        &parity,
        "windows",
        &absent_positions::<crate::hosts::windows::Windows>(),
    ));
    #[cfg(target_os = "macos")]
    claims.extend(absent_claims(
        &parity,
        "macos",
        &absent_positions::<crate::hosts::apple::Apple>(),
    ));
    #[cfg(target_os = "ios")]
    claims.extend(absent_claims(
        &parity,
        "ios",
        &absent_positions::<crate::hosts::apple::Apple>(),
    ));
    #[cfg(target_arch = "wasm32")]
    claims.extend(absent_claims(
        &parity,
        "web",
        &absent_positions::<crate::hosts::web::Web>(),
    ));
    #[cfg(target_os = "android")]
    claims.extend(absent_claims(
        &parity,
        "android",
        &absent_positions::<crate::hosts::android::Android>(),
    ));
    #[cfg(wayland_host)]
    claims.extend(absent_claims(
        &parity,
        "wayland",
        &absent_positions::<crate::hosts::linux::Wayland>(),
    ));
    #[cfg(x11_host)]
    claims.extend(absent_claims(
        &parity,
        "x11",
        &absent_positions::<crate::hosts::linux::X11>(),
    ));
    assert!(claims.is_empty(), "{claims:#?}");
}

/// A source with one host and one row, for the checks' own cases.
fn synthetic(position: &str, mark: &str, extra_status: &str) -> String {
    format!(
        r##"
preamble = "# P"
rules = "R"
summary = "S"
legend = []
quality = {{ intro = "Q", row = [] }}
capabilities = {{ intro = "C", row = [] }}

[[host]]
id = "headless"
environment = "Headless"
runner = "test double"
test_double = true

[[group]]
name = "Core"
[[group.section]]
[[group.section.row]]
id = "a-row"
feature = "A row"
position = "{position}"
status = {{ headless = "{mark}"{extra_status} }}
"##
    )
}

#[test]
fn the_source_checks_catch_their_violations() {
    let absent = [Position::PrimarySelection];
    // a supported cell in an absent position is a claim; an absent cell is not
    let claims = absent_claims(
        &parse_checked(&synthetic("primary-selection", "partial", "")),
        "headless",
        &absent,
    );
    assert_eq!(claims.len(), 1, "{claims:?}");
    let missing = parse_checked(&synthetic("primary-selection", "missing", ""));
    assert_eq!(
        absent_claims(&missing, "headless", &absent),
        Vec::<String>::new()
    );
    // a row marking a host the table does not declare is refused
    let stray =
        Parity::parse(&synthetic("drag", "yes", ", web = \"yes\"")).expect("the source parses");
    assert!(stray.check_shape().is_err());
    // a nightly run needs a host with a nightly runner, and code there
    let nightly = |mark: &str, runner: &str, named: &str| {
        let source = synthetic("drag", mark, "")
            .replace(
                "test_double = true",
                &format!("test_double = true\n{runner}"),
            )
            .replace(
                "position = \"drag\"",
                &format!("position = \"drag\"\n{named}"),
            )
            .replace(
                "[[group.section]]",
                "[[group.section]]\nheld_nightly = true",
            );
        Parity::parse(&source).expect("the source parses")
    };
    let runner = "nightly = \"ubuntu-latest\"";
    let test = "nightly = { headless = \"a_test\" }";
    let reason = "unheld = { headless = \"no such device\" }";
    for mark in ["yes", "partial"] {
        let passed = nightly(mark, runner, test);
        assert_eq!(passed.check_shape(), Ok(()));
        assert!(passed.render().contains(&format!("{NIGHTLY} |")));
        assert!(
            passed
                .render()
                .contains(&format!("Nightly{NIGHTLY}: Headless `a_test`."))
        );
        assert!(nightly(mark, "", test).check_shape().is_err());
        // a cell a nightly runner could check says why none does
        assert!(nightly(mark, runner, "").check_shape().is_err());
        let unheld = nightly(mark, runner, reason);
        assert_eq!(unheld.check_shape(), Ok(()));
        assert!(
            unheld
                .render()
                .contains("No nightly run: Headless (no such device).")
        );
        let both = nightly(mark, runner, &format!("{test}\n{reason}"));
        assert!(both.check_shape().is_err());
    }
    for named in [test, reason] {
        assert!(nightly("missing", runner, named).check_shape().is_err());
    }
    assert_eq!(nightly("missing", runner, "").check_shape(), Ok(()));
}

/// A renamed or deleted test leaves no row that still names it. A name is the
/// path of one test in the sources of the suites the runners run, cut at the
/// left where the rest is still that test's alone, so a name two suites share
/// says whose it is. The sources are read, since the test of one environment
/// is not compiled for another.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn every_nightly_test_is_one_test_of_the_sources() {
    let crates = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/.."));
    let mut sources = Vec::new();
    for suite in [
        "flui-native/src",
        "flui-native/tests",
        "flui-cli/tests",
        "flui-driver/tests",
    ] {
        read_sources(&crates.join(suite), "", &mut sources);
    }
    // A harness of its own names its cases in a table, beside the functions or
    // in the file above them, some by the path of their module.
    let quoted: std::collections::BTreeSet<&str> = sources
        .iter()
        .flat_map(|(_, source)| source.split('"'))
        .map(|name| name.rsplit("::").next().unwrap_or(name))
        .collect();
    let tests: Vec<String> = sources
        .iter()
        .flat_map(|(module, source)| functions_of(source, module))
        .filter(|function| function.attributed || quoted.contains(function.name))
        .map(|function| format!("{}::{}", function.module, function.name))
        .collect();
    let parity = parse_checked(SOURCE);
    let unclear: Vec<String> = parity
        .rows()
        .flat_map(|(_, row)| row.nightly.values().map(move |test| (&row.id, test)))
        .filter_map(|(row, named)| {
            let named_alone = format!("::{named}");
            let meant: Vec<&String> = tests
                .iter()
                .filter(|test| test.ends_with(&named_alone))
                .collect();
            (meant.len() != 1).then(|| format!("`{row}` names `{named}`: {meant:?}"))
        })
        .collect();
    assert!(unclear.is_empty(), "not one test: {unclear:#?}");
}

/// Reads each source file under `directory`, with its module's path under
/// `parent`.
#[cfg(not(target_arch = "wasm32"))]
fn read_sources(directory: &std::path::Path, parent: &str, sources: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(directory).expect("a directory of the suite") {
        let path = entry.expect("an entry of the suite").path();
        let stem = path
            .file_stem()
            .and_then(std::ffi::OsStr::to_str)
            .expect("a source file has a UTF-8 name");
        let module = match stem {
            "mod" => parent.to_owned(),
            stem => format!("{parent}::{stem}"),
        };
        if path.is_dir() {
            read_sources(&path, &module, sources);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let source = std::fs::read_to_string(&path).expect("a source file");
            sources.push((module, source));
        }
    }
}

/// A function a source declares: its module's path, its name, and whether a
/// test attribute is on it.
#[cfg(not(target_arch = "wasm32"))]
struct DeclaredFunction<'a> {
    module: String,
    name: &'a str,
    attributed: bool,
}

/// The functions `source` declares, a file of `module` as `cargo fmt` leaves
/// it: an inline module closes at the indentation it opens at.
#[cfg(not(target_arch = "wasm32"))]
fn functions_of<'a>(source: &'a str, module: &str) -> Vec<DeclaredFunction<'a>> {
    const TEST_ATTRIBUTES: [&str; 3] = ["#[test]", "#[tokio::test", "#[wasm_bindgen_test"];

    let mut found = Vec::new();
    let mut inline: Vec<(&str, &str)> = Vec::new();
    let mut attributed = false;
    for line in source.lines() {
        let code = line.trim_start();
        let indentation = &line[..line.len() - code.len()];
        if code == "}"
            && inline
                .last()
                .is_some_and(|(opened, _)| *opened == indentation)
        {
            inline.pop();
        }
        attributed |= TEST_ATTRIBUTES
            .iter()
            .any(|attribute| code.starts_with(attribute));
        let mut words = code.split_whitespace().skip_while(|word| {
            word.starts_with("pub") || matches!(*word, "async" | "const" | "unsafe")
        });
        match (words.next(), words.next()) {
            (Some("mod"), Some(name)) if code.ends_with('{') => inline.push((indentation, name)),
            (Some("fn"), Some(signature)) => {
                let modules = inline.iter().map(|(_, name)| *name);
                found.push(DeclaredFunction {
                    module: std::iter::once(module)
                        .chain(modules)
                        .collect::<Vec<_>>()
                        .join("::"),
                    name: signature.split(['(', '<']).next().unwrap_or(signature),
                    attributed: std::mem::take(&mut attributed),
                });
            }
            _ => {}
        }
    }
    found
}

/// A test is found by its own path, whatever stands around it: a comment and a
/// helper are no tests, and a module's end is the end of its path.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_functions_of_a_source_carry_their_module_and_attribute() {
    let source = "\
// fn gone() {}
mod outer {
    #[test]
    #[cfg_attr(
        windows,
        ignore = \"a reason\"
    )]
    fn first() {
    }
    pub(super) mod inner {
        pub(crate) async fn helper<T>() {}
    }
}
#[tokio::test(flavor = \"multi_thread\")]
async fn last() {}
";
    let found: Vec<(String, bool)> = functions_of(source, "::suite")
        .into_iter()
        .map(|function| {
            (
                format!("{}::{}", function.module, function.name),
                function.attributed,
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            ("::suite::outer::first".to_owned(), true),
            ("::suite::outer::inner::helper".to_owned(), false),
            ("::suite::last".to_owned(), true),
        ]
    );
}
