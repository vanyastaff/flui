//! `flui mcp`: the MCP server an AI agent drives a running app with (ADR-0421 §7 to §10).
//!
//! The server is [`flui_driver::mcp`]; this command says which app it drives, asks the
//! `flui run` that started it for what the run answers, and turns the flags into the
//! [`Grant`] of what a model may call. stdout carries the protocol and nothing else, so it
//! prints no banner and no `--json` events; a failure ends the process through the usual
//! error path on stderr.

use std::io;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use clap::builder::{PossibleValuesParser, TypedValueParser as _};
use flui_driver::Interrupt;
use flui_driver::mcp::{App, Grant, Host, IDLE_TIMEOUT, authorities, groups, serve};
use flui_driver::references::Pending;
use flui_driver::trace::{TraceOptions, TraceSummary};
use flui_protocol::error::{ErrorCode, ErrorObject};
use flui_protocol::method::{Authority, Tier};
use flui_protocol::session::LaunchParams;
use serde_json::Value;

use crate::agent::launched::LaunchedRun;
use crate::agent::{Credentials, run};
use crate::commands::drive::trace::{say_kept, say_text_is_left_out};
use crate::error::{CliError, CliResult, ResultExt};
use crate::ui;

/// The arguments of `flui mcp`.
#[derive(clap::Args, Debug)]
pub(crate) struct McpArgs {
    /// Groups of tools to serve beside the core one
    #[arg(
        long,
        value_name = "GROUP",
        value_delimiter = ',',
        value_parser = PossibleValuesParser::new(groups().into_iter().map(Tier::name))
            .map(|name| tier(&name)),
    )]
    caps: Vec<Tier>,

    /// Serve only these tools, of the ones the groups grant (`window_snapshot`)
    #[arg(long, value_name = "TOOL", value_delimiter = ',')]
    tools: Vec<String>,

    /// Leave these tools out
    #[arg(long, value_name = "TOOL", value_delimiter = ',')]
    exclude_tools: Vec<String>,

    /// Let the model reach past the app: `files` lets it name files of the machine the app runs on,
    /// for the app to read or write (`dialog_answer_path`, of the group `control`); `launch` lets it
    /// build and start the project in the working directory, and end it (`app_launch`, of the group
    /// `control`). `references` lets it take and refuse what the tests would change in the project's goldens
    /// and layouts (`references_accept`, of the group `pixels`)
    #[arg(
        long,
        value_name = "AUTHORITY",
        value_delimiter = ',',
        value_parser = PossibleValuesParser::new(authorities().into_iter().map(Authority::name))
            .map(|name| authority(&name)),
    )]
    allow: Vec<Authority>,

    /// Serve only the tools that read the app, and never take the driver's
    /// seat, so a person or a test can drive it meanwhile
    #[arg(long)]
    read_only: bool,

    /// Let the app go after this long without a call, unless a call left
    /// something in it (a paused clock, a recording): `90s`, `5m`, `1h` or
    /// `never`
    #[arg(long, value_name = "TIME", default_value_t = IdleTimeout(Some(IDLE_TIMEOUT)))]
    idle_timeout: IdleTimeout,

    /// Keep a trace of what the model does, for each connection to the app a directory
    /// `mcp-<n>.flui-trace` of its own in this one: `flui drive trace codegen` writes a test from
    /// it. The driver's seat is taken by the first call and kept, unless `--read-only`
    #[arg(long, value_name = "DIR", conflicts_with = "idle_timeout")]
    traces: Option<PathBuf>,

    /// Keep the app's text and what is typed in the traces. Without it a trace holds of them only
    /// what the calls name themselves
    #[arg(long, requires = "traces")]
    keep_text: bool,

    /// Keep the screenshots the calls take, and pictures of the window around each act, wait and
    /// failure, in the traces, its text still left out
    #[arg(long, requires = "traces")]
    keep_captures: bool,

    /// Session file written by `flui run --agent` (default: the nearest
    /// `target/flui-agent.json`, or FLUI_AGENT_ENDPOINT and FLUI_AGENT_TOKEN)
    #[arg(long, value_name = "FILE")]
    session: Option<PathBuf>,
}

fn tier(name: &str) -> Tier {
    groups()
        .into_iter()
        .find(|tier| tier.name() == name)
        .expect("BUG: clap takes the names of `groups` alone")
}

fn authority(name: &str) -> Authority {
    authorities()
        .into_iter()
        .find(|authority| authority.name() == name)
        .expect("BUG: clap takes the names of `authorities` alone")
}

/// How long an idle connection is kept; `None` keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct IdleTimeout(Option<Duration>);

impl FromStr for IdleTimeout {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text == "never" {
            return Ok(Self(None));
        }
        time(text)
            .map(|time| Self(Some(time)))
            .map_err(|_| "expected a time above zero, like `90s`, `5m` or `1h`, or `never`")
    }
}

/// Reads `90s`, `5m` or `1h`, a time above zero.
pub(crate) fn time(text: &str) -> Result<Duration, &'static str> {
    let split = text.len() - text.chars().next_back().map_or(0, char::len_utf8);
    let (number, unit) = text.split_at(split);
    let seconds = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 60 * 60,
        _ => 0,
    };
    number
        .parse::<u32>()
        .ok()
        .map(|number| Duration::from_secs(u64::from(number) * seconds))
        .filter(|time| !time.is_zero())
        .ok_or("expected a time above zero, like `90s`, `5m` or `1h`")
}

impl std::fmt::Display for IdleTimeout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Some(time) = self.0 else {
            return f.write_str("never");
        };
        match time.as_secs() {
            seconds if seconds % 3600 == 0 => write!(f, "{}h", seconds / 3600),
            seconds if seconds % 60 == 0 => write!(f, "{}m", seconds / 60),
            seconds => write!(f, "{seconds}s"),
        }
    }
}

/// Serves MCP on stdio until the client closes stdin or the process is told to stop.
///
/// # Errors
///
/// [`CliError::Usage`] for a tool the flags name that the server does not have or the groups do
/// not grant; an I/O error when stdin or stdout fails.
#[expect(
    clippy::bufreader_stdin,
    reason = "the server moves its input to a reader thread, and a `StdinLock` is not `Send`"
)]
pub(crate) fn execute(args: McpArgs) -> CliResult<()> {
    let grant = Grant {
        tiers: args.caps,
        only: args.tools,
        except: args.exclude_tools,
        authorities: args.allow,
        read_only: args.read_only,
        idle_timeout: args.idle_timeout.0,
        traces: args.traces.map(|dir| {
            TraceOptions::new(dir)
                .keep_text(args.keep_text)
                .keep_captures(args.keep_captures)
        }),
    };
    grant.check().map_err(CliError::Usage)?;
    if grant.traces.is_some() && !args.keep_text {
        // Nobody may read stderr.
        let _ = say_text_is_left_out();
    }
    let project = Project {
        session: args.session,
        launched: None,
    };
    serve(
        io::BufReader::new(io::stdin()),
        io::stdout(),
        &grant,
        project,
        crate::interrupt::for_calls(),
    )
    .context("the MCP session ended with an I/O error")
}

/// The app `flui run --agent` started, found anew at every connection: a restart moves it.
struct Project {
    /// A session file named with `--session`, which wins over discovery.
    session: Option<PathBuf>,
    /// The run a model asked for, whose app wins over both.
    launched: Option<LaunchedRun>,
}

impl Project {
    fn session(&self) -> Option<&Path> {
        self.launched
            .as_ref()
            .and_then(LaunchedRun::session)
            .or(self.session.as_deref())
    }
}

impl Host for Project {
    fn app(&mut self) -> Result<App, ErrorObject> {
        if let Some(ended) = self.launched.as_mut().and_then(LaunchedRun::ended) {
            return Err(ended);
        }
        let credentials =
            Credentials::find(self.session()).map_err(|error| run::no_app(error.to_string()))?;
        Ok(App {
            endpoint: credentials.endpoint,
            token: credentials.token,
        })
    }

    fn run(
        &mut self,
        method: &str,
        params: Value,
        interrupt: &Interrupt,
    ) -> Result<Value, ErrorObject> {
        let mut run = run::connect(self.session(), interrupt)?;
        run::call(&mut run, method, params, interrupt)
    }

    fn references(&mut self) -> Result<Pending, ErrorObject> {
        std::env::current_dir()
            .map_err(CliError::from)
            .and_then(crate::commands::test::pending_of)
            .map_err(|error| {
                let why = format!("no project's tests are found: {error}");
                ErrorObject::new(ErrorCode::NotFound, why)
            })
    }

    fn launch(&mut self, params: &LaunchParams, interrupt: &Interrupt) -> Result<(), ErrorObject> {
        self.end_launched();
        self.launched = Some(LaunchedRun::start(params, interrupt)?);
        Ok(())
    }

    fn end_launched(&mut self) {
        self.launched = None;
    }

    fn kept(&mut self, trace: flui_driver::Result<TraceSummary>) {
        // Nobody may read stderr, and a client that closed it is still served.
        let _ = match trace {
            Ok(trace) => say_kept(&trace),
            Err(error) => ui::warning(format!("a trace ends before the calls did: {error}")),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_idle_timeout_reads_as_it_prints() {
        let seconds = |seconds| IdleTimeout(Some(Duration::from_secs(seconds)));
        for (text, timeout) in [
            ("90s", seconds(90)),
            ("5m", seconds(300)),
            ("1h", seconds(3600)),
            ("never", IdleTimeout(None)),
        ] {
            assert_eq!(text.parse(), Ok(timeout), "{text}");
            assert_eq!(timeout.to_string(), text);
        }
        for text in ["", "m", "5", "0s", "-1m", "5 m", "1.5h", "5м"] {
            assert!(text.parse::<IdleTimeout>().is_err(), "{text}");
        }
    }

    /// The README's table of groups names tools there are, each under the group that lists it.
    #[test]
    fn the_readme_names_the_tools_of_each_group() {
        let readme = include_str!("../../README.md");
        let table = readme
            .split_once("| Group | Tools |\n")
            .and_then(|(_, rest)| rest.split_once("\n\n"))
            .expect("the table of groups")
            .0;
        let mut told = Vec::new();
        for line in table.lines().skip(1) {
            let mut quoted = line.split('`').skip(1).step_by(2);
            let group = if line.starts_with("| core |") {
                Tier::Core
            } else {
                tier(quoted.next().expect("a group"))
            };
            let grant = Grant {
                tiers: vec![group],
                authorities: authorities(),
                ..Grant::default()
            };
            let listed: Vec<String> = grant
                .listed()
                .iter()
                .map(|row| row.method())
                .filter(|method| method.tier == group)
                .map(flui_protocol::method::MethodRow::tool_name)
                .collect();
            for tool in quoted.filter(|word| word.contains('_')) {
                assert!(listed.contains(&tool.to_owned()), "{tool} in {group:?}");
            }
            told.push(group);
        }
        let mut offered = vec![Tier::Core];
        offered.extend(groups());
        assert_eq!(told, offered);
    }
}
