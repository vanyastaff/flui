//! A check held against an earlier one of the same application: the report `--save` kept, read back by
//! `--against`, and what is new since.
//!
//! Two runs of one application need not reach the same screens, so nothing here says that a thing was
//! mended: what the earlier check saw and this one did not is "not seen this time". What fails a check
//! is a failure or a kind of defect the earlier one had not; the frame times are shown and judge
//! nothing, since they are the machine's as much as the application's.

use std::collections::BTreeSet;
use std::fmt;
use std::fs::File;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use flui_driver::explore::{Audits, Defect, Exploration, Growth, RepeatedLoop};
use flui_protocol::audit::{AuditRule, without_measures};
use flui_protocol::check::SinceCheck;
use serde::{Deserialize, Serialize};

use super::FAILURES;
use super::report::{Frames, Report, SHOWN, counted};
use crate::build::staging::staged_file;
use crate::commands::drive::trace::printable;
use crate::commands::run::brief;
use crate::error::{CliError, CliResult};

/// The largest report read: far above one of 200 steps, which takes some hundred kilobytes.
const LARGEST_REPORT: u64 = 64 * 1024 * 1024;

/// What is read of an earlier report.
#[derive(Debug, Deserialize)]
pub(super) struct Earlier {
    package: String,
    app: String,
    repeat: String,
    score: EarlierScore,
    frames: Frames,
    exploration: Exploration,
}

#[derive(Debug, Deserialize)]
struct EarlierScore {
    total: u8,
}

impl Earlier {
    /// The report `--save` kept in `file`.
    pub(super) fn read(file: &Path) -> CliResult<Self> {
        let refused = |why: String| {
            CliError::Refused(format!(
                "`{}` cannot be compared with: {why}",
                file.display()
            ))
        };
        let mut text = String::new();
        File::open(file)
            .and_then(|opened| opened.take(LARGEST_REPORT + 1).read_to_string(&mut text))
            .map_err(|error| refused(error.to_string()))?;
        if text.len() as u64 > LARGEST_REPORT {
            return Err(refused("it is too large for a report".to_owned()));
        }
        serde_json::from_str(&text).map_err(|error| {
            refused(format!(
                "it is not a report `flui check --save` of this version keeps ({error})"
            ))
        })
    }

    /// `report` as a later check of the same process is held against it; `None` of one that was cut short,
    /// which saw less than it was asked to and would make what it missed new.
    pub(super) fn of(report: &Report<'_>, exploration: &Exploration) -> Option<Self> {
        if exploration.cut_short.is_some() {
            return None;
        }
        // As `--save` and `--against` hand it on.
        let kept = serde_json::to_string(report).ok()?;
        serde_json::from_str(&kept).ok()
    }

    /// Its score.
    #[cfg(test)]
    pub(super) fn score(&self) -> u8 {
        self.score.total
    }

    /// One with this score that found `failures`.
    #[cfg(test)]
    pub(super) fn scoring(total: u8, failures: usize) -> Self {
        let found = serde_json::json!({
            "violation": { "broken": { "name": "total", "message": "three is too many" } },
            "steps": [], "first": 1, "runs": 0, "is_minimal": false,
            "again": { "failed": 0, "runs": 0 }, "times": 1,
            "patience": { "secs": 0, "nanos": 0 },
        });
        let empty = serde_json::json!({
            "package": "shop", "app": "shop", "repeat": "", "score": { "total": total },
            "frames": Frames::default(),
            "exploration": {
                "seed": 0, "steps": 0, "launches": 1, "screens": 1, "places": [], "silent": [],
                "refused": [], "found": vec![found; failures], "cut_short": null,
            },
        });
        serde_json::from_value(empty).expect("a report")
    }

    /// How many failures it found.
    pub(super) fn failures(&self) -> usize {
        self.exploration.found.len()
    }

    /// Refuses a report of another application than the target `app` of `package`.
    pub(super) fn check_same_app(&self, package: &str, app: &str) -> CliResult<()> {
        if self.package == package && self.app == app {
            return Ok(());
        }
        Err(CliError::Refused(format!(
            "the report to compare with is of `{}` of the package `{}`, and this is `{app}` of `{package}`",
            printable(&self.app),
            printable(&self.package),
        )))
    }
}

/// Where a report is kept.
#[derive(Debug)]
pub(super) struct Keep {
    file: PathBuf,
    directory: PathBuf,
}

impl Keep {
    /// Keeps a report in `file`, which is tried now: a check takes minutes, and one that cannot be kept
    /// is refused before it starts. So is one kept in place of the report `against` it is held against:
    /// what it finds new would be known to the next.
    pub(super) fn into(file: &Path, against: Option<&Path>) -> CliResult<Self> {
        let refused = |why: String| {
            CliError::Refused(format!(
                "a report cannot be kept in `{}`: {why}",
                file.display()
            ))
        };
        if file.file_name().is_none() || file.is_dir() {
            return Err(refused("it names no file".to_owned()));
        }
        let is_the_same = against.is_some_and(|against| {
            file.canonicalize()
                .is_ok_and(|file| against.canonicalize().is_ok_and(|against| against == file))
        });
        if is_the_same {
            return Err(refused(
                "it is the one to compare with, and what is new would be known to the next check"
                    .to_owned(),
            ));
        }
        let directory = match file.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        staged_file(directory).map_err(|error| refused(error.to_string()))?;
        Ok(Self {
            file: file.to_owned(),
            directory: directory.to_owned(),
        })
    }

    /// Writes `report` of `exploration`, in place of what the file held once the whole of it is written.
    /// One that was cut short saw less than it was asked to, and would make what it missed new to the
    /// next check.
    pub(super) fn write(
        &self,
        report: &impl Serialize,
        exploration: &Exploration,
    ) -> CliResult<()> {
        let refused = |why: String| {
            CliError::Refused(format!(
                "the report was not kept in `{}`: {why}",
                self.file.display()
            ))
        };
        if let Some(why) = &exploration.cut_short {
            return Err(refused(format!(
                "the check ended early: {}",
                printable(why)
            )));
        }
        let mut staged =
            staged_file(&self.directory).map_err(|error| refused(error.to_string()))?;
        serde_json::to_writer_pretty(&mut staged, report)
            .map_err(|error| refused(error.to_string()))?;
        staged
            .write_all(b"\n")
            .map_err(|error| refused(error.to_string()))?;
        staged
            .persist(&self.file)
            .map_err(|error| refused(error.error.to_string()))?;
        Ok(())
    }
}

/// A kind of defect more elements show at once than did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct DefectIncrease {
    /// The kind, as this check found it.
    pub(super) kind: Defect,
    /// The most elements that showed it at once in the earlier check.
    pub(super) then: u32,
}

/// What is new in a check since an earlier one.
#[derive(Debug, Serialize)]
pub(super) struct Against {
    /// The earlier check's score.
    pub(super) score: u8,
    /// The command of the earlier check, where it chose its steps otherwise.
    pub(super) other_steps: Option<String>,
    /// The failures the earlier check had not.
    pub(super) new_failures: Vec<String>,
    /// Those it had and this one did not come upon.
    pub(super) unseen_failures: Vec<String>,
    /// The ways there and back that leave more on the heap each time, and left nothing in the earlier check.
    pub(super) new_leaks: Vec<String>,
    /// Those the earlier check had not repeated, or not for long enough to tell, or saw keep some from one screen
    /// and none from another: they may be as old.
    pub(super) uncompared_leaks: Vec<String>,
    /// Whether the earlier check told of some way what it keeps, and this one of none.
    pub(super) is_memory_unjudged: bool,
    /// Why the earlier check may have missed what this one tells as new.
    pub(super) may_have_missed: Vec<String>,
    /// What ended this check before its time.
    pub(super) ended_early: Option<String>,
    /// The kinds of defect the earlier check had not.
    pub(super) new_defects: Vec<Defect>,
    /// Those it had and this one did not come upon.
    pub(super) unseen_defects: Vec<Defect>,
    /// The kinds both had that more elements show at once now.
    pub(super) spread_defects: Vec<DefectIncrease>,
    /// Why no defect of a screen is compared: a check audited none.
    pub(super) unaudited: Option<&'static str>,
    /// Why none that only larger text shows is, though one of the checks looked for them.
    pub(super) unaudited_at_larger_text: Option<&'static str>,
    /// The rules a check never ran, or not with larger text, whose defects are not compared.
    pub(super) uncompared_rules: BTreeSet<String>,
    /// The time frames ran late for each second measured, in the earlier check and in this one, where
    /// both measured a frame.
    pub(super) late_a_second_ms: Option<[f64; 2]>,
}

/// Why the check of `exploration` may have missed something of the application.
fn may_have_missed(exploration: &Exploration) -> Vec<String> {
    let mut why = Vec::new();
    let failures = exploration.found.len();
    if failures >= FAILURES {
        why.push(format!(
            "the earlier check may have stopped at its {failures} failures"
        ));
    }
    let audits = [&exploration.audits, &exploration.audits_at_larger_text];
    let truncated = audits.map(|audits| audits.truncated).into_iter().max();
    if let Some(truncated @ 1..) = truncated {
        why.push(format!(
            "the earlier check left {} unread on one screen",
            counted(truncated.into(), "finding", "findings")
        ));
    }
    why
}

/// The rule of `defect`, and that only larger text shows it.
fn told_rule(defect: &Defect) -> String {
    rule_at(defect.rule, defect.text_scale.is_some())
}

/// `rule`, as it is told of an audit with larger text or of one of the app as it is.
fn rule_at(rule: AuditRule, with_larger_text: bool) -> String {
    let at = if with_larger_text {
        " with larger text"
    } else {
        ""
    };
    format!("{}{at}", rule.name())
}

/// Whether both are shown by the app as it is, or both by larger text alone.
fn at_one_size(one: &Defect, other: &Defect) -> bool {
    one.text_scale.is_some() == other.text_scale.is_some()
}

/// Whether a check that told `known` told of what `defect` is: the same rule in the same words, whatever their
/// measures, so that a control that moved, or a counter whose text changed, is the defect it was. What the app
/// shows as it is, it shows with larger text too, and not the other way round.
fn is_known_by(defect: &Defect, known: &Defect) -> bool {
    defect.rule == known.rule
        && without_measures(&defect.detail) == without_measures(&known.detail)
        && (defect.text_scale.is_some() || known.text_scale.is_none())
}

/// The rules one of the two never ran, of those an audit of either left out. An audit that judged some texts and
/// not others says that the rule did not run, and may have found a defect all the same.
fn uncompared_rules(then: &Exploration, now: &Exploration) -> BTreeSet<String> {
    let mut uncompared = BTreeSet::new();
    for with_larger_text in [false, true] {
        let audits = |explored: &Exploration| {
            if with_larger_text {
                explored.audits_at_larger_text.clone()
            } else {
                explored.audits.clone()
            }
        };
        let both = [then, now].map(|explored| (audits(explored), &explored.defects));
        if both.iter().any(|(audits, _)| audits.answered == 0) {
            // Nothing of these audits is compared, and that is said once.
            continue;
        }
        let judged = |(audits, defects): &(Audits, &Vec<Defect>), rule: AuditRule| {
            let mut skipped = audits.not_checked.iter();
            let skipped = skipped.find(|skipped| skipped.rule == rule);
            skipped.is_none_or(|skipped| skipped.audits < audits.answered)
                || defects
                    .iter()
                    .any(|had| had.rule == rule && had.text_scale.is_some() == with_larger_text)
        };
        for (audits, _) in &both {
            for skipped in &audits.not_checked {
                if !both.iter().all(|check| judged(check, skipped.rule)) {
                    uncompared.insert(rule_at(skipped.rule, with_larger_text));
                }
            }
        }
    }
    uncompared
}

/// What a check found that is held against an earlier one.
#[derive(Debug)]
pub(super) struct Now<'a> {
    pub(super) repeat: &'a str,
    pub(super) frames: &'a Frames,
    pub(super) exploration: &'a Exploration,
}

impl Against {
    /// What is new in `now` since `then`.
    pub(super) fn of(then: &Earlier, now: &Now<'_>) -> Self {
        let only_in = |some: &Exploration, others: &Exploration| -> Vec<String> {
            some.found
                .iter()
                .filter(|found| {
                    !(others.found.iter()).any(|other| other.violation.is_like(&found.violation))
                })
                .map(|found| found.violation.to_string())
                .collect()
        };
        let answered = |audits: fn(&Exploration) -> &Audits| {
            let answered = |explored| audits(explored).answered;
            (answered(&then.exploration), answered(now.exploration))
        };
        let unaudited = match answered(|explored| &explored.audits) {
            (0, 0) => Some("neither check audited a screen"),
            (0, _) => Some("the earlier check audited no screen"),
            (_, 0) => Some("this check audited no screen"),
            _ => None,
        };
        let unaudited_at_larger_text = match answered(|explored| &explored.audits_at_larger_text) {
            (0, 1..) => Some("the earlier check audited no screen with it"),
            (1.., 0) => Some("this check audited no screen with it"),
            _ => None,
        };
        let uncompared_rules = uncompared_rules(&then.exploration, now.exploration);
        let is_compared = |defect: &Defect| {
            let unaudited = match defect.text_scale {
                Some(_) => unaudited_at_larger_text,
                None => unaudited,
            };
            unaudited.is_none() && !uncompared_rules.contains(&told_rule(defect))
        };
        let (then_defects, now_defects) = (&then.exploration.defects, &now.exploration.defects);
        let mut new_defects = Vec::new();
        let mut spread_defects = Vec::new();
        for kind in now_defects {
            if !is_compared(kind) {
                continue;
            }
            match then_defects.iter().find(|had| is_known_by(kind, had)) {
                None => new_defects.push(kind.clone()),
                Some(had) if at_one_size(had, kind) && had.elements < kind.elements => {
                    spread_defects.push(DefectIncrease {
                        kind: kind.clone(),
                        then: had.elements,
                    });
                }
                Some(_) => {}
            }
        }
        let mut unseen_defects = Vec::new();
        for had in then_defects {
            if is_compared(had) && !now_defects.iter().any(|kind| is_known_by(had, kind)) {
                unseen_defects.push(had.clone());
            }
        }
        let (mut new_leaks, mut uncompared_leaks) = (Vec::new(), Vec::new());
        for way in &now.exploration.repeated {
            if way.keeps().is_none() {
                continue;
            }
            // By its round alone: the way there is the search's own, and may differ. Where one round is gone
            // from several screens, it is told only what holds from each of them.
            let alike = then.exploration.repeated.iter();
            let had: Vec<_> = alike.filter(|had| had.round == way.round).collect();
            let all =
                |is: fn(&RepeatedLoop) -> bool| !had.is_empty() && had.iter().all(|had| is(had));
            if all(|had| had.growth == Growth::Settled) {
                new_leaks.push(way.to_string());
            } else if !all(|had| had.keeps().is_some()) {
                uncompared_leaks.push(way.to_string());
            }
        }
        let tells = |explored: &Exploration| {
            (explored.repeated.iter()).any(|way| way.growth != Growth::Unsettled)
        };
        Self {
            score: then.score.total,
            other_steps: (then.repeat != now.repeat).then(|| then.repeat.clone()),
            new_failures: only_in(now.exploration, &then.exploration),
            unseen_failures: only_in(&then.exploration, now.exploration),
            new_leaks,
            uncompared_leaks,
            is_memory_unjudged: tells(&then.exploration) && !tells(now.exploration),
            may_have_missed: may_have_missed(&then.exploration),
            ended_early: now.exploration.cut_short.clone(),
            new_defects,
            unseen_defects,
            spread_defects,
            unaudited,
            unaudited_at_larger_text,
            uncompared_rules,
            late_a_second_ms: then
                .frames
                .late_a_second()
                .zip(now.frames.late_a_second())
                .map(|(then, now)| [then, now]),
        }
    }
}

impl Against {
    /// Fails for a failure, a kind of defect or a way that keeps memory the earlier check had not, and
    /// for a check that ended early, as one does whose application no longer starts.
    pub(super) fn verdict(&self) -> CliResult<()> {
        let mut new = Vec::new();
        for (count, one, many) in [
            (self.new_failures.len(), "new failure", "new failures"),
            (
                self.new_leaks.len(),
                "new way that keeps memory",
                "new ways that keep memory",
            ),
            (
                self.new_defects.len(),
                "new kind of defect",
                "new kinds of defect",
            ),
        ] {
            if count > 0 {
                new.push(counted(count as u64, one, many));
            }
        }
        if new.is_empty() {
            return match &self.ended_early {
                Some(why) => Err(CliError::Refused(format!(
                    "the check ended early, and may have missed what is new: {}",
                    printable(why)
                ))),
                None => Ok(()),
            };
        }
        Err(CliError::Refused(format!(
            "the check found {} since the earlier one",
            new.join(" and ")
        )))
    }
}

/// The words after a count of lines a list leaves out, where `--json` holds them.
const WITH_JSON: &str = ", all of them with --json";

impl Against {
    /// What is new, what was not seen and what is not compared, a line each. A list longer than is shown
    /// ends in how many it leaves out, and in `where_they_are`.
    fn lines(&self, where_they_are: &str) -> Vec<String> {
        let mut said = Vec::new();
        if let Some(command) = &self.other_steps {
            said.push(format!("it chose its steps otherwise: {command}"));
        }
        if let Some([then, now]) = self.late_a_second_ms {
            said.push(format!(
                "frames ran {now:.1} ms late a second, {then:.1} ms then"
            ));
        }
        if let Some(why) = &self.ended_early {
            said.push(format!(
                "this check ended early, and may have missed what is new: {why}"
            ));
        }
        if !(self.new_failures.is_empty() && self.new_defects.is_empty()) {
            let missed = self.may_have_missed.iter();
            said.extend(missed.map(|why| format!("what is new may be old: {why}")));
        }
        let defects = |kinds: &[Defect]| -> Vec<String> {
            kinds
                .iter()
                .map(|kind| format!("{}: {}", told_rule(kind), kind.detail))
                .collect()
        };
        let new_defects = defects(&self.new_defects);
        let unseen_defects = defects(&self.unseen_defects);
        let spread: Vec<_> = self
            .spread_defects
            .iter()
            .map(|spread| {
                let DefectIncrease { kind, then } = spread;
                let now = counted(kind.elements.into(), "element", "elements");
                format!(
                    "{}: {} ({now} at once, {then} then)",
                    told_rule(kind),
                    kind.detail
                )
            })
            .collect();
        for (heading, lines) in [
            ("new failure", &self.new_failures),
            ("keeps memory since", &self.new_leaks),
            (
                "keeps memory, and may have at the earlier check",
                &self.uncompared_leaks,
            ),
            ("new defect", &new_defects),
            ("on more elements", &spread),
            ("failure not seen this time", &self.unseen_failures),
            ("defect not seen this time", &unseen_defects),
        ] {
            let shown = lines.iter().take(SHOWN);
            said.extend(shown.map(|line| format!("{heading}: {line}")));
            if let more @ 1.. = lines.len().saturating_sub(SHOWN) {
                said.push(format!("and {more} more{where_they_are}"));
            }
        }
        if let Some(why) = self.unaudited {
            said.push(format!("screen defects not compared: {why}"));
        }
        if let Some(why) = self.unaudited_at_larger_text {
            said.push(format!("what larger text breaks is not compared: {why}"));
        }
        if self.is_memory_unjudged {
            said.push("memory not compared: this check could not judge it".to_owned());
        }
        if !self.uncompared_rules.is_empty() {
            let rules: Vec<_> = self.uncompared_rules.iter().map(String::as_str).collect();
            said.push(format!(
                "not compared, since a check never ran it: {}",
                rules.join(", ")
            ));
        }
        if !self.is_worse()
            && self.uncompared_leaks.is_empty()
            && spread.is_empty()
            && self.ended_early.is_none()
        {
            let is_whole =
                self.uncompared_rules.is_empty() && self.unaudited_at_larger_text.is_none();
            let defects = match (self.unaudited, is_whole) {
                (Some(_), _) => "",
                (None, true) => " and no new kind of defect",
                (None, false) => " and no new kind of defect among those compared",
            };
            said.push(format!("no new failure{defects}"));
        }
        said
    }

    /// Whether this check found a failure, a kind of defect or a way that keeps memory the earlier had not.
    fn is_worse(&self) -> bool {
        !(self.new_failures.is_empty() && self.new_defects.is_empty() && self.new_leaks.is_empty())
    }

    /// The comparison as a client of the run reads it (`app.check`).
    pub(super) fn answer(&self) -> SinceCheck {
        let mut told = SinceCheck::default();
        told.score = self.score;
        told.is_worse = self.is_worse();
        told.says = self.lines("").iter().map(brief).collect();
        told
    }
}

impl fmt::Display for Against {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "\nSINCE THE EARLIER CHECK, WHICH SCORED {}", self.score)?;
        for line in self.lines(WITH_JSON) {
            writeln!(f, "  {line}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// A failure that panicked with `message`.
    fn failure(message: &str) -> Value {
        json!({
            "violation": { "broken": { "name": message, "message": "it does not hold" } },
            "steps": [], "first": 1, "runs": 1, "is_minimal": true,
            "again": { "runs": 3, "failed": 3 }, "times": 1,
            "patience": { "secs": 1, "nanos": 0 },
        })
    }

    fn defect(rule: &str, detail: &str, elements: u32) -> Defect {
        serde_json::from_value(json!({
            "rule": rule, "detail": detail, "elements": elements, "steps": [],
            "is_seen_again": true,
        }))
        .expect("a defect")
    }

    /// `defect`, seen with larger text alone.
    fn larger(mut defect: Defect) -> Defect {
        let steps = json!([{ "act": { "text_scale": 2.0 } }]);
        defect.steps = serde_json::from_value(steps).expect("a step");
        defect.text_scale = Some(flui_driver::TextScale::DOUBLE);
        defect
    }

    fn audits(told: Value) -> Audits {
        serde_json::from_value(told).expect("what became of the audits")
    }

    /// The parts of a check of `shop` that measured no frame and audited 4 screens.
    struct Checked {
        frames: Frames,
        exploration: Exploration,
    }

    fn checked(failures: &[&str], defects: Vec<Defect>) -> Checked {
        let found: Vec<_> = failures.iter().map(|message| failure(message)).collect();
        Checked {
            frames: Frames::default(),
            exploration: serde_json::from_value(json!({
                "seed": 0, "steps": 9, "launches": 1, "screens": 1, "places": [], "silent": [],
                "refused": [], "found": found, "cut_short": null, "defects": defects,
                "audits": { "answered": 4, "unanswered": 0 },
                "audits_at_larger_text": { "answered": 2, "unanswered": 0 },
            }))
            .expect("an exploration"),
        }
    }

    /// `then` as `--save` keeps it and `--against` reads it.
    fn kept(then: &Checked) -> Earlier {
        serde_json::from_value(json!({
            "package": "shop", "app": "shop", "repeat": "flui check --seed 0", "score": { "total": 60 },
            "frames": then.frames, "exploration": then.exploration,
        }))
        .expect("a report")
    }

    fn against(then: &Checked, now: &Checked) -> Against {
        let now = Now {
            repeat: "flui check --seed 0",
            frames: &now.frames,
            exploration: &now.exploration,
        };
        Against::of(&kept(then), &now)
    }

    /// Only what the earlier check had not fails this one: a failure and a defect it had, the defect
    /// moved and on more elements, do not.
    #[test]
    fn a_check_fails_for_what_the_earlier_one_had_not() {
        let small = |size: &str| format!("this button's hit region is {size} logical px");
        let then = checked(
            &["saves"],
            vec![
                defect("target_size", &small("62.92 × 16.8"), 1),
                defect("unnamed", "this button has no name", 2),
            ],
        );
        let now = checked(&["saves"], vec![defect("target_size", &small("40 × 9"), 3)]);
        let same = against(&then, &now);
        assert!(same.verdict().is_ok(), "{same:?}");
        assert!(same.other_steps.is_none(), "{same:?}");
        let [spread] = same.spread_defects.as_slice() else {
            panic!("one kind on more elements: {same:?}");
        };
        assert_eq!((spread.then, spread.kind.elements), (1, 3));
        assert_eq!(same.unseen_defects, [then.exploration.defects[1].clone()]);

        let now = checked(
            &["saves", "opens"],
            vec![defect("no_keyboard", "this button takes no focus", 1)],
        );
        let worse = against(&then, &now);
        assert_eq!(worse.new_failures, ["opens: it does not hold"]);
        assert!(worse.unseen_failures.is_empty(), "{worse:?}");
        assert_eq!(worse.new_defects, now.exploration.defects);
        let said = worse.verdict().expect_err("two new things").to_string();
        assert!(
            said.contains("1 new failure and 1 new kind of defect"),
            "{said}"
        );
    }

    /// A way that keeps memory is new where the earlier check saw it keep nothing. One that check did not go,
    /// or could not tell of, may have kept as much then and fails nothing.
    #[test]
    fn a_way_is_a_new_leak_only_where_it_kept_nothing() {
        let gone = |ways: &[(&str, &str)]| {
            let mut checked = checked(&[], Vec::new());
            let ways = ways.iter().map(|(key, growth)| {
                json!({
                    "way": [], "round": [{ "act": { "press": key } }], "heap": [1, 2],
                    "growth": { "kind": growth, "bytes_per_round": 10_240 },
                })
            });
            let ways: Value = ways.collect();
            checked.exploration.repeated = serde_json::from_value(ways).expect("ways");
            checked
        };
        // One round gone from two screens kept something from the one all along: which of them it is now is not told.
        let then = gone(&[
            ("a", "settled"),
            ("b", "unsettled"),
            ("c", "settled"),
            ("c", "steady"),
        ]);
        let now = gone(&[
            ("a", "steady"),
            ("b", "steady"),
            ("c", "steady"),
            ("d", "steady"),
        ]);
        let told = against(&then, &now);
        assert_eq!(told.new_leaks, ["about 10.0 KiB stay each time: press a"]);
        let said = told.verdict().expect_err("one is new").to_string();
        assert!(said.contains("1 new way that keeps memory"), "{said}");
        let shown = told.to_string();
        assert!(
            shown.contains("keeps memory since: about 10.0 KiB"),
            "{shown}"
        );
        assert!(!shown.contains("no new failure"), "{shown}");
        assert_eq!(
            told.uncompared_leaks,
            ["b", "c", "d"].map(|key| format!("about 10.0 KiB stay each time: press {key}"))
        );
        assert!(
            shown.contains("keeps memory, and may have at the earlier check: about 10.0 KiB"),
            "{shown}"
        );
        let blind = against(&then, &gone(&[("a", "unsettled")])).to_string();
        assert!(blind.contains("memory not compared"), "{blind}");
        assert!(!shown.contains("memory not compared"), "{shown}");
        for same in [&then, &now] {
            assert!(against(same, same).verdict().is_ok());
        }
    }

    /// A rule that one of the two checks never ran says nothing of what is new: neither that a defect
    /// is, nor that one was mended.
    #[test]
    fn a_rule_one_check_never_ran_is_not_compared() {
        let contrast = || vec![defect("text_contrast", "this text is too pale", 1)];
        let never_ran = |mut checked: Checked, audits: u32| {
            let skipped =
                json!({ "rule": "text_contrast", "audits": audits, "reason": "no frame" });
            let skipped = json!({ "answered": 4, "unanswered": 0, "not_checked": [skipped] });
            checked.exploration.audits = self::audits(skipped);
            checked
        };
        let blind = never_ran(checked(&[], Vec::new()), 4);
        for (then, now) in [
            (&blind, &checked(&[], contrast())),
            (&checked(&[], contrast()), &blind),
        ] {
            let told = against(then, now);
            assert!(told.new_defects.is_empty(), "{told:?}");
            assert!(told.unseen_defects.is_empty(), "{told:?}");
            assert!(told.uncompared_rules.contains("text_contrast"), "{told:?}");
        }
        let told = against(&checked(&[], Vec::new()), &blind).to_string();
        assert!(told.contains("never ran it: text_contrast"), "{told}");
        assert!(told.ends_with("among those compared\n"), "{told}");
        // In one audit of the four it did run, and found nothing.
        let once = never_ran(checked(&[], Vec::new()), 3);
        let told = against(&once, &checked(&[], contrast()));
        assert_eq!(told.new_defects.len(), 1, "{told:?}");
        // A rule skipped for some text of every audit found this one all the same.
        let partly = never_ran(checked(&[], contrast()), 4);
        let told = against(&partly, &checked(&[], Vec::new()));
        assert_eq!(told.unseen_defects.len(), 1, "{told:?}");
    }

    /// What broke with larger text alone and now breaks as it is, is new; the reverse is not. Where a check
    /// looked at no screen with it, or never ran a rule there, that alone is not compared.
    #[test]
    fn a_defect_of_larger_text_is_another_than_one_without() {
        let cut = || defect("text_cut", "the text needs 9 px more", 1);
        let as_it_is = checked(&[], vec![cut()]);
        let with_larger = checked(&[], vec![larger(cut())]);
        let worse = against(&with_larger, &as_it_is);
        assert_eq!(worse.new_defects, [cut()]);
        assert!(worse.unseen_defects.is_empty(), "{worse:?}");
        let better = against(&as_it_is, &with_larger);
        assert!(better.new_defects.is_empty(), "{better:?}");
        assert_eq!(better.unseen_defects, [cut()]);

        let mut small_only = checked(&[], Vec::new());
        small_only.exploration.audits_at_larger_text.answered = 0;
        let told = against(&small_only, &with_larger);
        assert!(told.verdict().is_ok(), "{told:?}");
        let told = told.to_string();
        let why =
            "what larger text breaks is not compared: the earlier check audited no screen with it";
        assert!(told.contains(why), "{told}");
        assert!(told.ends_with("among those compared\n"), "{told}");

        let mut unread = checked(&[], Vec::new());
        unread.exploration.audits_at_larger_text = audits(json!({
            "answered": 2, "unanswered": 0,
            "not_checked": [{ "rule": "text_cut", "audits": 2, "reason": "no text" }],
        }));
        assert_eq!(against(&unread, &with_larger).new_defects, []);
        let told = against(&unread, &as_it_is);
        assert_eq!(told.new_defects.len(), 1, "{told:?}");
        let rules: Vec<_> = told.uncompared_rules.iter().map(String::as_str).collect();
        assert_eq!(rules, ["text_cut with larger text"]);
    }

    /// Where a check audited no screen nothing is told of the defects, and where the earlier one may
    /// have missed something that is new, or this one ended early, a reader is told so.
    #[test]
    fn what_a_check_may_have_missed_is_said() {
        let clean = checked(&[], Vec::new());
        let mut blind = checked(&[], Vec::new());
        blind.exploration.audits.answered = 0;
        let pale = checked(
            &[],
            vec![defect("text_contrast", "this text is too pale", 1)],
        );
        for (then, now, which) in [
            (&blind, &pale, "the earlier check audited no screen"),
            (&pale, &blind, "this check audited no screen"),
            (&blind, &blind, "neither check audited a screen"),
        ] {
            let told = against(then, now);
            assert!(told.new_defects.is_empty() && told.unseen_defects.is_empty());
            let told = told.to_string();
            assert!(told.contains(which), "{told}");
            assert!(told.ends_with("  no new failure\n"), "{told}");
        }

        let mut many = checked(&["one", "two", "three"], Vec::new());
        many.exploration.audits_at_larger_text.truncated = 9;
        let told = against(&many, &checked(&["four"], Vec::new())).to_string();
        assert!(
            told.contains("may have stopped at its 3 failures"),
            "{told}"
        );
        assert!(told.contains("left 9 findings unread"), "{told}");
        let told = against(&many, &clean).to_string();
        assert!(!told.contains("what is new may be old"), "{told}");

        let mut early = checked(&[], Vec::new());
        early.exploration.cut_short = Some("the app is gone".to_owned());
        let told = against(&clean, &early);
        let why = told.verdict().expect_err("it saw too little").to_string();
        assert!(why.contains("the app is gone"), "{why}");
        let told = told.to_string();
        assert!(!told.contains("no new"), "{told}");
        assert!(told.contains("ended early, and may have missed"), "{told}");
    }

    /// What a person reads of the comparison.
    #[test]
    fn the_comparison_names_what_is_new_and_what_was_not_seen() {
        let then = checked(
            &["saves"],
            vec![defect("unnamed", "this button has no name", 1)],
        );
        let now = checked(
            &["opens"],
            vec![defect("unnamed", "this button has no name", 2)],
        );
        let mut told = against(&then, &now);
        told.late_a_second_ms = Some([0.25, 12.0]);
        told.other_steps = Some("flui check --seed 7".to_owned());
        let wanted = "
SINCE THE EARLIER CHECK, WHICH SCORED 60
  it chose its steps otherwise: flui check --seed 7
  frames ran 12.0 ms late a second, 0.2 ms then
  new failure: opens: it does not hold
  on more elements: unnamed: this button has no name (2 elements at once, 1 then)
  failure not seen this time: saves: it does not hold
";
        assert_eq!(told.to_string(), wanted);
        let nothing = against(&then, &then).to_string();
        assert!(
            nothing.contains("no new failure and no new kind of defect"),
            "{nothing}"
        );
    }

    /// A report is kept whole in place of an older one and read back; what is no report, or one of
    /// another application, is refused, and so is a file that could not be kept.
    #[test]
    fn a_report_is_kept_and_read_back() {
        let dir = tempfile::tempdir().expect("a directory");
        let file = dir.path().join("check.json");
        let unread = Earlier::read(&file).expect_err("no file yet").to_string();
        assert!(unread.contains("check.json"), "{unread}");
        std::fs::write(&file, "{\"app\": \"shop\"}").expect("no report");
        let unread = Earlier::read(&file).expect_err("no report").to_string();
        assert!(unread.contains("is not a report"), "{unread}");

        let then = checked(&["saves"], Vec::new());
        let report = json!({
            "package": "shop", "app": "shop", "repeat": "flui check", "score": { "total": 60 },
            "frames": then.frames, "exploration": then.exploration,
        });
        let keep = Keep::into(&file, None).expect("a file to keep it in");
        keep.write(&report, &then.exploration).expect("it is kept");
        let read = Earlier::read(&file).expect("the report");
        assert_eq!(read.score.total, 60);
        assert!(read.check_same_app("shop", "shop").is_ok());
        assert!(read.check_same_app("shop", "counter").is_err());
        assert!(read.check_same_app("market", "shop").is_err());

        let mut early = checked(&[], Vec::new()).exploration;
        early.cut_short = Some("the app is gone".to_owned());
        let unkept = keep
            .write(&report, &early)
            .expect_err("cut short")
            .to_string();
        assert!(unkept.contains("the app is gone"), "{unkept}");
        assert_eq!(
            Earlier::read(&file).expect("the report before").score.total,
            60
        );
        let same = Keep::into(&file, Some(&dir.path().join("./check.json")));
        assert!(same.is_err(), "the report it is compared with");
        assert!(Keep::into(&file, Some(&dir.path().join("other.json"))).is_ok());

        assert!(Keep::into(dir.path(), None).is_err(), "a directory");
        assert!(Keep::into(&dir.path().join("no/check.json"), None).is_err());
    }
}
