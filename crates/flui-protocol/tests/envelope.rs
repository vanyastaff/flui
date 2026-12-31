//! The lines of a conversation (ADR-0238 §2): each [`ServerLine`] is read by its keys, each
//! client line round-trips, and an app serves every older client no break separates from it.

#![cfg(feature = "serde")]

use flui_protocol::version::BREAKING;
use flui_protocol::{
    envelope::Cancel, envelope::ClientLine, envelope::Greeting, envelope::Request,
    envelope::RequestId, envelope::ServerLine, envelope::Unread, error::ErrorCode,
    error::ErrorObject, error::HandleKind, error::Retry, events::Event, events::FrameEvent,
    events::GapEvent, session::Epoch, session::Hello, session::HelloReply, tree::WindowId,
    version::PROTOCOL_VERSION, version::ProtocolVersion,
};
use serde_json::{Value, json};

fn read(line: &Value) -> Result<ServerLine<Value>, String> {
    serde_json::from_value::<ServerLine<Value>>(line.clone()).map_err(|error| error.to_string())
}

fn epoch() -> Epoch {
    "3k7f2m9".parse().expect("an epoch")
}

fn window(id: u32) -> WindowId {
    WindowId::nth(id).expect("a window id is not zero")
}

#[test]
fn a_server_line_is_read_by_its_keys_and_writes_back_the_same() {
    let frame = Event::WindowFrame(Box::new(FrameEvent::new(window(2), 7, true)));
    let table: &[(&str, Value, ServerLine<Value>)] = &[
        (
            "the hello",
            json!({"hello": {"protocol": "0.9", "epoch": "3k7f2m9"}}),
            ServerLine::hello(HelloReply::new(ProtocolVersion::new(0, 9), epoch())),
        ),
        (
            "a result",
            json!({"id": 7, "result": {"windows": ["w1"]}}),
            ServerLine::answer(RequestId::Number(7), Ok(json!({"windows": ["w1"]}))),
        ),
        (
            "a null result is still a result",
            json!({"id": "a", "result": null}),
            ServerLine::answer(RequestId::Text("a".into()), Ok(Value::Null)),
        ),
        (
            "an error",
            json!({"id": 8, "error": {"code": "busy", "message": "full", "retry": "soon"}}),
            ServerLine::answer(
                RequestId::Number(8),
                Err(ErrorObject::new(ErrorCode::Busy, "full")
                    .retry(flui_protocol::error::Retry::Soon)),
            ),
        ),
        (
            "an error that answers no request",
            json!({"error": {"code": "version", "message": "old", "retry": "never"}}),
            ServerLine::refusal(ErrorObject::new(ErrorCode::Version, "old")),
        ),
        (
            "the word that a request is queued",
            json!({"queued": 7}),
            ServerLine::Queued {
                queued: RequestId::Number(7),
            },
        ),
        (
            "an event",
            json!({"event": "window.frame", "params": {"window": "w2", "frame": 7, "presented": true}}),
            ServerLine::Event(frame),
        ),
    ];
    for (case, line, expected) in table {
        assert_eq!(read(line).as_ref(), Ok(expected), "{case}: read");
        assert_eq!(
            serde_json::to_value(expected).ok().as_ref(),
            Some(line),
            "{case}: written"
        );
    }
}

#[test]
fn a_server_line_reads_past_what_it_does_not_know_and_says_what_is_wrong() {
    // A null id on an error is an error that answers no request, as an older app wrote it.
    assert_eq!(
        read(&json!({"id": null, "error": {"code": "busy", "message": "m", "retry": "never"}})),
        Ok(ServerLine::refusal(
            ErrorObject::new(ErrorCode::Busy, "m").retry(flui_protocol::error::Retry::Never)
        ))
    );
    // A key this reader does not know is a newer app's addition.
    assert_eq!(
        read(&json!({"id": 1, "result": 3, "trace": {"span": 9}})),
        Ok(ServerLine::answer(RequestId::Number(1), Ok(json!(3))))
    );
    // The event's own fields are its params', wherever the line's other keys are.
    assert_eq!(
        read(&json!({"note": 1, "event": "events.gap", "params": {"missed": 4}})),
        Ok(ServerLine::Event(Event::EventsGap(GapEvent::new(4))))
    );

    // Written as text: key order and repeated keys are what is under test.
    let refused: &[(&str, &str, &str)] = &[
        ("an empty object", "{}", "names none"),
        (
            "a result and an error",
            r#"{"id":1,"result":1,"error":{"code":"busy","message":"m","retry":"never"}}"#,
            "names several",
        ),
        (
            "a hello and an event",
            r#"{"hello":{"protocol":"0.9","epoch":"3k7f2m9"},"event":"events.gap","params":{"missed":1}}"#,
            "names several",
        ),
        (
            "a queued request and an answer",
            r#"{"queued":1,"id":1,"result":1}"#,
            "names several",
        ),
        (
            "a hello that names no run",
            r#"{"hello":{"protocol":"0.9"}}"#,
            "missing field `epoch`",
        ),
        (
            "a result without an id",
            r#"{"result":1}"#,
            "missing field `id`",
        ),
        (
            "an event without params",
            r#"{"event":"events.gap"}"#,
            "missing field `params`",
        ),
        (
            "params before the event's kind",
            r#"{"params":{"missed":1},"event":"events.gap"}"#,
            "names its `event` before its `params`",
        ),
        (
            "an event of a kind this build does not know",
            r#"{"event":"teleport","params":{}}"#,
            "unknown variant `teleport`",
        ),
        (
            "a repeated key",
            r#"{"id":1,"id":2,"result":1}"#,
            "duplicate field `id`",
        ),
        ("not an object", "[1,2]", "a server line"),
    ];
    for (case, line, says) in refused {
        let refused = serde_json::from_str::<ServerLine<Value>>(line);
        assert!(
            refused
                .as_ref()
                .is_err_and(|why| why.to_string().contains(says)),
            "{case}: expected an error saying {says:?}, got {refused:?}"
        );
    }
}

#[test]
fn a_client_line_round_trips() {
    let greeting = Greeting::new(Hello::new("t".repeat(32), PROTOCOL_VERSION).client("c/1"));
    let written = serde_json::to_value(&greeting).expect("a greeting writes");
    assert_eq!(
        written,
        json!({"hello": {"token": "t".repeat(32), "protocol": PROTOCOL_VERSION.to_string(), "client": "c/1"}})
    );
    assert_eq!(
        serde_json::from_value::<Greeting>(written).ok(),
        Some(greeting)
    );

    let request = Request::new(7_u64, "window.list", json!({}));
    let written = serde_json::to_value(&request).expect("a request writes");
    assert_eq!(
        written,
        json!({"id": 7, "method": "window.list", "params": {}})
    );
    assert_eq!(
        serde_json::from_value::<Request<Value>>(written).ok(),
        Some(request)
    );
    let meant = Request::new(8_u64, "window.list", json!({})).in_run(epoch());
    let written = serde_json::to_value(&meant).expect("a request writes");
    assert_eq!(
        written,
        json!({"id": 8, "epoch": "3k7f2m9", "method": "window.list", "params": {}})
    );
    assert_eq!(
        serde_json::from_value::<Request<Value>>(written).ok(),
        Some(meant)
    );
    let telling = Request::new(9_u64, "wait.until", json!({})).telling_queued();
    let written = serde_json::to_value(&telling).expect("a request writes");
    assert_eq!(
        written,
        json!({"id": 9, "method": "wait.until", "tells_queued": true, "params": {}})
    );
    assert_eq!(
        serde_json::from_value::<Request<Value>>(written).ok(),
        Some(telling)
    );
    // Absent params read as the default, a string id as text.
    assert_eq!(
        serde_json::from_value::<Request<Value>>(json!({"id": "x", "method": "window.list"})).ok(),
        Some(Request::new(
            RequestId::Text("x".into()),
            "window.list",
            Value::Null
        ))
    );
    // A key the reader does not know is skipped, whatever it holds.
    assert_eq!(
        serde_json::from_value::<Request<Value>>(
            json!({"id": 2, "jsonrpc": [1, {"a": null}], "method": "m", "params": [3]})
        )
        .ok(),
        Some(Request::new(2_u64, "m", json!([3])))
    );
    let hello = json!({"token": "t".repeat(32), "protocol": PROTOCOL_VERSION.to_string()});
    assert!(serde_json::from_value::<Greeting>(json!({"hello": hello, "id": 1})).is_ok());
    let twice = format!(r#"{{"hello": {hello}, "hello": {hello}}}"#);
    for refused in [
        br#"{"hello": {}}"#.as_slice(),
        br#"{"id": 1}"#,
        twice.as_bytes(),
        br#"{"he"#,
        br#"{"x": [1"#,
    ] {
        assert!(
            serde_json::from_slice::<Greeting>(refused).is_err(),
            "{} is no greeting",
            String::from_utf8_lossy(refused)
        );
    }
    for refused in [
        br#"{"id": 1}"#.as_slice(),
        br#"{"method": "m"}"#,
        br#"{"id": 1, "id": 2, "method": "m"}"#,
        br#"{"id": 1, "method": "m", "method": "n"}"#,
        br#"{"id": 1, "method": "m", "params": 1, "params": 2}"#,
        br#"{"id": 1, "method": 2}"#,
        // An epoch this build cannot read is not passed over: the request meant one run.
        br#"{"id": 1, "method": "m", "epoch": "3K7F2M9"}"#,
        br#"{"id": 1, "method": "m", "epoch": 7}"#,
        br#"{"id": 1, "method": "m", "epoch": null}"#,
        // Cut short in a key, in a skipped value and in the params.
        br#"{"id": 1, "meth"#,
        br#"{"id": 1, "method": "m", "x": [1"#,
        br#"{"id": 1, "method": "m", "params": [1"#,
    ] {
        assert!(
            serde_json::from_slice::<Request<Value>>(refused).is_err(),
            "{} is no request",
            String::from_utf8_lossy(refused)
        );
    }
    for refused in [
        json!({"id": 1.5, "method": "m"}),
        json!({"id": true, "method": "m"}),
    ] {
        assert!(
            serde_json::from_value::<Request<Value>>(refused.clone()).is_err(),
            "{refused} carries no request id"
        );
    }
    // A line is an object: the fields in order as an array read as nothing, and a line that is
    // no request carries the id only an object names.
    let array = json!([7, "window.list", {}]);
    assert!(serde_json::from_value::<Request<Value>>(array).is_err());
    assert!(serde_json::from_value::<Unread>(json!([7])).is_err());
    assert!(serde_json::from_value::<Greeting>(json!([hello])).is_err());
    for (line, id) in [
        (json!({"id": null}), None),
        (json!({"id": 6, "method": 1}), Some(RequestId::Number(6))),
        (
            json!({"id": "x", "unknown": [1]}),
            Some(RequestId::Text("x".into())),
        ),
        (json!({"method": "m"}), None),
    ] {
        let unread = serde_json::from_value::<Unread>(line.clone()).expect("an object reads");
        assert_eq!(unread.id, id, "{line}");
    }
    for refused in [
        br#"{"id": 1, "id": 2}"#.as_slice(),
        br#"{"id": true}"#,
        br#"{"i"#,
        br#"{"x": [1"#,
    ] {
        assert!(
            serde_json::from_slice::<Unread>(refused).is_err(),
            "{} names no id",
            String::from_utf8_lossy(refused)
        );
    }
}

#[test]
fn an_app_serves_every_older_client_no_break_separates_from_it() {
    let v = ProtocolVersion::new;
    let broke = BREAKING
        .iter()
        .map(|broke| broke.version)
        .max()
        .expect("a break is listed");
    let table: &[(&str, ProtocolVersion, ProtocolVersion, bool)] = &[
        ("the same version", PROTOCOL_VERSION, PROTOCOL_VERSION, true),
        ("an older minor", v(0, 9), v(0, 8), true),
        ("the version that broke", PROTOCOL_VERSION, broke, true),
        (
            "a minor before the break",
            PROTOCOL_VERSION,
            v(broke.major, broke.minor - 1),
            false,
        ),
        ("a newer client", v(0, 8), v(0, 9), false),
        ("another major", v(1, 0), v(0, 9), false),
        ("an older major", v(0, 9), v(1, 0), false),
    ];
    for (case, app, client, served) in table {
        assert_eq!(
            app.serves(*client),
            *served,
            "{case}: {app} serving {client}"
        );
    }
}

#[test]
fn a_run_answers_only_requests_meant_for_it_or_for_none() {
    let run = epoch();
    let request = || Request::new(1_u64, "window.list", json!({}));
    assert_eq!(
        request().check_run(run),
        Ok(()),
        "a request that names none"
    );
    assert_eq!(request().in_run(run).check_run(run), Ok(()));

    let other = "3k7f2ma".parse::<Epoch>().expect("an epoch");
    let refused = request()
        .in_run(other)
        .check_run(run)
        .expect_err("a request meant for another run");
    assert_eq!(refused.code, ErrorCode::Stale);
    assert_eq!(refused.retry, Retry::Never);
    assert_eq!(refused.kind, Some(HandleKind::Process));
    assert_eq!(
        refused.handle.as_deref(),
        Some("3k7f2ma"),
        "the refusal names the run that is gone"
    );
    // A reader that is told the run that answers would write it behind the handles it has.
    let said = &refused.message;
    assert!(
        said.contains("3k7f2ma") && !said.contains("3k7f2m9"),
        "{said}"
    );
}

/// A line after the hello withdraws a request where it names `cancel`, and is a request
/// otherwise. One that names both says nothing a server could do.
#[test]
fn a_client_line_is_a_request_or_the_withdrawal_of_one() {
    let read = |line: &str| serde_json::from_str::<ClientLine<Value>>(line);
    let withdrawn = Cancel::new(7_u64);
    assert_eq!(
        serde_json::to_string(&withdrawn).expect("it writes"),
        r#"{"cancel":7}"#
    );
    for (line, id) in [
        (r#"{"cancel": 7}"#, RequestId::Number(7)),
        (r#"{"cancel": "x"}"#, RequestId::Text("x".into())),
        // A key the reader does not know is skipped, and the line's own id is nobody's.
        (r#"{"id": 9, "cancel": 7, "why": []}"#, RequestId::Number(7)),
    ] {
        assert_eq!(read(line).ok(), Some(ClientLine::Cancel(Cancel::new(id))));
        assert!(serde_json::from_str::<Cancel>(line).is_ok(), "{line}");
    }
    assert_eq!(
        read(r#"{"id": 7, "method": "window.list"}"#).ok(),
        Some(ClientLine::Request(Request::new(
            7_u64,
            "window.list",
            Value::Null
        )))
    );
    for refused in [
        r#"{"id": 7, "method": "window.list", "cancel": 6}"#,
        r#"{"cancel": null}"#,
        r#"{"cancel": [7]}"#,
        r#"{"cancel": 7, "cancel": 8}"#,
        r#"{"id": 7}"#,
        r#"["window.list", 7]"#,
        r#"{"can"#,
    ] {
        assert!(read(refused).is_err(), "{refused} is no line of a client");
    }
    assert!(serde_json::from_str::<Cancel>(r#"{"id": 7}"#).is_err());
}
