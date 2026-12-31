//! The wire conventions of ADR-0403 §4 and §5, held over the published schema of the current
//! version: spelling, units, bounds, trees, journals and the names of events.

#![cfg(feature = "schemars")]

use std::path::Path;

use flui_protocol::events::EventName;
use flui_protocol::method::{self, METHODS, MethodEffect};
use flui_protocol::version::PROTOCOL_VERSION;
use serde_json::Value;

fn schema() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/schema")
        .join(format!("protocol-{PROTOCOL_VERSION}.json"));
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("reading {}: {error}", path.display()));
    serde_json::from_str(&text).expect("a golden schema is JSON")
}

/// The definition a `$ref` names, or the schema itself when it is no reference.
fn resolve<'a>(schema: &'a Value, node: &'a Value) -> &'a Value {
    node.get("$ref")
        .and_then(Value::as_str)
        .and_then(|reference| reference.strip_prefix("#/$defs/"))
        .map_or(node, |name| &schema["$defs"][name])
}

fn params_of<'a>(schema: &'a Value, method: &str) -> &'a Value {
    resolve(schema, &schema["methods"][method]["params"])
}

fn output_of<'a>(schema: &'a Value, method: &str) -> &'a Value {
    resolve(schema, &schema["methods"][method]["output"])
}

fn has_property(definition: &Value, name: &str) -> bool {
    definition["properties"].get(name).is_some()
}

/// Whether `definition` has the property at `path`, a dotted path of property names, following
/// each property's `$ref`.
fn has_property_at(schema: &Value, definition: &Value, path: &str) -> bool {
    let mut current = definition;
    for name in path.split('.') {
        let Some(next) = current["properties"].get(name) else {
            return false;
        };
        current = resolve(schema, next);
    }
    true
}

/// The paths of the properties of `definition` that bound how much an answer carries
/// (`max_nodes`, `max_matches`, `max_entries`), through nested definitions.
fn bounds_in(schema: &Value, definition: &Value, at: &str, found: &mut Vec<String>) {
    let Some(properties) = definition["properties"].as_object() else {
        return;
    };
    for (name, property) in properties {
        let path = if at.is_empty() {
            name.clone()
        } else {
            format!("{at}.{name}")
        };
        if ["max_nodes", "max_matches", "max_entries"].contains(&name.as_str()) {
            found.push(path);
        } else if path.matches('.').count() < 3 {
            bounds_in(schema, resolve(schema, property), &path, found);
        }
    }
}

/// Every property name and every enumerated string of the schema, with where it is.
fn names(schema: &Value) -> Vec<(String, String)> {
    fn walk(value: &Value, path: &str, out: &mut Vec<(String, String)>) {
        match value {
            Value::Object(map) => {
                for (key, child) in map {
                    match (key.as_str(), child) {
                        ("properties", Value::Object(properties)) => {
                            for (name, property) in properties {
                                out.push((format!("{path}/properties/{name}"), name.clone()));
                                walk(property, &format!("{path}/properties/{name}"), out);
                            }
                        }
                        ("enum", Value::Array(items)) => {
                            for item in items.iter().filter_map(Value::as_str) {
                                out.push((format!("{path}/enum"), item.to_owned()));
                            }
                        }
                        ("const", Value::String(text)) => {
                            out.push((format!("{path}/const"), text.clone()));
                        }
                        ("$defs", Value::Object(definitions)) => {
                            for (name, definition) in definitions {
                                walk(definition, &format!("{path}/$defs/{name}"), out);
                            }
                        }
                        _ => walk(child, &format!("{path}/{key}"), out),
                    }
                }
            }
            Value::Array(items) => {
                for item in items {
                    walk(item, path, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(schema, "", &mut out);
    out
}

/// Every name on the wire is lower snake case; a method or an event adds one dot.
#[test]
fn every_wire_name_is_lower_snake_case() {
    let word = |part: &str| {
        part.starts_with(|c: char| c.is_ascii_lowercase())
            && part
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    };
    let schema = schema();
    let mut refused = Vec::new();
    for (path, name) in names(&schema) {
        if path.starts_with("/methods") {
            continue;
        }
        let spelled = name.split('.').count() <= 2 && name.split('.').all(word);
        if !spelled {
            refused.push(format!("{path}: `{name}`"));
        }
    }
    for row in METHODS {
        assert!(
            row.name.split('.').count() == 2 && row.name.split('.').all(word),
            "`{}`",
            row.name
        );
    }
    assert!(
        refused.is_empty(),
        "names not in lower snake case:\n{}",
        refused.join("\n")
    );
}

/// A number named for a time word ends in its unit (ADR-0403 §4). A field the rule would
/// flag and that holds no time is listed in `SHIPPED` with what it holds.
#[test]
fn a_duration_or_a_time_names_its_unit() {
    const TIME_WORDS: &[&str] = &[
        "time", "duration", "timeout", "delay", "interval", "elapsed", "latency", "deadline",
        "period",
    ];
    const UNITS: &[&str] = &["_s", "_ms", "_us", "_ns"];
    /// Fields the rule would flag that hold no time, each with what it holds.
    const SHIPPED: &[(&str, &str)] = &[("haptic_frame_deadline_factor", "a ratio, no unit")];

    fn walk(value: &Value, path: &str, found: &mut Vec<String>) {
        match value {
            Value::Object(map) => {
                for (key, child) in map {
                    if key == "properties" {
                        if let Value::Object(properties) = child {
                            for (name, property) in properties {
                                let numeric = property["type"]
                                    .as_str()
                                    .is_some_and(|kind| kind == "integer" || kind == "number")
                                    || property["type"].as_array().is_some_and(|kinds| {
                                        kinds.iter().any(|kind| {
                                            matches!(kind.as_str(), Some("integer" | "number"))
                                        })
                                    });
                                let timed = name.split('_').any(|part| TIME_WORDS.contains(&part));
                                if numeric
                                    && timed
                                    && !UNITS.iter().any(|unit| name.ends_with(unit))
                                    && !SHIPPED.iter().any(|(shipped, _)| shipped == name)
                                {
                                    found.push(format!("{path}/{name}"));
                                }
                                walk(property, &format!("{path}/{name}"), found);
                            }
                        }
                    } else {
                        walk(child, &format!("{path}/{key}"), found);
                    }
                }
            }
            Value::Array(items) => items.iter().for_each(|item| walk(item, path, found)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    walk(&schema(), "", &mut found);
    assert!(
        found.is_empty(),
        "numbers named for a time without a unit:\n{}",
        found.join("\n")
    );
}

/// How a read says what it can leave out, or why it is fixed in size (ADR-0403 §4).
enum Bound {
    /// A `max_…` parameter the read takes, as a path of property names from its parameters
    /// (`query.max_nodes` for a bound inside a nested query).
    Parameter(&'static str),
    /// The answer does not grow with the application's state.
    FixedSize,
    /// The answer is a stream, bounded by the subscriber's queue.
    Stream,
    /// The read has no bound today, and the driver spec tracks giving it one.
    Unbounded,
}

/// Every read-only row names its bound or is fixed in size, so a read added later without either
/// is a line of this table.
#[test]
fn every_read_names_its_bound_or_is_fixed_size() {
    use Bound::{FixedSize, Parameter, Stream, Unbounded};
    let table: &[(&str, Bound)] = &[
        ("app.build", FixedSize),
        ("app.config", FixedSize),
        ("app.memory", FixedSize),
        ("app.process", FixedSize),
        ("app.trail", Parameter("max_entries")),
        ("audit.screen", Unbounded),
        ("element.actionability", FixedSize),
        ("element.locate", Parameter("max_matches")),
        // One element: its own text, and at most three scopes of one label each.
        ("element.locator", FixedSize),
        ("events.subscribe", Stream),
        ("events.unsubscribe", FixedSize),
        ("input.journal", Parameter("max_entries")),
        ("inspect.layer_tree", Parameter("max_nodes")),
        ("inspect.render_tree", Parameter("max_nodes")),
        ("inspect.widget_tree", Parameter("max_nodes")),
        // At most sixteen gaps a line, and of each distance `LayoutPart::MAX_TERMS` parts.
        ("layout.explain", FixedSize),
        ("perf.expect", FixedSize),
        ("perf.explain", FixedSize),
        ("perf.read", Parameter("max_entries")),
        ("perf.start", FixedSize),
        ("perf.stop", FixedSize),
        ("recording.start", Stream),
        ("recording.stop", FixedSize),
        // `MAX_LISTED` changes, the rest `after` the last of them, and one change: of a text at
        // most 200 lines. How little of them a model is sent is the adapter's to ask.
        ("references.list", FixedSize),
        ("references.show", FixedSize),
        ("session.capabilities", FixedSize),
        // Bounded by what one connection may hold (ADR-0421 §1), not by the application.
        ("session.holds", FixedSize),
        ("wait.frames", FixedSize),
        ("wait.settled", FixedSize),
        ("wait.until", FixedSize),
        ("window.announcements", Parameter("max_entries")),
        // At most `MAX_QUESTION_TEXT` bytes of an application's text.
        ("window.dialog", FixedSize),
        // At most `Environment::MAX_LOCALES` languages of `MAX_LOCALE_LEN` bytes.
        ("window.environment", FixedSize),
        // The driver's own answer, of trees it has read: nothing of it goes over the wire to an app.
        ("window.layout_shifts", Unbounded),
        ("window.list", FixedSize),
        ("window.log", Parameter("max_entries")),
        ("window.placement", FixedSize),
        ("window.rendered_screenshot", FixedSize),
        ("window.screenshot", FixedSize),
        ("window.snapshot", Parameter("query.max_nodes")),
    ];
    let schema = schema();
    for row in METHODS
        .iter()
        .filter(|row| row.effect == MethodEffect::ReadOnly)
    {
        let (_, bound) = table
            .iter()
            .find(|(name, _)| *name == row.name)
            .unwrap_or_else(|| panic!("`{}` is a read and names no bound", row.name));
        if matches!(bound, Bound::FixedSize) {
            let mut taken = Vec::new();
            bounds_in(&schema, params_of(&schema, row.name), "", &mut taken);
            assert!(
                taken.is_empty(),
                "`{}` is listed fixed in size, and its parameters take {taken:?}",
                row.name
            );
        }
        if let Bound::Parameter(field) = bound {
            assert!(
                has_property_at(&schema, params_of(&schema, row.name), field),
                "`{}` names the bound `{field}`, which its parameters lack",
                row.name
            );
        }
    }
    for (name, _) in table {
        let row = method::find(name).unwrap_or_else(|| panic!("`{name}` is no method"));
        assert_eq!(row.effect, MethodEffect::ReadOnly, "`{name}` is no read");
    }
}

/// A bounded journal is read by `since` and a `max_entries`, and answers `entries` and
/// `dropped`.
#[test]
fn every_journal_is_read_since_a_sequence_number() {
    let schema = schema();
    for name in [
        "app.trail",
        "input.journal",
        "window.announcements",
        "window.log",
    ] {
        let params = params_of(&schema, name);
        for field in ["since", "max_entries"] {
            assert!(has_property(params, field), "`{name}` takes `{field}`");
        }
        let output = output_of(&schema, name);
        for field in ["entries", "dropped"] {
            assert!(has_property(output, field), "`{name}` answers `{field}`");
        }
    }
}

/// An event is named `group.name` with a group of the method table (ADR-0403 §5), and a name is
/// listed once.
#[test]
fn every_event_is_named_for_a_group_of_the_table() {
    let mut seen = Vec::new();
    for event in EventName::ALL {
        let name = event.name();
        let (group, rest) = name
            .split_once('.')
            .unwrap_or_else(|| panic!("`{name}` is not `group.name`"));
        assert!(
            method::group_kind(group).is_some(),
            "`{name}`: `{group}` is no group of the table"
        );
        assert!(!rest.is_empty() && !rest.contains('.'), "`{name}`");
        assert!(!seen.contains(&name), "`{name}` is listed twice");
        seen.push(name);
    }
}

/// `Event` has one variant for each `EventName`, tagged with that name: a variant without a name
/// or a name without a variant is a line of this table.
#[test]
fn every_event_name_has_a_variant_tagged_with_it() {
    let schema = schema();
    let variants = schema["$defs"]["Event"]["oneOf"]
        .as_array()
        .expect("`Event` is a tagged union");
    let mut tags: Vec<&str> = variants
        .iter()
        .map(|variant| {
            variant["properties"]["event"]["const"]
                .as_str()
                .expect("a variant of `Event` is tagged by a constant `event`")
        })
        .collect();
    let mut names: Vec<&str> = EventName::ALL.iter().map(|event| event.name()).collect();
    tags.sort_unstable();
    names.sort_unstable();
    assert_eq!(tags, names);
}

/// A tree in an answer is one list whose nodes say their depth, so that no interface is nested deeper
/// than a reader of JSON follows: no definition holds itself, but for what a caller writes (a locator, a
/// condition) and a field's own value.
#[test]
fn a_tree_is_one_list() {
    fn refers_to(value: &Value, found: &mut Vec<String>) {
        match value {
            Value::Object(fields) => {
                let reference = fields.get("$ref").and_then(Value::as_str);
                found.extend(
                    reference
                        .and_then(|name| name.strip_prefix("#/$defs/"))
                        .map(str::to_owned),
                );
                fields.values().for_each(|value| refers_to(value, found));
            }
            Value::Array(values) => values.iter().for_each(|value| refers_to(value, found)),
            _ => {}
        }
    }
    let schema = schema();
    let definitions = schema["$defs"].as_object().expect("definitions");
    let holds_itself = |name: &&String| {
        let mut below = Vec::new();
        refers_to(&definitions[*name], &mut below);
        let mut at = 0;
        while let Some(next) = below.get(at).cloned() {
            if below[..at].contains(&next) {
                below.remove(at);
                continue;
            }
            refers_to(&definitions[&next], &mut below);
            at += 1;
        }
        below.contains(name)
    };
    let nested: Vec<&String> = definitions.keys().filter(holds_itself).collect();
    assert_eq!(nested, ["Condition", "InspectValue", "Locator"]);
}
