//! What the protocol's own schema says stands at each place of a method's parameters and output:
//! which strings are handles, the positions a replay renumbers, and which are text or a word of
//! the protocol's, which a redaction tells apart.
//!
//! A handle is a field whose schema is `WindowId`, `ElementId` or `ElementRef`, alone, optional
//! or in a list. The same field name can be a handle in one type and text in another (a node's
//! `id` is an element handle, an input source's `id` is the caller's name for it), so the
//! position is found by walking the value along its method's schema, never by the field's name.
//! Where the schema offers alternatives (an optional value, a tagged enum), every one is
//! followed: no two alternatives of one choice type a field of the same name as a handle in one
//! and as anything else in the other (`trace::no_alternative_types_a_field_two_ways` holds the
//! schema to it), so a field a value carries is a handle in every alternative or in none.

use std::collections::{BTreeMap, BTreeSet};

use flui_protocol::method::{
    EventsSubscribe, EventsUnsubscribe, Method as _, RecordingStart, RecordingStop,
};
use serde_json::{Map, Value};

/// The definitions a handle's schema refers to.
const HANDLE_DEFINITIONS: [&str; 3] = [
    "#/$defs/WindowId",
    "#/$defs/ElementId",
    "#/$defs/ElementRef",
];

/// How deep a walk follows a value before it stops: a tree read is far shallower, and a value
/// past it names no handle a replay pairs.
const MAX_DEPTH: usize = 256;

/// The schemas of each method's parameters and output and of an event line, and the definitions
/// they refer to.
#[derive(Debug)]
pub(crate) struct WireSchema {
    methods: BTreeMap<&'static str, (Value, Value)>,
    event: Value,
    definitions: Map<String, Value>,
}

impl WireSchema {
    /// The schema of every method of the protocol's table.
    pub(crate) fn of_the_protocol() -> Self {
        let mut generator = schemars::generate::SchemaSettings::draft2020_12().into_generator();
        let mut methods = BTreeMap::new();
        let to_value = |schema: schemars::Schema| serde_json::to_value(schema).unwrap_or_default();
        macro_rules! method_schemas {
            ($(
                $(#[$meta:meta])*
                $ty:ident = $name:literal, $served:ident $(($scope:ident))?, $effect:ident, $($leaves:ident)+, $tier:ident,
                    $params:ty => $output:ty;
            )+) => {$(
                methods.insert(
                    $name,
                    (
                        to_value(generator.subschema_for::<$params>()),
                        to_value(generator.subschema_for::<$output>()),
                    ),
                );
            )+};
        }
        flui_protocol::for_each_method!(method_schemas);
        let event = to_value(generator.subschema_for::<flui_protocol::events::Event>());
        Self {
            methods,
            event,
            definitions: generator.take_definitions(true),
        }
    }

    /// The place of `method`'s output when `output`, else of its parameters; none for a method the
    /// table does not have.
    pub(crate) fn method(&self, method: &str, output: bool) -> Option<Place<'_>> {
        let (params, result) = self.methods.get(method)?;
        Some(self.place([if output { result } else { params }]))
    }

    /// The place of a whole event line.
    pub(crate) fn event(&self) -> Place<'_> {
        self.place([&self.event])
    }

    /// The place `schemas` describe, every alternative of each in it.
    fn place<'a>(&'a self, schemas: impl IntoIterator<Item = &'a Value>) -> Place<'a> {
        let mut place = Place {
            wire: self,
            schemas: Vec::new(),
        };
        let mut open: Vec<&Value> = schemas.into_iter().collect();
        while let Some(schema) = open.pop() {
            let schema = self.resolve(schema);
            // A choice that comes back to itself adds nothing the second time.
            if place
                .schemas
                .iter()
                .any(|known| std::ptr::eq(*known, schema))
            {
                continue;
            }
            place.schemas.push(schema);
            for key in ["anyOf", "oneOf", "allOf"] {
                let options = schema.get(key).and_then(Value::as_array);
                open.extend(options.into_iter().flatten());
            }
        }
        place
    }

    /// The JSON pointers of the handles in `value`, `method`'s output when `output`, else its
    /// parameters; none for a method the table does not have.
    pub(crate) fn handles(&self, method: &str, output: bool, value: &Value) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        if let Some((params, result)) = self.methods.get(method) {
            let schema = if output { result } else { params };
            self.walk(value, schema, String::new(), 0, &mut found);
        }
        found
    }

    fn resolve<'a>(&'a self, schema: &'a Value) -> &'a Value {
        let mut schema = schema;
        for _ in 0..MAX_DEPTH {
            let Some(reference) = schema.get("$ref").and_then(Value::as_str) else {
                break;
            };
            let Some(definition) = reference
                .strip_prefix("#/$defs/")
                .and_then(|name| self.definitions.get(name))
            else {
                break;
            };
            schema = definition;
        }
        schema
    }

    fn walk(
        &self,
        value: &Value,
        schema: &Value,
        pointer: String,
        depth: usize,
        found: &mut BTreeSet<String>,
    ) {
        if depth > MAX_DEPTH {
            return;
        }
        if schema
            .get("$ref")
            .and_then(Value::as_str)
            .is_some_and(|reference| HANDLE_DEFINITIONS.contains(&reference))
        {
            if value.is_string() {
                found.insert(pointer);
            }
            return;
        }
        let schema = self.resolve(schema);
        for key in ["anyOf", "oneOf", "allOf"] {
            if let Some(options) = schema.get(key).and_then(Value::as_array) {
                for option in options {
                    self.walk(value, option, pointer.clone(), depth + 1, found);
                }
            }
        }
        match value {
            Value::Object(fields) => {
                let properties = schema.get("properties").and_then(Value::as_object);
                let additional = schema
                    .get("additionalProperties")
                    .filter(|extra| extra.is_object());
                for (key, child) in fields {
                    let child_schema = properties
                        .and_then(|properties| properties.get(key))
                        .or(additional);
                    if let Some(child_schema) = child_schema {
                        let escaped = key.replace('~', "~0").replace('/', "~1");
                        self.walk(
                            child,
                            child_schema,
                            format!("{pointer}/{escaped}"),
                            depth + 1,
                            found,
                        );
                    }
                }
            }
            Value::Array(items) => {
                if let Some(item_schema) = schema.get("items").filter(|items| items.is_object()) {
                    for (index, item) in items.iter().enumerate() {
                        self.walk(
                            item,
                            item_schema,
                            format!("{pointer}/{index}"),
                            depth + 1,
                            found,
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

/// What a string of the wire is, by its schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WireString {
    /// Any string.
    Free,
    /// One of the protocol's own: a word of a vocabulary, a handle, a string of a pattern.
    Closed,
}

/// A place in a value of the wire: every schema that may describe what stands there.
pub(crate) struct Place<'a> {
    wire: &'a WireSchema,
    schemas: Vec<&'a Value>,
}

impl<'a> Place<'a> {
    /// The place of the field `name` of what stands here; one the protocol does not describe
    /// when it has no such field.
    pub(crate) fn field(&self, name: &str) -> Place<'a> {
        self.wire.place(self.schemas.iter().filter_map(|schema| {
            schema
                .get("properties")
                .and_then(|properties| properties.get(name))
                .or_else(|| schema.get("additionalProperties"))
        }))
    }

    /// The place of an item of the list that stands here.
    pub(crate) fn item(&self) -> Place<'a> {
        self.wire
            .place(self.schemas.iter().filter_map(|schema| schema.get("items")))
    }

    /// What a string that stands here is; none when the protocol has no string here.
    pub(crate) fn string(&self) -> Option<WireString> {
        let mut found = None;
        for schema in &self.schemas {
            let closed = ["const", "enum", "pattern"]
                .iter()
                .any(|key| schema.get(*key).is_some());
            let string = match schema.get("type") {
                Some(Value::String(kind)) => kind == "string",
                Some(Value::Array(kinds)) => kinds.iter().any(|kind| kind == "string"),
                _ => closed,
            };
            if string && !closed {
                return Some(WireString::Free);
            }
            if string {
                found = Some(WireString::Closed);
            }
        }
        found
    }
}

/// What a call leaves held under a number its window mints: the run's, as a handle is, though its
/// schema is a plain integer.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct HoldNumber {
    /// The field that names it, in the answer that mints it and the parameters that name it.
    pub(crate) field: &'static str,
    /// The method whose answer mints it.
    minted_by: &'static str,
    /// The method whose parameters name it.
    named_by: &'static str,
}

const HOLD_NUMBERS: [HoldNumber; 2] = [
    HoldNumber {
        field: "recording",
        minted_by: RecordingStart::NAME,
        named_by: RecordingStop::NAME,
    },
    HoldNumber {
        field: "subscription",
        minted_by: EventsSubscribe::NAME,
        named_by: EventsUnsubscribe::NAME,
    },
];

/// A hold of a recorded run: the field its number stands in, the window that minted it (none for
/// a subscription to the app's events) and the number there.
pub(crate) type RecordedHold = (&'static str, Option<String>, u64);

impl HoldNumber {
    /// The number `method`'s answer mints, when it mints one.
    pub(crate) fn minted_by(method: &str) -> Option<&'static Self> {
        HOLD_NUMBERS.iter().find(|hold| hold.minted_by == method)
    }

    /// The number `method`'s parameters name, when they name one.
    pub(crate) fn named_by(method: &str) -> Option<&'static Self> {
        HOLD_NUMBERS.iter().find(|hold| hold.named_by == method)
    }

    /// The hold `value`, such an answer or such parameters, names.
    pub(crate) fn read(&self, value: &Value) -> Option<RecordedHold> {
        let number = value.get(self.field)?.as_u64()?;
        let window = value.get("window").and_then(Value::as_str);
        Some((self.field, window.map(str::to_owned), number))
    }
}
