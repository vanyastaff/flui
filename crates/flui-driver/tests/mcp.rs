//! The MCP server: what it lists, what a call comes to, and what becomes of its connections. Each
//! app is a [`ScriptedAgent`] on a local socket, one for each connection the server opens, so a
//! test names the order they are opened in; the client is a person's harness, which writes lines
//! and reads lines.

use std::collections::BTreeMap;
use std::io::{self, BufReader, Read, Write};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use flui_driver::mcp::{App, Grant, Host, groups, serve};
use flui_driver::pixels::read_png;
use flui_driver::protocol::error::{ErrorCode, ErrorObject, Retry};
use flui_driver::protocol::framing::{BlobId, Frame};
use flui_driver::protocol::method::{Leaves, METHODS, MethodEffect, Tier};
use flui_driver::protocol::session::{AppDescription, Capabilities, ClientRole};
use flui_driver::protocol::window::{CaptureSource, Pixels, Screenshot};
use flui_driver::rows::{ROWS, Row};
use flui_driver::testing::{Reply, ScriptedAgent};
use flui_driver::trace::TraceSummary;
use flui_foundation::sync::CrossThreadMutex;
use serde_json::{Value, json};

/// How long a test waits for what it expects before it fails.
const LIMIT: Duration = Duration::from_secs(20);

type Shared<T> = Arc<CrossThreadMutex<T>>;

/// The run that started the app: it names the next of its agents each time the server dials, and
/// answers `app.*` itself.
struct Run {
    agents: Shared<Vec<ScriptedAgent>>,
    dialed: usize,
    /// Whether every connection goes to the first of them.
    one_app: bool,
    asked: Shared<Vec<(String, Value)>>,
    kept: Shared<Vec<Result<TraceSummary, String>>>,
}

impl Host for Run {
    fn app(&mut self) -> Result<App, Box<ErrorObject>> {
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

    fn run(&mut self, method: &str, params: Value) -> Result<Value, Box<ErrorObject>> {
        self.asked.lock().push((method.to_owned(), params));
        Ok(json!({ "state": "running" }))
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
}

impl Read for Written {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.rest.is_empty() {
            let Ok(line) = self.lines.recv() else {
                return Ok(0);
            };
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
    answers: Sender<Value>,
}

impl Write for Answers {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for byte in bytes {
            if *byte == b'\n' {
                let answer = serde_json::from_slice(&self.line)?;
                self.line.clear();
                let _ = self.answers.send(answer);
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
    agents: Shared<Vec<ScriptedAgent>>,
    asked: Shared<Vec<(String, Value)>>,
    /// What came of the traces the server kept.
    pub(super) kept: Shared<Vec<Result<TraceSummary, String>>>,
    last_id: u64,
}

impl Client {
    /// A client of a server with `grant`, whose connections go to `agents` in turn.
    pub(super) fn start(grant: Grant, agents: Vec<ScriptedAgent>) -> Self {
        Self::start_on(grant, agents, false)
    }

    /// A client whose connections all go to `agent`, which serves that many.
    fn start_on_one(agent: ScriptedAgent) -> Self {
        Self::start_on(Grant::default(), vec![agent], true)
    }

    fn start_on(grant: Grant, agents: Vec<ScriptedAgent>, one_app: bool) -> Self {
        let (lines, written) = mpsc::channel();
        let (answers, read) = mpsc::channel();
        let agents = Arc::new(CrossThreadMutex::new(agents));
        let asked = Shared::default();
        let kept = Shared::default();
        let run = Run {
            agents: Arc::clone(&agents),
            dialed: 0,
            one_app,
            asked: Arc::clone(&asked),
            kept: Arc::clone(&kept),
        };
        let input = BufReader::new(Written {
            lines: written,
            rest: Vec::new(),
        });
        let output = Answers {
            line: Vec::new(),
            answers,
        };
        let server = thread::spawn(move || serve(input, output, &grant, run));
        Self {
            lines: Some(lines),
            answers: read,
            server: Some(server),
            agents,
            asked,
            kept,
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

    fn answer(&self) -> Value {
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

    fn tools(&mut self) -> Vec<Value> {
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
        let ended = self
            .server
            .take()
            .expect("the server is joined once")
            .join()
            .expect("the server does not panic");
        if !thread::panicking() {
            ended.expect("the server ends with its input");
        }
    }
}

/// The answer's text: the last of a result's blocks that is one.
fn text_of(result: &Value) -> &str {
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
const CORE_BYTES: usize = 24 << 10;

#[test]
fn with_no_flag_the_core_methods_are_the_tools() {
    let mut client = Client::start(Grant::default(), Vec::new());
    let tools = client.tools();
    assert_eq!(
        names(&tools),
        [
            "element_locate",
            "element_perform_action",
            "element_press_keys",
            "element_scroll_into_view",
            "element_tap",
            "element_type_text",
            "wait_until",
            "window_list",
            "window_log",
            "window_screenshot",
            "window_snapshot",
        ]
    );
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
    let mut client = Client::start(every_tier(), Vec::new());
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
            // Each needs an authority no grant gives.
            "app.launch",
            // The driver composes none of these yet.
            "audit.screen",
            // Events and recordings are streams.
            "events.subscribe",
            "events.unsubscribe",
            "perf.expect",
            "recording.start",
            "recording.stop",
            "session.attach",
            "session.close",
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
        (only("app_launch", every_tier()), "reaches past the app"),
        (only("recording_start", every_tier()), "flui record"),
        (only("events_subscribe", every_tier()), "journal"),
        (only("session_close", every_tier()), "does not compose"),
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
        json!({ "target": { "element": "w1/e3" }, "snapshot": "none" }),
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
    let mut client = Client::start(Grant::default(), vec![observed, driven]);
    client.call("window_log", json!({ "since": 4 }));
    assert_eq!(
        reads.lock().as_slice(),
        [(
            "window.log".to_owned(),
            json!({ "window": "w1", "since": 4 })
        )]
    );
    client.call("element_tap", json!({ "target": { "element": "e3" } }));
    client.call(
        "element_tap",
        json!({ "target": { "point": { "at": { "x": 1.0, "y": 2.0 } } }, "snapshot": "none" }),
    );
    let acts = acts.lock();
    assert_eq!(acts[0].1["target"]["element"], "w1/e3");
    assert_eq!(acts[0].1["snapshot"], "delta");
    assert_eq!(acts[1].1["target"]["point"]["window"], "w1");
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
    assert!(message.contains("w1, w3"), "{message}");

    let mut client = Client::start(Grant::default(), vec![agent(json!([]))]);
    let error = client.refused("window_log", json!({}));
    assert_eq!(
        (&error["code"], &error["retry"]),
        (&json!("not_found"), &json!("soon"))
    );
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
                "revision": 7, "count": 2, "truncated": false,
                "roots": [{
                    "id": "e1", "role": "window", "native_role": "window", "name": "Notes",
                    "window": "w1", "children": [button("e3", "Save")],
                }],
            }),
            "- window \"Notes\" [ref=e1] [window=w1]\n\
             \x20 - button \"Save\" [ref=e3] [actions=invoke]\n",
        ),
        (
            "element_locate",
            json!({ "locator": { "role": "button" } }),
            json!({
                "matches": [{ "element": "w1/e3", "revision": 7, "node": button("e3", "Save") }],
                "omitted": 2,
            }),
            "- button \"Save\" [ref=e3] [actions=invoke]\n(2 more)\n",
        ),
        (
            "element_tap",
            json!({ "target": { "element": "e3" } }),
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
             - button \"Undo\" [ref=e8] [actions=invoke]\n\
             changed:\n\
             - button \"Saved\" [ref=e3] [actions=invoke] (name, state)\n\
             gone:\n\
             - e5\n\
             - e6\n\
             (more changed than is said here: read the window)\n",
        ),
        (
            "element_tap",
            json!({ "target": { "element": "e3" } }),
            json!({
                "via": "synthetic", "effect": { "kind": "ran" },
                "snapshot": { "delta": { "from": 7, "to": 7 } },
            }),
            "{\"effect\":{\"kind\":\"ran\"},\"via\":\"synthetic\"}\n\
             (no element appeared, went or changed)\n",
        ),
        (
            "element_tap",
            json!({ "target": { "element": "e3" }, "snapshot": "full" }),
            json!({
                "via": "synthetic", "effect": { "kind": "ran" },
                "snapshot": { "full": {
                    "count": 1, "truncated": true, "roots": [button("e3", "Save")],
                } },
            }),
            "{\"effect\":{\"kind\":\"ran\"},\"via\":\"synthetic\"}\n\
             - button \"Save\" [ref=e3] [actions=invoke]\n\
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
             - button \"Save\" [ref=e3] [actions=invoke]\n\
             (2 more)\n",
        ),
        (
            "element_tap",
            json!({ "target": { "element": "e3" } }),
            json!({
                "via": "synthetic", "effect": { "kind": "ran" },
                "trail": { "since": 40, "omitted": 3, "framework": 6, "entries": [
                    { "seq": 41, "kind": "handler", "name": "notes::Home::build::{{closure}}",
                      "at": { "file": "src/lib.rs", "line": 46, "column": 26 } },
                    { "seq": 44, "kind": "write", "times": 2, "readers": 1,
                      "at": { "file": "src/lib.rs", "line": 47, "column": 19 } },
                    { "seq": 45, "kind": "mark", "text": "text = \"a\nb\u{1b}[2J\"",
                      "at": { "file": "src/lib.rs", "line": 48, "column": 9 } },
                    { "seq": 46, "kind": "key", "taken": true },
                    { "seq": 47, "kind": "build", "name": "notes::Home",
                      "at": { "file": "src/lib.rs", "line": 30, "column": 5 } },
                ] },
                "snapshot": { "delta": { "from": 7, "to": 7 } },
            }),
            "{\"effect\":{\"kind\":\"ran\"},\"via\":\"synthetic\"}\n\
             ran, up to entry 47, 6 of the framework's own left out:\n\
             - handler notes::Home::build at src/lib.rs:46:26\n\
             - write at src/lib.rs:47:19, 1 reader, 2 times\n\
             - mark text = \"a\\nb\\u{1b}[2J\" at src/lib.rs:48:9\n\
             - key, taken\n\
             - build notes::Home at src/lib.rs:30:5\n\
             (3 more: `app.trail`, a `control` tool, since 47)\n\
             (no element appeared, went or changed)\n",
        ),
        (
            "element_press_keys",
            json!({ "keys": ["F5"] }),
            json!({
                "via": "synthetic", "effect": { "kind": "ran" },
                "trail": {
                    "since": 47, "framework": 2,
                    "entries": [{ "seq": 50, "kind": "key", "taken": false }],
                    "marks_unseen": "compiled_out",
                },
            }),
            "{\"effect\":{\"kind\":\"ran\"},\"via\":\"synthetic\"}\n\
             ran, up to entry 50, 2 of the framework's own left out:\n\
             - key, not taken\n\
             (no handler of the app was seen to run, up to entry 50)\n\
             (a `mark!` is no code in this build, without debug assertions)\n",
        ),
        (
            "element_tap",
            json!({ "target": { "element": "e3" } }),
            json!({
                "via": "synthetic", "effect": { "kind": "ran" },
                "trail": {
                    "since": 50, "entries": [], "input_waits": true, "marks_unseen": "no_layer",
                },
            }),
            "{\"effect\":{\"kind\":\"ran\"},\"via\":\"synthetic\"}\n\
             (some input still waits, as a tap does for a double tap's second and a wheel for its \
             end: what it runs is in `app.trail`, a `control` tool, since 50)\n\
             (no `mark!` is kept: the app's log is set up without `flui_log::marks::layer`)\n",
        ),
        (
            "app_trail",
            json!({ "since": 50 }),
            json!({ "since": 50, "entries": [] }),
            "(nothing of the app ran since entry 50)\n",
        ),
        (
            "app_trail",
            json!({ "since": 50 }),
            json!({ "since": 50, "entries": [], "framework": 5 }),
            "(nothing of the app ran since entry 50)\n\
             (5 of the framework's own ran: `app.trail`, a `control` tool, with \
             `include_framework`)\n",
        ),
        (
            "app_trail",
            json!({ "since": 50, "max_entries": 0 }),
            json!({ "since": 50, "entries": [], "omitted": 4 }),
            "(4 more: `app.trail`, a `control` tool, since 50)\n",
        ),
        (
            "app_trail",
            json!({ "since": 50, "include_framework": true }),
            json!({ "since": 50, "dropped": 9, "entries": [
                { "seq": 60, "kind": "handler", "framework": true, "name": "flui_material::button::press" },
            ] }),
            "ran, up to entry 60:\n\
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

/// What does not fit leaves whole lines out. Entries that are alike are one line where they last ran,
/// so the third of these ran before the second too: no number of a line that is written has the rest
/// after it, and the part is read again from its start.
#[test]
fn a_trail_that_is_cut_is_read_again_from_its_start() {
    let row = Row::find("app.trail").expect("its row");
    let trail = json!({ "since": 40, "entries": [
        { "seq": 41, "kind": "mark", "text": "the first of three" },
        { "seq": 43, "kind": "mark", "text": "the second of three" },
        { "seq": 44, "kind": "mark", "text": "the third of three", "times": 2 },
    ] });
    let two = "ran after entry 40:\n\
               - mark the first of three\n\
               - mark the second of three\n\
               - … 1 more\n\
               (read it in parts: `app.trail`, a `control` tool, since 40 with `max_entries` 2)\n";
    assert_eq!(row.text(&trail, 60).as_deref(), Some(two));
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
    let tree = json!({
        "count": 4002, "truncated": false,
        "roots": [{
            "id": "e1", "role": "window", "native_role": "window",
            "children": [
                { "id": "e2", "role": "list", "native_role": "list", "children": rows },
                { "id": "e3", "role": "button", "native_role": "button", "name": "Save" },
            ],
        }],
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
        assert!(tree.contains(" more inside e2\n"), "{tree}");
        assert!(tree.ends_with("- button \"Save\" [ref=e3]\n"), "{tree}");
        assert!(note.contains("as the root"), "{note}");
    }
    let result = client.call("element_tap", json!({ "target": { "element": "e3" } }));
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
    let nodes = json!([field("e3"), field("e4"), button]);
    let matches: Vec<Value> = nodes
        .as_array()
        .expect("three elements")
        .iter()
        .map(|node| json!({ "element": format!("w1/{}", node["id"].as_str().expect("its handle")), "revision": 7, "node": node }))
        .collect();
    let answer = move |name: &str, _: &Value| {
        Reply::Result(match name {
            "window.snapshot" => json!({
                "count": 3, "truncated": false, "roots": nodes, "diagnostics": wrong,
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
    let mut client = Client::start(Grant::default(), vec![app(answer.clone()), app(answer)]);
    let of_role = json!({ "role": "button" });
    let calls = [
        ("window_snapshot", json!({})),
        ("element_locate", json!({ "locator": of_role })),
        ("wait_until", json!({ "condition": { "appears": of_role } })),
        ("element_tap", json!({ "target": { "element": "e3" } })),
    ];
    for (tool, arguments) in calls {
        let result = client.call(tool, arguments);
        let said = text_of(&result);
        assert!(
            (20_000..24_600).contains(&said.len()),
            "{tool}: {}",
            said.len()
        );
        for handle in ["[ref=e3]", "[ref=e4]", "\"Save\" [ref=e5]"] {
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
    let result = client.call("element_tap", json!({ "target": { "element": "e3" } }));
    let said = text_of(&result);
    assert!((20_000..24_600).contains(&said.len()), "{}", said.len());
    for line in [
        " (value, state, bounds)\n",
        "- button [ref=e5] (state)\n",
        "gone:\n- e9\n",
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

/// Every method whose answer names a node of the tree or an entry of the trail writes it as lines, so
/// none is added whose tool answers a model with their JSON.
#[test]
fn every_answer_that_holds_elements_is_written_as_lines() {
    for row in ROWS {
        let schema = row.answer_schema();
        let holds = ["Node", "TrailEntry"]
            .iter()
            .any(|part| schema["$defs"][part].is_object());
        assert_eq!(row.is_lines(), holds, "{}", row.name);
        assert_eq!(row.text(&Value::Null, 100), None, "{}", row.name);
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
        ("window_log", json!({ "since": "latest" }), "invalid type"),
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
    assert_eq!(result["structuredContent"]["windows"], json!(["w1"]));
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

/// An app that is process `pid`, whose window reads as one element, `e3`, and that answers an act by
/// `act`; and the acts it was sent.
fn process(
    pid: Option<u32>,
    act: impl FnMut() -> Reply + Send + 'static,
) -> (ScriptedAgent, Shared<Vec<(String, Value)>>) {
    process_for(1, pid, act)
}

/// As [`process`], serving this many connections.
fn process_for(
    connections: usize,
    pid: Option<u32>,
    act: impl FnMut() -> Reply + Send + 'static,
) -> (ScriptedAgent, Shared<Vec<(String, Value)>>) {
    process_showing(&["e3"], connections, pid, act)
}

/// As [`process_for`], its window reading as these `elements`.
fn process_showing(
    elements: &[&str],
    connections: usize,
    pid: Option<u32>,
    mut act: impl FnMut() -> Reply + Send + 'static,
) -> (ScriptedAgent, Shared<Vec<(String, Value)>>) {
    let heard = Shared::default();
    let log: Shared<Vec<(String, Value)>> = Arc::clone(&heard);
    let window = tree_of(elements);
    let agent = process_by(connections, pid, move |name, params| match name {
        "window.snapshot" => Reply::Result(window.clone()),
        "session.holds" => Reply::Result(json!({ "windows": [], "app_subscriptions": [] })),
        _ => {
            log.lock().push((name.to_owned(), params.clone()));
            act()
        }
    });
    (agent, heard)
}

/// The tree of a window that holds these `elements` alone.
fn tree_of(elements: &[&str]) -> Value {
    let roots: Vec<Value> = elements
        .iter()
        .map(|id| json!({ "id": id, "role": "button", "native_role": "button" }))
        .collect();
    json!({ "count": roots.len(), "roots": roots, "truncated": false })
}

/// An app of one window that is process `pid`, serves this many connections and answers a request by
/// `script`.
fn process_by(
    connections: usize,
    pid: Option<u32>,
    mut script: impl FnMut(&str, &Value) -> Reply + Send + 'static,
) -> ScriptedAgent {
    let mut app = AppDescription::new("app", "test");
    app.pid = pid;
    let mut capabilities = Capabilities::default();
    capabilities.methods = METHODS.iter().map(|row| row.name.to_owned()).collect();
    ScriptedAgent::start_for(
        connections,
        app,
        capabilities,
        Box::new(move |name, params| match name {
            "window.list" => Reply::Result(json!({ "windows": ["w1"] })),
            _ => script(name, params),
        }),
    )
    .expect("the stand-in binds its endpoint")
}

/// A handle read from one process of the app never reaches the next, whichever connection finds
/// out that the app was replaced: here the one that acts, opened only after it. A window reads
/// again under its old name, and what was read from the new process is good there.
#[test]
fn a_handle_of_a_replaced_app_is_not_sent_to_the_new_one() {
    let (first, _) = process(Some(1), tapped);
    let (second, acts) = process(Some(2), tapped);
    let (third, _) = process(Some(2), tapped);
    let mut client = Client::start(Grant::default(), vec![first, second, third]);
    client.call("window_snapshot", json!({}));

    let tap = |element: &str| json!({ "target": { "element": element } });
    let result = client.call("element_tap", tap("w1/e3"));
    assert_eq!(result["structuredContent"]["code"], "stale", "{result}");
    assert_eq!(result["structuredContent"]["handle"], "w1/e3");
    let said = result["content"][0]["text"].as_str().expect("a text block");
    assert!(said.contains("replaced"), "{said}");
    let error = client.refused("element_tap", tap("e3"));
    assert_eq!(error["code"], "stale", "in the only window too: {error}");
    let error = client.refused(
        "window_snapshot",
        json!({ "window": "w1", "query": { "root": "e3" } }),
    );
    assert_eq!(error["code"], "stale", "a part of it does not: {error}");
    assert!(acts.lock().is_empty(), "nothing was sent");

    let result = client.call("window_snapshot", json!({ "window": "w1" }));
    assert_eq!(result["isError"], false, "a window reads again: {result}");
    for element in ["w1/e3", "e3"] {
        let result = client.call("element_tap", tap(element));
        assert_eq!(result["isError"], false, "{result}");
    }
    let error = client.refused("element_tap", tap("w1/e4"));
    assert_eq!(error["code"], "stale", "not read from the new app: {error}");
    assert_eq!(acts.lock().len(), 2);
}

/// A handle a call names is good by what its client had been sent when it asked: one sent beside the
/// read that finds the new app was read from the one before, and so was one sent after a read whose
/// answer the client gave up.
#[test]
fn an_answer_the_client_had_not_seen_makes_no_handle_good() {
    for is_cancelled in [false, true] {
        let (called, calls) = mpsc::channel();
        let (let_go, waits) = mpsc::channel::<()>();
        let new_app = process_by(1, Some(2), move |name, _| {
            assert_eq!(name, "window.snapshot");
            let _ = called.send(());
            let _ = waits.recv_timeout(LIMIT);
            Reply::Result(tree_of(&["e3"]))
        });
        let (first, _) = process(Some(1), tapped);
        let (third, acts) = process(Some(2), tapped);
        let mut client = Client::start(Grant::default(), vec![first, new_app, third]);
        let tap = json!({ "target": { "element": "w1/e3" } });
        client.call("element_tap", tap.clone());

        let call = |tool: &str, arguments: Value| json!({ "name": tool, "arguments": arguments });
        let read = client.send(
            "tools/call",
            &call("window_snapshot", json!({ "window": "w1" })),
        );
        calls.recv_timeout(LIMIT).expect("the read is made");
        let result = if is_cancelled {
            client.write(json!({
                "jsonrpc": "2.0",
                "method": "notifications/cancelled",
                "params": { "requestId": read },
            }));
            // Answered after the cancellation was read.
            client.request("ping", &json!({}));
            let_go.send(()).expect("the app waits");
            client.call("element_tap", tap.clone())
        } else {
            let act = client.send("tools/call", &call("element_tap", tap.clone()));
            // Answered after the act was read.
            client.request("ping", &json!({}));
            let_go.send(()).expect("the app waits");
            assert_eq!(client.answer()["id"], read);
            let mut answer = client.answer();
            assert_eq!(answer["id"], act);
            answer["result"].take()
        };
        assert_eq!(result["structuredContent"]["code"], "stale", "{result}");
        assert!(acts.lock().is_empty(), "nothing was sent");

        // The client was told by now; it was sent the element in one case of the two.
        let result = client.call("element_tap", tap);
        assert_eq!(result["isError"], is_cancelled, "{result}");
        assert_eq!(acts.lock().len(), usize::from(!is_cancelled));
    }
}

/// An element that was cut from an answer was not read.
#[test]
fn an_element_cut_from_an_answer_was_not_read() {
    let (first, _) = process(Some(1), tapped);
    let second = process_by(1, Some(2), |_, _| {
        let button =
            |n: u32| json!({ "id": format!("e{n}"), "role": "button", "native_role": "button" });
        let children: Vec<Value> = (3..90).map(button).collect();
        Reply::Result(json!({
            "count": 88,
            "truncated": false,
            "roots": [{
                "id": "e2", "role": "window", "native_role": "window", "children": children,
            }],
        }))
    });
    let (third, acts) = process(Some(2), tapped);
    let mut client = Client::start(Grant::default(), vec![first, second, third]);
    let tap = |element: &str| json!({ "target": { "element": element } });
    client.call("element_tap", tap("w1/e3"));
    let result = client.call(
        "window_snapshot",
        json!({ "window": "w1", "max_tokens": 100 }),
    );
    let said = text_of(&result);
    assert!(said.contains("[ref=e3]"), "{said}");
    assert!(!said.contains("e89"), "{said}");
    let error = client.refused("element_tap", tap("w1/e89"));
    assert_eq!(error["code"], "stale", "{error}");
    let result = client.call("element_tap", tap("w1/e3"));
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(acts.lock().len(), 1);
}

/// A connection that finds another process closes the one beside it: that one goes on answering
/// for the app before, and a handle it gave would be sent to the new app as its own.
#[test]
fn both_connections_are_to_one_app() {
    let (first, _) = process(Some(1), tapped);
    let (second, _) = process(Some(2), tapped);
    let (third, _) = process(Some(2), tapped);
    let mut client = Client::start(Grant::default(), vec![first, second, third]);
    client.call("window_snapshot", json!({}));
    let locate = json!({ "target": { "locator": { "identifier": "go" } } });
    let result = client.call("element_tap", locate);
    assert_eq!(result["_meta"]["dev.flui/connection"], "replaced");

    let first = client.agents.lock().remove(0);
    first.join(LIMIT).expect("the app before is let go");
    client.agents.lock().insert(0, process(None, tapped).0);
    let result = client.call("window_snapshot", json!({ "window": "w1" }));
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
    let breaks = |pid| process(Some(pid), || Reply::Close).0;
    let answers = |pid| process(Some(pid), tapped).0;
    let mut client = Client::start(
        Grant::default(),
        vec![breaks(1), breaks(1), answers(2), answers(2)],
    );
    client.call("window_snapshot", json!({}));
    let tap = json!({ "target": { "locator": { "identifier": "go" } } });
    assert_eq!(client.refused("element_tap", tap.clone())["code"], "gone");
    // Both connections broke by now; the read goes again to the new app.
    let result = client.call("window_log", json!({}));
    let said = result["content"][0]["text"].as_str().expect("a text block");
    assert!(said.contains("was replaced since"), "{said}");
    let result = client.call("element_tap", tap);
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(result["_meta"], Value::Null, "{result}");
}

/// The elements a refusal offers a model to choose from were read from the app that refused.
#[test]
fn an_element_a_refusal_names_can_be_acted_on() {
    let mut is_first = true;
    let (second, acts) = process(Some(2), move || {
        if !std::mem::take(&mut is_first) {
            return tapped();
        }
        let mut error = ErrorObject::new(ErrorCode::Ambiguous, "two match");
        error.candidates = vec![
            "- button \"Save [ref=e9]\" [ref=e7] [actions=invoke]".into(),
            "- button \"Save\" [ref=e8]".into(),
        ];
        Reply::Error(error)
    });
    let mut client = Client::start(Grant::default(), vec![process(Some(1), tapped).0, second]);
    client.call("window_snapshot", json!({}));
    let error = client.refused(
        "element_tap",
        json!({ "target": { "locator": { "name": { "match": "exact", "text": "Save" } } } }),
    );
    assert_eq!(error["code"], "ambiguous", "{error}");
    let tap = |element: &str| json!({ "target": { "element": element } });
    for element in ["e7", "w1/e8"] {
        let result = client.call("element_tap", tap(element));
        assert_eq!(result["isError"], false, "{element}: {result}");
    }
    let error = client.refused("element_tap", tap("e9"));
    assert_eq!(error["code"], "stale", "a name is no handle: {error}");
    assert_eq!(acts.lock().len(), 3);
}

/// The seat of the app's driver may still be held by another client, the server's own last
/// conversation perhaps: a call that acts waits for it.
#[test]
fn a_seat_that_is_taken_is_waited_for() {
    let taken = || {
        let mut refusal = ErrorObject::new(ErrorCode::NotDriver, "another client drives the app");
        refusal.retry = Retry::Soon;
        ScriptedAgent::start_refusing(refusal).expect("the stand-in binds its endpoint")
    };
    let mut client = Client::start(
        Grant::default(),
        vec![taken(), taken(), app(|_, _| tapped())],
    );
    let result = client.call("element_tap", json!({ "target": { "element": "w1/e3" } }));
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(client.role(2), Some(ClientRole::Driver));
}

/// The new app's window takes an act that names it alone once it answered a read by that name,
/// and everything the read gave is good.
#[test]
fn a_window_read_again_is_the_new_apps() {
    let app = |pid| process_showing(&["e3", "e4"], 1, Some(pid), tapped).0;
    let mut client = Client::start(Grant::default(), vec![app(1), app(2), app(2)]);
    client.call("window_snapshot", json!({}));
    let press = json!({ "window": "w1", "keys": ["Enter"] });
    let error = client.refused("element_press_keys", press.clone());
    assert_eq!(error["code"], "stale", "{error}");
    assert_eq!(error["handle"], "w1", "{error}");

    client.call("window_snapshot", json!({ "window": "w1" }));
    let result = client.call("element_press_keys", press);
    assert_eq!(result["isError"], false, "{result}");
    for element in ["w1/e3", "w1/e4"] {
        let result = client.call("element_tap", json!({ "target": { "element": element } }));
        assert_eq!(result["isError"], false, "{element}: {result}");
    }
}

/// An app that is only starting does not answer yet, so it is asked for again; an app that never
/// answered had nothing to lose.
#[test]
fn an_app_that_does_not_answer_yet_is_asked_for_again() {
    let gone = || process_for(0, None, tapped).0;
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
    let gone = process_for(0, None, tapped).0;
    let mut client = Client::start_on_one(gone);
    let error = client.refused("window_log", json!({}));
    assert_eq!(error["code"], "gone", "{error}");
    assert_eq!(error["kind"], "process", "{error}");
    assert_eq!(error["retry"], "when_appears", "{error}");
    let said = error["message"].as_str().expect("a message");
    assert!(said.contains("flui run --agent"), "{said}");
}

/// A connection that broke to an app that lives on loses what it held and nothing else: the same
/// process gives a handle the same meaning, so the call that names one goes, and the result says
/// so.
#[test]
fn a_handle_outlives_a_connection_to_the_same_app() {
    let (first, _) = process(Some(1), || Reply::Close);
    let (second, acts) = process(Some(1), tapped);
    let mut client = Client::start(Grant::default(), vec![first, second]);
    let error = client.refused(
        "element_tap",
        json!({ "target": { "locator": { "identifier": "go" } } }),
    );
    assert_eq!(error["code"], "gone", "{error}");
    let result = client.call("element_tap", json!({ "target": { "element": "w1/e3" } }));
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(result["_meta"]["dev.flui/connection"], "replaced");
    let said = result["content"][0]["text"].as_str().expect("a text block");
    assert!(said.contains("still good"), "{said}");
    assert_eq!(acts.lock().len(), 1);
}

/// A page names no process id. What was read on one connection is good on the one opened beside
/// it, since a page that goes ends them both.
#[test]
fn an_app_that_names_no_process_is_the_same_beside_an_open_connection() {
    let (page, acts) = process_for(2, None, tapped);
    let mut client = Client::start_on_one(page);
    client.call("window_snapshot", json!({}));
    let result = client.call("element_tap", json!({ "target": { "element": "w1/e3" } }));
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(result["_meta"], Value::Null, "nothing was lost: {result}");
    assert_eq!(acts.lock().len(), 1);
}

/// A page that reloaded is another at the same address: the connection it was read on went with
/// it.
#[test]
fn an_app_that_names_no_process_is_another_once_its_connection_broke() {
    let mut reads = 0;
    let (page, acts) = process_for(2, None, move || {
        reads += 1;
        if reads == 1 { Reply::Close } else { tapped() }
    });
    let mut client = Client::start_on_one(page);
    let tap = json!({ "target": { "element": "w1/e3" } });
    assert_eq!(client.refused("element_tap", tap.clone())["code"], "gone");
    assert_eq!(client.refused("element_tap", tap)["code"], "stale");
    assert_eq!(acts.lock().len(), 1, "the second was not sent");
}

/// An app that names no process cannot be told from one at another address, so it is taken for a
/// new one.
#[test]
fn an_app_that_names_no_process_is_taken_for_another() {
    let (first, _) = process(None, tapped);
    let (second, acts) = process(None, tapped);
    let mut client = Client::start(Grant::default(), vec![first, second]);
    client.call("window_snapshot", json!({}));
    let error = client.refused("element_tap", json!({ "target": { "element": "w1/e3" } }));
    assert_eq!(error["code"], "stale", "{error}");
    assert!(acts.lock().is_empty());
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
    let tap = json!({ "target": { "element": "w1/e3" } });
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
    client.call("element_tap", json!({ "target": { "element": "w1/e3" } }));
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
    client.call("element_tap", json!({ "target": { "element": "w1/e3" } }));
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
                    "recordings": [], "subscriptions": [], "build_status": false,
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
    let tap = json!({ "target": { "element": "w1/e3" } });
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
            "subscriptions": [], "build_status": false,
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
        "subscriptions": [2], "build_status": true,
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
    client.call("element_tap", json!({ "target": { "element": "w1/e3" } }));
    let result = client.call("session_holds", json!({}));
    let mut both = driven;
    both["recordings"] = json!([4, 6]);
    assert_eq!(
        result["structuredContent"],
        json!({ "windows": [both, recorded("w2", 5)], "app_subscriptions": [7, 8] })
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
    let control = said(Grant {
        tiers: vec![Tier::Control],
        ..Grant::default()
    });
    for tool in ["`app_reload`", "`app_process`", "`app_trail`"] {
        assert!(control.contains(tool), "{tool}: {control}");
    }
    let reading = said(Grant {
        read_only: true,
        ..Grant::default()
    });
    assert!(!reading.contains("element_tap"), "{reading}");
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

/// A request cancelled while it is made is not answered, and one cancelled before its turn is
/// never made.
#[test]
fn a_cancelled_request_is_not_answered() {
    let (called, calls) = mpsc::channel();
    let (let_go, waits) = mpsc::channel::<()>();
    let mut is_first = true;
    let (agent, heard) = recorded(move |_, _| {
        if std::mem::take(&mut is_first) {
            let _ = called.send(());
            let _ = waits.recv_timeout(LIMIT);
        }
        read()
    });
    let mut client = Client::start(Grant::default(), vec![agent]);
    let log = |since: u64| json!({ "name": "window_log", "arguments": { "since": since } });
    let first = client.send("tools/call", &log(1));
    calls.recv_timeout(LIMIT).expect("the first call is made");
    let second = client.send("tools/call", &log(2));
    for id in [first, second] {
        client.write(json!({
            "jsonrpc": "2.0",
            "method": "notifications/cancelled",
            "params": { "requestId": id, "reason": "the person moved on" },
        }));
    }
    // Past the server's reader, so what was cancelled is known when the first call ends.
    client.request("ping", &json!({}));
    let_go.send(()).expect("the app waits");
    let third = client.send("tools/call", &log(3));
    let answer = client.answer();
    assert_eq!(answer["id"], third, "only the third is answered: {answer}");
    let heard = heard.lock();
    let sinces: Vec<&Value> = heard.iter().map(|(_, params)| &params["since"]).collect();
    assert_eq!(sinces, [&json!(1), &json!(3)], "the second was never made");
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
    client.write(json!({
        "jsonrpc": "2.0",
        "method": "notifications/cancelled",
        "params": { "requestId": id },
    }));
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
        fn app(&mut self) -> Result<App, Box<ErrorObject>> {
            panic!("the host broke")
        }
        fn run(&mut self, _: &str, _: Value) -> Result<Value, Box<ErrorObject>> {
            panic!("the host broke")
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
    });
    let server = thread::spawn(move || serve(input, io::sink(), &Grant::default(), Panics));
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
