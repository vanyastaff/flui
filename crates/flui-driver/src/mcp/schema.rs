//! A method's schemas as a tool lists them. A client puts the parameters of every listed tool in
//! its model's context, whether the tool is called or not, so what the types generate is
//! rewritten to say the same in fewer words:
//!
//! - a vocabulary is one `enum`, alternatives that differ in their tag alone are one object, and
//!   those that are each one property are an object that has one of them;
//! - an optional parameter is one that may be left out, not one that may be `null`;
//! - a description is its first sentence, and none that only repeats the parameter's name;
//! - a long definition several tools share (a locator) is written whole in the first of them, and
//!   in the others as an object with the names of its properties and the tool that has the rest.

use std::collections::BTreeSet;

use flui_protocol::method::{AppLaunch, Method as _, SessionClose};
use serde_json::{Map, Value, json};

use super::budget;
use crate::rows::schema::plain;
use crate::rows::{Row, SINCE};
use crate::trace::HANDLES;

/// The longest definition each tool that uses it writes whole, in bytes: a target fits, so what an
/// act is aimed at is said where the act is.
const LONG: usize = 640;

/// The parameters the server takes of `row`'s method, which may be fewer than the type has.
/// `session.close` has no `keep_app`: an app the server started ends with it, and any other runs on.
/// `app.launch` has the `target` alone: a model starts the project's app and names no program, and a
/// call says its input path itself.
pub(super) fn taken(row: &Row) -> Value {
    let mut schema = row.params_schema();
    let left_out: &[&str] = match row.name {
        SessionClose::NAME => &["keep_app"],
        AppLaunch::NAME => &["artifact", "args", "input", "isolation"],
        _ => &[],
    };
    if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        properties.retain(|name, _| !left_out.contains(&name.as_str()));
    }
    if row.name == AppLaunch::NAME
        && let Some(schema) = schema.as_object_mut()
    {
        // They are of the parameters left out.
        schema.remove("$defs");
    }
    schema
}

/// The definitions the tools described so far wrote whole, each with the tool's name.
#[derive(Debug, Default)]
pub(super) struct WrittenDefinitions(Vec<(String, String)>);

impl WrittenDefinitions {
    /// The schema of the method's parameters as a model writes them: a window may be left out,
    /// since the server names the app's only one, but not of a point, which is a place in one run
    /// of it; and the `os` input path is not offered, since the server has no lane to take it.
    pub(super) fn params(&mut self, row: &Row) -> Value {
        let mut schema = taken(row);
        // A pointer adds no key where the schema has none.
        let mut at = |pointer: &str, edit: &dyn Fn(&mut Value)| {
            if let Some(place) = schema.pointer_mut(pointer) {
                edit(place);
            }
        };
        let without_window = |required: &mut Value| {
            if let Some(required) = required.as_array_mut() {
                required.retain(|name| name != "window");
            }
        };
        at("/required", &without_window);
        // Where the method itself lets it be left out, it says what that means.
        if row.needs_window() {
            at("/properties/window", &|window| {
                window["description"] =
                    json!("The window (`w1@7f2m`); the app's only one when left out.");
            });
        }
        if row.name == AppLaunch::NAME {
            at("/properties/target", &|target| {
                target["description"] = json!(
                    "Where to run the project's app: `desktop` for this machine, or a device as \
                     `flui devices` names it (`browser:chrome`, `emulator-5554`)."
                );
            });
        }
        at("/properties/snapshot", &|snapshot| {
            snapshot["description"] =
                json!("Read back once the app settled: `delta` when left out.");
            if let Some(snapshot) = snapshot.as_object_mut() {
                snapshot.remove("default");
            }
        });
        // A place in one run of the app, which only a handle beside it says.
        if row.counts_since() {
            at(&format!("/properties/{SINCE}"), &|since| {
                let said = since["description"].as_str().unwrap_or_default();
                since["description"] =
                    json!(format!("{}; needs `window`.", said.trim_end_matches('.')));
            });
        }
        // The one of a target, and each that raw input goes to.
        at("/$defs/LogicalPoint", &|point| {
            point["description"] = json!(
                "A point of the window; needs `window`, unless an element's handle is named."
            );
        });
        at("/$defs/ElementRef", &|element| {
            element["description"] =
                json!("`w1/e12@7f2m`, or `e12@7f2m` in the app's only window.");
        });
        at("/$defs/TrailEntryId", &|entry| {
            entry["description"] = json!("`t47@7f2m`, as a trail names an entry.");
        });
        at("/$defs/DialogId", &|dialog| {
            dialog["description"] = json!("`d3@7f2m`, as `window_dialog` names it.");
        });
        at("/$defs/InspectHandle", &|node| {
            node["description"] = json!("`v3.2@7f2m`, as the `inspect_` tools name a node.");
        });
        at("/$defs/InputPath/oneOf", &|paths| {
            if let Some(paths) = paths.as_array_mut() {
                paths.retain(|path| path["const"] != "os");
            }
        });
        let_marks(&mut schema);
        rewrite(&mut schema, Of::Params);
        strip_nested_closed_objects(&mut schema);
        self.refer(&mut schema, &row.method().tool_name());
        // The type's own description says what the tool's does.
        let entries = schema
            .as_object_mut()
            .expect("BUG: a method's parameters are an object");
        entries.remove("description");
        // A method of no parameters has no `properties`, which some clients refuse.
        let properties = entries.entry("properties").or_insert_with(|| json!({}));
        if let Some((name, schema)) = budget::parameter(row) {
            properties[name] = schema;
        }
        entries.insert("additionalProperties".to_owned(), json!(false));
        schema
    }

    /// Shortens each long definition of `schema` that an earlier tool wrote whole, and drops the
    /// definitions only those used.
    fn refer(&mut self, schema: &mut Value, tool: &str) {
        let Some(Value::Object(mut definitions)) = schema
            .as_object_mut()
            .and_then(|entries| entries.remove("$defs"))
        else {
            return;
        };
        for (name, definition) in &mut definitions {
            let known = self.0.iter().find(|(known, _)| known == name);
            if let Some((_, tool)) = known {
                *definition = shortened(definition, tool);
            }
        }
        let used = reachable(schema, &definitions);
        definitions.retain(|name, _| used.contains(name));
        for (name, definition) in &definitions {
            let is_written = self.0.iter().any(|(known, _)| known == name);
            if !is_written && definition.to_string().len() > LONG {
                self.0.push((name.clone(), tool.to_owned()));
            }
        }
        if !definitions.is_empty() {
            schema["$defs"] = Value::Object(definitions);
        }
    }
}

/// The schema of what the method answers with, or the error object: what a client checks a result
/// by, without prose, since a model reads the result itself. `None` for an answer in lines,
/// which is text.
pub(super) fn of_answer(row: &Row) -> Option<Value> {
    if row.is_lines() {
        return None;
    }
    let mut schema = row.answer_schema();
    let_marks(&mut schema);
    rewrite(&mut schema, Of::Answer);
    Some(schema)
}

/// Lets a handle carry the run it is of (`w1/e12@7f2m`), which the protocol's own pattern does not: a
/// client may hold an answer, or a call, to the schema.
fn let_marks(schema: &mut Value) {
    for handle in HANDLES {
        let place = schema.pointer_mut(&format!("/$defs/{handle}"));
        if let Some(handle) = place.and_then(Value::as_object_mut) {
            handle.remove("pattern");
        }
    }
}

/// Whether the method's answer can carry a reading of the tree after it: a model that names none
/// gets what changed.
pub(super) fn reads_back(row: &Row) -> bool {
    row.takes("snapshot")
}

/// `definition` by what it is for, the names of its properties, and the `tool` that has the rest.
fn shortened(definition: &Value, tool: &str) -> Value {
    let mut said = definition["description"]
        .as_str()
        .map_or_default(|description| format!("{description}. "));
    said.push_str("See `");
    said.push_str(tool);
    said.push('`');
    let names: Vec<String> = definition["properties"]
        .as_object()
        .into_iter()
        .flat_map(|properties| properties.keys())
        .map(|name| format!("`{name}`"))
        .collect();
    if !names.is_empty() {
        said.push_str(" for ");
        said.push_str(&names.join(", "));
    }
    let mut short = json!({ "description": said });
    if !definition["type"].is_null() {
        short["type"] = definition["type"].clone();
    }
    short
}

/// The names of the definitions `schema` refers to, directly or through another.
fn reachable(schema: &Value, definitions: &Map<String, Value>) -> BTreeSet<String> {
    fn visit(schema: &Value, definitions: &Map<String, Value>, found: &mut BTreeSet<String>) {
        match schema {
            Value::Object(entries) => {
                if let Some(Value::String(reference)) = entries.get("$ref")
                    && let Some(name) = reference.strip_prefix("#/$defs/")
                    && found.insert(name.to_owned())
                    && let Some(definition) = definitions.get(name)
                {
                    visit(definition, definitions, found);
                }
                for value in entries.values() {
                    visit(value, definitions, found);
                }
            }
            Value::Array(items) => {
                for item in items {
                    visit(item, definitions, found);
                }
            }
            _ => {}
        }
    }
    let mut found = BTreeSet::new();
    visit(schema, definitions, &mut found);
    found
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Of {
    Params,
    Answer,
}

fn rewrite(schema: &mut Value, of: Of) {
    match schema {
        Value::Object(entries) => {
            entries.values_mut().for_each(|value| rewrite(value, of));
            rewrite_object(entries, of);
        }
        Value::Array(items) => items.iter_mut().for_each(|item| rewrite(item, of)),
        _ => {}
    }
}

/// Drops `"additionalProperties": false` from plain nested struct objects before the tool's root
/// input object marks itself closed: `serde` refuses unknown fields at deserialization, while
/// `join_members` unions (which carry `minProperties`/`maxProperties`) keep their closure marker.
fn strip_nested_closed_objects(schema: &mut Value) {
    match schema {
        Value::Object(entries) => {
            if entries.get("additionalProperties") == Some(&Value::Bool(false))
                && !entries.contains_key("minProperties")
                && !entries.contains_key("maxProperties")
            {
                entries.remove("additionalProperties");
            }
            for value in entries.values_mut() {
                strip_nested_closed_objects(value);
            }
        }
        Value::Array(items) => {
            for item in items {
                strip_nested_closed_objects(item);
            }
        }
        _ => {}
    }
}

/// Rewrites one schema whose parts are rewritten. A map of schemas by name (`properties`,
/// `$defs`) passes through: its values are no strings and no arrays, whatever the names are.
fn rewrite_object(entries: &mut Map<String, Value>, of: Of) {
    for key in ["$schema", "title", "format"] {
        if entries.get(key).is_some_and(Value::is_string) {
            entries.remove(key);
        }
    }
    if let Some(Value::String(description)) = entries.get_mut("description") {
        *description = plain(description);
        if of == Of::Answer || description.is_empty() {
            entries.remove("description");
        }
    }
    if let Some(Value::Object(properties)) = entries.get_mut("properties") {
        for (name, property) in properties {
            let says_the_name = property["description"]
                .as_str()
                .is_some_and(|description| is_name(description, name));
            if says_the_name && let Some(property) = property.as_object_mut() {
                property.remove("description");
            }
        }
    }
    for key in ["oneOf", "anyOf"] {
        if let Some(Value::Array(mut alternatives)) = entries.remove(key) {
            if of == Of::Params {
                alternatives.retain(|alternative| alternative["type"] != "null");
            }
            join_constants(&mut alternatives);
            join_tagged(&mut alternatives);
            join_members(&mut alternatives);
            match <[Value; 1]>::try_from(alternatives) {
                Ok([Value::Object(only)]) => {
                    for (key, value) in only {
                        entries.entry(key).or_insert(value);
                    }
                }
                Ok([only]) => {
                    entries.insert(key.to_owned(), json!([only]));
                }
                Err(alternatives) => {
                    entries.insert(key.to_owned(), Value::Array(alternatives));
                }
            }
        }
    }
    if of == Of::Params
        && let Some(Value::Array(types)) = entries.get_mut("type")
    {
        types.retain(|name| name != "null");
        if let [only] = types.as_slice() {
            let only = only.clone();
            entries.insert("type".to_owned(), only);
        }
    }
}

/// Whether `description` says no more than the property's name does: "The role" of `role`.
fn is_name(description: &str, name: &str) -> bool {
    let words = description
        .strip_prefix("The ")
        .or_else(|| description.strip_prefix("Which "))
        .unwrap_or(description);
    words.eq_ignore_ascii_case(&name.replace('_', " "))
}

/// Makes the alternatives that are each one string a single one that lists them.
fn join_constants(alternatives: &mut Vec<Value>) {
    let is_constant = |alternative: &Value| alternative["const"].is_string();
    let Some(first) = alternatives.iter().position(is_constant) else {
        return;
    };
    let names: Vec<Value> = alternatives
        .iter()
        .filter(|alternative| is_constant(alternative))
        .map(|alternative| alternative["const"].clone())
        .collect();
    alternatives.retain(|alternative| !is_constant(alternative));
    alternatives.insert(first, json!({ "type": "string", "enum": names }));
}

/// Makes the alternatives that are each an object of one property, its tag, a single object that
/// has exactly one of those properties.
fn join_members(alternatives: &mut Vec<Value>) {
    let member = |alternative: &Value| {
        let properties = alternative["properties"].as_object()?;
        let (name, _) = properties.iter().next()?;
        let is_member = properties.len() == 1
            && alternative["required"] == json!([name])
            && alternative["additionalProperties"] == false;
        is_member.then(|| name.clone())
    };
    let Some(first) = alternatives.iter().position(|it| member(it).is_some()) else {
        return;
    };
    let mut properties = Map::new();
    alternatives.retain_mut(|alternative| {
        let Some(name) = member(alternative) else {
            return true;
        };
        let mut property = alternative["properties"][&name].take();
        if let Some(property) = property.as_object_mut()
            && let Some(description) = alternative.get("description")
        {
            property
                .entry("description")
                .or_insert_with(|| description.clone());
        }
        properties.insert(name, property);
        false
    });
    if properties.len() > 1 {
        alternatives.insert(
            first,
            json!({
                "type": "object",
                "properties": properties,
                "additionalProperties": false,
                "minProperties": 1,
                "maxProperties": 1,
            }),
        );
    } else {
        for (name, property) in properties {
            alternatives.insert(
                first,
                json!({
                    "type": "object",
                    "properties": { name.as_str(): property },
                    "additionalProperties": false,
                    "required": [name],
                }),
            );
        }
    }
}

/// Joins alternatives that are the same object but for the constant of one property, its tag:
/// that property then lists the constants. What each tag means is lost with its description.
fn join_tagged(alternatives: &mut Vec<Value>) {
    let mut joined: Vec<Value> = Vec::with_capacity(alternatives.len());
    for alternative in alternatives.drain(..) {
        let into = joined.iter_mut().find_map(|known| {
            let tag = tag_apart(known, &alternative)?;
            Some((known, tag))
        });
        let Some((known, tag)) = into else {
            joined.push(alternative);
            continue;
        };
        let constant = alternative["properties"][&tag]["const"].clone();
        if let Some(known) = known.as_object_mut() {
            known.remove("description");
        }
        let property = &mut known["properties"][&tag];
        if let Some(constants) = property["enum"].as_array_mut() {
            constants.push(constant);
        } else {
            *property = json!({ "type": "string", "enum": [property["const"], constant] });
        }
    }
    *alternatives = joined;
}

/// The property by whose constant alone `other` differs from `known`, prose apart.
fn tag_apart(known: &Value, other: &Value) -> Option<String> {
    let properties = |schema: &Value| schema["properties"].as_object().cloned();
    let (known_properties, other_properties) = (properties(known)?, properties(other)?);
    if known["required"] != other["required"]
        || known["additionalProperties"] != other["additionalProperties"]
        || !known_properties.keys().eq(other_properties.keys())
    {
        return None;
    }
    let mut apart = known_properties
        .iter()
        .zip(other_properties.values())
        .filter(|((_, known), other)| !is_same_type(known, other))
        .map(|((name, known), other)| (name, known, other));
    let (name, known, other) = apart.next()?;
    let is_tag =
        (known["const"].is_string() || known["enum"].is_array()) && other["const"].is_string();
    (is_tag && apart.next().is_none()).then(|| name.clone())
}

fn is_same_type(one: &Value, other: &Value) -> bool {
    let bare = |schema: &Value| {
        let mut schema = schema.clone();
        if let Some(entries) = schema.as_object_mut() {
            entries.remove("description");
        }
        schema
    };
    bare(one) == bare(other)
}
