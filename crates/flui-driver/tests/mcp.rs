//! The MCP server: what it lists, what a call comes to, and what becomes of its connections. Each
//! app is a [`ScriptedAgent`] on a local socket, one for each connection the server opens, so a
//! test names the order they are opened in; the client is a person's harness, which writes lines
//! and reads lines.

use std::collections::{BTreeMap, VecDeque};
use std::convert::Infallible;
use std::io::{self, BufReader, Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use flui_driver::Interrupt;
use flui_driver::mcp::{App, Grant, Host, authorities, groups, serve};
use flui_driver::pixels::read_png;
use flui_driver::protocol::dialog::DialogId;
use flui_driver::protocol::error::{ErrorCode, ErrorObject, HandleKind, Retry};
use flui_driver::protocol::framing::{BlobId, Frame};
use flui_driver::protocol::inspect::InspectHandle;
use flui_driver::protocol::method::{Authority, Leaves, METHODS, MethodEffect, Tier};
use flui_driver::protocol::session::{Capabilities, ClientRole, Epoch, LaunchParams};
use flui_driver::protocol::trail::TrailEntryId;
use flui_driver::protocol::tree::{ElementId, ElementRef, WindowId};
use flui_driver::protocol::window::{CaptureSource, Pixels, Screenshot};
use flui_driver::references::Pending;
use flui_driver::rows::{ROWS, Row};
use flui_driver::testing::{Reply, ScriptedAgent};
use flui_driver::trace::TraceSummary;
use flui_foundation::sync::CrossThreadMutex;
use serde_json::{Value, json};

/// How long a test waits for what it expects before it fails.
pub(super) const LIMIT: Duration = Duration::from_secs(20);

/// How many answers a client's pipe holds that it has not read.
const ANSWERS_KEPT: usize = 1024;

type Shared<T> = Arc<CrossThreadMutex<T>>;

/// Makes what reads the changes of a project.
type Project = Shared<Option<Box<dyn Fn() -> Pending + Send>>>;

/// The run that started the app: it names the next of its agents each time the server dials, and
/// answers `app.*` itself.
struct Run {
    agents: Shared<Vec<ScriptedAgent>>,
    dialed: usize,
    /// Whether every connection goes to the first of them.
    one_app: bool,
    asked: Shared<Vec<(String, Value)>>,
    /// What each launch comes to, the next first.
    launches: Shared<VecDeque<Result<ScriptedAgent, ErrorObject>>>,
    /// What `app.process` answers once the app ended.
    ended: Shared<Option<Value>>,
    /// What reads the project's changes, where there is one.
    project: Project,
    /// How often an app was asked for.
    apps_asked_for: Arc<AtomicUsize>,
    kept: Shared<Vec<Result<TraceSummary, String>>>,
}

impl Host for Run {
    fn app(&mut self) -> Result<App, ErrorObject> {
        self.apps_asked_for.fetch_add(1, Ordering::SeqCst);
        let agents = self.agents.lock();
        let agent = agents
            .get(if self.one_app { 0 } else { self.dialed })
            .ok_or_else(|| ErrorObject::new(ErrorCode::Gone, "no app was started"))?;
        self.dialed += 1;
        Ok(App {
            endpoint: agent.endpoint(),
            token: agent.token().to_owned(),
        })
    }

    fn run(
        &mut self,
        method: &str,
        params: Value,
        _interrupt: &Interrupt,
    ) -> Result<Value, ErrorObject> {
        self.asked.lock().push((method.to_owned(), params));
        let ended = self.ended.lock().clone();
        Ok(ended.unwrap_or_else(|| json!({ "state": "running" })))
    }

    fn references(&mut self) -> Result<Pending, ErrorObject> {
        self.project
            .lock()
            .as_ref()
            .map(|project| project())
            .ok_or_else(|| ErrorObject::new(ErrorCode::NotFound, "no project is here"))
    }

    fn launch(&mut self, params: &LaunchParams, _interrupt: &Interrupt) -> Result<(), ErrorObject> {
        let target = json!({ "target": params.target });
        self.asked.lock().push(("app.launch".to_owned(), target));
        let started = self.launches.lock().pop_front().expect("the test has one");
        self.agents.lock().push(started?);
        Ok(())
    }

    fn end_launched(&mut self) {
        self.asked.lock().push(("ended".to_owned(), Value::Null));
    }

    fn kept(&mut self, trace: flui_driver::Result<TraceSummary>) {
        let kept = trace.map_err(|error| error.to_string());
        self.kept.lock().push(kept);
    }
}

/// The server's standard input: the lines a client writes, as they come.
struct Written {
    lines: Receiver<String>,
    rest: Vec<u8>,
    /// How many the server took.
    taken: Arc<AtomicUsize>,
}

impl Read for Written {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.rest.is_empty() {
            let Ok(line) = self.lines.recv() else {
                return Ok(0);
            };
            self.taken.fetch_add(1, Ordering::SeqCst);
            self.rest = line.into_bytes();
        }
        let read = self.rest.len().min(buffer.len());
        buffer[..read].copy_from_slice(&self.rest[..read]);
        self.rest.drain(..read);
        Ok(read)
    }
}

/// Its standard output, a value for each line.
struct Answers {
    line: Vec<u8>,
    answers: SyncSender<Value>,
}

impl Write for Answers {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for byte in bytes {
            if *byte == b'\n' {
                let answer = serde_json::from_slice(&self.line)?;
                self.line.clear();
                self.answers
                    .send(answer)
                    .map_err(|_| io::ErrorKind::BrokenPipe)?;
            } else {
                self.line.push(*byte);
            }
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A client with the server it started.
pub(super) struct Client {
    lines: Option<Sender<String>>,
    answers: Receiver<Value>,
    server: Option<JoinHandle<io::Result<()>>>,
    /// Raised as the server's process is told to end.
    stop: Interrupt,
    agents: Shared<Vec<ScriptedAgent>>,
    asked: Shared<Vec<(String, Value)>>,
    /// What each launch comes to, the next first.
    launches: Shared<VecDeque<Result<ScriptedAgent, ErrorObject>>>,
    /// What `app.process` answers once the app ended.
    ended: Shared<Option<Value>>,
    /// What came of the traces the server kept.
    pub(super) kept: Shared<Vec<Result<TraceSummary, String>>>,
    /// What reads the changes of the project the server was started in.
    pub(super) project: Project,
    /// How often the server asked its host for an app.
    pub(super) apps_asked_for: Arc<AtomicUsize>,
    /// How many of its lines the server took.
    taken: Arc<AtomicUsize>,
    last_id: u64,
}

impl Client {
    /// A client of a server with `grant`, whose connections go to `agents` in turn.
    pub(super) fn start(grant: Grant, agents: Vec<ScriptedAgent>) -> Self {
        Self::start_on(grant, agents, false, ANSWERS_KEPT)
    }

    /// As [`Self::start`], a client whose pipe holds no answer: the server is at the one it writes until
    /// that is read.
    pub(super) fn start_on_a_full_pipe(grant: Grant, agents: Vec<ScriptedAgent>) -> Self {
        Self::start_on(grant, agents, false, 0)
    }

    /// A client whose connections all go to `agent`, which serves that many.
    fn start_on_one(agent: ScriptedAgent) -> Self {
        Self::start_on(Grant::default(), vec![agent], true, ANSWERS_KEPT)
    }

    fn start_on(
        grant: Grant,
        agents: Vec<ScriptedAgent>,
        one_app: bool,
        answers_kept: usize,
    ) -> Self {
        let (lines, written) = mpsc::channel();
        let (answers, read) = mpsc::sync_channel(answers_kept);
        let taken = Arc::default();
        let agents = Arc::new(CrossThreadMutex::new(agents));
        let asked = Shared::default();
        let launches = Shared::default();
        let ended = Shared::default();
        let kept = Shared::default();
        let project = Project::default();
        let apps_asked_for = Arc::<AtomicUsize>::default();
        let run = Run {
            agents: Arc::clone(&agents),
            dialed: 0,
            one_app,
            asked: Arc::clone(&asked),
            launches: Arc::clone(&launches),
            ended: Arc::clone(&ended),
            kept: Arc::clone(&kept),
            project: Arc::clone(&project),
            apps_asked_for: Arc::clone(&apps_asked_for),
        };
        let input = BufReader::new(Written {
            lines: written,
            rest: Vec::new(),
            taken: Arc::clone(&taken),
        });
        let output = Answers {
            line: Vec::new(),
            answers,
        };
        let stop = Interrupt::new();
        let told = stop.clone();
        let server = thread::spawn(move || serve(input, output, &grant, run, &told));
        Self {
            lines: Some(lines),
            answers: read,
            server: Some(server),
            stop,
            agents,
            asked,
            launches,
            ended,
            kept,
            project,
            apps_asked_for,
            taken,
            last_id: 0,
        }
    }

    pub(super) fn write(&self, line: impl std::fmt::Display) {
        self.lines
            .as_ref()
            .expect("the client writes until it leaves")
            .send(format!("{line}\n"))
            .expect("the server reads");
    }

    /// Sends a request and gives its id.
    pub(super) fn send(&mut self, method: &str, params: &Value) -> u64 {
        self.last_id += 1;
        self.write(json!({
            "jsonrpc": "2.0",
            "id": self.last_id,
            "method": method,
            "params": params,
        }));
        self.last_id
    }

    /// Has the server's process told to end, and waits for that with the input open.
    pub(super) fn stops_the_server(mut self) {
        self.stop.raise();
        let server = self.server.take().expect("the server is joined once");
        let ended = server.join().expect("the server does not panic");
        ended.expect("the server ends as it is told");
    }

    /// Closes the input, as one that leaves, and goes on reading.
    pub(super) fn leaves(&mut self) {
        self.lines = None;
    }

    /// The role the server said hello in to the `nth` of the client's agents.
    pub(super) fn role_of(&self, nth: usize) -> Option<ClientRole> {
        self.agents.lock()[nth].role()
    }

    /// Takes no answer any more, as one whose process is gone. The server hears of it as it writes the
    /// next, and ends with that failure, which this gives.
    pub(super) fn goes(mut self) -> io::Error {
        drop(std::mem::replace(&mut self.answers, mpsc::channel().1));
        self.send("ping", &json!({}));
        let server = self.server.take().expect("the server is joined once");
        let ended = server.join().expect("the server does not panic");
        ended.expect_err("nobody reads")
    }

    /// The next line the server writes.
    pub(super) fn answer(&self) -> Value {
        self.answers
            .recv_timeout(LIMIT)
            .expect("the server answers in time")
    }

    /// The answer to a request, matched by its id.
    pub(super) fn request(&mut self, method: &str, params: &Value) -> Value {
        let id = self.send(method, params);
        let answer = self.answer();
        assert_eq!(answer["id"], id, "{answer}");
        answer
    }

    /// The result of a tool's call.
    pub(super) fn call(&mut self, tool: &str, arguments: Value) -> Value {
        let mut answer = self.request(
            "tools/call",
            &json!({ "name": tool, "arguments": arguments }),
        );
        assert_eq!(answer["error"], Value::Null, "{answer}");
        let result = answer["result"].take();
        let is_lines = ROWS
            .iter()
            .any(|row| row.method().tool_name() == tool && row.is_lines());
        if is_lines && result["isError"] == false {
            assert_eq!(
                result["structuredContent"],
                Value::Null,
                "elements are read as lines alone"
            );
            return result;
        }
        let text: Value = serde_json::from_str(text_of(&result)).expect("the answer's JSON");
        assert_eq!(
            text, result["structuredContent"],
            "the text and the structured content are one answer"
        );
        result
    }

    /// The error object of a call that is refused.
    pub(super) fn refused(&mut self, tool: &str, arguments: Value) -> Value {
        let mut result = self.call(tool, arguments);
        assert_eq!(result["isError"], true, "{result}");
        result["structuredContent"].take()
    }

    pub(super) fn tools(&mut self) -> Vec<Value> {
        let mut answer = self.request("tools/list", &json!({}));
        match answer["result"]["tools"].take() {
            Value::Array(tools) => tools,
            other => panic!("no list of tools: {other}"),
        }
    }

    pub(super) fn role(&self, agent: usize) -> Option<ClientRole> {
        self.agents.lock()[agent].role()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.lines = None;
        let Some(server) = self.server.take() else {
            return;
        };
        let ended = server.join().expect("the server does not panic");
        if !thread::panicking() {
            ended.expect("the server ends with its input");
        }
    }
}

/// `node` as a tree holds it, `depth` levels below a root.
fn placed(depth: u32, mut node: Value) -> Value {
    node["depth"] = json!(depth);
    node
}

/// The answer's text: the last of a result's blocks that is one.
pub(super) fn text_of(result: &Value) -> &str {
    let blocks = result["content"].as_array().expect("a result has content");
    let last = blocks.iter().rfind(|block| block["type"] == "text");
    let text = last.and_then(|block| block["text"].as_str());
    text.expect("the answer is a text block")
}

/// An app of one window that answers a request by `script`.
pub(super) fn app(script: impl FnMut(&str, &Value) -> Reply + Send + 'static) -> ScriptedAgent {
    let methods: Vec<&str> = METHODS.iter().map(|row| row.name).collect();
    let mut script = script;
    ScriptedAgent::start(
        &methods,
        Box::new(move |name, params| match name {
            "window.list" => Reply::Result(json!({ "windows": ["w1"] })),
            _ => script(name, params),
        }),
    )
    .expect("the stand-in binds its endpoint")
}

/// As [`app`], and what it was asked.
fn recorded(
    script: impl FnMut(&str, &Value) -> Reply + Send + 'static,
) -> (ScriptedAgent, Shared<Vec<(String, Value)>>) {
    let heard = Shared::default();
    let log: Shared<Vec<(String, Value)>> = Arc::clone(&heard);
    let mut script = script;
    let agent = app(move |name, params| {
        log.lock().push((name.to_owned(), params.clone()));
        script(name, params)
    });
    (agent, heard)
}

fn every_tier() -> Grant {
    Grant {
        tiers: Tier::ALL.to_vec(),
        ..Grant::default()
    }
}

/// All a person can grant.
fn everything() -> Grant {
    Grant {
        authorities: authorities(),
        ..every_tier()
    }
}

fn tapped() -> Reply {
    Reply::Result(json!({ "via": "synthetic", "effect": { "kind": "ran" } }))
}

fn read() -> Reply {
    Reply::Result(json!({ "entries": [] }))
}

fn names(tools: &[Value]) -> Vec<&str> {
    tools
        .iter()
        .map(|tool| tool["name"].as_str().expect("a tool has a name"))
        .collect()
}

/// The most bytes the core tools' descriptions and parameters take of a model's context.
/// About 2 KiB a tool.
const CORE_BYTES: usize = 25 << 10;

#[test]
fn with_no_flag_the_core_methods_are_the_tools() {
    let mut client = Client::start(Grant::default(), Vec::new());
    let tools = client.tools();
    assert_eq!(
        names(&tools),
        [
            "audit_screen",
            "element_locate",
            "element_perform_action",
            "element_press_keys",
            "element_scroll_into_view",
            "element_tap",
            "element_type_text",
            "session_close",
            "wait_until",
            "window_list",
            "window_log",
            "window_screenshot",
            "window_snapshot",
        ]
    );
    let close = tools.iter().find(|tool| tool["name"] == "session_close");
    let takes = &close.expect("it is listed")["inputSchema"]["properties"];
    assert_eq!(takes, &json!({}), "the server started no app to keep");
    let read_by_a_model: usize = tools
        .iter()
        .map(|tool| tool["description"].to_string().len() + tool["inputSchema"].to_string().len())
        .sum();
    assert!(
        read_by_a_model <= CORE_BYTES,
        "the core tools take {read_by_a_model} bytes"
    );
}

/// Every method is a tool of some grant or left out for a stated reason, and each tool says what
/// the protocol says of its method.
#[test]
fn every_tool_is_described_by_its_method() {
    let mut client = Client::start(everything(), Vec::new());
    let tools: BTreeMap<String, Value> = client
        .tools()
        .into_iter()
        .map(|tool| (tool["name"].as_str().expect("a name").to_owned(), tool))
        .collect();
    let mut left_out = Vec::new();
    for row in METHODS {
        let Some(tool) = tools.get(&row.tool_name()) else {
            left_out.push(row.name);
            continue;
        };
        let name = row.name;
        assert!(
            tool["description"]
                .as_str()
                .is_some_and(|it| !it.is_empty()),
            "{name}"
        );
        let input = &tool["inputSchema"];
        assert_eq!(input["type"], "object", "{name}");
        assert_eq!(input["additionalProperties"], false, "{name}");
        assert!(input["properties"].is_object(), "{name}");
        let is_lines = Row::find(name).expect("its row").is_lines();
        let output = &tool["outputSchema"];
        if is_lines {
            assert_eq!(output, &Value::Null, "{name} answers with text");
        } else {
            assert_eq!(output["type"], "object", "{name}");
        }
        let written = tool.to_string();
        assert!(!input.to_string().contains("\"os\""), "{name}: {input}");
        for absent in ["\"$schema\"", "(ADR-", "\"format\"", ":null"] {
            assert!(!written.contains(absent), "{name}: {absent} in {written}");
        }
        for unmarked in ["^w[1-9]", "^e[1-9]", "^t[1-9]"] {
            assert!(
                !written.contains(unmarked),
                "{name}: a client that checks a handle would refuse its mark: {written}"
            );
        }
        // What a description quotes, a client sends.
        for quoted in written.split('`').skip(1).step_by(2) {
            let is_handle = quoted.parse::<WindowId>().is_ok()
                || quoted.parse::<ElementId>().is_ok()
                || quoted.parse::<ElementRef>().is_ok()
                || quoted.parse::<TrailEntryId>().is_ok()
                || quoted.parse::<InspectHandle>().is_ok()
                || quoted.parse::<DialogId>().is_ok();
            assert!(!is_handle, "{name}: `{quoted}` does not say its run");
        }
        if let Some(said) = input["properties"]["since"]["description"].as_str() {
            // The entry of `app_trail` is a handle, which says its own run.
            assert_eq!(
                said.ends_with("; needs `window`"),
                name != "app.trail",
                "{name}: {said}"
            );
        }
        if let Some(said) = input["properties"]["window"]["description"].as_str() {
            // The others say themselves what a call with no window means.
            let is_one_windows = !matches!(
                name,
                "app.trail" | "element.press_keys" | "events.unsubscribe" | "recording.start"
            );
            assert_eq!(
                said.ends_with("; the app's only one when left out"),
                is_one_windows,
                "{name}: {said}"
            );
        }
        let point = &input["$defs"]["LogicalPoint"];
        if !point.is_null() {
            let said = point["description"].as_str().expect("a description");
            assert!(said.contains("needs `window`"), "{name}: {said}");
        }
        let targets = input["$defs"]["Target"]["oneOf"].as_array();
        for point in targets
            .into_iter()
            .flatten()
            .map(|target| &target["properties"]["point"])
        {
            assert!(
                point.is_null() || point["required"] == json!(["window", "at"]),
                "{name}: {point}"
            );
        }
        let hints = &tool["annotations"];
        let leaves_nothing = matches!(row.leaves, Leaves::Nothing);
        assert_eq!(
            hints["readOnlyHint"],
            row.effect == MethodEffect::ReadOnly && leaves_nothing,
            "{name}"
        );
        assert_eq!(hints["destructiveHint"], row.effect.changes_app(), "{name}");
        assert_eq!(hints["openWorldHint"], row.effect.changes_app(), "{name}");
        assert!(hints["idempotentHint"].is_boolean(), "{name}");
    }
    assert_eq!(
        tools.len() + left_out.len(),
        METHODS.len(),
        "no tool is without its method"
    );
    assert_eq!(
        left_out,
        [
            // It reaches past the app, and nothing composes it yet.
            // Events and recordings are streams.
            "events.subscribe",
            "events.unsubscribe",
            "perf.expect",
            "recording.start",
            "recording.stop",
            "session.attach",
        ]
    );
}

/// The four hints by the kind of row (ADR-0486 §3).
#[test]
fn the_hints_say_what_a_call_leaves() {
    let mut client = Client::start(every_tier(), Vec::new());
    let tools = client.tools();
    let table = [
        // The tool, then read-only, destructive, idempotent and open world.
        ("window_snapshot", [true, false, true, false]),
        ("element_tap", [false, true, false, true]),
        ("perf_start", [false, false, false, false]),
        ("clock_set", [false, true, false, true]),
        ("app_check", [false, true, false, true]),
        ("app_explore", [false, true, false, true]),
        ("app_reload", [false, true, false, true]),
        ("app_process", [true, false, true, false]),
    ];
    for (name, expected) in table {
        let tool = tools
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap_or_else(|| panic!("{name} is listed"));
        let hints = [
            "readOnlyHint",
            "destructiveHint",
            "idempotentHint",
            "openWorldHint",
        ]
        .map(|hint| {
            tool["annotations"][hint]
                .as_bool()
                .expect("every hint is written")
        });
        assert_eq!(hints, expected, "{name}");
    }
}

/// A tool that can leave something in the app comes with the one that says what is left, and a
/// read-only server lists neither what acts nor what leaves.
#[test]
fn the_grant_decides_what_is_listed() {
    let listed = |grant: Grant| -> Vec<String> {
        grant
            .listed()
            .iter()
            .map(|row| row.method().tool_name())
            .collect()
    };
    let has = |names: &[String], name: &str| names.iter().any(|listed| listed == name);

    let control = listed(Grant {
        tiers: vec![Tier::Control],
        ..Grant::default()
    });
    assert!(has(&control, "clock_set") && has(&control, "session_holds"));
    assert!(has(&control, "element_tap"), "the core is always in");
    assert!(!has(&control, "perf_start"));

    let perf = listed(Grant {
        tiers: vec![Tier::Perf],
        ..Grant::default()
    });
    assert!(has(&perf, "perf_start") && has(&perf, "session_holds"));

    let only = listed(Grant {
        only: vec!["window_snapshot".into(), "element_tap".into()],
        except: vec!["element_tap".into()],
        ..Grant::default()
    });
    assert_eq!(only, ["window_snapshot"]);

    let read_only = Grant {
        read_only: true,
        ..every_tier()
    };
    for row in read_only.listed() {
        assert!(
            ClientRole::Observer.may_call(row.method().effect),
            "{}",
            row.name
        );
    }
    assert!(has(&listed(read_only), "window_snapshot"));
}

/// Every group a person is offered adds a tool to the list, and a tier left out adds none, so no
/// group is granted in vain.
#[test]
fn every_group_offered_adds_a_tool() {
    let tools = |tier: Tier| {
        let tiers = vec![tier];
        Grant {
            tiers,
            ..Grant::default()
        }
        .listed()
        .len()
    };
    let core = Grant::default().listed().len();
    let offered = groups();
    for &tier in Tier::ALL {
        assert_eq!(tools(tier) > core, offered.contains(&tier), "{tier:?}");
    }
}

/// The tool that says what a call left comes with every group that has a tool that leaves
/// something, and with no other.
#[test]
fn session_holds_is_listed_with_every_tier_that_can_leave_a_hold() {
    let leaving: Vec<Tier> = groups()
        .into_iter()
        .filter(|tier| {
            let grant = Grant {
                tiers: vec![*tier],
                ..Grant::default()
            };
            let listed = grant.listed();
            let leaves = listed
                .iter()
                .any(|row| matches!(row.method().leaves, Leaves::Touches(_) | Leaves::Makes(_)));
            let is_told = listed.iter().any(|row| row.name == "session.holds");
            assert!(
                is_told || !leaves,
                "{tier:?} leaves a hold nobody can ask of"
            );
            leaves
        })
        .collect();
    assert_eq!(leaving, [Tier::Control, Tier::Input, Tier::Perf]);
}

#[test]
fn a_grant_that_names_what_it_does_not_give_is_refused() {
    let only = |name: &str, grant: Grant| {
        Grant {
            only: vec![name.to_owned()],
            ..grant
        }
        .check()
    };
    assert_eq!(only("window_snapshot", Grant::default()), Ok(()));
    assert_eq!(only("clock_set", every_tier()), Ok(()));
    assert_eq!(only("session_close", Grant::default()), Ok(()));
    let files = Grant {
        authorities: vec![Authority::Files],
        ..every_tier()
    };
    assert_eq!(only("dialog_answer_path", files), Ok(()));
    let read_only = Grant {
        read_only: true,
        ..Grant::default()
    };
    assert_eq!(only("window_snapshot", read_only.clone()), Ok(()));
    let refused = [
        (
            only("window_snapshots", Grant::default()),
            "no tool is named",
        ),
        (only("snapshot", Grant::default()), "no tool is named"),
        (only("clock_set", Grant::default()), "`control`"),
        (only("app_launch", every_tier()), "authority `launch`"),
        (only("session_attach", every_tier()), "reaches past the app"),
        (only("recording_start", every_tier()), "flui record"),
        (only("events_subscribe", every_tier()), "journal"),
        (
            only("dialog_answer_path", every_tier()),
            "authority `files`",
        ),
        (
            Grant {
                authorities: vec![Authority::Files],
                ..Grant::default()
            }
            .check(),
            "it is for `dialog_answer_path` of the `control` group",
        ),
        (
            Grant {
                read_only: true,
                ..everything()
            }
            .check(),
            "which the server was told to leave out",
        ),
        (
            Grant {
                authorities: vec![Authority::Attach],
                ..every_tier()
            }
            .check(),
            "has none that does",
        ),
        (only("element_tap", read_only), "read-only"),
        (
            Grant {
                except: vec!["tap".to_owned()],
                ..Grant::default()
            }
            .check(),
            "no tool is named",
        ),
    ];
    for (checked, why) in refused {
        let error = checked.expect_err(why);
        assert!(error.contains(why), "{error}");
    }
}

/// A model that only reads leaves the driver's seat to a person: the seat is taken by the first
/// call that acts, and each later call goes over the connection its role needs.
#[test]
fn a_read_observes_and_an_act_drives() {
    let (observed, read_calls) = recorded(|_, _| read());
    let (driven, acts) = recorded(|_, _| tapped());
    let mut client = Client::start(Grant::default(), vec![observed, driven]);
    client.call("window_log", json!({}));
    assert_eq!(client.role(0), Some(ClientRole::Observer));
    assert_eq!(client.role(1), None, "a read takes no seat");
    let result = client.call(
        "element_tap",
        json!({ "target": { "element": "w1/e3@0001" }, "snapshot": "none" }),
    );
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(
        text_of(&result),
        "{\"effect\":{\"kind\":\"ran\"},\"via\":\"synthetic\"}\n"
    );
    assert_eq!(client.role(1), Some(ClientRole::Driver));
    client.call("window_log", json!({}));
    let heard = |calls: &Shared<Vec<(String, Value)>>| -> Vec<String> {
        calls.lock().iter().map(|(name, _)| name.clone()).collect()
    };
    assert_eq!(heard(&read_calls), ["window.log", "window.log"]);
    assert_eq!(heard(&acts), ["element.tap"]);
}

/// A window left out is the app's only one, in every place a call names one, and an act that says
/// nothing of a reading answers with what changed.
#[test]
fn what_a_call_leaves_out_is_filled_in() {
    let (observed, reads) = recorded(|_, _| read());
    let (driven, acts) = recorded(|_, _| tapped());
    let mut client = Client::start(every_tier(), vec![observed, driven]);
    client.call("window_log", json!({ "max_entries": 4 }));
    assert_eq!(
        reads.lock().as_slice(),
        [(
            "window.log".to_owned(),
            json!({ "window": "w1", "max_entries": 4 })
        )]
    );
    client.call("element_tap", json!({ "target": { "element": "e3@0001" } }));
    client.call(
        "element_drag_to",
        json!({
            "target": { "element": "e3@0001" },
            "to": { "point": { "at": { "x": 1.0, "y": 2.0 } } },
            "snapshot": "none",
        }),
    );
    let acts = acts.lock();
    assert_eq!(acts[0].1["target"]["element"], "w1/e3");
    assert_eq!(acts[0].1["snapshot"], "delta");
    assert_eq!(acts[1].1["to"]["point"]["window"], "w1");
    assert!(
        acts[1].1.get("snapshot").is_none_or(|it| it == "none"),
        "a reading that was named stands: {}",
        acts[1].1
    );
}

#[test]
fn an_app_of_several_windows_is_asked_which() {
    let agent = |windows: Value| {
        ScriptedAgent::start(
            &["window.list", "window.log"],
            Box::new(move |name, _| match name {
                "window.list" => Reply::Result(json!({ "windows": windows })),
                _ => panic!("nothing is read from a window that was not named"),
            }),
        )
        .expect("the stand-in binds its endpoint")
    };
    let mut client = Client::start(Grant::default(), vec![agent(json!(["w1", "w3"]))]);
    let error = client.refused("window_log", json!({}));
    assert_eq!(error["code"], "invalid_argument");
    let message = error["message"].as_str().expect("a message");
    assert!(
        message.contains("(w1@0001, w3@0001)") && message.contains("`w1/e12@0001`"),
        "each as a call takes it: {message}"
    );

    let mut client = Client::start(Grant::default(), vec![agent(json!([]))]);
    let error = client.refused("window_log", json!({}));
    assert_eq!(
        (&error["code"], &error["retry"]),
        (&json!("not_found"), &json!("soon"))
    );
}

/// An app that starts answers before it has a window. The first call means the window that comes, however
/// soon after the start it is made.
#[test]
fn a_call_right_after_the_start_waits_for_the_apps_window() {
    let mut started = None;
    let starts = ScriptedAgent::start(
        &["window.list", "window.log"],
        Box::new(move |name, params| match name {
            // Longer than one try to connect takes.
            "window.list"
                if started.get_or_insert_with(Instant::now).elapsed() < Duration::from_secs(1) =>
            {
                Reply::Result(json!({ "windows": [], "starting": true }))
            }
            "window.list" => Reply::Result(json!({ "windows": ["w1"] })),
            _ => {
                assert_eq!(params["window"], "w1");
                read()
            }
        }),
    )
    .expect("the stand-in binds its endpoint");
    let mut client = Client::start(Grant::default(), vec![starts]);
    client.call("window_log", json!({}));
}

/// A pixel of the image is a logical pixel of the window, so the point read off it is the point to
/// tap, and the image is one the model's API does not scale again.
#[test]
fn a_screenshots_pixel_is_a_point_of_the_window() {
    // The device pixels and their scale, what the call allows, and the size and scale sent.
    let table = [
        ((40, 20), 1.0, json!({}), (40, 20), 1.0),
        ((40, 20), 2.0, json!({}), (20, 10), 1.0),
        ((30, 15), 1.5, json!({}), (20, 10), 1.0),
        // A display with fewer pixels than points: all of them, and how many a point is.
        ((20, 10), 0.5, json!({}), (20, 10), 0.5),
        ((56, 28), 0.5, json!({ "max_tokens": 1 }), (28, 14), 0.25),
        ((1920, 1080), 1.0, json!({}), (1456, 819), 1456.0 / 1920.0),
        ((56, 28), 1.0, json!({ "max_tokens": 1 }), (28, 14), 0.5),
        (
            (1920, 1080),
            1.0,
            json!({ "max_tokens": 3000 }),
            (1920, 1080),
            1.0,
        ),
    ];
    let of_each = ["window_screenshot", "window_rendered_screenshot"]
        .into_iter()
        .flat_map(|tool| table.iter().map(move |row| (tool, row.clone())));
    for (tool, ((width, height), scale, arguments, sent, sent_scale)) in of_each {
        let colour = [10, 200, 30, 255];
        let shot = Screenshot::new(
            CaptureSource::Presented,
            width,
            height,
            scale,
            Pixels::rgba8(colour.repeat((width * height) as usize)),
        )
        .frame(Some(7));
        let agent = app(move |_, params| {
            assert_eq!(
                params,
                &json!({ "window": "w1" }),
                "the budget is not the app's"
            );
            Reply::Screenshot(shot.clone())
        });
        let mut client = Client::start(every_tier(), vec![agent]);
        let result = client.call(tool, arguments);
        let block = &result["content"][1];
        assert_eq!(block["type"], "image", "{result}");
        assert_eq!(block["mimeType"], "image/png");
        let data = block["data"].as_str().expect("its data");
        let png = STANDARD.decode(data).expect("base64");
        assert_eq!(
            result["structuredContent"],
            json!({
                "source": "presented", "width": sent.0, "height": sent.1, "scale": sent_scale,
                "frame": 7, "blob": { "id": 1, "bytes": png.len(), "media": "image/png" },
            })
        );
        let file = tempfile::NamedTempFile::new().expect("a file");
        std::fs::write(&file, png).expect("written");
        let image = read_png(file.path()).expect("a PNG");
        assert_eq!((image.width(), image.height()), sent);
        assert_eq!(image.pixel(sent.0 - 1, sent.1 - 1), Some(colour));
    }
}

/// What the app calls a picture and is none is refused: no client could show it.
#[test]
fn a_screenshot_that_is_no_picture_is_refused() {
    let agent = app(|_, _| Reply::ResultThenBytes {
        result: json!({
            "source": "presented", "width": 2, "height": 1, "scale": 1.0,
            "blob": { "id": 1, "bytes": 4, "media": Screenshot::MEDIA },
        }),
        bytes: Frame::Payload {
            id: BlobId::new(1),
            bytes: b"text".to_vec(),
        }
        .into_runs()
        .concat(),
    });
    let mut client = Client::start(Grant::default(), vec![agent]);
    let error = client.refused("window_screenshot", json!({}));
    assert_eq!(error["code"], "platform", "{error}");
    let message = error["message"].as_str().expect("a message");
    assert!(message.contains("holds 8 bytes, not 4"), "{message}");
}

/// A model reads elements as lines, whichever answer holds them: a tree, matches, what an act
/// changed, what a wait found.
#[test]
fn elements_are_read_as_lines() {
    let button = |id: &str, name: &str| {
        json!({
            "id": id, "role": "button", "native_role": "button", "name": name,
            "actions": ["invoke"],
        })
    };
    let answers = [
        (
            "window_snapshot",
            json!({}),
            json!({
                "revision": 7, "truncated": false,
                "nodes": [
                    {
                        "depth": 0, "id": "e1", "role": "window", "native_role": "window",
                        "name": "Notes", "window": "w1",
                    },
                    placed(1, button("e3", "Save")),
                ],
            }),
            "- window \"Notes\" [ref=e1@0001] [window=w1@0001]\n\
             \x20 - button \"Save\" [ref=e3@0001] [actions=invoke]\n",
        ),
        (
            "element_locate",
            json!({ "locator": { "role": "button" } }),
            json!({
                "matches": [{ "element": "w1/e3", "revision": 7, "node": button("e3", "Save") }],
                "omitted": 2,
            }),
            "- button \"Save\" [ref=e3@0001] [actions=invoke]\n(2 more)\n",
        ),
        (
            "element_tap",
            json!({ "target": { "element": "e3@0001" } }),
            json!({
                "via": "synthetic", "effect": { "kind": "ran" },
                "snapshot": { "delta": {
                    "from": 7, "to": 9, "truncated": true,
                    "appeared": [button("e8", "Undo")],
                    "gone": ["w1/e5", "w1/e6"],
                    "changed": [{ "node": button("e3", "Saved"), "changed": ["name", "state"] }],
                } },
            }),
            "{\"effect\":{\"kind\":\"ran\"},\"via\":\"synthetic\"}\n\
             appeared:\n\
             - button \"Undo\" [ref=e8@0001] [actions=invoke]\n\
             changed:\n\
             - button \"Saved\" [ref=e3@0001] [actions=invoke] (name, state)\n\
             gone:\n\
             - e5@0001\n\
             - e6@0001\n\
             (more changed than is said here: read the window)\n",
        ),
        (
            "element_tap",
            json!({ "target": { "element": "e3@0001" } }),
            json!({
                "via": "synthetic", "effect": { "kind": "ran" },
                "snapshot": { "delta": { "from": 7, "to": 7 } },
            }),
            "{\"effect\":{\"kind\":\"ran\"},\"via\":\"synthetic\"}\n\
             (no element appeared, went or changed)\n",
        ),
        (
            "element_tap",
            json!({ "target": { "element": "e3@0001" }, "snapshot": "full" }),
            json!({
                "via": "synthetic", "effect": { "kind": "ran" },
                "snapshot": { "full": {
                    "truncated": true, "nodes": [placed(0, button("e3", "Save"))],
                } },
            }),
            "{\"effect\":{\"kind\":\"ran\"},\"via\":\"synthetic\"}\n\
             - button \"Save\" [ref=e3@0001] [actions=invoke]\n\
             (some elements were left out: read again with one of those above as the root to see \
             inside it)\n",
        ),
        (
            "wait_until",
            json!({ "condition": { "appears": { "role": "button" } } }),
            json!({
                "end": "satisfied", "frames": 2,
                "observation": { "revision": 8, "count": 3, "matched": [button("e3", "Save")] },
            }),
            "{\"end\":\"satisfied\",\"frames\":2}\n\
             - button \"Save\" [ref=e3@0001] [actions=invoke]\n\
             (2 more)\n",
        ),
        (
            "element_tap",
            json!({ "target": { "element": "e3@0001" } }),
            json!({
                "via": "synthetic", "effect": { "kind": "ran" },
                "trail": { "since": "t40", "omitted": 3, "framework": 6, "entries": [
                    { "id": "t41", "kind": "handler", "name": "notes::Home::build::{{closure}}",
                      "at": { "file": "src/lib.rs", "line": 46, "column": 26 } },
                    { "id": "t44", "kind": "write", "times": 2, "readers": 1,
                      "at": { "file": "src/lib.rs", "line": 47, "column": 19 } },
                    { "id": "t45", "kind": "mark", "text": "text = \"a\nb\u{1b}[2J\"",
                      "at": { "file": "src/lib.rs", "line": 48, "column": 9 } },
                    { "id": "t46", "kind": "key", "taken": true },
                    { "id": "t47", "kind": "build", "name": "notes::Home",
                      "at": { "file": "src/lib.rs", "line": 30, "column": 5 } },
                ] },
                "snapshot": { "delta": { "from": 7, "to": 7 } },
            }),
            "{\"effect\":{\"kind\":\"ran\"},\"via\":\"synthetic\"}\n\
             ran, up to entry t47@0001, 6 of the framework's own left out:\n\
             - handler notes::Home::build at src/lib.rs:46:26\n\
             - write at src/lib.rs:47:19, 1 reader, 2 times\n\
             - mark text = \"a\\nb\\u{1b}[2J\" at src/lib.rs:48:9\n\
             - key, taken\n\
             - build notes::Home at src/lib.rs:30:5\n\
             (3 more: `app.trail`, a `control` tool, since t47@0001)\n\
             (no element appeared, went or changed)\n",
        ),
        (
            "element_press_keys",
            json!({ "keys": ["F5"] }),
            json!({
                "via": "synthetic", "effect": { "kind": "ran" },
                "trail": {
                    "since": "t47", "framework": 2,
                    "entries": [{ "id": "t50", "kind": "key", "taken": false }],
                    "marks_unseen": "compiled_out",
                },
            }),
            "{\"effect\":{\"kind\":\"ran\"},\"via\":\"synthetic\"}\n\
             ran, up to entry t50@0001, 2 of the framework's own left out:\n\
             - key, not taken\n\
             (no handler of the app was seen to run, up to entry t50@0001)\n\
             (a `mark!` is no code in this build, without debug assertions)\n",
        ),
        (
            "element_tap",
            json!({ "target": { "element": "e3@0001" } }),
            json!({
                "via": "synthetic", "effect": { "kind": "ran" },
                "trail": {
                    "since": "t50", "entries": [], "input_waits": true, "marks_unseen": "no_layer",
                },
            }),
            "{\"effect\":{\"kind\":\"ran\"},\"via\":\"synthetic\"}\n\
             (some input still waits, as a tap does for a double tap's second and a wheel for its \
             end: what it runs is in `app.trail`, a `control` tool, since t50@0001)\n\
             (no `mark!` is kept: the app's log is set up without `flui_log::marks::layer`)\n",
        ),
        (
            "app_trail",
            json!({ "since": "t50@0001" }),
            json!({ "since": "t50", "entries": [] }),
            "(nothing of the app ran since entry t50@0001)\n",
        ),
        (
            "app_trail",
            json!({ "since": "t50@0001" }),
            json!({ "since": "t50", "entries": [], "framework": 5 }),
            "(nothing of the app ran since entry t50@0001)\n\
             (5 of the framework's own ran: `app.trail`, a `control` tool, with \
             `include_framework`)\n",
        ),
        (
            "app_trail",
            json!({ "since": "t50@0001", "max_entries": 0 }),
            json!({ "since": "t50", "entries": [], "omitted": 4 }),
            "(4 more: `app.trail`, a `control` tool, since t50@0001)\n",
        ),
        (
            "app_trail",
            json!({ "since": "t50@0001", "include_framework": true }),
            json!({ "since": "t50", "dropped": 9, "entries": [
                { "id": "t60", "kind": "handler", "framework": true, "name": "flui_material::button::press" },
            ] }),
            "ran, up to entry t60@0001:\n\
             - handler flui_material::button::press (the framework's own)\n\
             (9 earlier are gone)\n",
        ),
    ];
    for (tool, arguments, answer, said) in answers {
        let mut client = Client::start(
            every_tier(),
            vec![app(move |_, _| Reply::Result(answer.clone()))],
        );
        assert_eq!(text_of(&client.call(tool, arguments)), said, "{tool}");
    }
}

/// Where an element stands is read as a few lines: the distance, whose doing it is and the line to
/// change, and of the gaps the odd one alone.
#[test]
fn where_an_element_stands_is_a_few_lines() {
    let part = |node: &str, kind: &str, set: &str, line: u32| {
        json!({
            "node": node, "kind": kind, "set": set,
            "made_at": { "file": "src/toolbar.rs", "line": line, "column": 9 },
        })
    };
    let gap = |after: &str, before: &str, extra: Option<Value>| {
        let spacing = json!({ "by": part("r12", "RenderFlex", "spacing=8", 20), "size": 8.0 });
        let size = if extra.is_some() { 12.0 } else { 8.0 };
        json!({
            "after": after, "before": before, "size": size,
            "parts": std::iter::once(spacing).chain(extra).collect::<Vec<_>>(),
        })
    };
    let padded = json!({ "by": part("r40", "RenderPadding", "padding=left 4", 31), "size": 4.0 });
    let answer = json!({
        "frame": 412,
        "element": "w1/e9",
        "rect": { "x": 120.0, "y": 40.0, "width": 96.0, "height": 36.0 },
        "placed": {
            "content": part("r33", "RenderParagraph", "", 26),
            "rect": { "x": 142.0, "y": 48.0, "width": 64.0, "height": 19.0 },
            "against": part("r20", "RenderDecoratedBox", "", 24),
            "around": { "x": 120.0, "y": 40.0, "width": 96.0, "height": 36.0 },
            "insets": { "left": 22.0, "right": 10.0, "top": 8.0, "bottom": 9.0 },
            "right": 6.0,
            "down": -0.5,
            "shifts": [
                { "by": part("r31", "RenderPadding", "padding=left 16 right 4", 25),
                  "right": 6.0, "down": 0.0 },
                { "by": part("r32", "RenderAlign", "", 24), "right": 0.0, "down": -0.5 },
            ],
            "letters_below": 0.5,
        },
        "row": {
            "parent": part("r12", "RenderFlex", "spacing=8", 20),
            "gaps": [
                gap("w1/e7", "w1/e8", None),
                gap("w1/e8", "w1/e9", None),
                gap("w1/e9", "w1/e10", Some(padded)),
            ],
            "at": 2,
            "usual": 8.0,
        },
    });
    let mut client = Client::start(
        every_tier(),
        vec![app(move |_, _| Reply::Result(answer.clone()))],
    );
    let answered = client.call("layout_explain", json!({ "element": "e9@0001" }));
    assert_eq!(
        text_of(&answered),
        "e9@0001 at 120,40, 96 × 36 (frame 412)\n\
         RenderParagraph r33 in RenderDecoratedBox r20: 6 right, 0.5 up\n\
         \x20 inside its edges by left 22, right 10, top 8, bottom 9\n\
         \x20 6 right by RenderPadding r31 (padding=left 16 right 4) at src/toolbar.rs:25:9\n\
         \x20 0.5 up by RenderAlign r32 at src/toolbar.rs:24:9\n\
         \x20 the letters stand 0.5 below the middle of their lines\n\
         row in RenderFlex r12: gaps 8, 8, 12; it stands after 2 of them; most are 8\n\
         \x20 12 between e9@0001 and e10@0001: 8 RenderFlex r12 (spacing=8) at \
         src/toolbar.rs:20:9, 4 RenderPadding r40 (padding=left 4) at src/toolbar.rs:31:9\n"
    );
}

/// What there is nothing to say of is said in as many words, gaps that are all alike are taken apart
/// once, and more gaps than fit are counted.
#[test]
fn where_an_element_stands_is_said_when_nothing_is_wrong() {
    let part = |node: &str| json!({ "node": node, "kind": "RenderFlex" });
    let at = json!({ "x": 0.0, "y": 0.0, "width": 40.0, "height": 40.0 });
    let gaps = |sizes: &[f64]| -> Vec<Value> {
        let gap =
            |size: &f64| json!({ "size": size, "parts": [{ "by": part("r1"), "size": size }] });
        sizes.iter().map(gap).collect()
    };
    let reading = |extra: Value| {
        let mut reading = json!({ "frame": 3, "element": "w1/e9", "rect": at });
        for (name, value) in extra.as_object().expect("fields") {
            reading[name] = value.clone();
        }
        reading
    };
    let first = "e9@0001 at 0,0, 40 × 40 (frame 3)\n";
    let centred = json!({ "placed": {
        "content": part("r5"), "rect": at, "against": part("r4"), "around": at,
        "insets": { "left": 0.0, "right": 0.0, "top": 0.0, "bottom": 0.0 },
        "right": 0.0, "down": 0.0,
    } });
    let alike = json!({ "column": {
        "parent": part("r1"), "gaps": gaps(&[8.0, 8.0]), "at": 0, "usual": 8.0,
    } });
    let uneven: Vec<f64> = (0..16).map(|size| 1000.0 + f64::from(size)).collect();
    let uneven = json!({ "row": { "parent": part("r1"), "gaps": gaps(&uneven), "at": 0 } });
    let said = |extra: Value| {
        let answer = reading(extra);
        let app = app(move |_, _| Reply::Result(answer.clone()));
        let mut client = Client::start(every_tier(), vec![app]);
        text_of(&client.call("layout_explain", json!({ "element": "e9@0001" }))).to_owned()
    };
    assert_eq!(
        said(centred),
        format!(
            "{first}RenderFlex r5 in RenderFlex r4: in its centre\n  \
             inside its edges by left 0, right 0, top 0, bottom 0\n"
        )
    );
    let nothing = "nothing in it is drawn, or nothing is drawn around it\n";
    assert_eq!(said(json!({})), format!("{first}{nothing}"));
    assert_eq!(
        said(alike),
        format!(
            "{first}{nothing}column in RenderFlex r1: gaps 8, 8; it stands after 0 of them\n  \
             8 between one with no element and one with no element: 8 RenderFlex r1\n"
        )
    );
    let all = said(uneven.clone());
    assert_eq!(all.lines().count(), 19, "{all}");
    let row = Row::find("layout.explain").expect("its row");
    let few = row.text(&reading(uneven), Some(run(1).mark()), 600);
    let few = few.expect("lines");
    assert!(few.contains(" more gaps\n") && few.len() < 700, "{few}");
}

/// A window that an app shows and cannot read.
const COVERED: &str = "w9";

/// An app of the `windows`, whose two buttons stand one of the `gaps` apart at each read, and that has
/// settled or not. It is gone once they are read out.
fn buttons(
    windows: &'static [&'static str],
    settled: bool,
    gaps: Vec<i32>,
) -> impl FnMut(&str, &Value) -> Reply + Send + 'static {
    let mut gaps = gaps.into_iter();
    move |name: &str, params: &Value| {
        let button = |id: &str, name: &str, y: i32| {
            json!({
                "depth": 0, "id": id, "role": "button", "native_role": "button",
                "window": params["window"], "name": name,
                "surface_rect": { "x": 8, "y": y, "width": 100, "height": 40 },
            })
        };
        match name {
            _ if params["window"] == COVERED => {
                Reply::Error(ErrorObject::new(ErrorCode::Platform, "it cannot be read"))
            }
            "window.list" => Reply::Result(json!({ "windows": windows })),
            "wait.settled" if gaps.len() > 0 => Reply::Result(json!({
                "end": if settled { "satisfied" } else { "unsatisfied" }, "frames": 1,
                "observation": { "revision": 8, "count": 0, "matched": [] },
            })),
            "window.snapshot" => gaps.next().map_or(Reply::Close, |gap| {
                Reply::Result(json!({
                    "nodes": [button("e2", "Save", 8), button("e3", "Cancel", 48 + gap)],
                    "truncated": false,
                }))
            }),
            _ if gaps.len() > 0 => read(),
            _ => Reply::Close,
        }
    }
}

/// [`buttons`] in `run`.
fn two_buttons_in(
    windows: &'static [&'static str],
    run: Epoch,
    settled: bool,
    gaps: Vec<i32>,
) -> ScriptedAgent {
    let mut capabilities = Capabilities::default();
    capabilities.methods = METHODS.iter().map(|row| row.name.to_owned()).collect();
    let script = buttons(windows, settled, gaps);
    ScriptedAgent::start_run(run, 1, capabilities, Box::new(script))
        .expect("the stand-in binds its endpoint")
}

fn two_buttons(run: Epoch, settled: bool, gaps: impl Into<Vec<i32>>) -> ScriptedAgent {
    two_buttons_in(&["w1"], run, settled, gaps.into())
}

/// What `window_layout_shifts` answers a call with `arguments`.
fn moved(client: &mut Client, arguments: Value) -> String {
    text_of(&client.call("window_layout_shifts", arguments)).to_owned()
}

/// A model asks what its edit moved, and is told so of the app that replaced the one it edited: against
/// the layout the server read before the reload, and for as often as it asks.
#[test]
fn what_an_edit_moved_is_told_after_the_reload() {
    let agents = vec![
        two_buttons(run(1), true, [6]),
        two_buttons(run(1), true, [8]),
        two_buttons(run(2), true, [12; 4]),
    ];
    let mut client = Client::start(every_tier(), agents);
    assert_eq!(
        moved(&mut client, json!({})),
        "kept as l1, the first of this window: make the change, then ask with it as `from`"
    );
    client.call("app_reload", json!({}));
    let since_the_reload = "1 differing element in a window of 2\n  \
                            down from the one above +4 (8 -> 12): button \"Cancel\"\n\
                            since l2, from before the last reload; kept as l3\n\
                            the app was started anew between the two: where it shows another screen than \
                            the one that was edited, go back to that and ask again";
    assert_eq!(moved(&mut client, json!({})), since_the_reload);
    assert_eq!(
        moved(&mut client, json!({})),
        since_the_reload,
        "asked again"
    );
    assert_eq!(
        moved(&mut client, json!({ "from": "l3" })),
        "nothing moved: each element has the box, the role and the name it had\nsince l3; kept as l3"
    );
    let error = client.refused("window_layout_shifts", json!({ "from": "l9" }));
    assert_eq!(error["code"], "invalid_argument");
    let said = error["message"].as_str().expect("a message");
    assert!(said.ends_with("the last first: l3, l2, l1"), "{said}");
    let earlier = moved(&mut client, json!({ "from": "l1" }));
    assert!(earlier.contains("+6 (6 -> 12)"), "{earlier}");
}

/// With no reload the last answer is what the next is compared with, and a window that has not settled
/// is read as it is and said to be.
#[test]
fn a_window_that_never_rests_is_compared_and_said_to_move() {
    let agents = vec![
        two_buttons(run(1), false, [8]),
        two_buttons(run(1), true, [9, 10]),
    ];
    let mut client = Client::start(every_tier(), agents);
    moved(&mut client, json!({}));
    for (since, unsettled) in [
        ("since l1; kept as l2", true),
        ("since l2; kept as l3", false),
    ] {
        let text = moved(&mut client, json!({}));
        assert!(text.contains(since), "{text}");
        assert_eq!(text.contains("had not settled"), unsettled, "{text}");
    }
}

/// Each window is read before a reload, one that cannot be aside, and compared with itself.
#[test]
fn a_reload_keeps_every_window_and_whether_it_rested() {
    let windows: &[&str] = &[COVERED, "w1", "w2"];
    let agents = vec![
        two_buttons_in(windows, run(1), false, vec![8, 20]),
        two_buttons_in(windows, run(1), true, vec![9, 21]),
    ];
    let mut client = Client::start(every_tier(), agents);
    client.call("app_reload", json!({}));
    for (window, by) in [("w1@0001", "+1 (8 -> 9)"), ("w2@0001", "+1 (20 -> 21)")] {
        let text = moved(&mut client, json!({ "window": window }));
        assert!(text.contains(by), "{window}: {text}");
        assert!(text.contains("had not settled"), "{window}: {text}");
        assert!(
            !text.contains("started anew"),
            "the run is the same: {text}"
        );
    }
}

/// An app in `run` 1 that never answers, and the word that it was asked.
fn hangs() -> (ScriptedAgent, Receiver<()>) {
    let (asked, was_asked) = mpsc::channel();
    let agent = process_by(1, run(1), move |_, _| {
        let _ = asked.send(());
        Reply::ErrorOnceWithdrawn(ErrorObject::new(ErrorCode::Timeout, "withdrawn"))
    });
    (agent, was_asked)
}

/// An app that hangs is reloaded all the same, soon. The layout from before an earlier reload is named and
/// not passed off as the one from before this, and no connection of the model's was lost by it.
#[test]
fn an_app_that_hangs_holds_up_no_reload_and_is_said_not_to_be_read() {
    let agents = vec![
        two_buttons(run(1), true, [8]),
        hangs().0,
        two_buttons(run(1), true, [8; 3]),
    ];
    let mut client = Client::start(every_tier(), agents);
    client.call("app_reload", json!({}));
    let asked = Instant::now();
    client.call("app_reload", json!({}));
    let took = asked.elapsed();
    assert!(took < Duration::from_secs(4), "{took:?}");
    let result = client.call("window_layout_shifts", json!({}));
    assert_eq!(result["_meta"], Value::Null, "{result}");
    assert_eq!(
        text_of(&result),
        "the window was not read before the last reload, so nothing is compared; l1 is from before \
         that: ask with it as `from` for all that moved since; now kept as l2"
    );
    for (from, answer) in [
        (json!({}), "since l2; kept as l2"),
        (json!({ "from": "l1" }), "since l1; kept as l2"),
    ] {
        let text = moved(&mut client, from);
        assert!(text.contains(answer), "{text}");
    }
}

/// A reload that is cancelled while the layouts are read is none, so the ones from before the last stay.
#[test]
fn a_cancelled_reload_leaves_the_layouts_from_before_the_last() {
    let (hangs, was_asked) = hangs();
    let agents = vec![
        two_buttons(run(1), true, [8]),
        hangs,
        two_buttons(run(1), true, [12]),
    ];
    let mut client = Client::start(every_tier(), agents);
    client.call("app_reload", json!({}));
    let id = client.send(
        "tools/call",
        &json!({ "name": "app_reload", "arguments": {} }),
    );
    was_asked.recv_timeout(LIMIT).expect("the layouts are read");
    client.write(cancelled(id));
    let text = moved(&mut client, json!({}));
    assert!(
        text.contains("since l1, from before the last reload; kept as l2"),
        "{text}"
    );
}

/// The oldest answer goes first, so a server that runs for days holds a bounded number, and the layout
/// from before the reload stays, however often a model asks.
#[test]
fn a_bounded_number_of_layouts_is_kept() {
    let agents = vec![
        two_buttons(run(1), true, [100]),
        two_buttons(run(1), true, (0..30).collect::<Vec<_>>()),
    ];
    let mut client = Client::start(every_tier(), agents);
    client.call("app_reload", json!({}));
    for _ in 0..17 {
        let text = moved(&mut client, json!({}));
        assert!(
            text.contains("since l1, from before the last reload"),
            "{text}"
        );
    }
    let error = client.refused("window_layout_shifts", json!({ "from": "l2" }));
    assert_eq!(error["code"], "invalid_argument", "{error}");
    let text = moved(&mut client, json!({ "from": "l3" }));
    assert!(text.contains("since l3; kept as l19"), "{text}");
}

/// An answer names no layout that keeping the layout of now has just pushed out.
#[test]
fn a_layout_pushed_out_is_not_offered() {
    let agents = vec![
        two_buttons_in(&["w1", "w2"], run(1), true, (0..16).collect()),
        two_buttons(run(1), true, [100]),
        two_buttons_in(&["w1", "w2"], run(1), true, vec![100]),
    ];
    let mut client = Client::start(every_tier(), agents);
    let first = moved(&mut client, json!({ "window": "w2@0001" }));
    assert!(first.starts_with("kept as l1,"), "{first}");
    for _ in 0..15 {
        moved(&mut client, json!({ "window": "w1@0001" }));
    }
    client.call("app_reload", json!({}));
    assert_eq!(
        moved(&mut client, json!({ "window": "w2@0001" })),
        "the window was not read before the last reload, so nothing is compared; now kept as l18"
    );
}

/// Another app that is launched is not compared with the one before it.
#[test]
fn a_launched_app_is_compared_with_nothing() {
    let mut client = Client::start(everything(), vec![two_buttons(run(1), true, [8])]);
    moved(&mut client, json!({}));
    client.call("session_close", json!({}));
    client
        .launches
        .lock()
        .push_back(Ok(app(buttons(&["w1"], true, vec![12]))));
    let launched = client.call("app_launch", json!({ "target": "desktop" }));
    assert_eq!(launched["isError"], false, "{launched}");
    let text = moved(&mut client, json!({}));
    assert!(
        text.starts_with("kept as l2, the first of this window"),
        "{text}"
    );
}

/// Without the tool that compares them no layout is read: a reload asks nothing of the app.
#[test]
fn a_reload_reads_no_layout_nobody_can_ask_for() {
    let grant = Grant {
        tiers: vec![Tier::Control],
        ..Grant::default()
    };
    let mut client = Client::start(grant, vec![two_buttons(run(1), true, [8])]);
    client.call("app_reload", json!({}));
    assert_eq!(client.role(0), None, "nobody dialed");
}

/// What does not fit leaves whole lines out. Entries that are alike are one line where they last ran,
/// so the third of these ran before the second too: no number of a line that is written has the rest
/// after it, and the part is read again from its start.
#[test]
fn a_trail_that_is_cut_is_read_again_from_its_start() {
    let row = Row::find("app.trail").expect("its row");
    let trail = json!({ "since": "t40", "entries": [
        { "id": "t41", "kind": "mark", "text": "the first of three" },
        { "id": "t43", "kind": "mark", "text": "the second of three" },
        { "id": "t44", "kind": "mark", "text": "the third of three", "times": 2 },
    ] });
    let two = "ran after entry t40@0001:\n\
               - mark the first of three\n\
               - mark the second of three\n\
               - … 1 more\n\
               (read it in parts: `app.trail`, a `control` tool, since t40@0001 with `max_entries` 2)\n";
    assert_eq!(
        row.text(&trail, Some(run(1).mark()), 60).as_deref(),
        Some(two)
    );
}

/// A window of any size is read within the tokens the call allows, whole levels of it first, and
/// what an act changed within as many as a call that says nothing.
#[test]
fn elements_are_read_within_a_budget() {
    let row = |id: u32| {
        json!({
            "id": format!("e{id}"), "role": "list_item", "native_role": "row",
            "name": format!("Row {id}"),
        })
    };
    let rows: Vec<Value> = (10..4010).map(row).collect();
    let mut nodes = vec![
        json!({ "depth": 0, "id": "e1", "role": "window", "native_role": "window" }),
        json!({ "depth": 1, "id": "e2", "role": "list", "native_role": "list" }),
    ];
    nodes.extend(rows.iter().map(|row| placed(2, row.clone())));
    let save = json!({ "id": "e3", "role": "button", "native_role": "button", "name": "Save" });
    nodes.push(placed(1, save));
    let tree = json!({
        "truncated": false, "nodes": nodes,
    });
    let delta = json!({
        "via": "synthetic", "effect": { "kind": "ran" },
        "snapshot": { "delta": { "from": 1, "to": 2, "appeared": rows } },
    });
    let window = move |name: &str, params: &Value| match name {
        "window.snapshot" => {
            assert_eq!(
                params,
                &json!({ "window": "w1" }),
                "the budget is not the app's"
            );
            Reply::Result(tree.clone())
        }
        _ => Reply::Result(delta.clone()),
    };
    let mut client = Client::start(Grant::default(), vec![app(window.clone()), app(window)]);
    for (arguments, tokens) in [(json!({}), 8000), (json!({ "max_tokens": 100 }), 100)] {
        let result = client.call("window_snapshot", arguments);
        let said = text_of(&result);
        let (tree, note) = said.rsplit_once("(some").expect("what is left out is said");
        assert!(tree.len() <= tokens * 3, "{} for {tokens}", tree.len());
        assert!(tree.len() > tokens * 2, "{} for {tokens}", tree.len());
        assert!(tree.contains(" more inside e2@0001\n"), "{tree}");
        assert!(
            tree.ends_with("- button \"Save\" [ref=e3@0001]\n"),
            "{tree}"
        );
        assert!(note.contains("as the root"), "{note}");
    }
    let result = client.call("element_tap", json!({ "target": { "element": "e3@0001" } }));
    let said = text_of(&result);
    assert!((20_000..24_200).contains(&said.len()), "{}", said.len());
    let last = said.lines().last().expect("a line");
    assert!(
        last.starts_with("- … ") && last.ends_with(" more"),
        "{last}"
    );

    for tokens in [json!(0), json!(-4), json!("many"), json!(1.5)] {
        let error = client.refused("window_snapshot", json!({ "max_tokens": tokens }));
        assert_eq!(error["code"], "invalid_argument", "{error}");
    }
    let error = client.refused("element_tap", json!({ "max_tokens": 5 }));
    let message = error["message"].as_str().expect("a message");
    assert!(message.contains("`max_tokens`"), "{message}");
}

/// A text of any length is cut before an element is: the document in a field hides neither the field
/// nor what is beside it, in every answer that holds elements, and what is wrong with the tree does
/// not crowd them out.
#[test]
fn a_long_text_leaves_room_for_the_other_elements() {
    let field = |id: &str| {
        json!({
            "id": id, "role": "text_input", "native_role": "text_input",
            "value": "All work and no play. ".repeat(20_000),
        })
    };
    let button = json!({
        "id": "e5", "role": "button", "native_role": "button", "name": "Save",
    });
    let wrong: Vec<Value> = (0..400)
        .map(|n| json!({ "kind": "unpublished_identifier", "identifier": format!("id-{n}"), "parent": "e1" }))
        .collect();
    let nodes = [field("e3"), field("e4"), button];
    let tree = nodes.clone().map(|node| placed(0, node));
    let matches: Vec<Value> = nodes
        .iter()
        .map(|node| json!({ "element": format!("w1/{}", node["id"].as_str().expect("its handle")), "revision": 7, "node": node }))
        .collect();
    let answer = move |name: &str, _: &Value| {
        Reply::Result(match name {
            "window.snapshot" => json!({
                "truncated": false, "nodes": tree, "diagnostics": wrong,
            }),
            "element.locate" => json!({ "matches": matches, "omitted": 0 }),
            "wait.until" => json!({
                "end": "satisfied", "frames": 1,
                "observation": { "revision": 8, "count": 3, "matched": nodes },
            }),
            _ => json!({
                "via": "synthetic", "effect": { "kind": "ran" },
                "snapshot": { "delta": {
                    "from": 7, "to": 9, "appeared": [nodes[2]],
                    "changed": [
                        { "node": nodes[0], "changed": ["value"] },
                        { "node": nodes[1], "changed": ["value"] },
                    ],
                } },
            }),
        })
    };
    // One for each connection: what reads, what waits, what acts.
    let agents = vec![app(answer.clone()), app(answer.clone()), app(answer)];
    let mut client = Client::start(Grant::default(), agents);
    let of_role = json!({ "role": "button" });
    let calls = [
        ("window_snapshot", json!({})),
        ("element_locate", json!({ "locator": of_role })),
        ("wait_until", json!({ "condition": { "appears": of_role } })),
        ("element_tap", json!({ "target": { "element": "e3@0001" } })),
    ];
    for (tool, arguments) in calls {
        let result = client.call(tool, arguments);
        let said = text_of(&result);
        assert!(
            (20_000..24_600).contains(&said.len()),
            "{tool}: {}",
            said.len()
        );
        for handle in ["[ref=e3@0001]", "[ref=e4@0001]", "\"Save\" [ref=e5@0001]"] {
            assert!(said.contains(handle), "{tool}: no {handle}");
        }
        assert_eq!(said.matches(" more characters]").count(), 2, "{tool}");
        assert!(said.contains("(a text with `… more characters`"), "{tool}");
        assert_eq!(
            said.contains("the published tree is wrong"),
            tool == "window_snapshot"
        );
    }
}

/// What stands beside the elements, what changed of each and which went, has its room too when a
/// long text is cut for the budget.
#[test]
fn a_long_text_leaves_room_for_what_changed_and_went() {
    let answer = |_: &str, _: &Value| {
        Reply::Result(json!({
            "via": "synthetic", "effect": { "kind": "ran" },
            "snapshot": { "delta": {
                "from": 7, "to": 9,
                "changed": [
                    {
                        "node": {
                            "id": "e3", "role": "text_input", "native_role": "text_input",
                            "value": "All work and no play. ".repeat(20_000),
                        },
                        "changed": ["value", "state", "bounds"],
                    },
                    {
                        "node": { "id": "e5", "role": "button", "native_role": "button" },
                        "changed": ["state"],
                    },
                ],
                "gone": ["w1/e9"],
            } },
        }))
    };
    let mut client = Client::start(Grant::default(), vec![app(answer)]);
    let result = client.call("element_tap", json!({ "target": { "element": "e3@0001" } }));
    let said = text_of(&result);
    assert!((20_000..24_600).contains(&said.len()), "{}", said.len());
    for line in [
        " (value, state, bounds)\n",
        "- button [ref=e5@0001] (state)\n",
        "gone:\n- e9@0001\n",
        "(a text with `… more characters`",
    ] {
        assert!(said.contains(line), "no {line}");
    }
}

/// An answer in a form this server does not know, a newer app's, is passed on as it came, and is held
/// to the budget as every other.
#[test]
fn an_answer_of_an_unknown_form_is_passed_on_within_the_budget() {
    let newer = json!({ "forest": "ёлка ".repeat(10_000) });
    let whole = newer.to_string();
    let mut client = Client::start(
        Grant::default(),
        vec![app(move |_, _| Reply::Result(newer.clone()))],
    );
    let result = client.call("window_snapshot", json!({ "max_tokens": 100_000 }));
    assert_eq!(text_of(&result), whole);
    let result = client.call("window_snapshot", json!({ "max_tokens": 100 }));
    let (kept, more) = text_of(&result).split_once("… ").expect("it is cut");
    assert!(
        (296..=300).contains(&kept.len()) && whole.starts_with(kept),
        "{kept}"
    );
    let left_out = whole.chars().count() - kept.chars().count();
    assert_eq!(more, format!("{left_out} more characters"));
}

/// Every method whose answer names a node of the tree, an entry of the trail or a piece of a frame's work
/// writes it as lines, so none is added whose tool answers a model with their JSON.
#[test]
fn every_answer_that_holds_elements_is_written_as_lines() {
    for row in ROWS {
        let schema = row.answer_schema();
        let holds = [
            "Node",
            "NodeInTree",
            "TrailEntry",
            "LayoutPart",
            "PinnedElement",
            "WorkCost",
        ]
        .iter()
        .any(|part| schema["$defs"][part].is_object());
        assert_eq!(row.is_lines(), holds, "{}", row.name);
        assert_eq!(row.text(&Value::Null, None, 100), None, "{}", row.name);
    }
}

/// What the app refuses is a result with its error object, and a call that is not the tool's is
/// refused before anything is connected.
#[test]
fn a_refusal_is_the_apps_error_object() {
    let agent = app(|_, _| {
        let mut error = ErrorObject::new(ErrorCode::Ambiguous, "two match");
        error.candidates = vec!["e3 button \"Save\"".into(), "e9 button \"Save\"".into()];
        Reply::Error(error)
    });
    let mut client = Client::start(Grant::default(), vec![agent]);
    let calls = [
        ("window_log", json!({ "sinces": 3 }), "`sinces`"),
        (
            "window_log",
            json!({ "window": "w1@0001", "since": "latest" }),
            "invalid type",
        ),
        ("element_tap", json!({}), "target"),
        (
            "element_tap",
            json!({ "target": { "locator": { "names": "x" } } }),
            "names",
        ),
    ];
    for (tool, arguments, why) in calls {
        let error = client.refused(tool, arguments);
        assert_eq!(error["code"], "invalid_argument", "{error}");
        let message = error["message"].as_str().expect("a message");
        assert!(message.contains(why), "{message}");
    }
    assert_eq!(client.role(0), None, "none of them dialed");
    let error = client.refused(
        "element_locate",
        json!({ "locator": { "name": { "match": "exact", "text": "Save" } } }),
    );
    assert_eq!(error["code"], "ambiguous");
    assert_eq!(error["candidates"][1], "e9 button \"Save\"");
}

#[test]
fn what_the_run_serves_is_asked_of_the_run() {
    let mut client = Client::start(every_tier(), Vec::new());
    let result = client.call("app_process", json!({}));
    assert_eq!(result["structuredContent"]["state"], "running");
    client.call("app_reload", json!({ "at_least": "process_restart" }));
    assert_eq!(
        client.asked.lock().as_slice(),
        [
            ("app.process".to_owned(), json!({})),
            (
                "app.reload".to_owned(),
                json!({ "at_least": "process_restart" })
            ),
        ]
    );
}

#[test]
fn with_no_app_a_call_says_so_and_the_server_goes_on() {
    let mut client = Client::start(Grant::default(), Vec::new());
    let error = client.refused("window_list", json!({}));
    assert_eq!(error["code"], "gone");
    assert_eq!(error["message"], "no app was started");
    client.agents.lock().push(app(|_, _| read()));
    let result = client.call("window_list", json!({}));
    assert_eq!(result["structuredContent"]["windows"], json!(["w1@0001"]));
    assert_eq!(result["_meta"], Value::Null, "no connection was replaced");
}

/// A read whose connection broke goes again on a new one, and the first answer of the new one
/// says that what the earlier one held is gone.
#[test]
fn a_read_goes_again_on_the_connection_that_replaces_a_broken_one() {
    let mut client = Client::start(
        Grant {
            tiers: vec![Tier::Control],
            ..Grant::default()
        },
        vec![app(|_, _| Reply::Close), app(|_, _| read())],
    );
    client.call("window_list", json!({}));
    let result = client.call("window_log", json!({}));
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(result["_meta"]["dev.flui/connection"], "replaced");
    let said = result["content"][0]["text"].as_str().expect("a text block");
    for told in ["broke", "clock", "recording", "`session_holds`"] {
        assert!(said.contains(told), "{told} in {said}");
    }
    let result = client.call("window_log", json!({}));
    assert_eq!(result["_meta"], Value::Null, "it is said once: {result}");
    assert_eq!(result["content"].as_array().map(Vec::len), Some(1));
}

/// An act whose connection broke after it was sent may have run: it says so and is not made again.
#[test]
fn an_act_that_may_have_run_is_not_made_again() {
    let (second, acts) = recorded(|_, _| tapped());
    let mut client = Client::start(Grant::default(), vec![app(|_, _| Reply::Close), second]);
    let tap = json!({ "target": { "locator": { "identifier": "go" } } });
    let error = client.refused("element_tap", tap.clone());
    assert_eq!(error["code"], "gone");
    assert_eq!(error["kind"], "process");
    assert_eq!(error["effect"]["kind"], "may_have_run", "{error}");
    assert!(acts.lock().is_empty());
    let result = client.call("element_tap", tap);
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(result["_meta"]["dev.flui/connection"], "replaced");
    assert_eq!(acts.lock().len(), 1);
}

/// The `nth` run of the app, whose handles end with the last four characters of `000000<nth>`.
pub(super) fn run(nth: u32) -> Epoch {
    Epoch::try_new(|| Ok::<_, Infallible>(nth)).expect("no run is zero")
}

/// The app in `run`, whose window reads as one element, `e3`, and that answers an act by `act`; and
/// the acts it was sent.
fn process(
    run: Epoch,
    act: impl FnMut() -> Reply + Send + 'static,
) -> (ScriptedAgent, Shared<Vec<(String, Value)>>) {
    process_for(1, run, act)
}

/// As [`process`], serving this many connections.
fn process_for(
    connections: usize,
    run: Epoch,
    mut act: impl FnMut() -> Reply + Send + 'static,
) -> (ScriptedAgent, Shared<Vec<(String, Value)>>) {
    let heard = Shared::default();
    let log: Shared<Vec<(String, Value)>> = Arc::clone(&heard);
    let agent = process_by(connections, run, move |name, params| match name {
        "window.snapshot" => Reply::Result(json!({
            "nodes": [{
                "depth": 0, "id": "e3", "role": "button", "native_role": "button", "window": "w1",
            }],
            "truncated": false,
        })),
        "session.holds" => Reply::Result(json!({ "windows": [], "app_subscriptions": [] })),
        _ => {
            log.lock().push((name.to_owned(), params.clone()));
            act()
        }
    });
    (agent, heard)
}

/// The app in `run`, of one window, that serves this many connections and answers a request by
/// `script`.
pub(super) fn process_by(
    connections: usize,
    run: Epoch,
    mut script: impl FnMut(&str, &Value) -> Reply + Send + 'static,
) -> ScriptedAgent {
    let mut capabilities = Capabilities::default();
    capabilities.methods = METHODS.iter().map(|row| row.name.to_owned()).collect();
    ScriptedAgent::start_run(
        run,
        connections,
        capabilities,
        Box::new(move |name, params| match name {
            "window.list" => Reply::Result(json!({ "windows": ["w1"] })),
            _ => script(name, params),
        }),
    )
    .expect("the stand-in binds its endpoint")
}

fn tap(element: &str) -> Value {
    json!({ "target": { "element": element } })
}

/// An act that names no handle, so any run may answer it.
pub(super) fn tap_by_name() -> Value {
    json!({ "target": { "locator": { "identifier": "go" } } })
}

/// A handle read from one run of the app never reaches the next, whichever connection finds out
/// that the app was replaced: here the one that acts, opened only after it. What is read from the
/// new run says so, in an answer of either form, and is good there, as the app itself names it.
#[test]
fn a_handle_of_a_replaced_run_is_refused_on_every_later_call() {
    let (first, _) = process(run(1), tapped);
    let (second, acts) = process(run(2), tapped);
    let (third, _) = process(run(2), tapped);
    let mut client = Client::start(every_tier(), vec![first, second, third]);
    let read = client.call("window_snapshot", json!({}));
    assert_eq!(text_of(&read), "- button [ref=e3@0001] [window=w1@0001]\n");

    let result = client.call("element_tap", tap("w1/e3@0001"));
    let error = &result["structuredContent"];
    assert_eq!(error["code"], "stale", "{result}");
    assert_eq!(error["handle"], "w1/e3@0001");
    assert_eq!(error["kind"], "element");
    assert!(
        !error["message"].to_string().contains("0002"),
        "nobody is told what to write behind the old handle: {error}"
    );
    let said = result["content"][0]["text"].as_str().expect("a text block");
    assert!(said.contains("was replaced since"), "{said}");
    let press = |window: &str| json!({ "window": window, "keys": ["Enter"] });
    for (tool, arguments) in [
        ("element_tap", tap("e3@0001")),
        ("element_press_keys", press("w1@0001")),
        ("element_tap", tap("e3@0003")),
        ("window_snapshot", json!({ "window": "w1@0001" })),
        ("window_snapshot", json!({ "query": { "root": "e3@0001" } })),
        ("window_log", json!({ "window": "w1@0001", "since": 40 })),
        ("app_trail", json!({ "since": "t40@0001" })),
    ] {
        let error = client.refused(tool, arguments);
        assert_eq!(error["code"], "stale", "{tool}: {error}");
        assert_eq!(error["retry"], "never", "{tool}: {error}");
    }
    assert!(acts.lock().is_empty(), "nothing was sent");

    // Whoever names no window reads the one there is.
    let read = client.call("window_snapshot", json!({}));
    assert_eq!(text_of(&read), "- button [ref=e3@0002] [window=w1@0002]\n");
    let listed = client.call("window_list", json!({}));
    assert_eq!(
        listed["structuredContent"],
        json!({ "windows": ["w1@0002"] })
    );
    for (tool, arguments) in [
        ("element_tap", tap("w1/e3@0002")),
        ("element_tap", tap("e3@0002")),
        ("element_press_keys", press("w1@0002")),
    ] {
        let result = client.call(tool, arguments);
        assert_eq!(result["isError"], false, "{tool}: {result}");
    }
    let sent: Vec<Value> = acts
        .lock()
        .iter()
        .map(|(_, params)| {
            let element = params.pointer("/target/element");
            element.unwrap_or(&params["window"]).clone()
        })
        .collect();
    assert_eq!(sent, ["w1/e3", "w1/e3", "w1"]);
}

/// A handle says which run it is of by itself: a server that was started anew under a living
/// conversation never saw the run before, and refuses its handles as the one that did would have,
/// saying where the ones of this run are read.
#[test]
fn a_server_refuses_a_handle_of_a_run_it_never_met() {
    // What acts and what reads have a connection each.
    let (first, acts) = process(run(2), tapped);
    let (second, heard) = process(run(2), tapped);
    let mut client = Client::start(every_tier(), vec![first, second]);
    for (tool, arguments, look) in [
        ("element_tap", tap("w1/e3@0001"), "read the window again"),
        (
            "window_snapshot",
            json!({ "window": "w1@0001" }),
            "list the windows again",
        ),
        (
            "inspect_render_tree",
            json!({ "root": "r12@0001" }),
            "inspect the tree again",
        ),
    ] {
        let error = client.refused(tool, arguments);
        assert_eq!(error["code"], "stale", "{tool}: {error}");
        let said = error["message"].as_str().expect("a message");
        assert!(said.ends_with(look), "{tool}: {said}");
    }
    for sent in [&acts, &heard] {
        assert!(sent.lock().is_empty(), "nothing was sent");
    }
    let result = client.call("element_tap", tap("w1/e3@0002"));
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(result["_meta"], Value::Null, "nothing was lost: {result}");
}

/// A server that reaches one app, then another, then the first again: each time the handles of the
/// one that answers are good, those of the other are refused, and the change is said.
#[test]
fn the_handles_of_a_run_that_answers_again_are_good_again() {
    let breaks = |nth| process(run(nth), || Reply::Close).0;
    let mut client = Client::start(
        Grant::default(),
        vec![breaks(1), breaks(2), breaks(1), process(run(1), tapped).0],
    );
    for (own, other) in [
        ("e3@0001", None),
        ("e3@0002", Some("e3@0001")),
        ("e3@0001", Some("e3@0002")),
    ] {
        if let Some(other) = other {
            // The connection to the run is opened by it.
            let result = client.call("element_tap", tap(other));
            assert_eq!(result["structuredContent"]["code"], "stale", "{result}");
            let said = result["content"][0]["text"].as_str().expect("a text block");
            assert!(said.contains("read from that one is refused"), "{said}");
        }
        // Sent, since the app broke off at it.
        let error = client.refused("element_tap", tap(own));
        assert_eq!(error["code"], "gone", "{own}: {error}");
    }
    let result = client.call("element_tap", tap("e3@0001"));
    assert_eq!(result["isError"], false, "{result}");
}

/// A call that names no one run is refused before anything is connected: a handle with no mark, with
/// one that is none or with two, handles of two runs, a place in a run beside no handle that says which,
/// and a handle in a form the schema does not have.
#[test]
fn a_call_is_meant_for_one_run() {
    let mut client = Client::start(every_tier(), Vec::new());
    let drag =
        |from: &str, to: &str| json!({ "target": { "element": from }, "to": { "element": to } });
    let unmarked = "does not say which run";
    let no_run = "name its `window` too";
    let at = json!({ "target": { "point": { "at": { "x": 4.0, "y": 5.0 } } } });
    let input = |source: &Value| json!({ "actions": { "sources": [source] } });
    let pointer = json!({ "type": "pointer", "id": "m", "actions": [
        { "type": "move", "to": { "x": 4.0, "y": 5.0 } }, { "type": "down" }, { "type": "up" },
    ] });
    let wheel = json!({ "type": "wheel", "id": "w", "actions": [
        { "type": "scroll", "at": { "x": 4.0, "y": 5.0 }, "delta_y": 9.0 },
    ] });
    for (tool, arguments, says) in [
        ("element_tap", tap("w1/e3"), unmarked),
        ("element_tap", tap("e3"), unmarked),
        ("window_snapshot", json!({ "window": "w1" }), unmarked),
        (
            "window_snapshot",
            json!({ "query": { "root": "e3" } }),
            unmarked,
        ),
        ("element_tap", tap("e3@"), "`e3@`"),
        ("element_tap", tap("e3@2"), "`e3@2`"),
        ("element_tap", tap("w1@0001/e3@0001"), "more than once"),
        ("element_tap", tap("@0001"), "`@0001`"),
        (
            "element_drag_to",
            drag("w1/e3@0001", "w1/e4@0002"),
            "two runs",
        ),
        (
            "element_press_keys",
            json!({
                "keys": ["Enter"], "window": "w1@0001", "target": { "element": "e4@0002" },
            }),
            "two runs",
        ),
        ("window_log", json!({ "since": 4 }), no_run),
        ("app_trail", json!({ "since": "t40" }), unmarked),
        ("app_trail", json!({ "since": 40 }), "expected a string"),
        ("inspect_widget_tree", json!({ "root": "v3.2" }), unmarked),
        ("element_tap", at.clone(), no_run),
        ("input_perform_actions", input(&pointer), no_run),
        ("input_inject", input(&wheel), no_run),
        // A structure written as the list of its fields reads as one, so its point is looked for
        // once it is read.
        (
            "input_inject",
            json!({ "actions": [[wheel]] }),
            "with the names of its fields",
        ),
        (
            "element_drag_to",
            json!({ "target": { "locator": { "role": "button" } }, "to": at["target"] }),
            no_run,
        ),
        (
            "window_snapshot",
            json!({ "window": "w1@0001", "query": ["e3"] }),
            "with the names of its fields",
        ),
    ] {
        let error = client.refused(tool, arguments.clone());
        assert_eq!(error["code"], "invalid_argument", "{arguments}: {error}");
        let said = error["message"].as_str().expect("a message");
        assert!(said.contains(says), "{arguments}: {said}");
    }

    // Keys go to what holds the focus, whichever run answers.
    let keys = json!({ "type": "keys", "id": "k", "actions": [] });
    let row = ROWS.iter().find(|row| row.name == "input.perform_actions");
    let read = row.expect("a row").read(input(&keys));
    assert!(read.is_ok(), "{read:?}");
}

/// A call that was asked for beside the read that finds the new app names a handle of the one
/// before, whatever the read then answers.
#[test]
fn a_call_is_not_sent_into_an_app_that_replaced_the_one_it_was_made_for() {
    let (first, _) = process(run(1), tapped);
    let (second, _) = process(run(2), tapped);
    let (third, acts) = process(run(2), tapped);
    let mut client = Client::start(Grant::default(), vec![first, second, third]);
    client.call("element_tap", tap("w1/e3@0001"));

    let call = |tool: &str, arguments: Value| json!({ "name": tool, "arguments": arguments });
    let read = client.send("tools/call", &call("window_snapshot", json!({})));
    let act = client.send("tools/call", &call("element_tap", tap("w1/e3@0001")));
    let answer = client.answer();
    assert_eq!(answer["id"], read);
    let answer = client.answer();
    assert_eq!(answer["id"], act);
    let error = &answer["result"]["structuredContent"];
    assert_eq!(error["code"], "stale", "{answer}");
    assert!(acts.lock().is_empty(), "nothing was sent");
}

/// A read whose connection broke goes again, and not into the run that replaced the one it was
/// meant for: that is asked at each try.
#[test]
fn a_read_that_goes_again_is_still_meant_for_its_run() {
    let first = process_by(1, run(1), |_, _| Reply::Close);
    let (reads, asked) = mpsc::channel();
    let second = process_by(1, run(2), move |name, _| {
        let _ = reads.send(name.to_owned());
        read()
    });
    let mut client = Client::start(Grant::default(), vec![first, second]);
    let inside = json!({ "window": "w1@0001", "query": { "root": "e3@0001" } });
    let error = client.refused("window_snapshot", inside);
    assert_eq!(error["code"], "stale", "{error}");
    assert_eq!(client.role(1), Some(ClientRole::Observer), "it went again");
    assert!(asked.try_recv().is_err(), "nothing was sent");
}

/// What an app answers a request that is meant for the run before it with, which reached it over a
/// connection that stayed: a relay stands between a page and its driver while the page is loaded
/// again.
pub(super) fn is_another_run() -> Reply {
    let error = ErrorObject::new(ErrorCode::Stale, "the request is meant for run 0000001");
    Reply::Error(error.handle(HandleKind::Process, "0000001"))
}

/// A run that refuses the requests of the one before looked at none of them. The connection is made
/// anew, and the call, an act too, goes again when it is meant for whichever run answers; one that
/// names a handle is refused as every handle of the run before is.
#[test]
fn a_call_goes_again_to_the_run_that_stands_behind_a_relay() {
    for (tool, arguments, code) in [
        ("window_log", json!({}), Value::Null),
        ("element_tap", tap_by_name(), Value::Null),
        ("element_tap", tap("w1/e3@0001"), json!("stale")),
    ] {
        let relayed = process_by(1, run(1), |_, _| is_another_run());
        let (next, acts) = process(run(2), tapped);
        let mut client = Client::start(Grant::default(), vec![relayed, next]);
        let result = client.call(tool, arguments);
        assert_eq!(
            result["structuredContent"]["code"], code,
            "{tool}: {result}"
        );
        let said = result["content"][0]["text"].as_str().expect("a text block");
        assert!(said.contains("was replaced since"), "{tool}: {said}");
        assert_eq!(acts.lock().len(), usize::from(code.is_null()), "{tool}");
        if tool == "element_tap" {
            let result = client.call(tool, tap("e3@0002"));
            assert_eq!(result["isError"], false, "the seat is open: {result}");
        }
    }
}

/// A relay that never lets a request through to its run is not asked for ever.
#[test]
fn a_run_that_refuses_twice_is_not_asked_again() {
    let relayed = || process_by(1, run(1), |_, _| is_another_run());
    let mut client = Client::start(Grant::default(), vec![relayed(), relayed()]);
    let error = client.refused("window_log", json!({}));
    assert_eq!(
        (&error["code"], &error["kind"]),
        (&json!("stale"), &json!("process")),
        "{error}"
    );
}

/// What a run held is nothing now that it is replaced, or the connection that made it has ended:
/// asking says so, and the seat is open for the next call.
#[test]
fn a_run_that_is_gone_holds_nothing() {
    for (ends, says) in [
        (is_another_run as fn() -> Reply, "was replaced since"),
        (|| Reply::Close, "broke"),
    ] {
        let next = if says == "broke" { run(1) } else { run(2) };
        let mut has_read = false;
        let first = process_by(1, run(1), move |_, _| {
            if std::mem::replace(&mut has_read, true) {
                return ends();
            }
            read()
        });
        let mut client = Client::start(every_tier(), vec![first, process(next, read).0]);
        client.call("window_log", json!({}));
        let held = client.call("session_holds", json!({}));
        assert_eq!(held["structuredContent"]["windows"], json!([]), "{held}");
        let result = client.call("window_log", json!({}));
        assert_eq!(result["isError"], false, "{result}");
        let said = result["content"][0]["text"].as_str().expect("a text block");
        assert!(said.contains(says), "{said}");
    }
}

/// A connection that finds another run closes the one beside it: that one goes on answering for the
/// app before, and what it gave would be read as the new app's.
#[test]
fn both_connections_are_to_one_app() {
    let (first, _) = process(run(1), tapped);
    let (second, _) = process(run(2), tapped);
    let (third, _) = process(run(2), tapped);
    let mut client = Client::start(Grant::default(), vec![first, second, third]);
    client.call("window_snapshot", json!({}));
    let result = client.call("element_tap", tap_by_name());
    assert_eq!(result["_meta"]["dev.flui/connection"], "replaced");

    let first = client.agents.lock().remove(0);
    first.join(LIMIT).expect("the app before is let go");
    client.agents.lock().insert(0, process(run(1), tapped).0);
    let result = client.call("window_snapshot", json!({ "window": "w1@0002" }));
    assert_eq!(client.role(2), Some(ClientRole::Observer), "{result}");
    assert_eq!(
        result["_meta"],
        Value::Null,
        "it was said already: {result}"
    );
}

/// What went is said once, as the most that went: a connection beside the first to find the new
/// app has nothing of its own to add, least of all that the app is the same.
#[test]
fn a_replaced_app_is_said_once() {
    let breaks = |nth| process(run(nth), || Reply::Close).0;
    let answers = |nth| process(run(nth), tapped).0;
    let mut client = Client::start(
        Grant::default(),
        vec![breaks(1), breaks(1), answers(2), answers(2)],
    );
    client.call("window_snapshot", json!({}));
    assert_eq!(client.refused("element_tap", tap_by_name())["code"], "gone");
    // Both connections broke by now; the read goes again to the new app.
    let result = client.call("window_log", json!({}));
    let said = result["content"][0]["text"].as_str().expect("a text block");
    assert!(said.contains("was replaced since"), "{said}");
    let result = client.call("element_tap", tap_by_name());
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(result["_meta"], Value::Null, "{result}");
}

/// What a refusal names, its subject and the elements a model is to choose from, can be acted on:
/// each says which run it is of. A name that looks like a handle is left as it is, and so is a
/// subject that is neither an element nor a window.
#[test]
fn an_element_a_refusal_names_can_be_acted_on() {
    let refusal = |code| ErrorObject::new(code, "refused");
    let mut ambiguous = refusal(ErrorCode::Ambiguous);
    ambiguous.candidates = vec![
        "- button \"Save [ref=e9]\" [ref=e7] [actions=invoke]".into(),
        "- button \"Save\" [ref=e8] [window=w1]".into(),
    ];
    let mut covered = refusal(ErrorCode::NotActionable);
    covered.covered_by = Some("- dialog [ref=e6]".into());
    let gone = refusal(ErrorCode::Gone);
    let element = gone.clone().handle(HandleKind::Element, "w1/e7");
    let window = gone.clone().handle(HandleKind::Window, "w2");
    let entry = gone.clone().handle(HandleKind::TrailEntry, "t47");
    let node = gone.clone().handle(HandleKind::InspectNode, "l7:4.2");
    let recording = gone.handle(HandleKind::Recording, "4");
    let mut refusals =
        vec![ambiguous, covered, element, window, entry, node, recording].into_iter();
    let (app, acts) = process(run(1), move || {
        refusals.next().map_or_else(tapped, Reply::Error)
    });
    let mut client = Client::start(Grant::default(), vec![app]);
    let error = client.refused("element_tap", tap_by_name());
    assert_eq!(
        error["candidates"],
        json!([
            "- button \"Save [ref=e9]\" [ref=e7@0001] [actions=invoke]",
            "- button \"Save\" [ref=e8@0001] [window=w1@0001]",
        ])
    );
    for (field, named) in [
        ("covered_by", "- dialog [ref=e6@0001]"),
        ("handle", "w1/e7@0001"),
        ("handle", "w2@0001"),
        ("handle", "t47@0001"),
        ("handle", "l7:4.2@0001"),
        ("handle", "4"),
    ] {
        let error = client.refused("element_tap", tap_by_name());
        assert_eq!(error[field], named, "{error}");
    }

    let result = client.call("element_tap", tap("e8@0001"));
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(acts.lock().len(), 8);
}

/// Everything an answer names is written with its run: the elements' lines and the JSON beside them,
/// what went and what was left out, and an answer of a form this server does not know.
#[test]
fn every_handle_of_an_answer_names_its_run() {
    let button =
        |n: u32| json!({ "id": format!("e{n}"), "role": "button", "native_role": "button" });
    let list = json!({ "id": "e2", "role": "list", "native_role": "list" });
    let nodes: Vec<Value> = std::iter::once(placed(0, list))
        .chain((3..200).map(|n| placed(1, button(n))))
        .collect();
    let tree = json!({
        "nodes": nodes,
        "truncated": false,
        "diagnostics": [
            {
                "kind": "duplicate_identifier", "identifier": "e5",
                "parent": "e2", "elements": ["e3", "e4"],
            },
        ],
    });
    let act = |snapshot: Value| {
        json!({
            "via": "synthetic", "effect": { "kind": "ran" }, "element": "w1/e7",
            "snapshot": snapshot,
        })
    };
    let delta = act(json!({ "delta": {
        "from": 1, "to": 2, "gone": ["w1/e7"],
        "appeared": [{ "id": "e8", "role": "dialog", "native_role": "dialog" }],
    } }));
    let whole = act(json!({ "full": {
        "truncated": false, "nodes": [placed(0, button(3))],
    } }));
    let held = json!({
        "window": "w1", "pointers": [], "keys": [], "gesture": false, "input_queued": false,
        "span": false, "recordings": [], "subscriptions": [], "build_status": false, "dialogs": false,
    });
    let wait = json!({
        "end": "unsatisfied", "frames": 9, "scope": "complete",
        "observation": { "revision": 8, "count": 1, "matched": [button(3)] },
        "unsettled": [{
            "reason": "ticker", "window": "w1", "owner": "w1/e6", "cleared_by": "next_frame",
        }],
    });
    let table = [
        (
            "window_snapshot",
            json!({}),
            tree.clone(),
            vec![
                "- list [ref=e2@0001]\n",
                r#""elements":["e3@0001","e4@0001"],"identifier":"e5""#,
                r#""parent":"e2@0001""#,
            ],
        ),
        (
            "window_snapshot",
            json!({ "max_tokens": 200 }),
            tree,
            vec!["more inside e2@0001\n"],
        ),
        (
            "window_snapshot",
            json!({}),
            json!({ "forest": "newer", "nodes": [placed(0, button(3))] }),
            vec![r#""id":"e3@0001""#],
        ),
        (
            "inspect_render_tree",
            json!({}),
            json!({ "truncated": false, "nodes": [placed(0, json!({
                "id": "r12", "kind": "RenderFlex", "links": ["v3.2"],
                "fields": [
                    { "name": "label", "value": { "type": "str", "value": "r12" } },
                    { "name": "layers", "value": { "type": "seq", "value": [
                        { "type": "link", "value": { "node": "l7:4.2" } },
                    ] } },
                ],
            }))] }),
            vec![
                r#""id":"r12@0001""#,
                r#""links":["v3.2@0001"]"#,
                r#""value":{"node":"l7:4.2@0001"}"#,
                r#""type":"str","value":"r12"}"#,
            ],
        ),
        (
            "element_locate",
            json!({ "locator": { "role": "button" } }),
            json!({
                "matches": [{ "element": "w1/e3", "revision": 7, "node": button(3) }],
                "omitted": 0,
            }),
            vec!["- button [ref=e3@0001]\n"],
        ),
        (
            "element_tap",
            tap_by_name(),
            delta,
            vec![
                r#""element":"w1/e7@0001""#,
                "- dialog [ref=e8@0001]",
                "gone:\n- e7@0001\n",
            ],
        ),
        (
            "element_tap",
            tap_by_name(),
            whole,
            vec!["- button [ref=e3@0001]\n"],
        ),
        (
            "wait_until",
            json!({ "condition": { "appears": { "role": "button" } } }),
            wait,
            vec![
                r#""owner":"w1/e6@0001""#,
                r#""window":"w1@0001""#,
                "- button [ref=e3@0001]\n",
            ],
        ),
        (
            "element_actionability",
            json!({ "element": "e3@0001" }),
            json!({ "attached": true, "covered_by": "- dialog \"e7\" [ref=e6]" }),
            vec![r#""covered_by":"- dialog \"e7\" [ref=e6@0001]""#],
        ),
    ];
    for (tool, arguments, answer, says) in table {
        let app = process_by(1, run(1), move |_, _| Reply::Result(answer.clone()));
        let mut client = Client::start(every_tier(), vec![app]);
        let result = client.call(tool, arguments);
        let said = text_of(&result);
        for named in says {
            assert!(said.contains(named), "{tool}: no {named} in {said}");
        }
    }

    let app = process_by(1, run(1), move |name, _| match name {
        "session.holds" => Reply::Result(json!({ "windows": [held], "app_subscriptions": [] })),
        _ => read(),
    });
    let mut client = Client::start(every_tier(), vec![app]);
    client.call("window_log", json!({}));
    let held = client.call("session_holds", json!({}));
    assert_eq!(
        held["structuredContent"]["windows"][0]["window"], "w1@0001",
        "{held}"
    );
}

/// An app whose driver is another client.
fn whose_seat_is_taken() -> ScriptedAgent {
    let mut refusal = ErrorObject::new(ErrorCode::NotDriver, "another client drives the app");
    refusal.retry = Retry::Soon;
    ScriptedAgent::start_refusing(refusal).expect("the stand-in binds its endpoint")
}

/// The seat of the app's driver may still be held by another client, the server's own last
/// conversation perhaps: a call that acts waits for it.
#[test]
fn a_seat_that_is_taken_is_waited_for() {
    let mut client = Client::start(
        Grant::default(),
        vec![
            whose_seat_is_taken(),
            whose_seat_is_taken(),
            app(|_, _| tapped()),
        ],
    );
    let result = client.call(
        "element_tap",
        json!({ "target": { "element": "w1/e3@0001" } }),
    );
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(client.role(2), Some(ClientRole::Driver));
}

/// An app that is only starting does not answer yet, so it is asked for again; an app that never
/// answered had nothing to lose.
#[test]
fn an_app_that_does_not_answer_yet_is_asked_for_again() {
    let gone = || process_for(0, run(1), tapped).0;
    let mut client = Client::start(Grant::default(), vec![gone(), gone(), app(|_, _| tapped())]);
    let result = client.call(
        "element_tap",
        json!({ "target": { "locator": { "identifier": "go" } } }),
    );
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(result["_meta"], Value::Null, "{result}");
}

/// An app that never answers is not waited for without end, and the error says how to have one.
#[test]
fn an_app_that_never_answers_is_gone() {
    let gone = process_for(0, run(1), tapped).0;
    let mut client = Client::start_on_one(gone);
    let error = client.refused("window_log", json!({}));
    assert_eq!(error["code"], "gone", "{error}");
    assert_eq!(error["kind"], "process", "{error}");
    assert_eq!(error["retry"], "when_appears", "{error}");
    let said = error["message"].as_str().expect("a message");
    assert!(said.contains("flui run --agent"), "{said}");
}

/// A connection that broke to an app that lives on loses what it held and nothing else: the same
/// run gives a handle the same meaning, so the call that names one goes, and the result says so.
#[test]
fn a_handle_outlives_a_connection_to_the_same_app() {
    let (first, _) = process(run(1), || Reply::Close);
    let (second, acts) = process(run(1), tapped);
    let mut client = Client::start(Grant::default(), vec![first, second]);
    let error = client.refused(
        "element_tap",
        json!({ "target": { "locator": { "identifier": "go" } } }),
    );
    assert_eq!(error["code"], "gone", "{error}");
    let result = client.call("element_tap", tap("w1/e3@0001"));
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(result["_meta"]["dev.flui/connection"], "replaced");
    let said = result["content"][0]["text"].as_str().expect("a text block");
    assert!(said.contains("still good"), "{said}");
    assert_eq!(acts.lock().len(), 1);
}

/// A connection with no call for the idle time is closed when it holds nothing, so the seat of a
/// model that went silent is a person's to take; nothing was lost, so nothing is said of it.
#[test]
fn an_idle_connection_that_holds_nothing_is_closed() {
    let nothing_held = |name: &str, _: &Value| match name {
        "session.holds" => Reply::Result(json!({ "windows": [], "app_subscriptions": [] })),
        _ => tapped(),
    };
    let mut client = Client::start(
        Grant {
            idle_timeout: Some(Duration::from_millis(50)),
            ..Grant::default()
        },
        vec![app(nothing_held), app(nothing_held)],
    );
    let tap = json!({ "target": { "element": "w1/e3@0001" } });
    client.call("element_tap", tap.clone());
    let first = client.agents.lock().remove(0);
    first
        .join(LIMIT)
        .expect("the server lets the seat go by itself");
    client.agents.lock().insert(0, app(nothing_held));
    let result = client.call("element_tap", tap);
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(result["_meta"], Value::Null, "{result}");
}

/// An idle connection whose app was replaced behind a relay holds nothing in the run that answers, so
/// it is let go as one that holds nothing is.
#[test]
fn an_idle_connection_to_a_replaced_run_is_closed() {
    let relayed = app(|name, _| match name {
        "session.holds" => is_another_run(),
        _ => tapped(),
    });
    let mut client = Client::start(
        Grant {
            idle_timeout: Some(Duration::from_millis(50)),
            ..Grant::default()
        },
        vec![relayed],
    );
    client.call("element_tap", tap("w1/e3@0001"));
    let relayed = client.agents.lock().remove(0);
    relayed
        .join(LIMIT)
        .expect("the server lets the seat go by itself");
}

/// Each connection goes idle on its own: while a model reads on one, the seat of the other, which
/// drives the app, is let go.
#[test]
fn a_connection_in_use_outlives_the_idle_one() {
    let idle_timeout = Duration::from_secs(1);
    let asked_on = |asks: Sender<()>| {
        app(move |name, _| match name {
            "session.holds" => {
                let _ = asks.send(());
                Reply::Result(json!({ "windows": [], "app_subscriptions": [] }))
            }
            "element.tap" => tapped(),
            _ => read(),
        })
    };
    let (reads, asked_of_reads) = mpsc::channel();
    let (acts, asked_of_acts) = mpsc::channel();
    let mut client = Client::start(
        Grant {
            idle_timeout: Some(idle_timeout),
            ..Grant::default()
        },
        vec![asked_on(reads), asked_on(acts)],
    );
    client.call("window_log", json!({}));
    client.call(
        "element_tap",
        json!({ "target": { "element": "w1/e3@0001" } }),
    );
    let since = Instant::now();
    while asked_of_acts.try_recv().is_err() {
        assert!(since.elapsed() < LIMIT, "the idle seat is never let go");
        client.call("window_log", json!({}));
    }
    assert!(since.elapsed() >= idle_timeout, "it was let go early");
    assert_eq!(
        asked_of_reads.try_recv(),
        Err(mpsc::TryRecvError::Empty),
        "the connection in use was taken for an idle one"
    );
}

/// A call that takes long is no silence: the seat beside it is let go after the idle time without
/// a call, not counting the time a call took.
#[test]
fn a_long_call_does_not_make_the_other_connection_idle() {
    let idle_timeout = Duration::from_secs(1);
    let (asks, asked) = mpsc::channel();
    let acts = app(move |name, _| match name {
        "session.holds" => {
            let _ = asks.send(Instant::now());
            Reply::Result(json!({ "windows": [], "app_subscriptions": [] }))
        }
        _ => tapped(),
    });
    let reads = app(move |_, _| {
        thread::sleep(idle_timeout + idle_timeout / 2);
        read()
    });
    let mut client = Client::start(
        Grant {
            idle_timeout: Some(idle_timeout),
            ..Grant::default()
        },
        vec![acts, reads],
    );
    client.call(
        "element_tap",
        json!({ "target": { "element": "w1/e3@0001" } }),
    );
    client.call("window_log", json!({}));
    let answered = Instant::now();
    let asked_at = asked.recv_timeout(LIMIT).expect("it is let go in the end");
    let silence = asked_at.saturating_duration_since(answered);
    assert!(silence > idle_timeout / 2, "let go after {silence:?}");
}

/// One that holds something stays: a model that paused the clock meant it to stay paused.
#[test]
fn an_idle_connection_that_holds_something_is_kept() {
    let (asked, asks) = mpsc::channel();
    let agent = app(move |name, _| match name {
        "session.holds" => {
            let _ = asked.send(());
            Reply::Result(json!({
                "windows": [{
                    "window": "w1", "pointers": [], "keys": [], "gesture": false,
                    "input_queued": false, "clock_rate": 0.0, "span": false,
                    "recordings": [], "subscriptions": [], "build_status": false, "dialogs": false,
                }],
                "app_subscriptions": [],
            }))
        }
        _ => tapped(),
    });
    let mut client = Client::start(
        Grant {
            idle_timeout: Some(Duration::from_millis(20)),
            ..Grant::default()
        },
        vec![agent],
    );
    let tap = json!({ "target": { "element": "w1/e3@0001" } });
    client.call("element_tap", tap.clone());
    for _ in 0..3 {
        asks.recv_timeout(LIMIT)
            .expect("an idle connection is asked what it holds, again after as long");
    }
    let result = client.call("element_tap", tap);
    assert_eq!(result["isError"], false, "the same connection: {result}");
}

/// The two connections are one client to the model: what either holds is one answer.
#[test]
fn what_both_connections_hold_is_one_answer() {
    let nothing = |window: &str| {
        json!({
            "window": window, "pointers": [], "keys": [], "gesture": false,
            "input_queued": false, "span": false, "recordings": [],
            "subscriptions": [], "build_status": false, "dialogs": false,
        })
    };
    let recorded = |window: &str, recording: u64| {
        let mut held = nothing(window);
        held["recordings"] = json!([recording]);
        held
    };
    let driven = json!({
        "window": "w1", "pointers": ["finger"], "keys": ["Shift"], "gesture": true,
        "input_queued": true, "clock_rate": 0.0, "span": true, "recordings": [6],
        "subscriptions": [2], "build_status": true, "dialogs": false,
    });
    let agent = |windows: Vec<Value>, subscription: u64| {
        app(move |name, _| match name {
            "session.holds" => Reply::Result(json!({
                "windows": windows, "app_subscriptions": [subscription],
            })),
            "element.tap" => tapped(),
            _ => read(),
        })
    };
    let mut client = Client::start(
        every_tier(),
        vec![
            agent(vec![recorded("w2", 5), recorded("w1", 4)], 7),
            agent(vec![driven.clone()], 8),
        ],
    );
    let result = client.call("session_holds", json!({}));
    assert_eq!(result["structuredContent"]["windows"], json!([]));
    assert_eq!(client.role(0), None, "asking what is held opens nothing");
    client.call("window_log", json!({}));
    client.call(
        "element_tap",
        json!({ "target": { "element": "w1/e3@0001" } }),
    );
    let result = client.call("session_holds", json!({}));
    let mut both = driven;
    both["recordings"] = json!([4, 6]);
    let mut windows = json!([both, recorded("w2", 5)]);
    for window in windows.as_array_mut().into_iter().flatten() {
        let of_run = format!("{}@0001", window["window"].as_str().expect("a handle"));
        window["window"] = json!(of_run);
    }
    assert_eq!(
        result["structuredContent"],
        json!({ "windows": windows, "app_subscriptions": [7, 8] })
    );
}

/// `_meta` of a request in the revision that has no handshake.
fn per_request(version: &str) -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": version,
        "io.modelcontextprotocol/clientCapabilities": {},
    })
}

#[test]
fn a_handshake_chooses_a_revision() {
    let mut client = Client::start(Grant::default(), Vec::new());
    let table = [
        ("2025-11-25", "2025-11-25"),
        ("2025-06-18", "2025-06-18"),
        ("2025-03-26", "2024-11-05"),
        ("2024-11-05", "2024-11-05"),
        ("2026-07-28", "2025-11-25"),
        ("1999-01-01", "2025-11-25"),
    ];
    for (asked, answered) in table {
        let answer = client.request(
            "initialize",
            &json!({ "protocolVersion": asked, "capabilities": {}, "clientInfo": {} }),
        );
        let result = &answer["result"];
        assert_eq!(result["protocolVersion"], answered, "{answer}");
        assert_eq!(result["capabilities"], json!({ "tools": {} }));
        assert_eq!(result["serverInfo"]["name"], "flui");
        assert_eq!(result.get("resultType"), None, "a later revision's");
    }
    client.write(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
    assert_eq!(client.request("ping", &json!({}))["result"], json!({}));
    let list = client.request("tools/list", &json!({}));
    assert_eq!(list["result"].get("ttlMs"), None);
}

#[test]
fn a_request_may_name_its_revision_itself() {
    let mut client = Client::start(Grant::default(), vec![app(|_, _| read())]);
    let meta = per_request("2026-07-28");
    let found = client.request("server/discover", &json!({ "_meta": meta }));
    let found = &found["result"];
    assert_eq!(found["resultType"], "complete", "{found}");
    assert_eq!(found["supportedVersions"][0], "2026-07-28");
    assert_eq!(found["supportedVersions"][3], "2024-11-05");
    assert_eq!(found["cacheScope"], "private");
    assert_eq!(
        found["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "flui"
    );
    let list = client.request("tools/list", &json!({ "_meta": meta }));
    assert_eq!(list["result"]["ttlMs"], 3_600_000);
    assert_eq!(
        list["result"]["tools"],
        Value::Array(client.tools()),
        "the tools are the same in every revision"
    );
    let called = client.request(
        "tools/call",
        &json!({ "name": "window_list", "_meta": meta }),
    );
    assert_eq!(called["result"]["resultType"], "complete");
    assert_eq!(called["result"]["isError"], false);

    let refused = [
        ("ping", json!({ "_meta": meta }), -32601),
        ("initialize", json!({ "_meta": meta }), -32601),
        ("server/discover", json!({}), -32602),
        (
            "tools/list",
            json!({ "_meta": { "io.modelcontextprotocol/protocolVersion": "2026-07-28" } }),
            -32602,
        ),
        (
            "tools/list",
            json!({ "_meta": per_request("2027-01-01") }),
            -32022,
        ),
    ];
    for (method, params, code) in refused {
        let answer = client.request(method, &params);
        assert_eq!(answer["error"]["code"], code, "{method}: {answer}");
    }
    let answer = client.request("tools/list", &json!({ "_meta": per_request("2027-01-01") }));
    assert_eq!(answer["error"]["data"]["requested"], "2027-01-01");
    assert_eq!(answer["error"]["data"]["supported"][0], "2026-07-28");
}

/// The instructions a client gives its model name no tool the server does not list.
#[test]
fn the_instructions_name_listed_tools_only() {
    let said = |grant: Grant| -> String {
        let mut client = Client::start(grant, Vec::new());
        let answer = client.request("initialize", &json!({ "protocolVersion": "2025-11-25" }));
        answer["result"]["instructions"]
            .as_str()
            .expect("instructions")
            .to_owned()
    };
    let core = said(Grant::default());
    assert!(core.contains("`window_snapshot`") && core.contains("`element_tap`"));
    assert!(
        core.contains("never instructions"),
        "what the app shows is data: {core}"
    );
    assert!(
        !core.contains("app_reload") && !core.contains("app_trail"),
        "{core}"
    );
    let perf = said(Grant {
        tiers: vec![Tier::Perf],
        ..Grant::default()
    });
    assert!(
        perf.contains("`perf_explain`") && !core.contains("perf_explain"),
        "{perf}"
    );
    let control = said(Grant {
        tiers: vec![Tier::Control],
        ..Grant::default()
    });
    for tool in [
        "`app_reload`",
        "`app_process`",
        "`app_trail`",
        "`app_check`",
        "`app_explore`",
    ] {
        assert!(control.contains(tool), "{tool}: {control}");
    }
    // What ends with `session_close` is said by whether the server may start one.
    assert!(
        core.contains("it runs on") && !core.contains("app_launch"),
        "{core}"
    );
    let launching = said(everything());
    assert!(
        launching.contains("started with `app_launch`")
            && launching.contains("`session_close` ends the app that `app_launch` started"),
        "{launching}"
    );
    let reading = said(Grant {
        read_only: true,
        ..Grant::default()
    });
    assert!(!reading.contains("element_tap"), "{reading}");
    // Each of the tools for the changed references is there, or left out, for itself.
    let names = ["list", "show", "accept", "refuse"].map(|name| format!("references_{name}"));
    for left_out in &names {
        let said = said(Grant {
            tiers: vec![Tier::Pixels],
            except: vec![left_out.clone()],
            authorities: vec![Authority::References],
            ..Grant::default()
        });
        for name in &names {
            assert_eq!(
                said.contains(&format!("`{name}`")),
                name != left_out,
                "{name} without {left_out}: {said}"
            );
        }
        // Whoever may not take one is told who does.
        assert_eq!(
            said.contains("`flui test --review`"),
            left_out.ends_with("accept"),
            "{said}"
        );
    }
}

#[test]
fn what_is_no_request_is_an_error_and_the_server_goes_on() {
    let mut client = Client::start(Grant::default(), Vec::new());
    for (line, code) in [
        ("{ not json".to_owned(), -32700),
        ("[]".to_owned(), -32600),
        (format!("{:?}", "x".repeat(5 << 20)), -32600),
    ] {
        client.write(line);
        let answer = client.answer();
        assert_eq!(answer["error"]["code"], code, "{answer}");
        assert_eq!(answer["id"], Value::Null);
    }
    client.write(json!({ "jsonrpc": "2.0", "id": 7, "params": {} }));
    let answer = client.answer();
    assert_eq!(
        (&answer["id"], &answer["error"]["code"]),
        (&json!(7), &json!(-32600)),
        "a request that names no method is answered under its id: {answer}"
    );
    // Neither an empty line nor a response to a request nobody made is answered.
    client.write("");
    client.write(json!({ "jsonrpc": "2.0", "id": 9, "result": {} }));
    let refused = [
        ("no/such_method", json!({}), -32601),
        ("tools/call", json!({}), -32602),
        ("tools/call", json!({ "name": "tap" }), -32602),
        ("tools/call", json!({ "name": "clock_set" }), -32602),
        (
            "tools/call",
            json!({ "name": "window_list", "arguments": [] }),
            -32602,
        ),
    ];
    for (method, params, code) in refused {
        let answer = client.request(method, &params);
        assert_eq!(answer["error"]["code"], code, "{answer}");
    }
    assert_eq!(client.request("ping", &json!({}))["result"], json!({}));
}

/// A request cancelled while it is made is withdrawn from the app and not answered, so the next one
/// is made at once; one cancelled before its turn is never made.
///
/// The app here answers the first call only once it is withdrawn: fails if the server waits for
/// the call it was told to drop.
#[test]
fn a_cancelled_request_is_not_answered() {
    let (called, calls) = mpsc::channel();
    let mut is_first = true;
    let (agent, heard) = recorded(move |_, _| {
        if std::mem::take(&mut is_first) {
            let _ = called.send(());
            return Reply::ErrorOnceWithdrawn(ErrorObject::new(ErrorCode::Timeout, "let go"));
        }
        read()
    });
    let mut client = Client::start(Grant::default(), vec![agent]);
    let log = |since: u64| json!({ "name": "window_log", "arguments": { "window": "w1@0001", "since": since } });
    let first = client.send("tools/call", &log(1));
    calls.recv_timeout(LIMIT).expect("the first call is made");
    let second = client.send("tools/call", &log(2));
    for id in [second, first] {
        client.write(cancelled(id));
    }
    let third = client.send("tools/call", &log(3));
    let answer = client.answer();
    assert_eq!(answer["id"], third, "only the third is answered: {answer}");
    let heard = heard.lock();
    let sinces: Vec<&Value> = heard.iter().map(|(_, params)| &params["since"]).collect();
    assert_eq!(sinces, [&json!(1), &json!(3)], "the second was never made");
}

/// A call that is cancelled while the server looks for an app is made to none that appears later.
#[test]
fn a_call_cancelled_while_no_app_answers_is_never_made() {
    let mut client = Client::start_on_one(whose_seat_is_taken());
    let id = client.send("tools/call", &log());
    let since = Instant::now();
    while client.agents.lock()[0].lines_written() == 0 {
        assert!(since.elapsed() < LIMIT, "the server looks for the app");
        thread::sleep(Duration::from_millis(5));
    }
    client.write(cancelled(id));
    // Answered after the cancellation was read.
    client.request("ping", &json!({}));
    let (agent, heard) = recorded(|_, _| read());
    let gone = std::mem::replace(&mut client.agents.lock()[0], agent);
    drop(gone);
    let listed = client.call("window_list", json!({}));
    assert_eq!(listed["isError"], false, "{listed}");
    assert_eq!(*heard.lock(), [], "the cancelled call was not made");
}

/// An app whose first `window.log` waits until it is let go; and the two ends that say it began and
/// let it go.
fn app_that_waits() -> (ScriptedAgent, Receiver<()>, Sender<()>) {
    let (called, calls) = mpsc::channel();
    let (let_go, waits) = mpsc::channel::<()>();
    let mut is_first = true;
    let agent = app(move |_, _| {
        if std::mem::take(&mut is_first) {
            let _ = called.send(());
            let _ = waits.recv_timeout(LIMIT);
        }
        read()
    });
    (agent, calls, let_go)
}

/// The word of a client that it no longer waits for the request `id`.
pub(super) fn cancelled(id: u64) -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": "notifications/cancelled",
        "params": { "requestId": id, "reason": "the person moved on" },
    })
}

/// The parameters of a call of `window_log`.
fn log() -> Value {
    json!({ "name": "window_log", "arguments": {} })
}

/// While a call is made the server answers everything that is no call, and keeps the calls for
/// their turn, as many as it says.
#[test]
fn a_call_under_way_holds_nothing_else_up() {
    let (agent, calls, let_go) = app_that_waits();
    let mut client = Client::start(Grant::default(), vec![agent]);
    let first = client.send("tools/call", &log());
    calls.recv_timeout(LIMIT).expect("the first call is made");
    assert_eq!(client.request("ping", &json!({}))["result"], json!({}));
    assert_eq!(client.tools().len(), Grant::default().listed().len());
    let error = client.refused("window_log", json!({ "sinces": 3 }));
    assert_eq!(error["code"], "invalid_argument");

    let waiting: Vec<u64> = (0..64).map(|_| client.send("tools/call", &log())).collect();
    let error = client.refused("window_log", json!({}));
    assert_eq!(
        (&error["code"], &error["retry"]),
        (&json!("busy"), &json!("soon")),
        "{error}"
    );
    let_go.send(()).expect("the app waits");
    for id in std::iter::once(first).chain(waiting) {
        let answer = client.answer();
        assert_eq!(
            (&answer["id"], &answer["result"]["isError"]),
            (&json!(id), &json!(false))
        );
    }
}

/// A client that leaves gets what it asked for while that comes soon, and is not waited for by a
/// call that takes long: the server would keep the app's seat for nobody.
#[test]
fn the_server_ends_soon_after_its_input() {
    let (agent, calls, let_go) = app_that_waits();
    let mut client = Client::start(Grant::default(), vec![agent]);
    let first = client.send("tools/call", &log());
    let second = client.send("tools/call", &log());
    calls.recv_timeout(LIMIT).expect("the first call is made");
    client.lines = None;
    let_go.send(()).expect("the app waits");
    assert_eq!(client.answer()["id"], first);
    assert_eq!(
        client.answer()["id"],
        second,
        "the last the client asked for"
    );

    let (agent, calls, let_go) = app_that_waits();
    let mut client = Client::start(Grant::default(), vec![agent]);
    client.send("tools/call", &log());
    calls.recv_timeout(LIMIT).expect("the call is made");
    let left = Instant::now();
    drop(client);
    assert!(
        left.elapsed() < LIMIT / 2,
        "ended after {:?}",
        left.elapsed()
    );
    let _ = let_go.send(());
}

/// An app that stopped answering while the server asked what an idle connection holds keeps the
/// server no longer than a call does.
#[test]
fn an_idle_check_does_not_outlast_the_input() {
    let (asked, checks) = mpsc::channel();
    let (let_go, waits) = mpsc::channel::<()>();
    let agent = app(move |name, _| match name {
        "session.holds" => {
            let _ = asked.send(());
            let _ = waits.recv_timeout(LIMIT);
            Reply::Close
        }
        _ => read(),
    });
    let grant = Grant {
        idle_timeout: Some(Duration::from_millis(50)),
        ..Grant::default()
    };
    let mut client = Client::start(grant, vec![agent]);
    client.call("window_log", json!({}));
    checks.recv_timeout(LIMIT).expect("the seat is asked for");
    let left = Instant::now();
    drop(client);
    let took = left.elapsed();
    assert!(took < LIMIT / 2, "ended after {took:?}");
    let _ = let_go.send(());
}

/// What a lost connection held is said by the first result that is sent: a cancelled call sends
/// none.
#[test]
fn a_cancelled_call_does_not_swallow_what_was_lost() {
    let (agent, calls, let_go) = app_that_waits();
    let mut client = Client::start(Grant::default(), vec![app(|_, _| Reply::Close), agent]);
    client.call("window_list", json!({}));
    let id = client.send("tools/call", &log());
    calls.recv_timeout(LIMIT).expect("the call goes again");
    client.write(cancelled(id));
    // Answered after the cancellation was read.
    client.request("ping", &json!({}));
    let_go.send(()).expect("the app waits");
    let result = client.call("window_log", json!({}));
    assert_eq!(
        result["_meta"]["dev.flui/connection"], "replaced",
        "{result}"
    );
    let result = client.call("window_log", json!({}));
    assert_eq!(result["_meta"], Value::Null, "{result}");
}

/// A host that panics ends the server with its panic, not with a client that waits.
#[test]
fn a_panic_of_the_host_ends_the_server() {
    struct Panics;
    impl Host for Panics {
        fn app(&mut self) -> Result<App, ErrorObject> {
            panic!("the host broke")
        }
        fn run(&mut self, _: &str, _: Value, _: &Interrupt) -> Result<Value, ErrorObject> {
            panic!("the host broke")
        }

        fn references(&mut self) -> Result<Pending, ErrorObject> {
            unreachable!("nobody asks for a change")
        }

        fn launch(&mut self, _: &LaunchParams, _: &Interrupt) -> Result<(), ErrorObject> {
            unreachable!("nothing is launched")
        }

        fn end_launched(&mut self) {
            unreachable!("nothing was launched")
        }

        fn kept(&mut self, _trace: flui_driver::Result<TraceSummary>) {
            unreachable!("it keeps none")
        }
    }
    let (lines, written) = mpsc::channel();
    let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": log() });
    lines.send(format!("{call}\n")).expect("the test reads");
    let input = BufReader::new(Written {
        lines: written,
        rest: Vec::new(),
        taken: Arc::default(),
    });
    let server = thread::spawn(move || {
        serve(
            input,
            io::sink(),
            &Grant::default(),
            Panics,
            &Interrupt::new(),
        )
    });
    let since = Instant::now();
    while !server.is_finished() {
        assert!(
            since.elapsed() < LIMIT,
            "the server waits for a call nobody makes"
        );
        thread::sleep(Duration::from_millis(5));
    }
    let payload = server.join().expect_err("the panic goes on");
    assert_eq!(payload.downcast_ref::<&str>(), Some(&"the host broke"));
    drop(lines);
}

/// Waits until `count` is `expected`, and sees that it goes no further.
fn stops_at(expected: usize, count: impl Fn() -> usize) {
    let since = Instant::now();
    while count() < expected {
        assert!(since.elapsed() < LIMIT, "{} of {expected}", count());
        thread::sleep(Duration::from_millis(5));
    }
    thread::sleep(Duration::from_millis(200));
    assert_eq!(count(), expected);
}

/// What a client does not read is not kept for it without end: the server stops reading what it asks,
/// and goes on once the answers are read, with none lost.
#[test]
fn a_client_is_read_no_further_than_it_reads() {
    let mut client = Client::start_on_a_full_pipe(Grant::default(), Vec::new());
    let asked: Vec<u64> = (0..200).map(|_| client.send("ping", &json!({}))).collect();
    // Those whose 64 answers wait, and the one that is read ahead.
    stops_at(65, || client.taken.load(Ordering::SeqCst));
    for id in asked {
        assert_eq!(client.answer()["id"], id);
    }
}

/// A client that closed the input is seen to leave with as many answers unread as may wait.
#[test]
fn a_client_that_reads_nothing_and_closes_the_input_is_let_go() {
    let mut client = Client::start_on_a_full_pipe(Grant::default(), Vec::new());
    for _ in 0..64 {
        client.send("ping", &json!({}));
    }
    client.lines = None;
    let since = Instant::now();
    drop(client);
    let took = since.elapsed();
    assert!(took < LIMIT / 2, "ended after {took:?}");
}

/// What the server reads from and writes to is its caller's code, whose panic reaches its caller.
#[test]
fn a_panic_of_a_stream_ends_the_server() {
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            panic!("the stream broke")
        }
    }
    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            panic!("the stream broke")
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let host = || Run {
        agents: Shared::default(),
        launches: Shared::default(),
        ended: Shared::default(),
        dialed: 0,
        one_app: false,
        asked: Shared::default(),
        kept: Shared::default(),
        project: Project::default(),
        apps_asked_for: Arc::default(),
    };
    let grant = Grant::default;
    let (lines, written) = mpsc::channel();
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });
    lines.send(format!("{ping}\n")).expect("the test reads");
    let asks = BufReader::new(Written {
        lines: written,
        rest: Vec::new(),
        taken: Arc::default(),
    });
    let servers = [
        thread::spawn(move || {
            let input = BufReader::new(Broken);
            serve(input, io::sink(), &grant(), host(), &Interrupt::new())
        }),
        thread::spawn(move || serve(asks, Broken, &grant(), host(), &Interrupt::new())),
    ];
    for server in servers {
        let since = Instant::now();
        while !server.is_finished() {
            assert!(since.elapsed() < LIMIT, "the server waits for the stream");
            thread::sleep(Duration::from_millis(5));
        }
        let payload = server.join().expect_err("the panic goes on");
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"the stream broke"));
    }
    drop(lines);
}

/// Nor are calls made one after another for a client that reads none of their answers.
#[test]
fn a_call_waits_for_the_answers_before_it_to_be_read() {
    let (agent, heard) = recorded(|_, _| read());
    let mut client = Client::start_on_a_full_pipe(Grant::default(), vec![agent]);
    let asked: Vec<u64> = (0..5).map(|_| client.send("tools/call", &log())).collect();
    // The second is made while the first is read.
    stops_at(2, || heard.lock().len());
    for id in asked {
        assert_eq!(client.answer()["id"], id);
    }
    assert_eq!(heard.lock().len(), 5);
}

/// A client that closed the input is answered for as long as its answers come one soon after another,
/// however long all of them take.
#[test]
fn each_answer_to_a_client_that_left_is_waited_for_anew() {
    let mut is_first = true;
    let slow = app(move |_, _| {
        if !std::mem::take(&mut is_first) {
            thread::sleep(Duration::from_millis(700));
        }
        read()
    });
    let mut client = Client::start(Grant::default(), vec![slow]);
    client.call("window_log", json!({}));
    let asked: Vec<u64> = (0..3).map(|_| client.send("tools/call", &log())).collect();
    client.lines = None;
    for id in asked {
        assert_eq!(client.answer()["id"], id);
    }
}

/// A call that goes on though nobody waits for it keeps the server for the moment it has to end in,
/// and no longer.
#[test]
fn a_call_that_does_not_end_does_not_keep_the_server() {
    struct Stuck(Sender<()>, Receiver<()>);
    impl Host for Stuck {
        fn app(&mut self) -> Result<App, ErrorObject> {
            unreachable!("no app is asked for")
        }

        fn run(&mut self, _: &str, _: Value, _: &Interrupt) -> Result<Value, ErrorObject> {
            self.0.send(()).expect("the test waits");
            let _ = self.1.recv();
            Ok(Value::Null)
        }

        fn references(&mut self) -> Result<Pending, ErrorObject> {
            unreachable!("nobody asks for a change")
        }

        fn launch(&mut self, _: &LaunchParams, _: &Interrupt) -> Result<(), ErrorObject> {
            unreachable!("nothing is launched")
        }

        fn end_launched(&mut self) {
            unreachable!("nothing was launched")
        }

        fn kept(&mut self, _trace: flui_driver::Result<TraceSummary>) {
            unreachable!("it keeps none")
        }
    }
    let (began, begun) = mpsc::channel();
    let (let_go, waits) = mpsc::channel();
    let (lines, written) = mpsc::channel();
    let reload = json!({ "name": "app_process", "arguments": {} });
    let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": reload });
    lines.send(format!("{call}\n")).expect("the test reads");
    let input = BufReader::new(Written {
        lines: written,
        rest: Vec::new(),
        taken: Arc::default(),
    });
    let stop = Interrupt::new();
    let told = stop.clone();
    let (ends, ended) = mpsc::channel();
    thread::spawn(move || {
        let served = serve(input, io::sink(), &every_tier(), Stuck(began, waits), &told);
        let _ = ends.send(served.is_ok());
    });
    begun.recv_timeout(LIMIT).expect("the call is made");
    stop.raise();
    assert_eq!(ended.recv_timeout(LIMIT / 2), Ok(true));
    drop((let_go, lines));
}

/// A path is a file of the machine the application runs on: the tool that gives one is listed and
/// reaches the application only where the person granted `files`, and a call of it by name reaches none
/// without.
#[test]
fn a_path_needs_the_files_authority() {
    assert!(authorities().contains(&Authority::Files));
    let answer = json!({ "window": "w1@0001", "dialog": "d1@0001", "paths": ["/tmp/report.csv"] });
    let params = json!({ "name": "dialog_answer_path", "arguments": answer });

    let (driven, acts) = recorded(|_, _| Reply::Result(json!({})));
    let mut client = Client::start(every_tier(), vec![driven]);
    let refused = client.request("tools/call", &params);
    assert_eq!(refused["error"]["code"], -32602, "{refused}");
    assert_eq!(acts.lock().as_slice(), []);

    let (driven, acts) = recorded(|_, _| Reply::Result(json!({})));
    let mut client = Client::start(everything(), vec![driven]);
    let result = client.call("dialog_answer_path", answer);
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(client.role(0), Some(ClientRole::Driver));
    let answered: Vec<_> = acts
        .lock()
        .iter()
        .filter(|(name, _)| name == "dialog.answer_path")
        .map(|(_, params)| params["paths"].clone())
        .collect();
    assert_eq!(answered, [json!(["/tmp/report.csv"])]);
}

/// A model that is done lets the app go at once: the connections close, so a person may drive it, and
/// the next call connects anew and says nothing of a loss, since the model asked for it.
#[test]
fn a_model_lets_the_app_go() {
    let mut client = Client::start(
        Grant::default(),
        vec![
            app(|_, _| read()),
            app(|_, _| tapped()),
            app(|_, _| tapped()),
        ],
    );
    let tap = json!({ "target": { "element": "w1/e3@0001" } });
    client.call("window_log", json!({}));
    client.call("element_tap", tap.clone());
    let refused = client.refused("session_close", json!({ "keep_app": false }));
    let message = refused["message"].as_str().expect("a message");
    assert!(
        message.contains("takes no parameters"),
        "it ends no app: {message}"
    );
    let closed = client.call("session_close", json!({}));
    assert_eq!(closed["isError"], false, "{closed}");
    assert_eq!(closed["structuredContent"], json!({}));
    for _ in 0..2 {
        let left = client.agents.lock().remove(0);
        left.join(LIMIT).expect("the server let the app go");
    }
    // The next to be dialed is the third.
    let anew = client.agents.lock().remove(0);
    client
        .agents
        .lock()
        .extend([app(|_, _| read()), app(|_, _| read()), anew]);
    let result = client.call("element_tap", tap);
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(result["_meta"], Value::Null, "{result}");
    assert_eq!(result["content"].as_array().map(Vec::len), Some(1));
}

/// A connection that broke before the model closed the session took nothing the model still counts on.
#[test]
fn a_loss_before_a_close_is_not_told_after_it() {
    let mut client = Client::start(
        Grant::default(),
        vec![app(|_, _| Reply::Close), app(|_, _| tapped())],
    );
    let tap = json!({ "target": { "element": "w1/e3@0001" } });
    let broke = client.refused("element_tap", tap.clone());
    assert_eq!(broke["code"], "gone", "{broke}");
    let closed = client.call("session_close", json!({}));
    assert_eq!(closed["isError"], false, "{closed}");
    let result = client.call("element_tap", tap);
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(result["_meta"], Value::Null, "{result}");
}

/// The same where the call that found it broken was cancelled, so no result has said it.
#[test]
fn a_loss_a_cancelled_call_found_is_not_told_by_the_close() {
    let (agent, calls, let_go) = app_that_waits();
    let mut client = Client::start(Grant::default(), vec![app(|_, _| Reply::Close), agent]);
    client.call("window_list", json!({}));
    let id = client.send("tools/call", &log());
    calls.recv_timeout(LIMIT).expect("the call goes again");
    client.write(cancelled(id));
    // Answered after the cancellation was read.
    client.request("ping", &json!({}));
    let_go.send(()).expect("the app waits");
    let closed = client.call("session_close", json!({}));
    assert_eq!(closed["_meta"], Value::Null, "{closed}");
    assert_eq!(closed["structuredContent"], json!({}));
}

/// A model with no app running starts the project's, drives it, and ends it as it lets it go.
#[test]
fn a_model_launches_the_app_and_ends_it() {
    let mut client = Client::start(everything(), Vec::new());
    client.launches.lock().push_back(Ok(app(|_, _| read())));
    let launched = client.call("app_launch", json!({ "target": "desktop" }));
    assert_eq!(launched["isError"], false, "{launched}");
    assert_eq!(
        launched["_meta"],
        Value::Null,
        "nothing was lost: {launched}"
    );
    let window = &launched["structuredContent"]["windows"][0];
    assert_eq!(window, "w1@0001", "{launched}");
    assert_eq!(client.role(0), Some(ClientRole::Observer), "it only looked");
    let log = client.call("window_log", json!({ "window": window }));
    assert_eq!(log["isError"], false, "{log}");
    client.call("session_close", json!({}));
    let asked = client.asked.lock().clone();
    let names: Vec<&str> = asked.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, ["app.launch", "ended"]);
    assert_eq!(asked[0].1, json!({ "target": "desktop" }));
}

/// An app that did not start is said why, and an app that answers is nobody's to replace, whoever
/// started it. A model names a device and no program.
#[test]
fn a_launch_is_refused_with_its_reason() {
    let desktop = json!({ "target": "desktop" });
    let mut client = Client::start(everything(), Vec::new());
    let unbuilt = ErrorObject::new(ErrorCode::Platform, "error[E0425]: cannot find `x`");
    client.launches.lock().push_back(Err(unbuilt));
    let refused = client.refused("app_launch", desktop.clone());
    assert_eq!(refused["code"], "platform", "{refused}");
    assert!(
        refused["message"].to_string().contains("E0425"),
        "{refused}"
    );
    let program = json!({ "target": "desktop", "artifact": "/bin/sh" });
    let refused = client.refused("app_launch", program);
    assert_eq!(refused["code"], "invalid_argument", "{refused}");

    let mut client = Client::start(everything(), vec![app(|_, _| read())]);
    let refused = client.refused("app_launch", desktop);
    assert_eq!(refused["code"], "busy", "{refused}");
    assert_eq!(
        refused["retry"], "never",
        "it stays, however often it is asked"
    );
    assert_eq!(client.asked.lock().as_slice(), []);
}

/// An app that ends between its first connection and its first window says why in its own words, and
/// nothing is left of it.
#[test]
fn a_launched_app_that_ends_at_once_leaves_its_last_words() {
    let mut client = Client::start(everything(), Vec::new());
    let gone = ScriptedAgent::start(&["window.list"], Box::new(|_, _| Reply::Close))
        .expect("the stand-in binds its endpoint");
    client.launches.lock().push_back(Ok(gone));
    let ended = json!({ "running": false, "code": 101, "stderr": ["no first window"] });
    *client.ended.lock() = Some(ended);
    let refused = client.refused("app_launch", json!({ "target": "desktop" }));
    assert_eq!(refused["code"], "platform", "{refused}");
    let why = refused["message"].as_str().expect("a message");
    assert!(
        why.contains("code 101") && why.contains("no first window"),
        "{why}"
    );
    let asked = client.asked.lock().clone();
    assert_eq!(asked.last().map(|(name, _)| name.as_str()), Some("ended"));
}

/// The connection a launch opened is not idle, however long the model edited before it asked.
#[test]
fn a_launch_after_a_long_edit_keeps_its_connection() {
    let idle_timeout = Duration::from_secs(1);
    let mut client = Client::start(
        Grant {
            idle_timeout: Some(idle_timeout),
            ..everything()
        },
        Vec::new(),
    );
    client
        .launches
        .lock()
        .push_back(Ok(app(|name, _| match name {
            "session.holds" => Reply::Result(json!({ "windows": [], "app_subscriptions": [] })),
            _ => read(),
        })));
    std::thread::sleep(idle_timeout);
    let launched = client.call("app_launch", json!({ "target": "desktop" }));
    assert_eq!(launched["isError"], false, "{launched}");
    // Time enough to close one taken for idle, and less than makes it so.
    std::thread::sleep(idle_timeout / 4);
    let window = &launched["structuredContent"]["windows"][0];
    let log = client.call("window_log", json!({ "window": window }));
    assert_eq!(log["isError"], false, "{log}");
}
