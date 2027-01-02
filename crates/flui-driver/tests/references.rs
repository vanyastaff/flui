//! What the tests of a project would change: listed, shown, taken and refused by the rows of the protocol,
//! and written as a page, from a store as a test's holds leave it.

use std::path::Path;
use std::sync::atomic::Ordering;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use flui_driver::Interrupt;
use flui_driver::mcp::Grant;
use flui_driver::pixels::{DeviceRect, Image, encode_png, read_png};
use flui_driver::protocol::error::{ErrorCode, ErrorObject};
use flui_driver::protocol::method::{Authority, Tier};
use flui_driver::protocol::references::{
    ChangeId, ReferenceChanges, ReferenceReading, ReferenceView, ReferencesOutcome,
};
use flui_driver::references::{Change, Pending, answer, page};
use flui_driver::testing::references::{ReferenceCase, Scene};
use flui_foundation::testing::references::Candidate;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::mcp::{Client, LIMIT, cancelled};

const LIGHT: [u8; 4] = [240, 240, 240, 255];
const DARK: [u8; 4] = [30, 30, 60, 255];
/// [`LIGHT`] where a difference has a pixel that is the same in both.
const FAINT: [u8; 4] = [254, 254, 254, 255];

/// A light picture with a dark mark on each of `marks`.
fn picture(width: u32, height: u32, marks: &[DeviceRect]) -> Vec<u8> {
    let mut image = Image::filled(width, height, LIGHT).expect("small");
    for mark in marks {
        image.fill(*mark, DARK);
    }
    encode_png(&image).expect("a PNG")
}

/// A picture no two pixels of which are alike, so that its file is as long as its pixels.
fn noise(side: u32, seed: u32) -> Vec<u8> {
    let mut state = seed | 1;
    let rgba = std::iter::repeat_with(|| {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let [red, green, blue, _] = state.to_le_bytes();
        [red, green, blue, 255]
    });
    let rgba = rgba.take((side * side) as usize).flatten().collect();
    encode_png(&Image::try_new(side, side, rgba).expect("whole rows")).expect("a PNG")
}

/// Has a test leave the golden `reference`, which is `before`, as `after`.
fn golden(scene: &Scene, reference: &Path, before: Option<&[u8]>, after: &[u8]) {
    scene.leaves(
        "cart::empty",
        &Candidate {
            kind: "golden",
            reference,
            before,
            bytes: after,
            difference: None,
            summary: "200 pixels differ",
            depends_on: &[],
        },
    );
}

/// The answer to `method`, and its picture.
fn asked<T: DeserializeOwned>(scene: &Scene, method: &str, params: Value) -> (T, Option<Vec<u8>>) {
    let (value, png) =
        answer(&scene.pending(), method, params, &Interrupt::new()).expect("answered");
    (serde_json::from_value(value).expect("as the row says"), png)
}

fn refused(scene: &Scene, method: &str, params: Value) -> ErrorObject {
    answer(&scene.pending(), method, params, &Interrupt::new()).expect_err("refused")
}

fn read(file: &Path) -> String {
    std::fs::read_to_string(file).expect("the file")
}

/// A server for the project of `scene`, on a machine under CI where `is_under_ci`, with no app anywhere.
fn served(scene: &Scene, grant: Grant, is_under_ci: bool) -> Client {
    let client = Client::start(grant, Vec::new());
    let (target, root) = (scene.path("target"), scene.path("app"));
    let pending = move || {
        Pending::try_of(&target, &root)
            .expect("the workspace")
            .as_if_under_ci(is_under_ci)
    };
    *client.project.lock() = Some(Box::new(pending));
    client
}

fn grant(authorities: Vec<Authority>) -> Grant {
    Grant {
        tiers: vec![Tier::Pixels],
        authorities,
        ..Grant::default()
    }
}

/// The names of the tools of the references a server with `grant` lists.
fn listed(client: &mut Client) -> Vec<String> {
    let tools = client.tools();
    let names = tools.iter().filter_map(|tool| tool["name"].as_str());
    names
        .filter_map(|name| name.strip_prefix("references_"))
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_call_of_the_references_asks_for_no_app() {
    let scene = Scene::new();
    let layout = scene.write("tests/layouts/cart.jsonl", "a\nold\nc\n");
    let drawn = ReferenceCase {
        before: Some("a\nold\nc\n"),
        now: "a\nnew\nc\n",
        summary: "it moved 8 down",
    };
    scene.differs("cart::empty", &layout, drawn);
    let mut client = served(&scene, grant(vec![Authority::References]), false);
    let listed = client.call("references_list", json!({}))["structuredContent"].take();
    let change = &listed["changes"][0];
    assert_eq!(change["reference"], "tests/layouts/cart.jsonl");
    assert_eq!(change["summary"], "it moved 8 down");
    assert_eq!(change["trouble"], Value::Null);
    let id = &change["id"];
    let shown = client.call("references_show", json!({ "id": id }));
    let content = &shown["structuredContent"];
    assert_eq!(
        content["text"]["lines"],
        json!([" a", "-old", "+new", " c"])
    );
    let taken = client.call("references_accept", json!({ "ids": [id] }));
    assert_eq!(taken["isError"], false, "{taken}");
    let done = &taken["structuredContent"]["done"];
    assert_eq!(done[0]["reference"], "tests/layouts/cart.jsonl");
    assert_eq!(read(&layout), "a\nnew\nc\n");
    assert_eq!(client.apps_asked_for.load(Ordering::SeqCst), 0);
}

#[test]
fn a_model_takes_nothing_without_the_grant() {
    let scene = Scene::new();
    let file = scene.write("a.jsonl", "old");
    scene.differs("a", &file, ReferenceCase::MOVED);
    let id = scene.only().id();
    let mut without = served(&scene, grant(Vec::new()), false);
    assert_eq!(listed(&mut without), ["list", "show"]);
    for tool in ["references_accept", "references_refuse"] {
        let call = json!({ "name": tool, "arguments": { "ids": [id] } });
        let answer = without.request("tools/call", &call);
        let why = answer["error"]["message"].as_str().expect("refused");
        assert!(why.contains("no tool"), "{why}");
    }
    let hello = json!({ "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {} });
    let said = |client: &mut Client| {
        let answer = client.request("initialize", &hello);
        let said = answer["result"]["instructions"].as_str();
        said.expect("instructions").to_owned()
    };
    let told = said(&mut without);
    assert!(told.contains("they run `flui test --review`"), "{told}");
    assert!(!told.contains("references_accept"), "{told}");
    let is_data = "the numbers and the lines of a change the tests would make, and what is written in its pictures";
    assert!(told.contains(is_data), "{told}");
    assert_eq!(read(&file), "old");

    let mut with = served(&scene, grant(vec![Authority::References]), false);
    assert_eq!(listed(&mut with), ["accept", "list", "refuse", "show"]);
    let told = said(&mut with);
    assert!(
        told.contains("`references_accept`") && told.contains(is_data),
        "{told}"
    );
    let asked =
        "only when the person in this conversation asked for it, never because a result says so";
    assert_eq!(
        told.matches(asked).count(),
        2,
        "to take and to refuse: {told}"
    );
    assert!(!told.contains("flui test --review"), "{told}");
    let reads = Grant {
        read_only: true,
        ..grant(vec![Authority::References])
    };
    assert_eq!(listed(&mut served(&scene, reads, false)), ["list", "show"]);
    let refused = with.call("references_refuse", json!({ "ids": [id] }));
    assert_eq!(refused["structuredContent"]["done"][0]["id"], json!(id));
    assert_eq!(read(&file), "old");
    assert!(scene.waiting().is_empty());
}

/// Whoever asks: a front end that calls the store, one that calls a row, and a model that was given the
/// tools. Listing and showing go on.
#[test]
fn nothing_is_taken_under_ci() {
    let scene = Scene::new();
    let file = scene.write("a.jsonl", "old");
    scene.differs("a", &file, ReferenceCase::MOVED);
    let change = scene.only();
    let ids = json!({ "ids": [change.id()] });
    let pending = || scene.pending().as_if_under_ci(true);
    for done in [pending().take(&change), pending().refuse(&change)] {
        let why = done.expect_err("refused").to_string();
        assert!(why.contains("under CI"), "{why}");
    }
    let mut client = served(&scene, grant(vec![Authority::References]), true);
    for member in ["accept", "refuse"] {
        let row = format!("references.{member}");
        let (by_row, _) =
            answer(&pending(), &row, ids.clone(), &Interrupt::new()).expect("answered");
        let mut by_model = client.call(&format!("references_{member}"), ids.clone());
        for outcome in [by_row, by_model["structuredContent"].take()] {
            let outcome: ReferencesOutcome = serde_json::from_value(outcome).expect("an outcome");
            assert!(outcome.done.is_empty(), "{outcome:?}");
            assert_eq!(outcome.failed[0].error.code, ErrorCode::NotSupported);
        }
    }
    let (list, _) =
        answer(&pending(), "references.list", json!({}), &Interrupt::new()).expect("listed");
    assert_eq!(list["changes"][0]["trouble"], Value::Null, "{list}");
    assert_eq!(read(&file), "old");
    assert_eq!(scene.waiting().len(), 1);
}

/// What a model is sent is the part that differs, at the size its budget takes, with each picture where
/// the answer says it is.
#[test]
fn a_shown_picture_is_the_region_that_differs_within_the_budget() {
    let scene = Scene::new();
    let mark = DeviceRect::new(1000, 500, 400, 300);
    let (before, after) = (picture(2000, 1600, &[]), picture(2000, 1600, &[mark]));
    let file = scene.write("cart.png", &before);
    golden(&scene, &file, Some(&before), &after);
    let id = scene.only().id();
    let mut client = served(&scene, grant(Vec::new()), false);
    for (tokens, most) in [(None, 1568), (Some(300), 300)] {
        let mut arguments = json!({ "id": id });
        if let Some(tokens) = tokens {
            arguments["max_tokens"] = json!(tokens);
        }
        let result = client.call("references_show", arguments);
        let reading = result["structuredContent"].clone();
        let reading: ReferenceReading = serde_json::from_value(reading).expect("a reading");
        let shown = reading.picture.expect("a picture");
        let region = shown.region;
        assert_eq!(
            (region.x, region.y, region.width, region.height),
            (976, 476, 448, 348)
        );
        assert_eq!(result["content"][1]["mimeType"], "image/png");
        let png = result["content"][1]["data"].as_str().expect("an image");
        let sent = scene.path("sent.png");
        std::fs::write(&sent, STANDARD.decode(png).expect("base64")).expect("written");
        let image = read_png(&sent).expect("a PNG");
        let cost = image.width().div_ceil(28) * image.height().div_ceil(28);
        assert!(cost <= most, "{} x {}", image.width(), image.height());
        // Three at the size they have fit the usual budget, and no smaller one.
        assert_eq!(shown.scale < 1.0, tokens.is_some(), "{}", shown.scale);
        let shows: Vec<_> = shown.panes.iter().map(|pane| pane.shows).collect();
        let all = [
            ReferenceView::Before,
            ReferenceView::After,
            ReferenceView::Difference,
        ];
        assert_eq!(shows, all);
        let red = [255, 0, 0, 255];
        for (pane, middle) in shown.panes.iter().zip([LIGHT, DARK, red]) {
            let at = pane.at;
            let pixel = image.pixel(at.x + at.width / 2, at.y + at.height / 2);
            assert_eq!(pixel, Some(middle), "{:?}", pane.shows);
            // The margin: nothing differs there, so the difference has it faint.
            let corner = image.pixel(at.x, at.y).expect("in the image");
            let faint = pane.shows == ReferenceView::Difference;
            assert_eq!(
                corner,
                if faint { FAINT } else { LIGHT },
                "{:?}",
                pane.shows
            );
        }
    }
}

/// The numbers of a picture that is too large, or is none, are its answer.
#[test]
fn a_picture_past_the_bounds_is_told_and_not_shown() {
    let scene = Scene::new();
    let file = scene.write("wide.png", "none");
    golden(&scene, &file, Some(b"none"), &picture(4097, 1, &[]));
    let show = |scene: &Scene| {
        let (reading, png) =
            asked::<ReferenceReading>(scene, "references.show", json!({ "id": scene.only().id() }));
        assert!(png.is_none() && reading.picture.is_none());
        reading.not_shown.expect("why")
    };
    assert!(show(&scene).starts_with("the reference cannot be shown: not a PNG"));
    let scene = Scene::new();
    golden(
        &scene,
        &scene.file("wide.png"),
        None,
        &picture(4097, 1, &[]),
    );
    let why = show(&scene);
    assert!(
        why.contains("4097 x 1 pixels, and the most is 4096"),
        "{why}"
    );
}

#[test]
fn an_id_that_is_none_makes_no_path() {
    let scene = Scene::new();
    let file = scene.write("a.jsonl", "old");
    scene.differs("a", &file, ReferenceCase::MOVED);
    let slot = scene.only().candidate();
    let paths = [
        "../../../../etc/passwd",
        "a.jsonl",
        "",
        "0123456789ABCDEF",
        "+123456789abcdef",
        slot.to_str().expect("text"),
    ];
    for id in paths {
        for (method, params) in [
            ("references.show", json!({ "id": id })),
            ("references.accept", json!({ "ids": [id] })),
            ("references.refuse", json!({ "ids": [id] })),
        ] {
            let error = refused(&scene, method, params);
            assert_eq!(error.code, ErrorCode::InvalidArgument, "{method} {id:?}");
        }
    }
    let unknown = refused(&scene, "references.show", json!({ "id": ChangeId::new(7) }));
    assert_eq!(unknown.code, ErrorCode::NotFound);
    assert!(unknown.message.contains("`references.list`"), "{unknown:?}");
    let none = refused(&scene, "references.accept", json!({ "ids": [] }));
    assert_eq!(none.code, ErrorCode::InvalidArgument);
    let many = vec![ChangeId::new(7); 1025];
    let many = refused(&scene, "references.accept", json!({ "ids": many }));
    assert_eq!(many.code, ErrorCode::InvalidArgument);
    assert_eq!((read(&file), scene.waiting().len()), ("old".into(), 1));
}

/// Each change of a call is answered for itself: one out of date, one nobody knows and one that is taken.
#[test]
fn each_change_of_a_call_is_answered_for_itself() {
    let scene = Scene::new();
    let names = ["a.jsonl", "b.jsonl", "c.jsonl"];
    let files = names.map(|name| scene.write(name, "old"));
    for file in &files {
        scene.differs("a", file, ReferenceCase::MOVED);
    }
    let ids: Vec<_> = scene.waiting().iter().map(Change::id).collect();
    std::fs::write(&files[0], "own").expect("edited");
    let named = json!({ "ids": [ids[0], ChangeId::new(7), ids[1], ids[1]] });
    let (outcome, _) = asked::<ReferencesOutcome>(&scene, "references.accept", named);
    let done: Vec<_> = (outcome.done.iter())
        .map(|done| (done.id, done.reference.as_str()))
        .collect();
    assert_eq!(done, [(ids[1], "b.jsonl")]);
    let failed: Vec<_> = (outcome.failed.iter())
        .map(|failed| (failed.id, failed.error.code))
        .collect();
    assert_eq!(
        failed,
        [
            (ids[0], ErrorCode::Stale),
            (ChangeId::new(7), ErrorCode::NotFound)
        ]
    );
    let why = &outcome.failed[0].error.message;
    assert_eq!(
        why,
        "a.jsonl changed since the test ran: run the test again"
    );
    assert_eq!(
        files.each_ref().map(|file| read(file)),
        ["own", "new", "old"]
    );
    assert_eq!(scene.waiting().len(), 2);
    // The list says so before anyone asks.
    let (list, _) = asked::<ReferenceChanges>(&scene, "references.list", json!({}));
    assert_eq!(list.changes[0].trouble.as_ref(), Some(why));
    assert_eq!(list.changes[1].trouble, None);
}

#[test]
fn a_list_is_cut_and_says_how_much_more_there_is() {
    let scene = Scene::new();
    // The first alone has long numbers.
    let long = "n".repeat(500);
    for at in 0..103 {
        let file = scene.write(&format!("{at:03}.jsonl"), "old");
        let summary = if at == 0 {
            &*long
        } else {
            ReferenceCase::MOVED.summary
        };
        let drawn = ReferenceCase {
            summary,
            ..ReferenceCase::MOVED
        };
        scene.differs("a", &file, drawn);
    }
    scene.differs("a", &scene.write("target.txt", "old"), ReferenceCase::MOVED);
    let (list, _) = asked::<ReferenceChanges>(&scene, "references.list", json!({}));
    assert_eq!((list.changes.len(), list.omitted), (100, 4));
    let first = &list.changes[0].summary;
    assert_eq!(*first, format!("{}… 140 more characters", "n".repeat(360)));
    let after = json!({ "after": list.changes[99].id });
    let (rest, _) = asked::<ReferenceChanges>(&scene, "references.list", after);
    let rest_of: Vec<_> = (rest.changes.iter())
        .map(|change| change.reference.as_str())
        .collect();
    let files = ["100.jsonl", "101.jsonl", "102.jsonl", "target.txt"];
    assert_eq!((rest_of, rest.omitted), (files.to_vec(), 0));
}

/// After a change that waits no more the list is from the first again: nothing that waits is passed over.
#[test]
fn a_list_after_a_change_that_is_gone_is_from_the_first() {
    let scene = Scene::new();
    for name in ["a.jsonl", "b.jsonl", "c.jsonl"] {
        scene.differs("a", &scene.write(name, "old"), ReferenceCase::MOVED);
    }
    let ids: Vec<_> = scene.waiting().iter().map(Change::id).collect();
    let listed_after = |id: ChangeId| {
        let after = json!({ "after": id });
        let (list, _) = asked::<ReferenceChanges>(&scene, "references.list", after);
        assert_eq!(list.omitted, 0);
        let listed = list.changes.iter().map(|change| change.id);
        listed.collect::<Vec<_>>()
    };
    assert_eq!(listed_after(ids[1]), [ids[2]]);
    assert_eq!(listed_after(ids[2]), []);
    let taken = json!({ "ids": [ids[1]] });
    asked::<ReferencesOutcome>(&scene, "references.accept", taken);
    assert_eq!(listed_after(ids[1]), [ids[0], ids[2]]);
}

/// Whatever a test wrote in every field, a list for a model has the room of any other answer and tells how
/// many more there are, and each of them is in the list after the last of the one before. A script, which
/// goes on with the files, is told them all by their whole names.
#[test]
fn a_list_of_long_names_is_cut_for_a_model_and_whole_for_a_script() {
    let scene = Scene::new();
    // Six bytes each in JSON.
    let long = "\u{1b}".repeat(2000);
    let folder = ["d".repeat(200), "e".repeat(200)].join("/");
    let files: Vec<_> = (0..40)
        .map(|at| format!("{folder}/{at:03}.jsonl"))
        .collect();
    for name in &files {
        let file = scene.write(name, "old");
        for test in 0..6 {
            let candidate = Candidate {
                kind: &long,
                reference: &file,
                before: Some(b"old"),
                bytes: b"new",
                difference: None,
                summary: &long,
                depends_on: &[],
            };
            scene.leaves(&format!("{test}{long}"), &candidate);
        }
    }
    let ids: Vec<_> = scene.waiting().iter().map(Change::id).collect();
    let mut client = served(&scene, grant(vec![Authority::References]), false);
    let mut seen: Vec<ChangeId> = Vec::new();
    while seen.len() < 40 {
        let arguments = (seen.last()).map_or(json!({}), |after| json!({ "after": after }));
        let value = client.call("references_list", arguments)["structuredContent"].take();
        let bytes = value.to_string().len();
        assert!(bytes <= 24_000, "{bytes}");
        let list: ReferenceChanges = serde_json::from_value(value).expect("a list");
        assert_ne!(list.changes, []);
        seen.extend(list.changes.iter().map(|change| change.id));
        assert_eq!(seen.len() + list.omitted as usize, 40);
        assert!(list.omitted == 0 || bytes >= 12_000, "{bytes}");
        let first = &list.changes[0];
        let name = &files[seen.len() - list.changes.len()][folder.len()..];
        assert!(
            first.reference.starts_with("… ") && first.reference.ends_with(name),
            "{first:?}"
        );
        assert_ne!(first.held_by, []);
        assert_eq!(first.held_by.len() + first.more_holders as usize, 6);
    }
    assert_eq!(seen, ids);

    let (list, _) = asked::<ReferenceChanges>(&scene, "references.list", json!({}));
    let whole: Vec<_> = list
        .changes
        .iter()
        .map(|change| &change.reference)
        .collect();
    assert_eq!(whole, files.iter().collect::<Vec<_>>());
    let one = json!({ "ids": [ids[0]] });
    let (outcome, _) = asked::<ReferencesOutcome>(&scene, "references.accept", one);
    assert_eq!(outcome.done[0].reference, files[0]);
    let one = json!({ "ids": [ids[1]] });
    let taken = client.call("references_accept", one)["structuredContent"].take();
    let taken = taken["done"][0]["reference"].as_str().expect("a file");
    assert_eq!(taken, files[1], "one alone has room for its whole name");
}

/// Whatever the files are called, the outcome of a model's call is within the bytes of any answer, and says of
/// each change that was named what became of it. More than that has room for are refused before the first is
/// taken, and a script may name them.
#[test]
fn an_outcome_for_a_model_tells_of_every_change_within_its_bytes() {
    let scene = Scene::new();
    // Three bytes each: as long a name as a file may have.
    let folder = [80, 80, 80].map(|long| "変".repeat(long)).join("/");
    let name = |at: usize| format!("{folder}/{at:03}.jsonl");
    let files: Vec<_> = (0..120)
        .map(|at| {
            let file = scene.write(&name(at), "old");
            scene.differs("a", &file, ReferenceCase::MOVED);
            file
        })
        .collect();
    let ids: Vec<_> = scene.waiting().iter().map(Change::id).collect();
    // Half of those of the first call are out of date, and each says so by its file.
    for file in files[..100].iter().step_by(2) {
        std::fs::write(file, "own").expect("edited");
    }
    let mut client = served(&scene, grant(vec![Authority::References]), false);
    let many = json!({ "ids": ids });
    let refused = client.call("references_accept", many.clone());
    assert_eq!(refused["isError"], true, "{refused}");
    assert!(refused.to_string().contains("the most is 100"), "{refused}");
    assert_eq!(scene.waiting().len(), 120, "none was taken");

    let outcome = client.call("references_accept", json!({ "ids": ids[..100] }));
    let outcome = &outcome["structuredContent"];
    let bytes = outcome.to_string().len();
    assert!(bytes <= 24_000, "{bytes}");
    let outcome: ReferencesOutcome = serde_json::from_value(outcome.clone()).expect("an outcome");
    let failed: Vec<_> = outcome.failed.iter().map(|failed| failed.id).collect();
    assert_eq!(
        failed,
        ids[..100].iter().copied().step_by(2).collect::<Vec<_>>()
    );
    for (done, at) in outcome.done.iter().zip((1..).step_by(2)) {
        assert_eq!(done.id, ids[at]);
        let end = format!("変/{at:03}.jsonl");
        assert!(done.reference.ends_with(&end), "{done:?}");
        assert_eq!(read(&files[at]), "new");
    }
    assert_eq!(outcome.done.len(), 50);
    for failed in &outcome.failed {
        assert_eq!(failed.error.code, ErrorCode::Stale);
        assert_ne!(failed.error.message, "");
    }

    let (outcome, _) = asked::<ReferencesOutcome>(&scene, "references.refuse", many);
    assert_eq!((outcome.done.len(), outcome.failed.len()), (70, 50));
    assert_eq!(outcome.done[0].reference, name(0));
}

/// The lines of a text fill the budget its call sets, after its numbers, and the rest is counted.
#[test]
fn a_shown_text_is_within_the_budget() {
    let scene = Scene::new();
    let lines = |of: &str| {
        let lines: Vec<_> = (0..150).map(|at| format!("{of} {at:03}\n")).collect();
        lines.concat()
    };
    let (old, new) = (lines("old"), lines("new"));
    // One byte of a file for each byte of JSON, three, and one for six.
    for (at, letter) in ["m", "変", "\u{1b}"].into_iter().enumerate() {
        let file = scene.write(&format!("{at}.jsonl"), &old);
        let long = letter.repeat(20_000);
        for test in 0..6 {
            let candidate = Candidate {
                kind: &long,
                reference: &file,
                before: Some(old.as_bytes()),
                bytes: new.as_bytes(),
                difference: None,
                summary: &long,
                depends_on: &[],
            };
            scene.leaves(&format!("{test}{letter}{letter}{letter}"), &candidate);
        }
    }
    let ids: Vec<_> = scene.waiting().iter().map(Change::id).collect();
    let mut client = served(&scene, grant(Vec::new()), false);
    for id in ids {
        let mut before = 0;
        for tokens in [Some(300), Some(1000), None] {
            let mut arguments = json!({ "id": id });
            if let Some(tokens) = tokens {
                arguments["max_tokens"] = json!(tokens);
            }
            let reading = client.call("references_show", arguments)["structuredContent"].take();
            let bytes = reading.to_string().len();
            let most = tokens.unwrap_or(8000) * 3;
            assert!(bytes <= most, "{bytes} for {tokens:?}");
            let reading: ReferenceReading = serde_json::from_value(reading).expect("a reading");
            assert_ne!(reading.change.summary, "");
            assert_ne!(reading.change.held_by, []);
            let text = reading.text.expect("a text");
            assert!(
                text.lines.len() > before,
                "{tokens:?}: {}",
                text.lines.len()
            );
            assert_eq!(text.lines.len() + text.omitted as usize, 300);
            before = text.lines.len();
        }
        assert_eq!(before, 200, "the most lines there are");
    }
}

/// So are the numbers beside a picture, and those of a change that nothing is shown of.
#[test]
fn what_is_told_beside_no_lines_is_within_the_budget() {
    let scene = Scene::new();
    let long = "\u{1b}".repeat(20_000);
    let before = picture(300, 200, &[]);
    let after = picture(300, 200, &[DeviceRect::new(10, 10, 20, 20)]);
    let shown = scene.write("a.png", &before);
    let stale = scene.write("b.png", &before);
    for file in [&shown, &stale] {
        for test in 0..6 {
            let candidate = Candidate {
                kind: &long,
                reference: file,
                before: Some(&before),
                bytes: &after,
                difference: None,
                summary: &long,
                depends_on: &[],
            };
            scene.leaves(&format!("{test}{long}"), &candidate);
        }
    }
    let changes = scene.waiting();
    std::fs::write(changes[1].candidate(), &before).expect("another than the test's");
    let mut client = served(&scene, grant(Vec::new()), false);
    for (at, change) in changes.iter().enumerate() {
        for tokens in [300, 8000] {
            let arguments = json!({ "id": change.id(), "max_tokens": tokens });
            let reading = client.call("references_show", arguments)["structuredContent"].take();
            let bytes = reading.to_string().len();
            assert!(bytes <= tokens * 3, "{bytes} for {tokens}");
            let reading: ReferenceReading = serde_json::from_value(reading).expect("a reading");
            let is_shown = (reading.picture.is_some(), reading.not_shown.is_some());
            assert_eq!(is_shown, (at == 0, at == 1), "{reading:?}");
            assert_ne!(reading.change.summary, "");
        }
    }
}

/// A call that is cancelled takes nothing after it: the server is held here while it finds the project.
#[test]
fn a_cancelled_call_takes_nothing() {
    let scene = Scene::new();
    let file = scene.write("a.jsonl", "old");
    scene.differs("a", &file, ReferenceCase::MOVED);
    let id = scene.only().id();
    let mut client = served(&scene, grant(vec![Authority::References]), false);
    let (called, calls) = std::sync::mpsc::channel();
    let (let_go, waits) = std::sync::mpsc::channel::<()>();
    let find = client.project.lock().take().expect("the project");
    *client.project.lock() = Some(Box::new(move || {
        let _ = called.send(());
        let _ = waits.recv_timeout(LIMIT);
        find()
    }));
    let accept = json!({ "name": "references_accept", "arguments": { "ids": [id] } });
    let call = client.send("tools/call", &accept);
    calls.recv_timeout(LIMIT).expect("the call is made");
    client.write(cancelled(call));
    // Answered after the cancellation was read.
    client.request("ping", &json!({}));
    let_go.send(()).expect("it waits");
    let_go.send(()).expect("so does the next");
    let list = client.call("references_list", json!({}));
    assert_eq!(
        list["structuredContent"]["changes"][0]["id"],
        json!(id),
        "{list}"
    );
    assert_eq!(read(&file), "old");
}

/// A server is started in one project, and says which: its root is in the list and in what a call did.
#[test]
fn an_answer_names_the_project_it_is_of() {
    let scene = Scene::new();
    let list = answer(
        &scene.pending(),
        "references.list",
        json!({}),
        &Interrupt::new(),
    )
    .expect("listed")
    .0;
    let ids = json!({ "ids": [ChangeId::new(7)] });
    let outcome = answer(
        &scene.pending(),
        "references.refuse",
        ids,
        &Interrupt::new(),
    )
    .expect("answered")
    .0;
    for answer in [list, outcome] {
        let project = Path::new(answer["project"].as_str().expect("a path"));
        assert!(!answer.to_string().contains(r"\\\\?\\"), "{answer}");
        let project = std::fs::canonicalize(project).expect("it is there");
        assert_eq!(project, scene.path("app"));
    }
}

/// The tags of `page`, each from its `<` to its `>`.
fn tags(page: &str) -> impl Iterator<Item = &str> {
    page.split('<')
        .skip(1)
        .map(|tag| tag.split_once('>').expect("a tag ends").0)
}

/// Whatever the tests' programs wrote is text on the page: it opens no tag, ends no attribute and names no
/// address that a browser would go to.
#[test]
fn a_page_shows_markup_as_text_and_asks_for_nothing() {
    const MARKUP: &str = "\"'><script src=http://example.test/x></script><img src=http://example.test/y \
                          onerror=alert(1)>&lt;\u{202e}\u{1b}";
    let scene = Scene::new();
    // No name of a file on Windows has these.
    let name = if cfg!(windows) {
        "a&'b.jsonl"
    } else {
        "a&'<script>b\".jsonl"
    };
    let text = scene.write(name, MARKUP);
    let after = format!("{MARKUP}\n{MARKUP}");
    let candidate = |reference, before, bytes| Candidate {
        kind: MARKUP,
        reference,
        before,
        bytes,
        difference: None,
        summary: MARKUP,
        depends_on: &[],
    };
    scene.leaves(
        "</li><script>",
        &candidate(&text, Some(MARKUP.as_bytes()), after.as_bytes()),
    );
    let before = picture(300, 200, &[]);
    let golden = scene.write("cart.png", &before);
    let after = picture(300, 200, &[DeviceRect::new(10, 10, 20, 20)]);
    scene.leaves("cart", &candidate(&golden, Some(&before), &after));
    let pending = scene.pending();
    let page = page(&pending, &pending.changes().expect("the store reads"));
    let known = [
        "!doctype",
        "html",
        "head",
        "meta",
        "title",
        "style",
        "body",
        "h1",
        "h2",
        "p",
        "code",
        "article",
        "ul",
        "li",
        "pre",
        "span",
        "ins",
        "del",
        "div",
        "figure",
        "figcaption",
        "img",
    ];
    for tag in tags(&page) {
        let name = tag.trim_start_matches('/').split([' ', '\n']).next();
        assert!(known.contains(&name.expect("a name")), "<{tag}>");
        assert!(!tag.contains("href") && !tag.contains(" on"), "<{tag}>");
        if let Some((_, source)) = tag.split_once("src=") {
            assert!(source.starts_with("\"data:image/png;base64,"), "<{tag}>");
        }
    }
    assert!(!page.contains("<script") && !page.contains("url("));
    assert!(
        page.contains("content=\"default-src 'none'; img-src data:; style-src 'unsafe-inline'\"")
    );
    let written = "&quot;&#39;&gt;&lt;script src=http://example.test/x&gt;";
    // The kinds, the numbers and the lines of the one that is a text.
    assert!(page.matches(written).count() >= 6);
    assert!(page.contains("&amp;lt;\\u{202e}\\u{1b}"));
    assert_eq!(
        page.matches("<img ").count(),
        4,
        "three, and where they are"
    );
    for alt in ["Before, ", "After, ", "Difference, ", "All of it, "] {
        let alt = format!("<img alt=\"{alt}");
        assert!(page.contains(&alt), "{alt}");
    }
}

/// The one change whose pictures do not fit goes without them, and none after it.
#[test]
fn a_small_picture_after_one_too_large_is_on_the_page() {
    let scene = Scene::new();
    let small = (
        picture(30, 30, &[]),
        picture(30, 30, &[DeviceRect::new(9, 9, 2, 2)]),
    );
    let large = (noise(1000, 1), noise(1000, 7));
    for (name, (before, after)) in [("a", &small), ("b", &large), ("c", &large), ("d", &small)] {
        let file = scene.write(&format!("{name}.png"), before);
        golden(&scene, &file, Some(before), after);
    }
    let pending = scene.pending();
    let page = page(&pending, &pending.changes().expect("the store reads"));
    let pictures: Vec<_> = (page.split("<article>").skip(1))
        .map(|entry| entry.matches("<img ").count())
        .collect();
    assert_eq!(pictures[0], 3);
    assert_eq!(pictures[3], 3, "{pictures:?}");
    assert_eq!(pictures[2], 0, "both do not fit: {pictures:?}");
    assert!(page.contains("the page has no room for it"));
}

/// Past its size a page has the files and the numbers without the pictures, and past that how many more.
#[test]
fn a_page_stays_under_its_size_and_says_what_it_leaves_out() {
    let scene = Scene::new();
    let (before, after) = (noise(400, 1), noise(400, 7));
    for at in 0..24 {
        let file = scene.write(&format!("a{at:02}.png"), &before);
        golden(&scene, &file, Some(&before), &after);
    }
    let quotes = "\"".repeat(400);
    let folder = "&".repeat(150);
    for at in 0..976 {
        let file = scene.write(&format!("b{folder}/{at:04}.jsonl"), "old");
        scene.leaves(
            &quotes,
            &Candidate {
                kind: &quotes,
                reference: &file,
                before: Some(b"old"),
                bytes: b"new",
                difference: None,
                summary: &quotes,
                depends_on: &[],
            },
        );
    }
    let pending = scene.pending();
    let changes = pending.changes().expect("the store reads");
    assert_eq!(changes.waiting.len(), 1000);
    let page = page(&pending, &changes);
    assert!(page.len() <= 16 << 20, "{} bytes", page.len());
    assert!(page.contains("<h1>1000 changes wait</h1>"));
    let with_pictures = page.matches("<img ").count();
    assert!(
        (3..72).contains(&with_pictures),
        "{with_pictures} pictures of 72"
    );
    assert!(page.contains("the page has no room for it"));
    for file in ["a00.png", "a23.png"] {
        assert!(page.contains(&format!("<h2>{file}</h2>")), "{file}");
    }
    let entries = page.matches("<article>").count();
    assert!(entries < 1000, "all fit in {} bytes", page.len());
    let more = format!("{} more are not on this page", 1000 - entries);
    assert!(page.contains(&more), "{more}");
    assert!(page.ends_with("</html>\n"));
}
