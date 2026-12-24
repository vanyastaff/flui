//! Codegen: the Rust test a trace replays as, written by [`codegen()`].

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::time::Duration;

use flui_protocol::act::EffectKind;
use flui_protocol::arguments::{ArgumentValue, ArgumentValues};
use flui_protocol::input::{Direction, InputPath, InputPolicy, TypeMode};
use flui_protocol::locator::{Locator, Pick, StateFilter, TextMatch};
use flui_protocol::method::{self, Leaves, Method as _};
use flui_protocol::tree::WindowId;
use flui_protocol::verdict::Verdict;
use flui_protocol::version::{PROTOCOL_VERSION, ProtocolVersion};
use flui_protocol::wait::{Condition, Expectation, WaitEnd};
use flui_protocol::wire::{ActionName, Checked};
use serde_json::Value;

use super::format::Privacy;
use super::handles::{HeldAs, Hold, WireSchema};
use super::reader::Trace;
use super::redact::holds_redaction;
use super::step::Step;
use crate::error::{Error, Result};

/// What a generated test is called and how it starts its app.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub struct CodegenOptions {
    test_name: String,
    launch: String,
}

impl CodegenOptions {
    /// A test named `test_name` that launches its app with the Rust expression `launch`, a
    /// [`Launch`](crate::Launch) (`Launch::headless(app)`, `Launch::cargo_example("gallery")`).
    pub fn new(test_name: impl Into<String>, launch: impl Into<String>) -> Self {
        Self {
            test_name: test_name.into(),
            launch: launch.into(),
        }
    }
}

/// The Rust test `trace` replays as (ADR-0241 §7): the commands that acted, written against the
/// driver's API, and the checks that held, written as assertions.
///
/// - A gesture on a locator becomes `driver.main_window()?.locate(…).tap()?`, the gesture's own
///   arguments (text, keys) as written, when the locator's criteria have builders: required
///   states and two of the criteria a locator starts from have none.
/// - An element named by its handle becomes the locator the trace holds beside it (ADR-0497 §3), looked
///   for in the main window, so what was done by handles is written as if by locators.
/// - A wait becomes the [`expect`](crate::expect()) assertion that sends it. One no assertion sends
///   (`wait.settled`, `wait.frames`, another condition) and `audit.accessibility` are sent as
///   recorded, and the test asserts that they held.
/// - Any other command that does not repeat (ADR-0421 §4: an act, the start or the stop of a
///   recording, a span or a subscription) is sent as recorded, through `Driver::call_value`, its
///   strings as Rust literals and without the reading of the tree it was asked for with (`snapshot`);
///   the file's header then says it needs `serde_json`. A stop names the
///   recording or the subscription the test's own start answered.
/// - Any other command that repeats (it changes nothing in the app and passes or sets its hold,
///   as a read and a build status do) is left out: the test reads what it asserts.
/// - A command whose recorded parameters its row no longer reads (a trace of an older protocol)
///   is left out when its row leaves nothing, checks nothing and does not change the app; any
///   other is written as a gesture when it is one.
///
/// A command that cannot be written, or that did not do in the trace what the test would claim,
/// is a `// not generated:` line where it was sent, with why, and the file's header counts them:
///
/// - one that failed, that the app answered it did not do, that the trace holds no answer to, or a
///   check that did not hold; the line quotes the statement it would be, when that is one line;
/// - one whose text the trace redacted, typed or in the name of the element it acts on;
/// - one that names an element by a handle the trace holds no locator for, acts in a window other
///   than the main one, or stops what the test does not start: these names are the run's, and the
///   test's run mints its own;
/// - one not in the protocol's method table yet (a pixel check), and a session's start or end. A
///   replay skips the same two and lists them.
///
/// The test sends its input to the app itself unless a recorded command asks for the operating
/// system's. The header says how many commands went through it in the trace without the test asking
/// for it, how many prefer it, which go to the app itself with no lane, and how many require it, for
/// which the test needs a lane. It also says when the trace is of a protocol this one broke with,
/// since a command may mean something else now.
///
/// Locators are never resolved to coordinates or handles, so the test finds the elements again.
/// Nothing a trace holds reaches the test but inside a literal or, escaped, inside a comment, so a
/// trace from elsewhere writes no code of its own.
///
/// # Errors
///
/// [`Error::InvalidArgument`] for a test name that is not a Rust identifier, or is `expect` or
/// `Ok`, which the test calls.
pub fn codegen(trace: &Trace, options: &CodegenOptions) -> Result<String> {
    checked_name(&options.test_name)?;
    let steps = trace.steps();
    let first_listed = || steps.iter().find_map(listed_main_window);
    let mut run = Run {
        schema: WireSchema::of_the_protocol(),
        redacted: trace.header().privacy == Privacy::Redact,
        main: trace
            .header()
            .window
            .and_then(|window| window.id)
            .or_else(first_listed),
        started: BTreeMap::new(),
    };
    let mut body: Vec<String> = Vec::new();
    // The starts whose answer no variable holds yet, each with its line: one gets a variable when
    // a stop names it, so the test holds no answer it does not use.
    let mut unnamed: BTreeMap<HeldAs, usize> = BTreeMap::new();
    let mut uses = Uses::of_a_test(options);
    let (mut drives, mut not_generated) = (false, 0);
    let (mut through_os, mut need_lane, mut prefer_os) = (0, 0, 0);
    for step in &steps {
        if let Some(main) = listed_main_window(step) {
            run.main = Some(main);
        }
        match run.statement(step) {
            Statement::LeftOut => {}
            Statement::Code(code) => {
                drives = true;
                match asked_for_os(&step.command.params) {
                    Some(true) => need_lane += 1,
                    Some(false) => prefer_os += 1,
                    None if went_through_os(step) => through_os += 1,
                    None => {}
                }
                body.extend(code.lines);
                uses.join(code.uses);
                if let Some(held) = code.starts {
                    unnamed.insert(held, body.len() - 1);
                }
                if let Some((held, variable)) = code.stops
                    && let Some(line) = unnamed.remove(&held)
                {
                    body[line] = format!("let {variable} = {}", body[line]);
                }
            }
            Statement::NotGenerated { reason, would_be } => {
                not_generated += 1;
                let mut line = format!(
                    "// not generated: {} (seq {}): {reason}",
                    in_comment(&step.command.method),
                    step.command.seq
                );
                if let Some(code) = would_be {
                    let _ = write!(line, "; it would be `{}`", code.lines.join(" "));
                }
                body.push(line);
            }
        }
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "//! Generated by `flui_driver::trace::codegen` from a trace of {}: edit freely.",
        in_comment(trace.header().target.app.as_deref().unwrap_or("the app"))
    );
    if uses.serde_json {
        out.push_str(
            "//! It sends some commands as recorded, so it needs `serde_json` as a \
             dev-dependency.\n",
        );
    }
    if not_generated > 0 {
        let _ = writeln!(
            out,
            "//! Not generated: {not_generated} command(s), each marked `// not generated:` where it \
             was sent; the test does not do what they did."
        );
    }
    if through_os > 0 {
        let _ = writeln!(
            out,
            "//! {through_os} of its command(s) went through the operating system's input in the \
             trace, which the test does not ask for: with no lane it sends them to the app itself."
        );
    }
    if prefer_os > 0 {
        let _ = writeln!(
            out,
            "//! {prefer_os} of its command(s) prefer the operating system's input, as the trace's did: \
             with no lane they go to the app itself, so attach one with `Driver::with_lane` to send \
             them there."
        );
    }
    if need_lane > 0 {
        let _ = writeln!(
            out,
            "//! {need_lane} of its command(s) require the operating system's input, as the \
             trace's did, so the test needs a lane: attach one with `Driver::with_lane`."
        );
    }
    let recorded_at = &trace.header().protocol;
    let same_meanings = recorded_at
        .parse::<ProtocolVersion>()
        .is_ok_and(|recorded_at| PROTOCOL_VERSION.serves(recorded_at));
    if !same_meanings {
        let _ = writeln!(
            out,
            "//! The trace was recorded at protocol {}, and a command can mean something else at \
             {PROTOCOL_VERSION} (`flui_driver::protocol::version::BREAKING`): read the test before \
             trusting it.",
            in_comment(recorded_at)
        );
    }
    if !trace.is_complete() {
        out.push_str(
            "//! The trace was cut short before its end, so the test holds only what came \
             before.\n",
        );
    }
    write_test(&mut out, options, uses, drives, &body, DONE);
    Ok(out)
}

/// Whether a test can be named `name`: a Rust identifier other than `expect` and `Ok`, which the test calls.
#[must_use]
pub fn is_test_name(name: &str) -> bool {
    is_identifier(name) && !SHADOWED.contains(&name)
}

/// Refuse a test name no function of the test's file can have.
fn checked_name(name: &str) -> Result<()> {
    if is_test_name(name) {
        return Ok(());
    }
    Err(Error::invalid_argument(format!(
        "a test's name is a Rust identifier other than `expect` and `Ok`, which the test calls, not \
         `{name}`"
    )))
}

/// Write what the test `options` names imports, and the test: its app launched, then `body`. The
/// session is mutable when the body `drives` it. The test answers `end`.
fn write_test(
    out: &mut String,
    options: &CodegenOptions,
    uses: Uses,
    drives: bool,
    body: &[String],
    end: &str,
) {
    let names: Vec<&str> = uses.names.into_iter().collect();
    let _ = match names.as_slice() {
        [only] => writeln!(out, "\nuse flui_driver::{only};"),
        names => writeln!(out, "\nuse flui_driver::{{{}}};", names.join(", ")),
    };
    let driver = if drives { "mut driver" } else { "_driver" };
    let _ = write!(
        out,
        "\n#[test]\nfn {}() -> flui_driver::Result<()> {{\n    let {driver} = Driver::launch({})?;\n",
        options.test_name, options.launch
    );
    for line in body {
        let _ = writeln!(out, "    {line}");
    }
    let _ = writeln!(out, "    {end}\n}}");
}

/// The window a generated test does its gestures in, by the session's method that answers it.
const MAIN: &str = "main_window";
const TOP: &str = "top_window";

/// What a generated test that came to its end answers.
const DONE: &str = "Ok(())";

/// A line of a test that [`test_of_lines`] writes.
pub(crate) enum TestLine {
    /// A gesture: its method, and its parameters with a locator for its target.
    Gesture(&'static str, Value),
    /// As [`Self::Gesture`], of one that may find nothing to be done on: it is given this long, and what it
    /// comes to is passed over.
    Attempt(&'static str, Value, Duration),
    /// As [`Self::Gesture`], and what it comes to is kept under this name.
    Kept(&'static str, &'static str, Value),
    /// Rust, as it stands.
    Statement(String),
}

/// The Rust test of `lines`, each gesture in the window opened last; `about`, in a comment at its head,
/// says what it is of. A gesture the driver's API has no call for is sent as the protocol writes it. The
/// test answers `end`.
///
/// # Errors
///
/// As [`codegen`].
pub(crate) fn test_of_lines(
    about: &str,
    lines: impl IntoIterator<Item = TestLine>,
    end: &str,
    options: &CodegenOptions,
) -> Result<String> {
    checked_name(&options.test_name)?;
    let mut uses = Uses::of_a_test(options);
    let mut depth = 0;
    let mut body = Vec::new();
    for line in lines {
        let line = match line {
            TestLine::Statement(statement) => statement,
            TestLine::Gesture(method, params) => sent(method, &params, None, &mut uses),
            TestLine::Kept(name, method, params) => {
                let line = sent(method, &params, None, &mut uses);
                format!("let {name} = {};", line.trim_end_matches("?;"))
            }
            TestLine::Attempt(method, params, within) => {
                let line = sent(method, &params, Some(within), &mut uses);
                format!("let _ = {};", line.trim_end_matches("?;"))
            }
        };
        if line.starts_with('}') {
            depth -= 1;
        }
        body.push(format!("{}{line}", "    ".repeat(depth)));
        if line.ends_with('{') {
            depth += 1;
        }
    }
    let mut out = format!("//! {}\n", in_comment(about));
    write_test(&mut out, options, uses, true, &body, end);
    Ok(out)
}

/// The gesture of a test's line, its element waited for as long as `within` says.
fn sent(method: &str, params: &Value, within: Option<Duration>, uses: &mut Uses) -> String {
    gesture(method, params, TOP, within, uses).unwrap_or_else(|| {
        let params = json_code(params, String::new(), &BTreeMap::new());
        format!("driver.call_value({method:?}, serde_json::json!({params}))?;")
    })
}

/// The functions the test calls by their bare names, which a test of the name would hide.
const SHADOWED: &[&str] = &["Ok", "expect"];

/// The words of Rust's grammar that no function is named: its keywords in edition 2024, strict and
/// reserved.
const KEYWORDS: &[&str] = &[
    "Self", "abstract", "as", "async", "await", "become", "box", "break", "const", "continue",
    "crate", "do", "dyn", "else", "enum", "extern", "false", "final", "fn", "for", "gen", "if",
    "impl", "in", "let", "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub",
    "ref", "return", "self", "static", "struct", "super", "trait", "true", "try", "type", "typeof",
    "unsafe", "unsized", "use", "virtual", "where", "while", "yield",
];

/// Whether a function can be named `name`, written in ASCII.
fn is_identifier(name: &str) -> bool {
    name.chars()
        .next()
        .is_some_and(|c| c == '_' || c.is_ascii_alphabetic())
        && name.chars().all(|c| c == '_' || c.is_ascii_alphanumeric())
        && name != "_"
        && !KEYWORDS.contains(&name)
}

/// `text` of the trace as part of a one-line comment: what would end the line, or show a reader
/// another order than the compiler reads (a control character, a bidirectional mark), escaped.
fn in_comment(text: &str) -> String {
    text.chars().fold(String::new(), |mut line, c| {
        if matches!(c, '"' | '\'' | '\\') {
            line.push(c);
        } else {
            line.extend(c.escape_debug());
        }
        line
    })
}

/// What a command becomes in the test.
enum Statement {
    /// Nothing: a call that repeats (ADR-0421 §4) and checks nothing changes nothing in the app and
    /// passes or sets its hold, and the test reads what it asserts; so is a recorded read whose
    /// parameters this protocol no longer reads.
    LeftOut,
    /// A statement.
    Code(Code),
    /// A marked line: why it is not code, and the statement it would be, when there is one the
    /// trace says did not do what it would claim.
    NotGenerated {
        reason: Cow<'static, str>,
        would_be: Option<Code>,
    },
}

/// Lines of the test, what they use and what they leave held.
#[derive(Default)]
struct Code {
    lines: Vec<String>,
    uses: Uses,
    /// What the last line starts.
    starts: Option<HeldAs>,
    /// What the last line stops by the number a start answered, and the variable it reads the
    /// number from.
    stops: Option<(HeldAs, String)>,
}

/// What the test imports.
#[derive(Default)]
struct Uses {
    /// The items of `flui_driver`.
    names: BTreeSet<&'static str>,
    /// `serde_json`, by its path.
    serde_json: bool,
}

impl Uses {
    /// What every test uses: the session and what `options` launch its app with.
    fn of_a_test(options: &CodegenOptions) -> Self {
        let mut uses = Self::default();
        uses.name("Driver");
        if options.launch.contains("Launch::") {
            uses.name("Launch");
        }
        uses
    }

    fn name(&mut self, name: &'static str) {
        self.names.insert(name);
    }

    fn join(&mut self, other: Self) {
        self.names.extend(other.names);
        self.serde_json |= other.serde_json;
    }
}

/// The recorded run, as far as its commands are written from it.
struct Run {
    schema: &'static WireSchema,
    /// Its text is redacted.
    redacted: bool,
    /// The main window's handle: the first of the last list of windows the app answered, or of
    /// the first one to come when neither a list nor the trace's header named one yet.
    main: Option<WindowId>,
    /// What the test starts, by the command that did.
    started: BTreeMap<HeldAs, u64>,
}

impl Run {
    /// The statement `step` becomes.
    fn statement(&mut self, step: &Step<'_>) -> Statement {
        let command = step.command;
        let marked = |reason: &'static str| Statement::NotGenerated {
            reason: reason.into(),
            would_be: None,
        };
        let Some(row) = method::find(&command.method) else {
            // The pixel commands until their rows join the method table with the front ends: a
            // replay lists them as skipped for the same reason, and the test says where they were.
            return marked("not a method of the protocol's table yet, which a replay skips too");
        };
        // A handle is the run's: the element is named by the locator the trace holds for it, in the
        // window of its handle, which has to be the main one (`written`).
        let mut params = command.with_locators(|_, _| true);
        // A reading of the tree after an act is the caller's: the act is the same without it.
        if params.get("snapshot").is_some()
            && let Some(fields) = params.to_mut().as_object_mut()
        {
            fields.remove("snapshot");
        }
        let repeats = crate::connection::parsed_call_repeats(row.name, &params);
        // A check repeats, and it is what the test asserts.
        let check = Check::of(row.name);
        if repeats == Some(true) && check.is_none() {
            return Statement::LeftOut;
        }
        if crate::compose::begins_or_ends_session(row.name) {
            return marked("it begins or ends a session, which the test holds");
        }
        // A row that leaves nothing and does not change the app is a read, whatever the
        // parameters were.
        if repeats.is_none()
            && check.is_none()
            && row.leaves == Leaves::Nothing
            && !row.effect.changes_app()
        {
            return Statement::LeftOut;
        }
        // Whether `call_value` may send the recorded parameters: a row that no longer reads them
        // would refuse them at that line instead of doing what the trace did.
        let written = self.written(row.name, &params, repeats.is_some(), check);
        match (shortfall(step, check), written) {
            (None, Ok(mut code)) => {
                code.starts = started_by(row.name, step);
                if let Some(held) = &code.starts {
                    self.started.insert(held.clone(), command.seq);
                }
                Statement::Code(code)
            }
            (None, Err(reason)) => marked(reason),
            (Some(reason), written) => Statement::NotGenerated {
                reason,
                // One line, or the comment does not hold it.
                would_be: written.ok().filter(|code| code.lines.len() == 1),
            },
        }
    }

    /// The statement that sends `method` with `params`, as recorded only when `sendable`, and
    /// asserts what `check` says of its answer; or why there is none.
    fn written(
        &self,
        method: &str,
        params: &Value,
        sendable: bool,
        check: Option<Check>,
    ) -> std::result::Result<Code, &'static str> {
        if self.redacted && holds_redaction(params) {
            return Err(
                "its text was redacted, so the trace does not hold it; record with \
                 `keep_text` to generate it",
            );
        }
        let handles = self.schema.handles(method, false, params);
        let own = |position: &String| {
            let handle = params.pointer(position).and_then(Value::as_str);
            let window = handle.and_then(|handle| handle.parse::<WindowId>().ok());
            window.is_some() && window == self.main
        };
        if !handles.iter().all(own) {
            return Err(
                "it names an element or a window by the recorded run's handle, which another run \
                 mints anew",
            );
        }
        let mut code = Code::default();
        if let Some(line) = gesture(method, params, MAIN, None, &mut code.uses) {
            code.lines.push(line);
            return Ok(code);
        }
        code = Code::default();
        if method == method::WaitUntil::NAME
            && let Some(line) = expectation(params, &mut code.uses)
        {
            code.lines.push(line);
            return Ok(code);
        }
        if !sendable {
            return Err(
                "its recorded parameters are not this protocol's, so it cannot be sent as recorded",
            );
        }
        if json_steps(params) > MAX_JSON_STEPS {
            return Err("its parameters are nested deeper or wider than `serde_json::json!` takes");
        }
        code = Code::default();
        code.uses.serde_json = true;
        // The run's own names in the parameters, by what the test has for each.
        let mut names: BTreeMap<String, String> = handles
            .into_iter()
            .map(|position| (position, "window".to_owned()))
            .collect();
        if !names.is_empty() {
            code.lines
                .push("let window = driver.main_window()?.id();".to_owned());
        }
        if let Some(hold) = Hold::stopped_by(method) {
            let held = hold.stopped(params);
            let Some((held, seq)) = held.and_then(|held| {
                let seq = *self.started.get(&held)?;
                Some((held, seq))
            }) else {
                return Err(
                    "it stops a recording, a subscription or a perf span the test does not start",
                );
            };
            if let Some(field) = hold.number {
                let variable = format!("{field}_{seq}");
                names.insert(format!("/{field}"), format!("{variable}[{field:?}]"));
                code.stops = Some((held, variable));
            }
        }
        let params = json_code(params, String::new(), &names);
        let call = format!("driver.call_value({method:?}, serde_json::json!({params}))?;");
        if let Some(Check { field, held }) = check {
            code.lines.push(format!("let answer = {call}"));
            code.lines.push(format!(
                "assert_eq!(answer[{field:?}], {held:?}, \"{{answer}}\");"
            ));
        } else if may_be_declined(method) {
            code.lines.push(format!("let answer = {call}"));
            code.lines.push(format!(
                "assert_ne!(answer[\"effect\"][\"kind\"], {:?}, \"{{answer}}\");",
                EffectKind::Declined.name()
            ));
        } else {
            code.lines.push(call);
        }
        Ok(code)
    }
}

/// Whether `method` is an act on an element, which the app may be asked for by the element's own action and
/// answer that it did not do.
fn may_be_declined(method: &str) -> bool {
    method::find(method).is_some_and(|row| row.group() == "element" && row.effect.changes_app())
}

/// How a call that repeats says in its answer whether something held, which is what the test
/// asserts of it.
#[derive(Debug, Clone, Copy)]
struct Check {
    /// The answer's field.
    field: &'static str,
    /// What it says when it held.
    held: &'static str,
}

impl Check {
    fn of(method: &str) -> Option<Self> {
        let waits = [
            method::WaitUntil::NAME,
            method::WaitSettled::NAME,
            method::WaitFrames::NAME,
        ];
        if waits.contains(&method) {
            Some(Self {
                field: "end",
                held: WaitEnd::Satisfied.name(),
            })
        } else if method == method::AuditAccessibility::NAME {
            Some(Self {
                field: "verdict",
                held: Verdict::Pass.name(),
            })
        } else {
            None
        }
    }
}

/// Whether `step` says it sent its input through the operating system.
fn went_through_os(step: &Step<'_>) -> bool {
    let answer = step.result.and_then(|result| result.ok.as_ref());
    answer.and_then(|ok| ok.get("via")).and_then(Value::as_str) == Some(InputPath::Os.name())
}

/// Whether `params` ask for the operating system's input, and if so, whether they take no other.
fn asked_for_os(params: &Value) -> Option<bool> {
    let policy = serde_json::from_value::<InputPolicy>(params.get("via")?.clone()).ok()?;
    (policy.prefer == InputPath::Os).then_some(policy.require)
}

/// What `step`, a call to `method`, left held.
fn started_by(method: &str, step: &Step<'_>) -> Option<HeldAs> {
    Hold::started_by(method)?.started(&step.command.params, step.result?.ok.as_ref()?)
}

/// Why `step` did not do in the trace what its statement would claim, if it did not: it was not
/// answered, it failed, the app did not do it, or what it checked did not hold.
fn shortfall(step: &Step<'_>, check: Option<Check>) -> Option<Cow<'static, str>> {
    let Some(result) = step.result else {
        return Some("the trace holds no answer to it".into());
    };
    if let Some(error) = &result.error {
        return Some(match error.code {
            Some(code) => format!("it failed in the trace with `{code}`").into(),
            None => "it failed in the trace".into(),
        });
    }
    let kind = result.ok.as_ref().and_then(|ok| ok.pointer("/effect/kind"));
    if kind.and_then(Value::as_str) == Some(EffectKind::Declined.name()) {
        return Some("the app was asked in the trace and did not do it".into());
    }
    let Check { field, held } = check?;
    let said = result.ok.as_ref().and_then(|ok| ok.get(field));
    let Some(said) = said.and_then(Value::as_str) else {
        return Some(format!("its answer in the trace has no `{field}`").into());
    };
    (said != held).then(|| {
        format!(
            "its `{field}` was `{}` in the trace, not `{held}`",
            in_comment(said)
        )
        .into()
    })
}

/// The main window's handle, when `step` is a list of the windows the app answered.
fn listed_main_window(step: &Step<'_>) -> Option<WindowId> {
    if step.command.method != method::WindowList::NAME {
        return None;
    }
    let windows = step.result?.ok.as_ref()?.get("windows")?;
    windows.get(0)?.as_str()?.parse().ok()
}

/// The longest list written inside a `serde_json::json!`: the macro takes a list one item at a
/// time, each a step deeper, and rustc stops it at 128, which a recorded drag is longer than.
const JSON_LIST: usize = 16;

/// The deepest [`json_steps`] written: rustc's 128, less a margin for what stands around it.
const MAX_JSON_STEPS: usize = 100;

/// How deep `serde_json::json!` recurses to take `value` as [`json_code`] writes it: three steps
/// a field, two an item, and what stands in it from there.
fn json_steps(value: &Value) -> usize {
    match value {
        Value::Object(fields) => fields
            .values()
            .enumerate()
            .map(|(index, field)| 3 * (index + 1) + json_steps(field))
            .max()
            .unwrap_or(0)
            .saturating_add(2),
        Value::Array(items) => {
            let own = if items.len() > JSON_LIST {
                4
            } else {
                2 * (items.len() + 1)
            };
            own + items.iter().map(json_steps).max().unwrap_or(0)
        }
        _ => 1,
    }
}

/// `value`, at the JSON pointer `at` of a command's parameters, in `serde_json::json!`'s syntax:
/// each string a Rust literal (control characters escaped as Rust spells them, which JSON's
/// `\u0001` is not), each number of a type that holds it, a list past [`JSON_LIST`] a `vec!`, and
/// what stands at one of `names`, a name of the recorded run, the test's own in its place.
fn json_code(value: &Value, at: String, names: &BTreeMap<String, String>) -> String {
    if let Some(name) = names.get(&at) {
        return name.clone();
    }
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => {
            // An integer with no suffix is an `i32`, and one past it does not compile.
            let fits = |n: i64| i32::try_from(n).is_ok();
            match (number.as_i64(), number.as_u64()) {
                (Some(signed), _) if fits(signed) => signed.to_string(),
                (Some(signed), _) => format!("{signed}_i64"),
                (None, Some(unsigned)) => format!("{unsigned}_u64"),
                (None, None) => number.to_string(),
            }
        }
        Value::String(text) => format!("{text:?}"),
        Value::Array(items) => {
            let long = items.len() > JSON_LIST;
            let items: Vec<String> = items
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    let item = json_code(item, format!("{at}/{index}"), names);
                    if long {
                        format!("serde_json::json!({item})")
                    } else {
                        item
                    }
                })
                .collect();
            let list = if long { "vec!" } else { "" };
            format!("{list}[{}]", items.join(", "))
        }
        Value::Object(fields) => {
            let fields: Vec<String> = fields
                .iter()
                .map(|(key, value)| {
                    let at = format!("{at}/{}", key.replace('~', "~0").replace('/', "~1"));
                    format!("{key:?}: {}", json_code(value, at, names))
                })
                .collect();
            format!("{{{}}}", fields.join(", "))
        }
    }
}

/// The call that gives what is awaited `ms` milliseconds.
fn timeout_code(ms: u64) -> String {
    format!(".timeout(std::time::Duration::from_millis({ms}))")
}

/// A gesture on a locator, as the API writes it: its element is waited for as long as `within` says, or
/// else as the session does.
fn gesture(
    method: &str,
    params: &Value,
    window: &str,
    within: Option<Duration>,
    uses: &mut Uses,
) -> Option<String> {
    let fields = params.as_object()?;
    // One that asks for nothing is what the test's session does anyway.
    let via = fields.get("via").cloned().map(serde_json::from_value);
    let asks_for_a_path =
        via.is_some_and(|via| !via.is_ok_and(|via: InputPolicy| via == InputPolicy::default()));
    let only = |allowed: &[&str]| {
        fields
            .keys()
            .filter(|key| asks_for_a_path || *key != "via")
            .all(|key| key == "target" || allowed.contains(&key.as_str()))
    };
    let keys = || -> Option<String> {
        let keys = fields.get("keys")?.as_array()?;
        let keys: Option<Vec<String>> = keys
            .iter()
            .map(|key| key.as_str().map(|key| format!("{key:?}")))
            .collect();
        Some(format!("press_keys(&[{}])", keys?.join(", ")))
    };
    let Some(target) = fields.get("target") else {
        // To whatever holds the focus of the window, which the caller knows for `window`.
        return (method == method::ElementPressKeys::NAME && only(&["keys", "window"]))
            .then(keys)?
            .map(|call| format!("driver.{window}()?.{call}?;"));
    };
    let locator = locator_code(target.get("locator")?, uses)?;
    let call = match method {
        _ if method == method::ElementTap::NAME && only(&[]) => "tap()".to_owned(),
        _ if method == method::ElementDoubleTap::NAME && only(&[]) => "double_tap()".to_owned(),
        _ if method == method::ElementLongPress::NAME && only(&[]) => "long_press(None)".to_owned(),
        _ if method == method::ElementSwipe::NAME && only(&["direction"]) => {
            format!("swipe({})", direction(fields, uses)?)
        }
        _ if method == method::ElementFling::NAME && only(&["direction"]) => {
            format!("fling({})", direction(fields, uses)?)
        }
        _ if method == method::ElementDragTo::NAME && only(&["to"]) => {
            let to = locator_code(fields.get("to")?.get("locator")?, uses)?;
            format!("drag_to({to})")
        }
        _ if method == method::ElementScrollIntoView::NAME && only(&[]) => {
            "scroll_into_view()".to_owned()
        }
        _ if method == method::ElementPerformAction::NAME
            && only(&["action", "command", "arguments"])
            && let Some(call) = operation(fields, uses) =>
        {
            call
        }
        _ if method == method::ElementTypeText::NAME && only(&["text", "mode"]) => {
            let text = fields.get("text")?.as_str()?;
            let mode = fields.get("mode").cloned().map(serde_json::from_value);
            match mode.transpose().ok()?.unwrap_or_default() {
                TypeMode::Replace => format!("type_text({text:?})"),
                TypeMode::Insert => {
                    uses.name("TypeMode");
                    format!("type_text_with({text:?}, TypeMode::Insert)")
                }
                _ => return None,
            }
        }
        _ if method == method::ElementPressKeys::NAME && only(&["keys"]) => keys()?,
        _ => return None,
    };
    let timeout = within.map_or_default(|within| {
        timeout_code(u64::try_from(within.as_millis()).unwrap_or(u64::MAX))
    });
    Some(format!(
        "driver.{window}()?.locate({locator}){timeout}.{call}?;"
    ))
}

/// The command a call asks for, by its label and with the arguments it gives, or the action it gives some.
fn operation(fields: &serde_json::Map<String, Value>, uses: &mut Uses) -> Option<String> {
    let action: ActionName = serde_json::from_value(fields.get("action")?.clone()).ok()?;
    let label = match fields.get("command") {
        Some(label) => Some(label.as_str()?),
        None => None,
    };
    let arguments: ArgumentValues = match fields.get("arguments") {
        Some(given) => serde_json::from_value(given.clone()).ok()?,
        None => ArgumentValues::new(),
    };
    let mut given = String::new();
    for (name, value) in arguments.iter() {
        let _ = write!(given, ".with({name:?}, {})", argument(value));
    }
    match (action, label) {
        (ActionName::Command, Some(label)) if given.is_empty() => {
            Some(format!("command({label:?})"))
        }
        (ActionName::Command, Some(label)) => {
            uses.name("CommandCall");
            Some(format!("command(CommandCall::new({label:?}){given})"))
        }
        (_, None) if action != ActionName::Command => {
            uses.name("ActionName");
            uses.name("ArgumentValues");
            Some(format!(
                "semantics_action_with(ActionName::{action:?}, ArgumentValues::new(){given})"
            ))
        }
        _ => None,
    }
}

/// The value of an argument as an expression that becomes it.
fn argument(value: &ArgumentValue) -> String {
    match value {
        ArgumentValue::Flag(flag) => flag.to_string(),
        ArgumentValue::Number(number) => format!("{:?}", number.get()),
        ArgumentValue::Text(text) => format!("{text:?}"),
        ArgumentValue::Integer(whole) => {
            let whole = whole.get();
            // A literal without a suffix is an `i32`.
            let suffix = match (i32::try_from(whole), i64::try_from(whole)) {
                (Ok(_), _) => "",
                (_, Ok(_)) => "_i64",
                _ => "_u64",
            };
            format!("{whole}{suffix}")
        }
        ArgumentValue::Null => "flui_driver::protocol::arguments::ArgumentValue::Null".to_owned(),
    }
}

/// The direction of a stroke as its variant.
fn direction(fields: &serde_json::Map<String, Value>, uses: &mut Uses) -> Option<String> {
    let direction: Direction = serde_json::from_value(fields.get("direction")?.clone()).ok()?;
    uses.name("Direction");
    Some(format!("Direction::{direction:?}"))
}

/// A wait as the `expect` assertion that sends it; none when no assertion does.
fn expectation(params: &Value, uses: &mut Uses) -> Option<String> {
    let fields = params.as_object()?;
    let allowed = ["window", "condition", "timeout_ms"];
    if !fields.keys().all(|key| allowed.contains(&key.as_str())) {
        return None;
    }
    let condition = fields.get("condition")?;
    let timeout = fields
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .map_or_default(timeout_code);
    let (locator, assertion) = match serde_json::from_value(condition.clone()).ok()? {
        Condition::Appears(_) => (condition.get("appears")?, "to_appear()".to_owned()),
        Condition::Gone(_) => (condition.get("gone")?, "to_be_gone()".to_owned()),
        Condition::Matches { expect, .. } => {
            let assertion = match expect {
                Expectation::Name(TextMatch::Exact {
                    text,
                    ignore_case: false,
                }) => format!("to_have_name({text:?})"),
                Expectation::Value(TextMatch::Exact {
                    text,
                    ignore_case: false,
                }) => format!("to_have_value({text:?})"),
                Expectation::Count(count) => format!("to_have_count({count})"),
                Expectation::Focused => "to_be_focused()".to_owned(),
                Expectation::State(state) => state_assertion(&state)?.to_owned(),
                _ => return None,
            };
            (condition.get("matches")?.get("locator")?, assertion)
        }
        _ => return None,
    };
    let locator = locator_code(locator, uses)?;
    uses.name("expect");
    Some(format!(
        "expect(driver.main_window()?.locate({locator})){timeout}.{assertion}?;"
    ))
}

/// The assertion that requires exactly `state`.
fn state_assertion(state: &StateFilter) -> Option<&'static str> {
    let only = |set: fn(&mut StateFilter)| {
        let mut required = StateFilter::default();
        set(&mut required);
        *state == required
    };
    if only(|state| state.checked = Some(Checked::True)) {
        Some("to_be_checked()")
    } else if only(|state| state.disabled = Some(false)) {
        Some("to_be_enabled()")
    } else {
        None
    }
}

/// A locator as builder calls; none for one the builder does not write in an expression (required
/// states, two of the criteria it starts from) and for one that names nothing. The window it was
/// resolved in is left to `main_window`.
fn locator_code(value: &Value, uses: &mut Uses) -> Option<String> {
    let written = [
        "window",
        "root",
        "role",
        "name",
        "value",
        "description",
        "identifier",
        "within",
        "has",
        "pick",
    ];
    let fields = value.as_object()?;
    if !fields.keys().all(|key| written.contains(&key.as_str())) {
        return None;
    }
    let mut locator: Locator = serde_json::from_value(value.clone()).ok()?;
    locator.window = None;
    if locator == Locator::default() {
        return None;
    }
    let mut name = locator.name.as_ref();
    let mut code = match (locator.root, &locator.identifier, locator.role) {
        (true, None, None) => "Locator::root()".to_owned(),
        (false, Some(identifier), None) => format!("Locator::identifier({identifier:?})"),
        (false, None, Some(role)) => {
            uses.name("Role");
            format!("Locator::role(Role::{role:?})")
        }
        (false, None, None) => match name {
            Some(TextMatch::Exact {
                text,
                ignore_case: false,
            }) => {
                name = None;
                format!("Locator::named({text:?})")
            }
            _ => "Locator::default()".to_owned(),
        },
        _ => return None,
    };
    uses.name("Locator");
    match name {
        Some(TextMatch::Exact {
            text,
            ignore_case: false,
        }) => {
            let _ = write!(code, ".name({text:?})");
        }
        Some(name) => {
            let _ = write!(code, ".name_matching({})", text_match(name, uses)?);
        }
        None => {}
    }
    if let Some(value) = &locator.value {
        let _ = write!(code, ".value({})", text_match(value, uses)?);
    }
    if let Some(description) = &locator.description {
        let _ = write!(code, ".description({})", text_match(description, uses)?);
    }
    for relation in ["within", "has"] {
        if let Some(other) = fields.get(relation) {
            let _ = write!(code, ".{relation}({})", locator_code(other, uses)?);
        }
    }
    if locator.pick != Pick::Strict {
        uses.name("Pick");
        let _ = write!(code, ".pick(Pick::{:?})", locator.pick);
    }
    Some(code)
}

/// A text match as its constructor.
fn text_match(text: &TextMatch, uses: &mut Uses) -> Option<String> {
    let (constructor, needle, ignore_case) = match text {
        TextMatch::Exact { text, ignore_case } => ("exact", text, *ignore_case),
        TextMatch::Contains { text, ignore_case } => ("contains", text, *ignore_case),
        TextMatch::Prefix { text, ignore_case } => ("prefix", text, *ignore_case),
        _ => return None,
    };
    uses.name("TextMatch");
    let case = if ignore_case { ".ignoring_case()" } else { "" };
    Some(format!("TextMatch::{constructor}({needle:?}){case}"))
}
