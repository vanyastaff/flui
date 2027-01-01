//! The command line of `flui drive`: a group for each group of the method table, a command for
//! each method, and `call`, which takes any method with its parameters as JSON.
//!
//! The flags of a method are made only once clap reaches its command ([`Command::defer`]), so
//! no other `flui` command pays for the schemas.

use std::path::PathBuf;

use clap::builder::PossibleValuesParser;
use clap::error::ErrorKind;
use clap::{Arg, ArgMatches, Args as _, Command, FromArgMatches, Subcommand};
use flui_protocol::method::{GROUPS, Method as _, ReferencesShow, SessionClose};
use serde_json::{Value, json};

use super::explore::Exploring;
use super::flag::Flags;
use super::notation;
use super::trace::{TraceRequest, TraceTask};
use flui_driver::rows::schema::{Shape, plain};
use flui_driver::rows::{ROWS, Row};

/// The command that takes a method by its wire name.
const CALL: &str = "call";

/// What `flui drive` was asked for.
#[derive(Debug, clap::Args)]
#[command(subcommand_help_heading = "Groups", subcommand_value_name = "GROUP")]
pub(crate) struct DriveArgs {
    /// Session file written by `flui run --agent` (default: the nearest
    /// `target/flui-agent.json`, or FLUI_AGENT_ENDPOINT and FLUI_AGENT_TOKEN)
    #[arg(long, value_name = "FILE", global = true)]
    pub(super) session: Option<PathBuf>,
    #[command(subcommand)]
    pub(super) task: Task,
}

/// What one command does.
#[derive(Debug)]
pub(crate) enum Task {
    /// Makes one call.
    Call(Call),
    /// Keeps a connection for the commands after it, until it is closed.
    StartSession(TraceRequest),
    /// Uses the app until something goes wrong.
    Explore(Box<Exploring>),
    /// Writes the trace of a session as a test, or does it again.
    Trace(TraceTask),
}

/// One call of the protocol, as the command line wrote it.
#[derive(Debug)]
pub(crate) struct Call {
    pub(super) row: &'static Row,
    pub(super) params: Value,
    /// Where the PNG goes: of a method that answers with an image, and of one that may, where it is named.
    pub(super) output: Option<PathBuf>,
}

impl Call {
    fn new(row: &'static Row, params: Value, output: Option<PathBuf>) -> Result<Self, clap::Error> {
        let schema = row.params_schema();
        if let Some(key) = Shape::root(&schema).unknown_key(&params) {
            let known: Vec<String> = Shape::root(&schema)
                .properties()
                .map(|property| format!("`{}`", property.name))
                .collect();
            let takes = if known.is_empty() {
                "it has no parameters".to_owned()
            } else {
                format!("its parameters are {}", known.join(", "))
            };
            return Err(clap::Error::raw(
                ErrorKind::UnknownArgument,
                format!("`{}` takes no `{key}`: {takes}\n", row.name),
            ));
        }
        if row.is_image() != output.is_some() && row.name != ReferencesShow::NAME {
            return Err(if output.is_none() {
                clap::Error::raw(
                    ErrorKind::MissingRequiredArgument,
                    format!(
                        "`{}` answers with an image: name the PNG it goes to with `-o`\n",
                        row.name
                    ),
                )
            } else {
                clap::Error::raw(
                    ErrorKind::ArgumentConflict,
                    format!("`{}` answers with no image to write with `-o`\n", row.name),
                )
            });
        }
        Ok(Self {
            row,
            params,
            output,
        })
    }
}

/// The group whose commands a drive session is started and closed by.
const SESSION: &str = "session";

/// The command of [`SESSION`] that starts one. It is no method: it runs until the session ends.
const START: &str = "start";

/// The command for the traces that sessions kept.
const TRACE: &str = "trace";

/// The command that explores the app.
const EXPLORE: &str = "explore";

/// The argument that names the file an image goes to.
const OUTPUT: &str = "output";

fn output() -> Arg {
    Arg::new(OUTPUT)
        .short('o')
        .long(OUTPUT)
        .value_name("FILE")
        .help("The PNG file the image goes to")
        .value_parser(clap::value_parser!(PathBuf))
}

fn written_to(matches: &ArgMatches) -> Option<PathBuf> {
    matches.get_one::<PathBuf>(OUTPUT).cloned()
}

/// Whether the answer to `row` comes with a picture, always or where there is one.
fn takes_output(row: &Row) -> bool {
    row.is_image() || row.name == ReferencesShow::NAME
}

/// `command`, the method `name`'s, with its flags.
pub(super) fn with_flags(command: Command, name: &str) -> Command {
    let row = Row::find(name).expect("BUG: a method's command is made from its row");
    // Beside the options every command has, under a heading of their own.
    let command = if takes_output(row) {
        command.arg(output())
    } else {
        command
    };
    Flags::of(&row.params_schema()).args(command.next_help_heading("Parameters"))
}

/// The command of `row`: its member, with `-` for `_` (ADR-0403 §7).
fn command_name(row: &Row) -> String {
    row.method().member().replace('_', "-")
}

/// The methods of `group`, in the table's order.
fn members(group: &str) -> impl Iterator<Item = &'static Row> {
    ROWS.iter().filter(move |row| row.method().group() == group)
}

/// The command that calls `row`'s method.
fn method_command(row: &'static Row) -> Command {
    let command = Command::new(command_name(row))
        .about(plain(row.about))
        .defer(super::row::deferred_flags(row.name));
    if row.name == SessionClose::NAME {
        // What a session that was started is stopped by.
        command.visible_alias("stop")
    } else {
        command
    }
}

/// The command that starts a drive session.
fn start_command() -> Command {
    let command = Command::new(START)
        .about("Keep a connection to the app, so what one command leaves is there for the next")
        .long_about(
            "Keep a connection to the app, so what one command leaves is there for the next.\n\n\
             A clock's rate, a perf span or a key held down ends with the connection that made it, \
             which is one command long. While a session runs, every `flui drive` command goes \
             through it, one after another, so what a command leaves stays until another lets it \
             go. It runs until `flui drive session close`, Ctrl-C or the end of the app, and holds \
             the app's driver's seat meanwhile.",
        );
    TraceRequest::augment_args(command)
}

/// The command that explores the app.
fn explore_command() -> Command {
    let command = Command::new(EXPLORE)
        .about("Use the app as nobody planned to until something goes wrong, and say by which steps")
        .long_about(
            "Use the app as nobody planned to until something goes wrong, and say by which steps.\n\n\
             The project's app is built, started and tapped, typed into, swiped and pressed keys in, led \
             towards the code no step reached yet. After every step it must run, answer, hold no \
             failure and no input, and offer no control that cannot be pressed. A failure is \
             shortened: the app is started again and again, until no step can be left out, and \
             `-o tests/basket.rs` writes what is left as a Rust test. It opens its windows on this \
             desktop and does what its buttons do, so keep it from what it should not touch: \
             `--avoid`.\n\n\
             Exits 1 when something went wrong. Ctrl-C ends the search and tells what it found.",
        );
    Exploring::augment_args(command)
}

impl Subcommand for Task {
    fn augment_subcommands(command: Command) -> Command {
        let groups = GROUPS.iter().map(|(group, _)| {
            let mut names: Vec<String> = members(group).map(command_name).collect();
            let mut commands: Vec<Command> = members(group).map(method_command).collect();
            if *group == SESSION {
                names.insert(0, START.to_owned());
                commands.insert(0, start_command());
            }
            Command::new(*group)
                .about(names.join(", "))
                .subcommand_required(true)
                .arg_required_else_help(true)
                .subcommands(commands)
        });
        command
            .subcommand_required(true)
            .arg_required_else_help(true)
            .subcommands(groups)
            .subcommand(TraceTask::augment_subcommands(
                Command::new(TRACE)
                    .about("Write the trace a session kept as a test, or do it again")
                    .subcommand_required(true)
                    .arg_required_else_help(true),
            ))
            .subcommand(explore_command())
            .subcommand(
                Command::new(CALL)
                    .about("Call a method by its name in the protocol, its parameters as JSON")
                    .arg(
                        Arg::new("method")
                            .value_name("METHOD")
                            .help("The method, such as `element.tap`")
                            .required(true)
                            .hide_possible_values(true)
                            .value_parser(PossibleValuesParser::new(
                                ROWS.iter().map(|row| row.name),
                            )),
                    )
                    .arg(
                        Arg::new("params")
                            .long("params")
                            .value_name("JSON")
                            .help("The parameters; `@FILE` reads a file, `@-` standard input")
                            .value_parser(notation::json_text),
                    )
                    .arg(output()),
            )
    }

    fn augment_subcommands_for_update(command: Command) -> Command {
        Self::augment_subcommands(command)
    }

    fn has_subcommand(name: &str) -> bool {
        [CALL, TRACE, EXPLORE].contains(&name) || GROUPS.iter().any(|(group, _)| *group == name)
    }
}

impl FromArgMatches for Task {
    fn from_arg_matches(matches: &ArgMatches) -> Result<Self, clap::Error> {
        let missing = || clap::Error::new(ErrorKind::MissingSubcommand);
        let (group, matches) = matches.subcommand().ok_or_else(missing)?;
        if group == CALL {
            let method = matches
                .get_one::<String>("method")
                .expect("BUG: clap requires the method");
            let row = Row::find(method).expect("BUG: clap admits the table's names alone");
            let params = matches.get_one::<Value>("params").cloned();
            return Call::new(
                row,
                params.unwrap_or_else(|| json!({})),
                written_to(matches),
            )
            .map(Self::Call);
        }
        if group == EXPLORE {
            return Exploring::from_arg_matches(matches)
                .map(|asked| Self::Explore(Box::new(asked)));
        }
        if group == TRACE {
            return TraceTask::from_arg_matches(matches).map(Self::Trace);
        }
        let (member, matches) = matches.subcommand().ok_or_else(missing)?;
        if group == SESSION && member == START {
            return TraceRequest::from_arg_matches(matches).map(Self::StartSession);
        }
        let row = members(group)
            .find(|row| command_name(row) == member)
            .expect("BUG: clap admits the group's commands alone");
        let output = if takes_output(row) {
            written_to(matches)
        } else {
            None
        };
        Call::new(row, Flags::of(&row.params_schema()).params(matches), output).map(Self::Call)
    }

    fn update_from_arg_matches(&mut self, matches: &ArgMatches) -> Result<(), clap::Error> {
        *self = Self::from_arg_matches(matches)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// `flui drive`'s own command, as `flui` mounts it.
    #[derive(Debug, clap::Parser)]
    #[command(name = "drive")]
    struct Drive {
        #[command(flatten)]
        args: DriveArgs,
    }

    fn read(line: &[&str]) -> Result<Call, clap::Error> {
        use clap::Parser as _;
        let drive = Drive::try_parse_from(std::iter::once(&"drive").chain(line))?;
        match drive.args.task {
            Task::Call(call) => Ok(call),
            task => panic!("{line:?} is no call: {task:?}"),
        }
    }

    /// Each method of the protocol is a command, and clap finds nothing wrong with any of its
    /// flags.
    #[test]
    fn every_method_is_a_command_clap_accepts() {
        use clap::CommandFactory as _;
        let mut command = Drive::command();
        command.build();
        for row in ROWS {
            let method = row.method();
            let found = command
                .find_subcommand(method.group())
                .and_then(|group| group.find_subcommand(command_name(row)));
            assert!(found.is_some(), "{} has no command", row.name);
        }
        Drive::command().debug_assert();
        assert_eq!(ROWS.len(), flui_protocol::method::METHODS.len());
    }

    /// A session is started by a command that is no method, and stopped by the method that closes
    /// one, whichever of its two names is written.
    #[test]
    fn a_session_is_started_and_stopped_beside_its_methods() {
        use clap::Parser as _;
        let started = Drive::try_parse_from(["drive", "session", "start"]).expect("a command");
        assert!(matches!(started.args.task, Task::StartSession(_)));
        for name in ["close", "stop"] {
            assert_eq!(
                read(&["session", name]).expect("a call").row.name,
                "session.close"
            );
        }
    }

    /// What a trace keeps is asked for beside the trace: alone it would keep nothing, unsaid.
    #[test]
    fn what_a_trace_keeps_is_said_with_the_trace() {
        use clap::Parser as _;
        let start = |options: &[&str]| {
            Drive::try_parse_from(["drive", "session", "start"].iter().chain(options))
        };
        for option in ["--keep-text", "--keep-captures"] {
            let alone = start(&[option]).expect_err("no trace to keep it in");
            assert_eq!(alone.kind(), ErrorKind::MissingRequiredArgument, "{option}");
            start(&["--trace", "a.flui-trace", option]).expect("a command");
        }
    }

    /// A parameter no flag writes would be one only `flui drive call` reaches.
    #[test]
    fn every_parameter_of_every_method_has_a_flag() {
        for row in ROWS {
            let schema = row.params_schema();
            let properties: BTreeSet<String> = Shape::root(&schema)
                .properties()
                .map(|property| property.name.to_owned())
                .collect();
            assert_eq!(Flags::of(&schema).written(), properties, "{}", row.name);
        }
    }

    /// What a person types, and the parameters it stands for.
    #[test]
    fn flags_write_the_parameters_the_protocol_takes() {
        let table: &[(&[&str], &str, Value)] = &[
            (&["window", "list"], "window.list", json!({})),
            (
                &["window", "snapshot", "--max-depth", "3", "--root", "e4"],
                "window.snapshot",
                json!({ "query": { "max_depth": 3, "root": "e4" } }),
            ),
            (
                &[
                    "element",
                    "locate",
                    "--role",
                    "button",
                    "--name",
                    "Increment",
                ],
                "element.locate",
                json!({ "locator": {
                    "role": "button",
                    "name": { "match": "exact", "text": "Increment" },
                } }),
            ),
            (
                &[
                    "element",
                    "tap",
                    "--target",
                    "w1/e5",
                    "--via",
                    "os",
                    "--require",
                ],
                "element.tap",
                json!({
                    "target": { "element": "w1/e5" },
                    "via": { "prefer": "os", "require": true },
                }),
            ),
            (
                &[
                    "element", "tap", "--at", "-3,8", "--window", "w2", "--force",
                ],
                "element.tap",
                json!({
                    "target": { "point": { "window": "w2", "at": { "x": -3.0, "y": 8.0 } } },
                    "force": true,
                }),
            ),
            (
                &[
                    "element",
                    "type-text",
                    "--identifier",
                    "email",
                    "--text=-a@b.c",
                ],
                "element.type_text",
                json!({ "target": { "locator": { "identifier": "email" } }, "text": "-a@b.c" }),
            ),
            (
                &[
                    "element",
                    "press-keys",
                    "--keys",
                    "Control+A",
                    "Delete",
                    "--window",
                    "w1",
                ],
                "element.press_keys",
                json!({ "keys": ["Control+A", "Delete"], "window": "w1" }),
            ),
            (
                &[
                    "element",
                    "drag-to",
                    "--name",
                    "Card",
                    "--to",
                    "role=list,name=Done",
                ],
                "element.drag_to",
                json!({
                    "target": { "locator": { "name": { "match": "exact", "text": "Card" } } },
                    "to": { "locator": {
                        "role": "list",
                        "name": { "match": "exact", "text": "Done" },
                    } },
                }),
            ),
            (
                &[
                    "wait",
                    "until",
                    "--appears",
                    "name*=Saved",
                    "--timeout-ms",
                    "500",
                ],
                "wait.until",
                json!({
                    "condition": { "appears": {
                        "name": { "match": "contains", "text": "Saved" },
                    } },
                    "timeout_ms": 500,
                }),
            ),
            (
                &["wait", "until", "--settled"],
                "wait.until",
                json!({ "condition": "settled" }),
            ),
            (
                &[
                    "wait",
                    "until",
                    "--condition",
                    r#"{"all":["settled",{"frames":2}]}"#,
                ],
                "wait.until",
                json!({ "condition": { "all": ["settled", { "frames": 2 }] } }),
            ),
            (
                &["dialog", "set-answerer", "--answerer", "client"],
                "dialog.set_answerer",
                json!({ "answerer": "client" }),
            ),
            (
                &["dialog", "answer", "--dialog", "d1@7f2m", "--button", "yes"],
                "dialog.answer",
                json!({ "dialog": "d1@7f2m", "answer": { "button": "yes" } }),
            ),
            (
                &["dialog", "answer", "--dialog", "d1@7f2m", "--cancelled"],
                "dialog.answer",
                json!({ "dialog": "d1@7f2m", "answer": "cancelled" }),
            ),
            (
                &[
                    "dialog",
                    "answer",
                    "--dialog",
                    "d2@7f2m",
                    "--save-as",
                    "a.txt",
                ],
                "dialog.answer",
                json!({ "dialog": "d2@7f2m", "answer": { "save_as": { "name": "a.txt" } } }),
            ),
            (
                &[
                    "dialog",
                    "answer-path",
                    "--dialog",
                    "d1@7f2m",
                    "--paths",
                    "/a",
                ],
                "dialog.answer_path",
                json!({ "dialog": "d1@7f2m", "paths": ["/a"] }),
            ),
            (&["window", "dialog"], "window.dialog", json!({})),
            (
                &["wait", "until", "--dialog", "true"],
                "wait.until",
                json!({ "condition": { "dialog": true } }),
            ),
            (
                &["element", "actionability", "--element", "w2/e7"],
                "element.actionability",
                json!({ "element": "w2/e7" }),
            ),
            (
                &["element", "locate", "--name", "Save", "--window", "w2"],
                "element.locate",
                json!({ "locator": {
                    "name": { "match": "exact", "text": "Save" },
                    "window": "w2",
                } }),
            ),
            (
                &["clock", "set", "--rate", "0.5"],
                "clock.set",
                json!({ "request": { "rate": 0.5 } }),
            ),
            (
                &["clock", "set", "--step-ms", "16"],
                "clock.set",
                json!({ "request": { "step_ms": 16 } }),
            ),
            (
                &["events", "subscribe", "--events", "window.closed"],
                "events.subscribe",
                json!({ "events": [{ "event": "window.closed" }] }),
            ),
            (
                &["overlay", "set-debug-overlays", "--damage"],
                "overlay.set_debug_overlays",
                json!({ "damage": true, "recorded": false, "layer_bounds": false }),
            ),
            (
                &["audit", "text-scale", "--scales", "1.5", "2"],
                "audit.text_scale",
                json!({ "scales": [1.5, 2.0] }),
            ),
            (
                &["audit", "screen", "--rules", "unnamed", "target_size"],
                "audit.screen",
                json!({ "rules": ["unnamed", "target_size"] }),
            ),
            (
                &[
                    "window",
                    "screenshot",
                    "-o",
                    "shot.png",
                    "--region",
                    "0,0,40,20",
                ],
                "window.screenshot",
                json!({ "region": { "x": 0.0, "y": 0.0, "width": 40.0, "height": 20.0 } }),
            ),
            (
                &["app", "reload", "--at-least", "restart"],
                "app.reload",
                json!({ "at_least": "restart" }),
            ),
            (
                &[
                    "call",
                    "wait.frames",
                    "--params",
                    r#"{"window":"w1","frames":2}"#,
                ],
                "wait.frames",
                json!({ "window": "w1", "frames": 2 }),
            ),
            (&["call", "session.holds"], "session.holds", json!({})),
            (
                &["element", "tap", "--target", "w1/e5@7f2m"],
                "element.tap",
                json!({ "target": { "element": "w1/e5@7f2m" } }),
            ),
            (
                &[
                    "window", "snapshot", "--window", "w1@7f2m", "--root", "e4@7f2m",
                ],
                "window.snapshot",
                json!({ "window": "w1@7f2m", "query": { "root": "e4@7f2m" } }),
            ),
        ];
        for (line, method, params) in table {
            let call = read(line).unwrap_or_else(|error| panic!("{line:?}: {error}"));
            assert_eq!((call.row.name, &call.params), (*method, params), "{line:?}");
        }
    }

    /// A file an answer gives is written by its path, sent by its name and what it holds, and
    /// refused past what an answer may hold.
    #[test]
    fn a_file_of_an_answer_is_given_by_its_path() {
        let folder = tempfile::tempdir().expect("a temporary directory");
        let path = |name: &str, contents: &[u8]| {
            let path = folder.path().join(name);
            std::fs::write(&path, contents).expect("the file is written");
            path.into_os_string()
                .into_string()
                .expect("a path in UTF-8")
        };
        let (first, second) = (path("a.txt", b"hello"), path("b.txt", b""));
        let call = read(&[
            "dialog", "answer", "--dialog", "d1@7f2m", "--files", &first, &second,
        ])
        .expect("two files");
        assert_eq!(
            call.params,
            json!({ "dialog": "d1@7f2m", "answer": { "files": [
                { "name": "a.txt", "contents": "aGVsbG8=" },
                { "name": "b.txt", "contents": "" },
            ] } })
        );
        let long = path(
            "long",
            &vec![0; flui_protocol::dialog::MAX_ANSWER_BYTES + 1],
        );
        let refused = read(&["dialog", "answer", "--dialog", "d1@7f2m", "--files", &long]);
        assert!(refused.unwrap_err().to_string().contains("answer-path"));
    }

    /// A line that does not say one thing is refused before anything is sent, and the refusal
    /// names what to write.
    #[test]
    fn a_line_that_does_not_say_one_thing_is_refused() {
        let table: &[(&[&str], &str)] = &[
            (&["element", "tap"], "--target"),
            (
                &["element", "tap", "--target", "e5", "--name", "Save"],
                "--name",
            ),
            (
                &["element", "tap", "--element", "e5", "--at", "1,2"],
                "--at",
            ),
            (&["element", "tap", "--name", "Save", "--require"], "--via"),
            (&["element", "tap", "--role", "buttons"], "button"),
            (&["element", "swipe", "--name", "List"], "--direction"),
            (&["wait", "until"], "--appears"),
            (&["wait", "until", "--settled", "--frames", "2"], "--frames"),
            (&["wait", "frames", "--frames", "-2"], "-2"),
            (&["window", "snapshot", "--window", "3"], "`w3@7f2m`"),
            (
                &[
                    "element",
                    "tap",
                    "--target",
                    r#"{"locator":{"rol":"button"}}"#,
                ],
                "takes no `target.locator.rol`",
            ),
            (&["window", "snapshot", "--root", "w1/e5"], "`e12@7f2m`"),
            (&["call", "element.poke"], "element.poke"),
            (&["element", "locate", "--element", "e5"], "--element"),
            (&["element", "type-text", "--name", "Email"], "--text"),
            (&["element", "press-keys", "--keys"], "--keys"),
            (&["clock", "set", "--step-ms", "1.5"], "1.5"),
            (&["clock", "set", "--rate", "inf"], "not a finite number"),
            (&["window"], "snapshot"),
            (&["call", "window.list", "--params", "@none"], "none"),
            (
                &["call", "window.list", "--params", r#"{"window":"w1"}"#],
                "takes no `window`: it has no parameters",
            ),
            (
                &["call", "window.snapshot", "--params", r#"{"max_depth":0}"#],
                "takes no `max_depth`: its parameters are `query`, `window`",
            ),
            (
                &[
                    "call",
                    "element.locate",
                    "--params",
                    r#"{"locator":{"rol":"button"}}"#,
                ],
                "takes no `locator.rol`",
            ),
        ];
        for (line, says) in table {
            let refused = read(line).expect_err("the line says nothing one can send");
            assert_eq!(refused.exit_code(), 2, "{line:?}");
            let shown = refused.to_string();
            assert!(shown.contains(says), "{line:?}: {shown}");
        }
    }
}
