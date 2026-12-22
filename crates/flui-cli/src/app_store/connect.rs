//! The App Store Connect API's build uploads (4.1 and later): a build is
//! announced, its file cut into the parts App Store Connect names, each part
//! put where it says, and the file declared whole; App Store Connect then
//! reads the archive and says whether it takes it.

use std::fs::File;
use std::io::{Read, Seek as _, SeekFrom};
use std::time::{Duration, SystemTime};

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::json;

use super::Error;
use super::archive::Archive;
use super::key::ApiKey;

/// Where the API is served.
const API: &str = "https://api.appstoreconnect.apple.com";

/// The most bytes read of one answer. A build upload's is a few kilobytes,
/// and that of a file of a hundred parts under a hundred.
const MAX_ANSWER: u64 = 4 * 1024 * 1024;

/// The budget of one question to the API.
const QUESTION_DEADLINE: Duration = Duration::from_mins(1);

/// The budget of one part of the archive: App Store Connect cuts parts of some
/// tens of megabytes.
const PART_DEADLINE: Duration = Duration::from_mins(15);

/// How many times one request is sent when the network or Apple's servers
/// fail.
const ATTEMPTS: u32 = 4;

/// The wait before the second attempt; it doubles before each later one.
const FIRST_RETRY: Duration = Duration::from_secs(2);

/// The wait before App Store Connect is first asked for its verdict, and the
/// longest between two later questions.
const FIRST_LOOK: Duration = Duration::from_secs(10);
const LONGEST_LOOK: Duration = Duration::from_mins(1);

/// One HTTP request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Request {
    pub(crate) method: String,
    pub(crate) url: String,
    pub(crate) headers: Vec<(String, String)>,
}

/// What a request carries.
pub(crate) enum Body<'a> {
    Empty,
    Json(&'a [u8]),
    /// `length` bytes of the archive.
    Part {
        bytes: &'a mut dyn Read,
        length: u64,
    },
}

/// An answer of any status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Answer {
    pub(crate) status: u16,
    pub(crate) body: Vec<u8>,
}

/// The network and the clock, which a test stands in for.
pub(crate) trait Wire {
    /// Send `request`: the answer, or why there is none.
    fn send(&mut self, request: &Request, body: Body<'_>) -> Result<Answer, String>;

    /// Wait before asking again.
    fn pause(&mut self, wait: Duration);

    /// The time a token is issued at.
    fn now(&self) -> SystemTime;
}

/// The real network.
pub(crate) struct Https {
    questions: ureq::Agent,
    parts: ureq::Agent,
}

impl Https {
    pub(crate) fn new() -> Self {
        Self {
            questions: crate::https::agent(QUESTION_DEADLINE),
            parts: crate::https::agent(PART_DEADLINE),
        }
    }
}

impl Wire for Https {
    fn send(&mut self, request: &Request, body: Body<'_>) -> Result<Answer, String> {
        let mut head = ureq::http::Request::builder()
            .method(request.method.as_str())
            .uri(&request.url);
        for (name, value) in &request.headers {
            head = head.header(name, value);
        }
        let malformed = |error: ureq::http::Error| format!("the request is malformed: {error}");
        let answered = match body {
            Body::Empty => self.questions.run(head.body(()).map_err(malformed)?),
            Body::Json(bytes) => self.questions.run(
                head.header(ureq::http::header::CONTENT_TYPE, "application/json")
                    .body(bytes)
                    .map_err(malformed)?,
            ),
            // The length is stated: the storage takes no chunked body.
            Body::Part { bytes, length } => self.parts.run(
                head.header(ureq::http::header::CONTENT_LENGTH, length)
                    .body(ureq::SendBody::from_reader(&mut { bytes }))
                    .map_err(malformed)?,
            ),
        };
        let mut response = answered.map_err(|error| error.to_string())?;
        let body = response
            .body_mut()
            .with_config()
            .limit(MAX_ANSWER)
            .read_to_vec()
            .map_err(|error| error.to_string())?;
        Ok(Answer {
            status: response.status().as_u16(),
            body,
        })
    }

    fn pause(&mut self, wait: Duration) {
        std::thread::sleep(wait);
    }

    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
}

/// The identifier App Store Connect gives a build upload.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(transparent)]
pub(crate) struct UploadId(String);

impl std::fmt::Display for UploadId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// What App Store Connect said of a build it read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// It took the build, with these remarks.
    Taken { remarks: Vec<String> },
    /// It had not finished when the caller stopped waiting.
    StillReading,
}

#[derive(Deserialize)]
struct Document<T> {
    data: T,
}

#[derive(Deserialize)]
struct Resource<T> {
    id: String,
    #[serde(default = "Option::default")]
    attributes: Option<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApplicationFacts {
    bundle_id: String,
}

#[derive(Deserialize)]
struct Nothing {}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileFacts {
    #[serde(default)]
    upload_operations: Vec<Operation>,
}

/// Where one part of the file goes.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Operation {
    method: String,
    url: String,
    offset: u64,
    length: u64,
    #[serde(default)]
    request_headers: Vec<Header>,
}

#[derive(Deserialize)]
struct Header {
    name: String,
    value: String,
}

#[derive(Deserialize)]
struct UploadFacts {
    #[serde(default)]
    state: Option<State>,
}

#[derive(Deserialize)]
struct State {
    #[serde(rename = "state")]
    stage: String,
    #[serde(default)]
    errors: Vec<Detail>,
    #[serde(default)]
    warnings: Vec<Detail>,
}

#[derive(Deserialize)]
struct Detail {
    #[serde(default)]
    code: String,
    #[serde(default)]
    description: String,
}

impl Detail {
    fn told(details: &[Self]) -> Vec<String> {
        details
            .iter()
            .map(|detail| format!("{} ({})", detail.description, detail.code))
            .collect()
    }
}

#[derive(Deserialize)]
struct Refusals {
    errors: Vec<Refusal>,
}

#[derive(Deserialize)]
struct Refusal {
    code: String,
    detail: String,
}

/// An account of App Store Connect, spoken to with its API key.
pub(crate) struct Connect<W> {
    key: ApiKey,
    wire: W,
}

impl<W: Wire> Connect<W> {
    pub(crate) fn new(key: ApiKey, wire: W) -> Self {
        Self { key, wire }
    }

    /// Hand `archive` to App Store Connect, telling `sent` the bytes of it that
    /// are there after each part.
    ///
    /// # Errors
    ///
    /// The account has no such application, App Store Connect refuses the
    /// build (one of its number is there already), the archive cannot be read,
    /// or a request fails [`ATTEMPTS`] times.
    pub(crate) fn upload(
        &mut self,
        archive: &Archive,
        sent: &mut dyn FnMut(u64),
    ) -> Result<UploadId, Error> {
        let application = self.application(&archive.bundle_id)?;
        let upload: Resource<Nothing> = self.ask(
            "the build",
            "POST",
            "/v1/buildUploads",
            Some(&json!({ "data": {
                "type": "buildUploads",
                "attributes": {
                    "cfBundleShortVersionString": archive.version,
                    "cfBundleVersion": archive.build,
                    "platform": "IOS",
                },
                "relationships": {
                    "app": { "data": { "type": "apps", "id": application } },
                },
            }})),
        )?;
        let file: Resource<FileFacts> = self.ask(
            "the archive",
            "POST",
            "/v1/buildUploadFiles",
            Some(&json!({ "data": {
                "type": "buildUploadFiles",
                "attributes": {
                    "assetType": "ASSET",
                    "fileName": archive
                        .path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned()),
                    "fileSize": archive.size,
                    "uti": "com.apple.ipa",
                },
                "relationships": {
                    "buildUpload": { "data": { "type": "buildUploads", "id": upload.id } },
                },
            }})),
        )?;
        let parts = file
            .attributes
            .map_or_default(|facts| facts.upload_operations);
        self.send_parts(archive, parts, sent)?;
        let _: Resource<Nothing> = self.ask(
            "the end of the archive",
            "PATCH",
            &format!("/v1/buildUploadFiles/{}", file.id),
            Some(&json!({ "data": {
                "type": "buildUploadFiles",
                "id": file.id,
                "attributes": { "uploaded": true },
            }})),
        )?;
        Ok(UploadId(upload.id))
    }

    /// Wait up to `limit` for App Store Connect to read the build `upload`
    /// handed it.
    ///
    /// # Errors
    ///
    /// [`Error::Refused`] with every reason it gives for not taking the build,
    /// or a question that fails [`ATTEMPTS`] times.
    pub(crate) fn verdict(&mut self, upload: &UploadId, limit: Duration) -> Result<Verdict, Error> {
        let mut waited = Duration::ZERO;
        let mut wait = FIRST_LOOK;
        while waited < limit {
            self.wire.pause(wait);
            waited += wait;
            wait = (wait * 2).min(LONGEST_LOOK);
            let build: Resource<UploadFacts> = self.ask(
                "the state of the build",
                "GET",
                &format!("/v1/buildUploads/{upload}"),
                None,
            )?;
            let Some(state) = build.attributes.and_then(|facts| facts.state) else {
                continue;
            };
            match state.stage.as_str() {
                "COMPLETE" => {
                    return Ok(Verdict::Taken {
                        remarks: Detail::told(&state.warnings),
                    });
                }
                "FAILED" => {
                    let reasons = Detail::told(&state.errors);
                    return Err(Error::Refused {
                        what: "the build",
                        reason: if reasons.is_empty() {
                            "it gave no reason".to_owned()
                        } else {
                            reasons.join("; ")
                        },
                    });
                }
                _ => {}
            }
        }
        Ok(Verdict::StillReading)
    }

    /// The account's application of `bundle_id`. The filter also finds
    /// applications whose identifier only contains it.
    fn application(&mut self, bundle_id: &str) -> Result<String, Error> {
        let what = "the search for the application";
        let plain = bundle_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-');
        if !plain {
            return Err(Error::Refused {
                what,
                reason: format!("`{bundle_id}` is no bundle identifier"),
            });
        }
        let found: Vec<Resource<ApplicationFacts>> = self.ask(
            what,
            "GET",
            &format!(
                "/v1/apps?filter%5BbundleId%5D={bundle_id}&fields%5Bapps%5D=bundleId&limit=200"
            ),
            None,
        )?;
        found
            .into_iter()
            .find(|application| {
                application
                    .attributes
                    .as_ref()
                    .is_some_and(|facts| facts.bundle_id == bundle_id)
            })
            .map(|application| application.id)
            .ok_or_else(|| Error::NoApplication {
                bundle_id: bundle_id.to_owned(),
            })
    }

    /// Put each part of `archive` where App Store Connect says, once they are
    /// seen to be the whole file.
    fn send_parts(
        &mut self,
        archive: &Archive,
        mut parts: Vec<Operation>,
        sent: &mut dyn FnMut(u64),
    ) -> Result<(), Error> {
        let what = "a part of the archive";
        let unreadable = |error: std::io::Error| Error::Archive {
            path: archive.path.clone(),
            reason: error.to_string(),
        };
        parts.sort_by_key(|part| part.offset);
        let covered = parts.iter().try_fold(0_u64, |end, part| {
            (part.offset == end && part.length > 0)
                .then(|| end.checked_add(part.length))
                .flatten()
        });
        if covered != Some(archive.size) {
            return Err(Error::NoAnswer {
                what,
                reason: format!(
                    "the parts it names are not the {} bytes of the archive",
                    archive.size
                ),
            });
        }
        let mut file = File::open(&archive.path).map_err(unreadable)?;
        for part in parts {
            let request = Request {
                method: part.method,
                url: part.url,
                headers: part
                    .request_headers
                    .into_iter()
                    .filter(|header| !header.name.eq_ignore_ascii_case("content-length"))
                    .map(|header| (header.name, header.value))
                    .collect(),
            };
            let answer = Self::persist(&mut self.wire, what, true, |wire| {
                file.seek(SeekFrom::Start(part.offset))
                    .map_err(|error| error.to_string())?;
                wire.send(
                    &request,
                    Body::Part {
                        bytes: &mut (&file).take(part.length),
                        length: part.length,
                    },
                )
            })?;
            if !(200..300).contains(&answer.status) {
                return Err(Error::Refused {
                    what,
                    reason: format!("its storage answered {}", answer.status),
                });
            }
            sent(part.offset + part.length);
        }
        Ok(())
    }

    /// Ask the API `what` and read the `data` of its answer.
    fn ask<T: DeserializeOwned>(
        &mut self,
        what: &'static str,
        method: &str,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<T, Error> {
        let bytes = body.map(|body| body.to_string().into_bytes());
        let key = &self.key;
        let answer = Self::persist(&mut self.wire, what, method != "POST", |wire| {
            let request = Request {
                method: method.to_owned(),
                url: format!("{API}{path}"),
                headers: vec![(
                    "Authorization".to_owned(),
                    format!("Bearer {}", key.token(wire.now())),
                )],
            };
            wire.send(&request, bytes.as_deref().map_or(Body::Empty, Body::Json))
        })?;
        if !(200..300).contains(&answer.status) {
            return Err(Error::Refused {
                what,
                reason: refusal(&answer),
            });
        }
        serde_json::from_slice::<Document<T>>(&answer.body)
            .map(|document| document.data)
            .map_err(|error| Error::NoAnswer {
                what,
                reason: format!("its answer says nothing: {error}"),
            })
    }

    /// Make `attempt` until something other than the network or Apple's
    /// servers answers it, [`ATTEMPTS`] times at most. A request that is not
    /// `repeatable` is made again only when it was turned away unread: one
    /// whose answer was lost may have been carried out.
    fn persist(
        wire: &mut W,
        what: &'static str,
        repeatable: bool,
        mut attempt: impl FnMut(&mut W) -> Result<Answer, String>,
    ) -> Result<Answer, Error> {
        let mut wait = FIRST_RETRY;
        let mut left = ATTEMPTS;
        loop {
            left -= 1;
            let (failure, unread) = match attempt(wire) {
                Ok(answer) if answer.status == 429 || answer.status >= 500 => {
                    (refusal(&answer), answer.status == 429)
                }
                Ok(answer) => return Ok(answer),
                Err(reason) => (reason, false),
            };
            if left == 0 || !(repeatable || unread) {
                return Err(Error::NoAnswer {
                    what,
                    reason: failure,
                });
            }
            crate::ui::debug(format!("{what}: {failure}; asking again"));
            wire.pause(wait);
            wait *= 2;
        }
    }
}

/// Why App Store Connect answered as `answer` does, in its words where it has
/// any.
fn refusal(answer: &Answer) -> String {
    let told = serde_json::from_slice::<Refusals>(&answer.body).map_or_default(|refusals| {
        refusals
            .errors
            .iter()
            .map(|refusal| format!("{} ({})", refusal.detail, refusal.code))
            .collect::<Vec<String>>()
            .join("; ")
    });
    match (answer.status, told.is_empty()) {
        // Its own words for this one do not name what a person wrote.
        (401, _) => "it does not know the key: check `key`, `key_id` and `issuer` of [app_store] \
                     in flui.toml"
            .to_owned(),
        (status, true) => format!("it answered {status}"),
        (_, false) => told,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_store::{archive, key};
    use std::collections::VecDeque;
    use std::path::Path;

    /// What one request is met with.
    enum Reply {
        Told(u16, serde_json::Value),
        Lost(&'static str),
    }

    /// App Store Connect and its storage, answering from a list.
    struct Script {
        answers: VecDeque<Reply>,
        asked: Vec<(Request, Vec<u8>)>,
        waited: Vec<u64>,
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

    fn script(answers: impl IntoIterator<Item = Reply>) -> Script {
        Script {
            answers: answers.into_iter().collect(),
            asked: Vec::new(),
            waited: Vec::new(),
        }
    }

    fn connect<'a>(dir: &Path, script: &'a mut Script) -> Connect<&'a mut Script> {
        let (settings, _) = key::sample(dir, None);
        Connect::new(ApiKey::read(&settings, dir).expect("the key"), script)
    }

    fn notes(dir: &Path) -> Archive {
        let path = dir.join("Notes.ipa");
        archive::sample(&path, &archive::UPLOADABLE);
        Archive::read(&path).expect("an archive")
    }

    fn found() -> Reply {
        Reply::Told(
            200,
            json!({ "data": [
                { "id": "1", "attributes": { "bundleId": "com.example.notes.beta" } },
                { "id": "2", "attributes": { "bundleId": "com.example.notes" } },
            ]}),
        )
    }

    fn announced() -> Reply {
        Reply::Told(201, json!({ "data": { "id": "build-7" } }))
    }

    /// The archive cut at `cut`, its parts named out of order.
    fn cut(size: u64, cut: u64) -> Reply {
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

    /// The whole exchange: the application by its exact identifier, the build
    /// by the archive's own numbers, every byte once and where it was asked
    /// for, the storage never shown the account's token, then the end.
    #[test]
    fn an_archive_reaches_the_build_app_store_connect_opened_for_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let archive = notes(dir.path());
        let ok = || Reply::Told(200, json!({}));
        let mut store = script([
            found(),
            announced(),
            cut(archive.size, 100),
            ok(),
            ok(),
            Reply::Told(200, json!({ "data": { "id": "file-9" } })),
        ]);
        let mut progress = Vec::new();
        let upload = connect(dir.path(), &mut store)
            .upload(&archive, &mut |sent| progress.push(sent))
            .expect("uploaded");
        assert_eq!(upload, UploadId("build-7".to_owned()));
        assert_eq!(progress, [100, archive.size]);
        assert_eq!(store.waited, Vec::<u64>::new());

        let lines: Vec<String> = store
            .asked
            .iter()
            .map(|(request, _)| format!("{} {}", request.method, request.url))
            .collect();
        assert_eq!(
            lines,
            [
                "GET https://api.appstoreconnect.apple.com/v1/apps?filter%5BbundleId%5D=com.example.notes&fields%5Bapps%5D=bundleId&limit=200",
                "POST https://api.appstoreconnect.apple.com/v1/buildUploads",
                "POST https://api.appstoreconnect.apple.com/v1/buildUploadFiles",
                "PUT https://storage.example/0",
                "PUT https://storage.example/100",
                "PATCH https://api.appstoreconnect.apple.com/v1/buildUploadFiles/file-9",
            ]
        );
        let body = |index: usize| -> serde_json::Value {
            serde_json::from_slice(&store.asked[index].1).expect("JSON")
        };
        assert_eq!(
            body(1),
            json!({ "data": {
                "type": "buildUploads",
                "attributes": {
                    "cfBundleShortVersionString": "1.2.0",
                    "cfBundleVersion": "12",
                    "platform": "IOS",
                },
                "relationships": { "app": { "data": { "type": "apps", "id": "2" } } },
            }})
        );
        assert_eq!(
            body(2),
            json!({ "data": {
                "type": "buildUploadFiles",
                "attributes": {
                    "assetType": "ASSET",
                    "fileName": "Notes.ipa",
                    "fileSize": archive.size,
                    "uti": "com.apple.ipa",
                },
                "relationships": {
                    "buildUpload": { "data": { "type": "buildUploads", "id": "build-7" } },
                },
            }})
        );
        assert_eq!(body(5)["data"]["attributes"], json!({ "uploaded": true }));
        assert_eq!(
            [&store.asked[3].1[..], &store.asked[4].1[..]].concat(),
            std::fs::read(&archive.path).expect("the archive")
        );
        for (index, (request, _)) in store.asked.iter().enumerate() {
            let authorized = request
                .headers
                .iter()
                .any(|(name, value)| name == "Authorization" && value.starts_with("Bearer "));
            assert_eq!(authorized, !(3..5).contains(&index), "{request:?}");
        }
        assert_eq!(
            store.asked[3].0.headers,
            [(
                "Content-Type".to_owned(),
                "application/octet-stream".to_owned()
            )],
            "the client states the length itself"
        );
    }

    /// A part lost on the way is sent again whole. An announcement whose
    /// answer was lost is not: App Store Connect may have opened the build.
    #[test]
    fn a_lost_part_is_sent_again_and_a_lost_announcement_is_not() {
        let dir = tempfile::tempdir().expect("temp dir");
        let archive = notes(dir.path());
        let mut store = script([
            Reply::Lost("connection reset"),
            found(),
            Reply::Told(429, json!({})),
            announced(),
            cut(archive.size, 100),
            Reply::Lost("connection reset"),
            Reply::Told(503, json!({})),
            Reply::Told(200, json!({})),
            Reply::Told(200, json!({})),
            Reply::Told(200, json!({ "data": { "id": "file-9" } })),
        ]);
        connect(dir.path(), &mut store)
            .upload(&archive, &mut |_| {})
            .expect("uploaded");
        assert_eq!(store.waited, [2, 2, 2, 4]);
        let first_part = std::fs::read(&archive.path).expect("the archive")[..100].to_vec();
        for (attempt, (_, sent)) in store.asked.iter().enumerate().take(8).skip(5) {
            assert_eq!(*sent, first_part, "attempt {attempt}");
        }

        for lost in [Reply::Lost("connection reset"), Reply::Told(500, json!({}))] {
            let mut store = script([found(), lost]);
            let refused = connect(dir.path(), &mut store)
                .upload(&archive, &mut |_| {})
                .expect_err("no answer");
            assert!(matches!(refused, Error::NoAnswer { .. }), "{refused}");
            assert_eq!(store.waited, Vec::<u64>::new());
        }

        let mut store = script((0..4).map(|_| Reply::Lost("no route")));
        let refused = connect(dir.path(), &mut store)
            .upload(&archive, &mut |_| {})
            .expect_err("no network")
            .to_string();
        assert!(refused.contains("no route"), "{refused}");
        assert_eq!(store.waited, [2, 4, 8]);
    }

    /// Parts that leave a gap, overlap or run past the archive would make
    /// another file of it: nothing is sent.
    #[test]
    fn parts_that_are_not_the_archive_are_not_sent() {
        let dir = tempfile::tempdir().expect("temp dir");
        let archive = notes(dir.path());
        for parts in [
            json!([]),
            json!([[0, archive.size - 1]]),
            json!([[0, archive.size + 1]]),
            json!([[0, 10], [11, archive.size - 11]]),
            json!([[0, 10], [9, archive.size - 9]]),
            json!([[0, archive.size], [archive.size, 0]]),
            json!([[0, 10], [10, u64::MAX]]),
        ] {
            let operations: Vec<_> = parts
                .as_array()
                .expect("parts")
                .iter()
                .map(|part| {
                    json!({
                        "method": "PUT",
                        "url": "https://storage.example/",
                        "offset": part[0],
                        "length": part[1],
                    })
                })
                .collect();
            let mut store = script([
                found(),
                announced(),
                Reply::Told(
                    201,
                    json!({ "data": { "id": "file-9", "attributes": {
                        "uploadOperations": operations,
                    }}}),
                ),
            ]);
            let refused = connect(dir.path(), &mut store)
                .upload(&archive, &mut |_| {})
                .expect_err("not the archive");
            assert!(matches!(refused, Error::NoAnswer { .. }), "{refused}");
            assert_eq!(store.asked.len(), 3, "{parts}");
        }
    }

    /// A refusal says what App Store Connect said, and an application the
    /// account does not have is named with where to add it.
    #[test]
    fn a_refusal_is_told_in_app_store_connects_words() {
        let dir = tempfile::tempdir().expect("temp dir");
        let archive = notes(dir.path());
        let refused = |answers: Vec<_>| {
            let mut store = script(answers);
            connect(dir.path(), &mut store)
                .upload(&archive, &mut |_| {})
                .expect_err("refused")
                .to_string()
        };
        let told = json!({ "errors": [{
            "status": "409",
            "code": "ENTITY_ERROR.ATTRIBUTE.INVALID.DUPLICATE",
            "title": "taken",
            "detail": "The bundle version must be higher than 12",
        }]});
        let message = refused(vec![found(), Reply::Told(409, told)]);
        assert!(message.contains("must be higher than 12"), "{message}");
        assert!(message.contains("DUPLICATE"), "{message}");

        let message = refused(vec![Reply::Told(401, json!({}))]);
        assert!(message.contains("[app_store]"), "{message}");

        let message = refused(vec![found(), Reply::Told(403, json!({}))]);
        assert!(message.contains("403"), "{message}");

        let message = refused(vec![Reply::Told(
            200,
            json!({ "data": [
                { "id": "1", "attributes": { "bundleId": "com.example.notes.beta" } },
            ]}),
        )]);
        assert!(
            message.contains("no application com.example.notes"),
            "{message}"
        );
    }

    /// The build is asked after at widening intervals until App Store Connect
    /// takes it with its remarks, refuses it with its reasons, or the caller's
    /// patience ends.
    #[test]
    fn the_verdict_on_a_build_is_waited_for() {
        let dir = tempfile::tempdir().expect("temp dir");
        let upload = UploadId("build-7".to_owned());
        let state = |state: &str| {
            Reply::Told(
                200,
                json!({ "data": { "id": "build-7", "attributes": { "state": {
                    "state": state,
                    "errors": [
                        { "code": "90022", "description": "Missing required icon file" },
                        { "code": "90725", "description": "SDK version issue" },
                    ],
                    "warnings": [{ "code": "90901", "description": "An old key" }],
                }}}}),
            )
        };
        let limit = Duration::from_mins(3);

        let mut store = script([
            Reply::Told(200, json!({ "data": { "id": "build-7" } })),
            state("PROCESSING"),
            state("COMPLETE"),
        ]);
        assert_eq!(
            connect(dir.path(), &mut store).verdict(&upload, limit),
            Ok(Verdict::Taken {
                remarks: vec!["An old key (90901)".to_owned()]
            })
        );
        assert_eq!(store.waited, [10, 20, 40]);

        let mut store = script([state("FAILED")]);
        let refused = connect(dir.path(), &mut store)
            .verdict(&upload, limit)
            .expect_err("refused")
            .to_string();
        assert!(
            refused.contains("Missing required icon file (90022)"),
            "{refused}"
        );
        assert!(refused.contains("SDK version issue (90725)"), "{refused}");

        let mut store = script((0..5).map(|_| state("PROCESSING")));
        assert_eq!(
            connect(dir.path(), &mut store).verdict(&upload, limit),
            Ok(Verdict::StillReading)
        );
        assert_eq!(store.waited, [10, 20, 40, 60, 60]);
    }
}
