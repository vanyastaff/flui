//! Codegen: the Rust test a trace replays as, written by [`codegen()`].

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::time::Duration;

use flui_foundation::geometry::DevicePixelRatio;
use flui_protocol::act::EffectKind;
use flui_protocol::arguments::{ArgumentValue, ArgumentValues};
use flui_protocol::input::{Direction, InputPath, InputPolicy, TypeMode};
use flui_protocol::locator::{Locator, Pick, StateFilter, TextMatch};
use flui_protocol::method::{self, Leaves, Method as _};
use flui_protocol::tree::WindowId;
use flui_protocol::verdict::Verdict;
use flui_protocol::version::{PROTOCOL_VERSION, ProtocolVersion};
use flui_protocol::wait::{Condition, Expectation, WaitEnd};
use flui_protocol::wire::{ActionName, CheckedState, Role};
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
    starts: Starts,
    kit: String,
}

/// How a test starts its app, each a Rust expression.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Starts {
    /// Through the driver, by a [`Launch`](crate::Launch).
    Launched(String),
    /// In the test's own process with no window, by the path of a function that answers the app's view.
    Mounted(String),
}

impl CodegenOptions {
    /// A test named `test_name` that launches its app with the Rust expression `launch`, a
    /// [`Launch`](crate::Launch) (`Launch::headless(app)`, `Launch::cargo_example("gallery")`).
    pub fn new(test_name: impl Into<String>, launch: impl Into<String>) -> Self {
        Self::starting(test_name.into(), Starts::Launched(launch.into()))
    }

    /// A test named `test_name` that mounts the view the function at the Rust path `root` answers, in its
    /// own process, with no window and on a virtual clock.
    pub fn mounted(test_name: impl Into<String>, root: impl Into<String>) -> Self {
        Self::starting(test_name.into(), Starts::Mounted(root.into()))
    }

    fn starting(test_name: String, starts: Starts) -> Self {
        Self {
            test_name,
            starts,
            kit: "flui::testing".to_owned(),
        }
    }

    /// The path the test names the testing kit by, `flui::testing` unless set: a package that has no `flui`
    /// names `flui_testing`.
    pub fn kit(mut self, path: impl Into<String>) -> Self {
        self.kit = path.into();
        self
    }

    /// Where the names a scenario uses are: the root of the facade's `testing`, the module `scenario` of
    /// `flui-testing` itself.
    fn names_path(&self) -> String {
        match self.kit.as_str() {
            "flui_testing" => "flui_testing::scenario".to_owned(),
            kit => kit.to_owned(),
        }
    }

    /// The packages the test is built with.
    fn needs(&self, uses: &Uses) -> String {
        let mut needs = match self.kit.split("::").next() {
            Some("flui") | None => "`flui` with its feature `testing`".to_owned(),
            Some(kit) => format!("`{}`", kit.replace('_', "-")),
        };
        if uses.serde_json || matches!(self.starts, Starts::Launched(_)) {
            needs.push_str(", `flui-driver`");
        }
        if uses.serde_json {
            needs.push_str(", `serde_json`");
        }
        needs
    }

    /// The `Launch` the driver starts the app by.
    fn launch(&self) -> String {
        match &self.starts {
            Starts::Launched(launch) => launch.clone(),
            Starts::Mounted(root) => format!("Launch::headless({root})"),
        }
    }
}

/// The Rust test `trace` replays as (ADR-0241 §7): a scenario of the testing kit, `fn name<C:
/// Connection>(t: &mut Tester<C>)`, with the commands that acted as its verbs and the checks that held as
/// its expectations, and what runs it. A scenario runs over any connection, so one written from a session
/// of a live app runs in the test's own process as well ([`CodegenOptions::mounted`]).
///
/// - A gesture on a locator becomes `t.tap(&find::button("Save"))`, the gesture's own
///   arguments (text, keys) as written, when the locator's criteria have builders: required
///   states and two of the criteria a locator starts from have none.
/// - An element named by its handle becomes the locator the trace holds beside it (ADR-0497 §3), looked
///   for in the main window, so what was done by handles is written as if by locators.
/// - A wait becomes the `t.expect` that asks the same, and `wait.settled` becomes `t.wait_settled()`; both
///   hold out five seconds. An element that appeared alone is expected to be the only one. A wait that was
///   given longer, one no expectation asks (`wait.frames`, another condition) and `audit.screen` are
///   sent as recorded, and the test asserts that they held.
/// - Any other command that does not repeat (ADR-0421 §4: an act, the start or the stop of a
///   recording, a span or a subscription) is sent as recorded, over the test's connection, its
///   strings as Rust literals and without the reading of the tree it was asked for with (`snapshot`);
///   the test then needs `flui-driver` and `serde_json`, as the file's header says. A sequence of raw
///   input (`input.perform_actions`) that asks for its path is marked. A stop names the
///   recording or the subscription the test's own start answered. One that is not to a window (a reload)
///   has no place in a scenario and is marked.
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
/// - one with a field this protocol does not have, which would be passed over;
/// - one not in the protocol's method table yet (a pixel check), and a session's start or end. A
///   replay skips the same two and lists them.
///
/// The test sends its input to the app itself unless a recorded command asks for the operating
/// system's. The header says how many commands went through it in the trace without the test asking
/// for it, how many prefer it, which go to the app itself with no lane, and how many require it, for
/// which the test needs a lane. A mounted test has no such input: a command that requires it is marked,
/// and any other goes to the app itself. The header also says when the trace is of a protocol this one
/// broke with, since a command may mean something else now.
///
/// Locators are never resolved to coordinates or handles, so the test finds the elements again.
/// Nothing a trace holds reaches the test but inside a literal or, escaped, inside a comment, so a
/// trace from elsewhere writes no code of its own.
///
/// # Errors
///
/// [`Error::InvalidArgument`] for a test name that is not a Rust identifier, or one the test's file has
/// already ([`is_test_name`]) or that what starts the app names.
pub fn codegen(trace: &Trace, options: &CodegenOptions) -> Result<String> {
    checked_name(&options.test_name)?;
    let (Starts::Launched(start) | Starts::Mounted(start)) = &options.starts;
    if names(start, &options.test_name) {
        return Err(Error::invalid_argument(format!(
            "the test is named `{}`, and what starts its app, `{start}`, means something else by it: name \
             the test otherwise",
            options.test_name
        )));
    }
    let steps = trace.steps();
    let first_listed = || steps.iter().find_map(listed_main_window);
    let mut run = Run {
        schema: WireSchema::of_the_protocol(),
        redacted: trace.header().privacy == Privacy::Redact,
        mounted: matches!(options.starts, Starts::Mounted(_)),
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
    let mut uses = Uses::default();
    let mut not_generated = 0;
    let (mut through_os, mut need_lane, mut prefer_os) = (0, 0, 0);
    for step in &steps {
        if let Some(main) = listed_main_window(step) {
            run.main = Some(main);
        }
        match run.statement(step) {
            Statement::LeftOut => {}
            Statement::Code(code) => {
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
    let _ = writeln!(out, "//! Its dev-dependencies: {}.", options.needs(&uses));
    if not_generated > 0 {
        let _ = writeln!(
            out,
            "//! Not generated: {not_generated} command(s), each marked `// not generated:` where it \
             was sent; the test does not do what they did."
        );
    }
    let through_os_in_memory = if run.mounted {
        through_os + prefer_os
    } else {
        0
    };
    if through_os_in_memory > 0 {
        let _ = writeln!(
            out,
            "//! {through_os_in_memory} of its command(s) went through the operating system's input in the \
             trace, or preferred it: here all go to the app itself."
        );
    }
    if through_os > 0 && !run.mounted {
        let _ = writeln!(
            out,
            "//! {through_os} of its command(s) went through the operating system's input in the \
             trace, which the test does not ask for: with no lane it sends them to the app itself."
        );
    }
    if prefer_os > 0 && !run.mounted {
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
    let window = window_of(trace);
    if window.is_none() {
        out.push_str(
            "//! The trace names no window a test can ask for, so this one asks for 800 x 600.\n",
        );
    }
    if !run.mounted {
        out.push_str(
            "//! An app whose window has another size, scale or safe area than `WindowSpec` says is refused.\n",
        );
    }
    let window = window.unwrap_or_else(|| "WindowSpec::new(800, 600)".to_owned());
    write_scenario(&mut out, options, &window, &uses, &body);
    Ok(out)
}

/// Whether a test can be named `name`: a Rust identifier that a generated file does not name something
/// else by (`Ok`, `call_by_name`, `each`, `t`).
#[must_use]
pub fn is_test_name(name: &str) -> bool {
    is_identifier(name) && !SHADOWED.contains(&name)
}

/// Whether the Rust expression or path `code` says `name` for an item of the file it stands in: by itself or
/// in `self`, not in another path, as a method or in a string.
fn names(code: &str, name: &str) -> bool {
    // Outside the quotes is every other piece.
    code.split('"').step_by(2).any(|code| {
        code.match_indices(name).any(|(start, _)| {
            let part_of_a_name = |c: char| c == '_' || c.is_alphanumeric();
            let before = &code[..start];
            let before = before.strip_suffix("self::").unwrap_or(before);
            !before.ends_with(|c: char| part_of_a_name(c) || c == ':' || c == '.')
                && !code[start + name.len()..].starts_with(part_of_a_name)
        })
    })
}

/// Refuse a test name no function of the test's file can have.
fn checked_name(name: &str) -> Result<()> {
    if is_test_name(name) {
        return Ok(());
    }
    Err(Error::invalid_argument(format!(
        "a test's name is a Rust identifier other than `{}`, which a generated file names something else \
         by, not `{name}`",
        SHADOWED.join("`, `")
    )))
}

/// A `use` of `names` of `path`, one alone without braces; nothing for none.
fn import(out: &mut String, path: &str, names: &BTreeSet<&str>) {
    let names: Vec<&str> = names.iter().copied().collect();
    let _ = match names.as_slice() {
        [] => Ok(()),
        [only] => writeln!(out, "use {path}::{only};"),
        names => writeln!(out, "use {path}::{{{}}};", names.join(", ")),
    };
}

/// Write the scenario `options` names, of the steps in `body`, what it imports, and what runs it in a
/// `window`: the test's own process, or the app the driver launches.
fn write_scenario(
    out: &mut String,
    options: &CodegenOptions,
    window: &str,
    uses: &Uses,
    body: &[String],
) {
    let CodegenOptions {
        test_name,
        starts,
        kit,
    } = options;
    let mut of_the_kit = uses.names.clone();
    of_the_kit.extend(["Connection", "Tester", "WindowSpec"]);
    if window.contains("DevicePixelRatio") {
        of_the_kit.insert("DevicePixelRatio");
    }
    out.push('\n');
    let mut of_the_driver = BTreeSet::new();
    if let Starts::Launched(launch) = starts {
        of_the_driver.insert("Driver");
        if launch.contains("Launch::") {
            of_the_driver.insert("Launch");
        }
    }
    if uses.serde_json {
        of_the_driver.insert("call_by_name");
    }
    import(out, "flui_driver", &of_the_driver);
    import(out, &options.names_path(), &of_the_kit);

    let t = if body.iter().all(|line| line.starts_with("//")) {
        "_t"
    } else {
        "t"
    };
    let _ = writeln!(
        out,
        "\nfn {test_name}<C: Connection>({t}: &mut Tester<C>) {{"
    );
    for line in body {
        let _ = writeln!(out, "    {line}");
    }
    out.push_str("}\n\n");
    let _ = match starts {
        Starts::Mounted(root) => writeln!(
            out,
            "{kit}::scenarios! {{\n    root: {root},\n    window: {window},\n    [{test_name}]\n}}"
        ),
        Starts::Launched(launch) => writeln!(
            out,
            "#[test]\nfn {test_name}_in_the_app() {{\n    \
             let mut t = Tester::attach(\n        \
             Driver::launch({launch}).expect(\"the app starts\"),\n        \
             {window},\n    );\n    \
             {test_name}(&mut t);\n    \
             t.finish();\n}}"
        ),
    };
}

/// The window `trace` was recorded in, as the scenario fixes it; none where the trace does not say, or says
/// what no window is.
fn window_of(trace: &Trace) -> Option<String> {
    let lengths = 1.0..=f64::from(u16::MAX);
    let window = trace.header().window.as_ref()?;
    if !lengths.contains(&window.width) || !lengths.contains(&window.height) {
        return None;
    }
    DevicePixelRatio::try_new(window.scale)?;
    let mut spec = format!("WindowSpec::new({:.0}, {:.0})", window.width, window.height);
    if window.scale != 1.0 {
        let _ = write!(
            spec,
            ".scale(DevicePixelRatio::try_new({:?}).expect(\"a ratio\"))",
            window.scale
        );
    }
    Some(spec)
}

/// Write what the test `options` names imports, and the test: its app launched, then `body`. The test
/// answers `end`.
fn write_test(out: &mut String, options: &CodegenOptions, uses: Uses, body: &[String], end: &str) {
    out.push('\n');
    import(out, "flui_driver", &uses.names);
    let _ = write!(
        out,
        "\n#[test]\nfn {}() -> flui_driver::Result<()> {{\n    let mut driver = Driver::launch({})?;\n",
        options.test_name,
        options.launch()
    );
    for line in body {
        let _ = writeln!(out, "    {line}");
    }
    let _ = writeln!(out, "    {end}\n}}");
}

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
    write_test(&mut out, options, uses, &body, end);
    Ok(out)
}

/// The gesture of a test's line in the window opened last, its element waited for as long as `within`
/// says, or else as the session does.
fn sent(method: &str, params: &Value, within: Option<Duration>, uses: &mut Uses) -> String {
    by_the_driver(method, params, within, uses).unwrap_or_else(|| {
        let params = json_code(params, String::new(), &BTreeMap::new());
        format!("driver.call_value({method:?}, serde_json::json!({params}))?;")
    })
}

/// The size of text set in the window opened last, where `params` say that alone and name no window.
fn text_scale_code(params: &Value, uses: &mut Uses) -> Option<String> {
    let fields = params.as_object()?;
    let scale = match (fields.len(), fields.get("text_scale")) {
        (0, _) => "None".to_owned(),
        (1, Some(scale)) => {
            uses.name("TextScale");
            let scale = scale.as_f64()?;
            format!("Some(TextScale::try_new({scale:?}).expect(\"a text scale\"))")
        }
        _ => return None,
    };
    Some(format!("driver.top_window()?.set_text_scale({scale})?;"))
}

/// The gesture `method` as an act of the driver's window.
fn by_the_driver(
    method: &str,
    params: &Value,
    within: Option<Duration>,
    uses: &mut Uses,
) -> Option<String> {
    if method == method::EmulationSetPreferences::NAME {
        return text_scale_code(params, uses);
    }
    let gesture = Gesture::read(method, params, uses)?;
    let Some(target) = gesture.target else {
        let keys = gesture.arguments.join(", ");
        return Some(format!("driver.top_window()?.press_keys({keys})?;"));
    };
    let on = locator_code(target, uses)?;
    let (row, params, made) = match (gesture.verb, gesture.arguments.as_slice()) {
        ("tap", []) => ("ElementTap", "TapParams", format!("new({on})")),
        ("double_tap", []) => ("ElementDoubleTap", "TapParams", format!("new({on})")),
        ("long_press", []) => ("ElementLongPress", "LongPressParams", format!("new({on})")),
        ("scroll_into_view", []) => {
            let made = format!("new({on})");
            ("ElementScrollIntoView", "ScrollIntoViewParams", made)
        }
        ("drag", []) => {
            let to = locator_code(gesture.to?, uses)?;
            ("ElementDragTo", "DragParams", format!("new({on}, {to})"))
        }
        ("swipe", [towards]) => (
            "ElementSwipe",
            "SwipeParams",
            format!("new({on}, {towards})"),
        ),
        ("fling", [towards]) => (
            "ElementFling",
            "SwipeParams",
            format!("new({on}, {towards})"),
        ),
        ("press_keys", [keys]) => {
            let made = format!("on({on}, {})", keys.trim_start_matches('&'));
            ("ElementPressKeys", "PressKeysParams", made)
        }
        ("type_text", [text]) => (
            "ElementTypeText",
            "TypeTextParams",
            format!("new({on}, {text})"),
        ),
        ("type_text_with", [text, mode]) => {
            let made = format!("new({on}, {text}).mode({mode})");
            ("ElementTypeText", "TypeTextParams", made)
        }
        ("command", [call]) => (
            "ElementPerformAction",
            "ActParams",
            format!("command({on}, {call})"),
        ),
        ("semantics_action_with", [action, given]) => {
            let made = format!("new({on}, {action}).arguments({given})");
            ("ElementPerformAction", "ActParams", made)
        }
        _ => return None,
    };
    let within = within.map(|within| u64::try_from(within.as_millis()).unwrap_or(u64::MAX));
    let timeout = match within {
        None => String::new(),
        Some(ms) if params == "ActParams" => format!(".timeout_ms({ms})"),
        Some(ms) => {
            uses.name("GestureOptions");
            format!(".options(GestureOptions::default().timeout_ms({ms}))")
        }
    };
    uses.name("method");
    uses.name(params);
    Some(format!(
        "driver.top_window()?.act::<method::{row}>({params}::{made}{timeout})?;"
    ))
}

/// The gesture `method` as a verb of the scenario's tester.
fn by_the_tester(method: &str, params: &Value, uses: &mut Uses) -> Option<String> {
    let gesture = Gesture::read(method, params, uses)?;
    let mut arguments = Vec::new();
    for element in [gesture.target, gesture.to].into_iter().flatten() {
        arguments.push(format!("&{}", find_code(element, uses)?));
    }
    arguments.extend(gesture.arguments);
    let verb = match (gesture.verb, gesture.target) {
        ("press_keys", Some(_)) => "press_keys_on",
        (verb, _) => verb,
    };
    Some(format!("t.{verb}({});", arguments.join(", ")))
}

/// The names a generated file has something else by, which a test of the name would hide or clash with.
const SHADOWED: &[&str] = &["Ok", "t", "call_by_name", "each"];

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
    /// The items of the API the test is written against.
    names: BTreeSet<&'static str>,
    /// `serde_json`, by its path, for a command sent as recorded.
    serde_json: bool,
}

impl Uses {
    /// What every test against the driver uses: the session and what `options` launch its app with.
    fn of_a_test(options: &CodegenOptions) -> Self {
        let mut uses = Self::default();
        uses.name("Driver");
        if options.launch().contains("Launch::") {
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
    /// The test runs in its own process, with no window.
    mounted: bool,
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
        if self.mounted {
            match asked_for_os(&params) {
                Some(true) => {
                    return marked(
                        "it requires the operating system's input, which a test with no window does \
                         not have",
                    );
                }
                // The driver falls back to the app's own input with no lane. The app, which the test asks
                // itself, refuses the preference.
                Some(false) => {
                    if let Some(fields) = params.to_mut().as_object_mut() {
                        fields.remove("via");
                    }
                }
                None => {}
            }
        }
        let matched = step
            .result
            .and_then(|result| result.ok.as_ref()?.pointer("/observation/count")?.as_u64());
        // A row that no longer reads the recorded parameters would refuse them at that line instead of
        // doing what the trace did.
        let sendable = repeats.is_some();
        let written = self.written(row.name, &params, sendable, check, matched);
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
    /// asserts what `check` says of its answer; or why there is none. The trace says that a wait ended with
    /// `matched` elements.
    fn written(
        &self,
        method: &str,
        params: &Value,
        sendable: bool,
        check: Option<Check>,
        matched: Option<u64>,
    ) -> std::result::Result<Code, &'static str> {
        if self.redacted && holds_redaction(params) {
            return Err(
                "its text was redacted, so the trace does not hold it; record with \
                 `keep_text` to generate it",
            );
        }
        if super::redact::lacks_a_file(method, params) {
            return Err("it gave the application files, of which the trace keeps only the digest");
        }
        let handles = self.schema.handles(method, false, params);
        let own = |position: &String| {
            let handle = params.pointer(position).and_then(Value::as_str);
            let window = handle.and_then(|handle| handle.parse::<WindowId>().ok());
            window.is_some() && window == self.main
        };
        if !handles.iter().all(own) {
            return Err(
                "it names an element, a window or a dialog by the recorded run's handle, which another run \
                 mints anew",
            );
        }
        if !crate::client::is_called_by_name(method) {
            return Err("it is not done to a window, which is all a scenario drives");
        }
        if !self
            .schema
            .method(method, false)
            .is_none_or(|place| place.describes(params))
        {
            return Err(
                "a field of its parameters is not this protocol's, which would pass over it and do \
                 something else",
            );
        }
        let mut code = Code::default();
        if let Some(line) = by_the_tester(method, params, &mut code.uses) {
            code.lines.push(line);
            return Ok(code);
        }
        code = Code::default();
        if let Some(line) = waited(method, params, matched, &mut code.uses) {
            code.lines.push(line);
            return Ok(code);
        }
        if method == method::InputPerformActions::NAME && asks_for_a_path(params) {
            return Err("it asks for a path of its input, which the test's connection chooses");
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
            code.lines.push("let window = t.window();".to_owned());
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
        let call = format!(
            "call_by_name(t.connection_mut(), {method:?}, serde_json::json!({params}))\
             .expect(\"it is answered\");"
        );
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
        } else if method == method::AuditScreen::NAME {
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

/// A gesture on an element, or keys for the one with the focus, as both APIs a test is written against have
/// it.
struct Gesture<'a> {
    /// The method of the element: the same in the driver's API and in the kit's, but for `drag`.
    verb: &'static str,
    /// The locator of its element; none for keys that go to the focused one.
    target: Option<&'a Value>,
    /// The locator of the element it ends on.
    to: Option<&'a Value>,
    /// What else it takes, each as Rust.
    arguments: Vec<String>,
}

impl<'a> Gesture<'a> {
    /// The gesture a call of `method` with `params` is; none for a call that says more than a method of the
    /// APIs takes.
    fn read(method: &str, params: &'a Value, uses: &mut Uses) -> Option<Self> {
        let fields = params.as_object()?;
        // One that asks for nothing is what the test's session does anyway.
        let asks_for_a_path = asks_for_a_path(params);
        let only = |allowed: &[&str]| {
            fields
                .keys()
                .filter(|key| asks_for_a_path || *key != "via")
                .all(|key| key == "target" || allowed.contains(&key.as_str()))
        };
        let locator = |of: &str| -> Option<&'a Value> { fields.get(of)?.get("locator") };
        let of = |verb: &'static str, arguments: Vec<String>| -> Option<Self> {
            Some(Self {
                verb,
                target: Some(locator("target")?),
                to: None,
                arguments,
            })
        };
        let keys = || -> Option<String> {
            let keys = fields.get("keys")?.as_array()?;
            let keys: Option<Vec<String>> = keys
                .iter()
                .map(|key| key.as_str().map(|key| format!("{key:?}")))
                .collect();
            Some(format!("&[{}]", keys?.join(", ")))
        };
        match method {
            // To whatever holds the focus of the window, which the caller knows.
            method::ElementPressKeys::NAME if !fields.contains_key("target") => {
                only(&["keys", "window"]).then(keys)?.map(|keys| Self {
                    verb: "press_keys",
                    target: None,
                    to: None,
                    arguments: vec![keys],
                })
            }
            method::ElementPressKeys::NAME if only(&["keys"]) => of("press_keys", vec![keys()?]),
            method::ElementTap::NAME if only(&[]) => of("tap", Vec::new()),
            method::ElementDoubleTap::NAME if only(&[]) => of("double_tap", Vec::new()),
            method::ElementLongPress::NAME if only(&[]) => of("long_press", Vec::new()),
            method::ElementScrollIntoView::NAME if only(&[]) => of("scroll_into_view", Vec::new()),
            method::ElementSwipe::NAME if only(&["direction"]) => {
                of("swipe", vec![direction(fields, uses)?])
            }
            method::ElementFling::NAME if only(&["direction"]) => {
                of("fling", vec![direction(fields, uses)?])
            }
            method::ElementDragTo::NAME if only(&["to"]) => Some(Self {
                to: Some(locator("to")?),
                ..of("drag", Vec::new())?
            }),
            method::ElementPerformAction::NAME if only(&["action", "command", "arguments"]) => {
                let (verb, arguments) = operation(fields, uses)?;
                of(verb, arguments)
            }
            method::ElementTypeText::NAME if only(&["text", "mode"]) => {
                let text = fields.get("text")?.as_str()?;
                let mode = fields.get("mode").cloned().map(serde_json::from_value);
                match mode.transpose().ok()?.unwrap_or_default() {
                    TypeMode::Replace => of("type_text", vec![format!("{text:?}")]),
                    TypeMode::Insert => {
                        uses.name("TypeMode");
                        {
                            let mode = "TypeMode::Insert".to_owned();
                            of("type_text_with", vec![format!("{text:?}"), mode])
                        }
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

/// Whether `params` ask another path of the input than a session takes anyway.
fn asks_for_a_path(params: &Value) -> bool {
    params
        .get("via")
        .is_some_and(|via| serde_json::from_value(via.clone()).ok() != Some(InputPolicy::default()))
}

/// The command a call asks for, by its label and with the arguments it gives, or the action it gives some.
fn operation(
    fields: &serde_json::Map<String, Value>,
    uses: &mut Uses,
) -> Option<(&'static str, Vec<String>)> {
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
        let _ = write!(given, ".with({name:?}, {})", argument(value, uses));
    }
    match (action, label) {
        (ActionName::Command, Some(label)) if given.is_empty() => {
            Some(("command", vec![format!("{label:?}")]))
        }
        (ActionName::Command, Some(label)) => {
            uses.name("CommandCall");
            Some((
                "command",
                vec![format!("CommandCall::new({label:?}){given}")],
            ))
        }
        (_, None) if action != ActionName::Command => {
            uses.name("ActionName");
            uses.name("ArgumentValues");
            Some((
                "semantics_action_with",
                vec![
                    format!("ActionName::{action:?}"),
                    format!("ArgumentValues::new(){given}"),
                ],
            ))
        }
        _ => None,
    }
}

/// The value of an argument as an expression that becomes it.
fn argument(value: &ArgumentValue, uses: &mut Uses) -> String {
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
        ArgumentValue::Null => {
            uses.name("ArgumentValue");
            "ArgumentValue::Null".to_owned()
        }
    }
}

/// The direction of a stroke as its variant.
fn direction(fields: &serde_json::Map<String, Value>, uses: &mut Uses) -> Option<String> {
    let direction: Direction = serde_json::from_value(fields.get("direction")?.clone()).ok()?;
    uses.name("Direction");
    Some(format!("Direction::{direction:?}"))
}

/// How long a wait of the kit's tester holds out, in milliseconds.
const KIT_LIMIT: u64 = 5_000;

/// A wait as the statement of the scenario that asks the same, when the tester waits as long; the trace
/// says that it ended with `matched` elements. None when no statement does.
fn waited(method: &str, params: &Value, matched: Option<u64>, uses: &mut Uses) -> Option<String> {
    let fields = params.as_object()?;
    let given = match fields.get("timeout_ms") {
        Some(given) => given.as_u64()?,
        None => KIT_LIMIT,
    };
    let only = |allowed: &[&str]| fields.keys().all(|key| allowed.contains(&key.as_str()));
    match method {
        _ if given > KIT_LIMIT => None,
        method::WaitSettled::NAME if only(&["window", "timeout_ms"]) => {
            Some("t.wait_settled();".to_owned())
        }
        method::WaitUntil::NAME if only(&["window", "condition", "timeout_ms"]) => {
            expectation(fields.get("condition")?, matched, uses)
        }
        _ => None,
    }
}

/// `condition` as an expectation of the scenario; none when none asks it.
fn expectation(condition: &Value, matched: Option<u64>, uses: &mut Uses) -> Option<String> {
    let mut is_a_set = matched != Some(1);
    let (locator, matcher) = match serde_json::from_value(condition.clone()).ok()? {
        Condition::Appears(_) => (condition.get("appears")?, "exists()".to_owned()),
        Condition::Gone(_) => {
            is_a_set = false;
            (condition.get("gone")?, "gone()".to_owned())
        }
        Condition::Matches { expect, .. } => {
            let matcher = match expect {
                Expectation::Name(TextMatch::Exact {
                    text,
                    ignore_case: false,
                }) => format!("name({text:?})"),
                Expectation::Value(TextMatch::Exact {
                    text,
                    ignore_case: false,
                }) => format!("value({text:?})"),
                Expectation::Value(TextMatch::Contains {
                    text,
                    ignore_case: false,
                }) => format!("value_contains({text:?})"),
                Expectation::Description(TextMatch::Exact {
                    text,
                    ignore_case: false,
                }) => format!("description({text:?})"),
                Expectation::Count(count) => {
                    is_a_set = true;
                    format!("count({count})")
                }
                Expectation::Focused => "focused()".to_owned(),
                Expectation::State(state) => state_matcher(&state)?.to_owned(),
                _ => return None,
            };
            (condition.get("matches")?.get("locator")?, matcher)
        }
        _ => return None,
    };
    let find = find_code(locator, uses)?;
    // A set keeps no pick, and a pick names one element of several anyway.
    let is_picked = locator.get("pick").is_some_and(|pick| pick != "strict");
    let all = if is_a_set && !is_picked { ".all()" } else { "" };
    uses.name("matcher");
    Some(format!("t.expect(&{find}{all}, matcher::{matcher});"))
}

/// The matcher that requires exactly `state`.
fn state_matcher(state: &StateFilter) -> Option<&'static str> {
    let only = |set: fn(&mut StateFilter)| {
        let mut required = StateFilter::default();
        set(&mut required);
        *state == required
    };
    if only(|state| state.checked = Some(CheckedState::True)) {
        Some("checked()")
    } else if only(|state| state.disabled = Some(false)) {
        Some("enabled()")
    } else if only(|state| state.disabled = Some(true)) {
        Some("disabled()")
    } else {
        None
    }
}

/// A locator as the kit's finds: the function of `find` that says it, or else the locator itself. None for
/// one [`locator_code`] writes none of.
fn find_code(value: &Value, uses: &mut Uses) -> Option<String> {
    let whole = value.as_object()?;
    let mut own = whole.clone();
    let mut related = String::new();
    let relations: Vec<(&str, Value)> = ["within", "has"]
        .into_iter()
        .filter_map(|relation| Some((relation, own.remove(relation)?)))
        .collect();
    let mut code = plain_find(&own, uses);
    if code.is_some() {
        for (relation, other) in relations {
            let _ = write!(related, ".{relation}({})", find_code(&other, uses)?);
        }
    } else {
        // What is related to nothing that has a find of its own is a locator as a whole.
        let locator = locator_code(value, uses)?;
        uses.name("Find");
        code = Some(format!("Find::from_locator({locator})"));
    }
    Some(format!("{}{related}", code?))
}

/// Whether the builder of a locator has a call for each of `fields`: a required state has none, and the element
/// found without one of them may be another.
fn is_written_whole(fields: &serde_json::Map<String, Value>) -> bool {
    fields.keys().all(|key| {
        matches!(
            key.as_str(),
            "window"
                | "root"
                | "role"
                | "name"
                | "value"
                | "description"
                | "identifier"
                | "within"
                | "has"
                | "pick"
        )
    })
}

/// The function of `find` that makes the locator of `fields`, when one does.
fn plain_find(fields: &serde_json::Map<String, Value>, uses: &mut Uses) -> Option<String> {
    let mut locator: Locator = serde_json::from_value(Value::Object(fields.clone())).ok()?;
    locator.window = None;
    let exact = |name: &Option<TextMatch>| match name {
        Some(TextMatch::Exact {
            text,
            ignore_case: false,
        }) => Some(text.clone()),
        _ => None,
    };
    let code = if locator == Locator::root() {
        "root()".to_owned()
    } else if let Some(identifier) = locator.identifier.clone()
        && locator == Locator::identifier(identifier.clone())
    {
        format!("id({identifier:?})")
    } else if let Some(name) = exact(&locator.name)
        && locator == Locator::named(name.clone())
    {
        format!("text({name:?})")
    } else if let Some(name) = exact(&locator.name)
        && locator == Locator::role(Role::Button).name(name.clone())
    {
        format!("button({name:?})")
    } else if let Some(role) = locator.role
        && locator == Locator::role(role)
    {
        uses.name("Role");
        format!("role(Role::{role:?})")
    } else {
        return None;
    };
    uses.name("find");
    Some(format!("find::{code}"))
}

/// A locator as builder calls; none for one the builder does not write in an expression (required
/// states, two of the criteria it starts from) and for one that names nothing. The window it was
/// resolved in is left to the test.
fn locator_code(value: &Value, uses: &mut Uses) -> Option<String> {
    if !is_written_whole(value.as_object()?) {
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
        if let Some(other) = value.get(relation) {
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
