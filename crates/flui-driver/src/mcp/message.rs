//! JSON-RPC as MCP's stdio transport writes it: one message a line, in the revision each request
//! names or the one a handshake chose.

use std::io::{self, BufRead, Read as _};

use serde_json::{Value, json};

/// The revision whose requests each name it, with the client's capabilities, in their `_meta`.
pub(super) const PER_REQUEST: &str = "2026-07-28";

/// The revisions an `initialize` request chooses between, newest first. 2025-03-26 is not among
/// them: it alone has a client send several messages as one array.
pub(super) const HANDSHAKE: [&str; 3] = ["2025-11-25", "2025-06-18", "2024-11-05"];

/// The longest message read: a call's parameters are a model's words.
const MAX_MESSAGE: u64 = 4 << 20;

const PROTOCOL_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const CLIENT_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const SERVER_INFO: &str = "io.modelcontextprotocol/serverInfo";

/// JSON-RPC's codes, and MCP's for a revision the server does not speak.
pub(super) mod code {
    pub(in crate::mcp) const PARSE: i32 = -32700;
    pub(in crate::mcp) const INVALID_REQUEST: i32 = -32600;
    pub(in crate::mcp) const NO_METHOD: i32 = -32601;
    pub(in crate::mcp) const INVALID_PARAMS: i32 = -32602;
    pub(in crate::mcp) const UNSUPPORTED_VERSION: i32 = -32022;
}

/// What a client sent on one line.
#[derive(Debug)]
pub(super) enum Message {
    Request(Request),
    /// A client stopped waiting for the request of this id.
    Cancelled(Value),
    /// What is no message, with what to answer it: the id it names, `null` for none.
    Malformed(Value, Refusal),
}

#[derive(Debug)]
pub(super) struct Request {
    pub(super) id: Value,
    pub(super) method: String,
    pub(super) params: Value,
}

/// A JSON-RPC error.
#[derive(Debug)]
pub(super) struct Refusal {
    pub(super) code: i32,
    pub(super) message: String,
    pub(super) data: Option<Value>,
}

impl Refusal {
    pub(super) fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }
}

/// How the client of a request speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Era {
    /// It opened with `initialize`, or says nothing of a revision.
    Handshake,
    /// Each request says its revision.
    PerRequest,
}

impl Request {
    /// The era the request is served in.
    ///
    /// # Errors
    ///
    /// When it names a revision the server serves only after a handshake, or none it knows, and
    /// when it leaves out what the revision asks of every request.
    pub(super) fn era(&self) -> Result<Era, Refusal> {
        let meta = &self.params["_meta"];
        let Some(version) = meta.get(PROTOCOL_VERSION) else {
            return if self.method == "server/discover" {
                Err(Refusal::new(
                    code::INVALID_PARAMS,
                    format!("`_meta` names no `{PROTOCOL_VERSION}`"),
                ))
            } else {
                Ok(Era::Handshake)
            };
        };
        if version != PER_REQUEST {
            let mut refusal =
                Refusal::new(code::UNSUPPORTED_VERSION, "Unsupported protocol version");
            refusal.data = Some(json!({ "supported": supported(), "requested": version }));
            return Err(refusal);
        }
        if !meta[CLIENT_CAPABILITIES].is_object() {
            return Err(Refusal::new(
                code::INVALID_PARAMS,
                format!("`_meta` names no `{CLIENT_CAPABILITIES}`"),
            ));
        }
        Ok(Era::PerRequest)
    }
}

impl Request {
    /// The name its client gives to what it wants to be told of the request while it is not answered.
    pub(super) fn progress_token(&self) -> Option<&Value> {
        let token = &self.params["_meta"]["progressToken"];
        (token.is_string() || token.is_number()).then_some(token)
    }
}

/// The revision that serves a handshake asking for `wanted`: that one, or else the newest before
/// it, which its client knows as well. The newest of all for a client older than each.
pub(super) fn handshake(wanted: Option<&str>) -> &'static str {
    HANDSHAKE
        .into_iter()
        .find(|version| wanted.is_some_and(|wanted| *version <= wanted))
        .unwrap_or(HANDSHAKE[0])
}

/// Every revision the server speaks, newest first.
pub(super) fn supported() -> Vec<&'static str> {
    std::iter::once(PER_REQUEST).chain(HANDSHAKE).collect()
}

/// The server's name and version.
pub(super) fn server_info() -> Value {
    json!({ "name": "flui", "version": env!("CARGO_PKG_VERSION") })
}

/// The line that answers request `id`.
pub(super) fn answer(id: &Value, era: Era, outcome: Result<Value, Refusal>) -> Value {
    match outcome {
        Ok(mut result) => {
            if era == Era::PerRequest {
                result["resultType"] = json!("complete");
                result["_meta"][SERVER_INFO] = server_info();
            }
            json!({ "jsonrpc": "2.0", "id": id, "result": result })
        }
        Err(refusal) => refuse(id, refusal),
    }
}

/// The line that refuses request `id`, `null` for one that could not be read.
pub(super) fn refuse(id: &Value, refusal: Refusal) -> Value {
    let mut error = json!({ "code": refusal.code, "message": refusal.message });
    if let Some(data) = refusal.data {
        error["data"] = data;
    }
    json!({ "jsonrpc": "2.0", "id": id, "error": error })
}

/// The line that tells of a request, by the `token` its client gave it, that it goes on after so many
/// `seconds`, and what is done.
pub(super) fn progress(token: &Value, seconds: u64, words: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": "notifications/progress",
        "params": { "progressToken": token, "progress": seconds, "message": words },
    })
}

/// The next message of `input`; `None` once it ended. A notification the server has no use for,
/// a response to a request it never sends, and an empty line are passed over.
pub(super) fn next(input: &mut impl BufRead) -> io::Result<Option<Message>> {
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = input
            .by_ref()
            .take(MAX_MESSAGE + 1)
            .read_until(b'\n', &mut line)?;
        if read == 0 {
            return Ok(None);
        }
        if line.last() != Some(&b'\n') && read as u64 > MAX_MESSAGE {
            input.skip_until(b'\n')?;
            return Ok(Some(Message::Malformed(
                Value::Null,
                Refusal::new(
                    code::INVALID_REQUEST,
                    format!("a message is at most {MAX_MESSAGE} bytes"),
                ),
            )));
        }
        if line.trim_ascii().is_empty() {
            continue;
        }
        if let Some(message) = parse(&line) {
            return Ok(Some(message));
        }
    }
}

fn parse(line: &[u8]) -> Option<Message> {
    let mut message = match serde_json::from_slice::<Value>(line) {
        Ok(message) if message.is_object() => message,
        Ok(_) => {
            return Some(Message::Malformed(
                Value::Null,
                Refusal::new(code::INVALID_REQUEST, "a message is one JSON object"),
            ));
        }
        Err(error) => {
            return Some(Message::Malformed(
                Value::Null,
                Refusal::new(code::PARSE, format!("parse error: {error}")),
            ));
        }
    };
    let id = message["id"].take();
    let Some(method) = message["method"].as_str().map(str::to_owned) else {
        // A response, to a request this server never sends, has a result or an error.
        let is_response = message.get("result").is_some() || message.get("error").is_some();
        return (!id.is_null() && !is_response).then(|| {
            Message::Malformed(
                id,
                Refusal::new(code::INVALID_REQUEST, "a request names its `method`"),
            )
        });
    };
    let params = message["params"].take();
    if !id.is_null() {
        return Some(Message::Request(Request { id, method, params }));
    }
    let cancelled = method == "notifications/cancelled" && !params["requestId"].is_null();
    cancelled.then(|| Message::Cancelled(params["requestId"].clone()))
}
