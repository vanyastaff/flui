//! App Store Connect as the tests of the upload meet it: its answers, and
//! those of its storage, given from a list.

use std::collections::VecDeque;
use std::path::Path;
use std::time::{Duration, SystemTime};

use serde_json::json;

use super::archive::{self, Archive};
use super::connect::{Answer, Body, Connect, Request, Wire};
use super::key::{self, ApiKey};

/// What one request is met with.
pub(crate) enum Reply {
    Told(u16, serde_json::Value),
    Lost(&'static str),
}

/// App Store Connect and its storage, answering from a list.
pub(crate) struct Script {
    answers: VecDeque<Reply>,
    pub(crate) asked: Vec<(Request, Vec<u8>)>,
    pub(crate) waited: Vec<u64>,
}

impl Wire for &mut Script {
    fn send(&mut self, request: &Request, body: Body<'_>) -> Result<Answer, String> {
        let mut held = Vec::new();
        match body {
            Body::Empty => {}
            Body::Json(bytes) => held.extend_from_slice(bytes),
            Body::Part { bytes, length } => {
                bytes.read_to_end(&mut held).expect("the part");
                assert_eq!(held.len() as u64, length);
            }
        }
        self.asked.push((request.clone(), held));
        match self.answers.pop_front().expect("no more questions") {
            Reply::Told(status, body) => Ok(Answer {
                status,
                body: body.to_string().into_bytes(),
            }),
            Reply::Lost(reason) => Err(reason.to_owned()),
        }
    }

    fn pause(&mut self, wait: Duration) {
        self.waited.push(wait.as_secs());
    }

    fn now(&self) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_hours(500_000)
    }
}

/// A store that meets its requests with `answers`, in their order.
pub(crate) fn script(answers: impl IntoIterator<Item = Reply>) -> Script {
    Script {
        answers: answers.into_iter().collect(),
        asked: Vec::new(),
        waited: Vec::new(),
    }
}

/// The account of a key made in `dir`, spoken to through `script`.
pub(crate) fn connect<'a>(dir: &Path, script: &'a mut Script) -> Connect<&'a mut Script> {
    let (settings, _) = key::sample(dir, None);
    Connect::new(ApiKey::read(&settings, dir).expect("the key"), script)
}

/// An archive of `com.example.notes` 1.2.0 (12), written in `dir`.
pub(crate) fn notes(dir: &Path) -> Archive {
    let path = dir.join("Notes.ipa");
    archive::sample(&path, &archive::UPLOADABLE);
    Archive::read(&path).expect("an archive")
}

/// The search for the application: another whose identifier starts the same,
/// then the one asked for.
pub(crate) fn found() -> Reply {
    Reply::Told(
        200,
        json!({ "data": [
            { "id": "1", "attributes": { "bundleId": "com.example.notes.beta" } },
            { "id": "2", "attributes": { "bundleId": "com.example.notes" } },
        ]}),
    )
}

/// The build upload opened.
pub(crate) fn announced() -> Reply {
    Reply::Told(201, json!({ "data": { "id": "build-7" } }))
}

/// The archive cut at `cut`, its parts named out of order.
pub(crate) fn cut(size: u64, cut: u64) -> Reply {
    let part = |offset: u64, length: u64| {
        json!({
            "method": "PUT",
            "url": format!("https://storage.example/{offset}"),
            "offset": offset,
            "length": length,
            "requestHeaders": [
                { "name": "Content-Type", "value": "application/octet-stream" },
                { "name": "Content-Length", "value": "1" },
            ],
        })
    };
    Reply::Told(
        201,
        json!({ "data": { "id": "file-9", "attributes": {
            "uploadOperations": [part(cut, size - cut), part(0, cut)],
        }}}),
    )
}
