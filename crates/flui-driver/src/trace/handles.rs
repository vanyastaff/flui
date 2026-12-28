//! What the protocol's own schema says stands at each place of a method's parameters and output:
//! which strings are handles, the positions a replay renumbers and a front end marks with the run
//! they are of, and which are text or a word of the protocol's, which a redaction tells apart.
//!
//! A handle is a field whose schema is one of [`HANDLES`], alone, optional or in a list. The same
//! field name can be a handle in one type and text in another (a node's `id` is an element handle,
//! an input source's `id` is the caller's name for it), so the position is found by walking the value
//! along its method's schema, never by the field's name.
//! Where the schema offers alternatives (an optional value, a tagged enum), every one is
//! followed: no two alternatives of one choice type a field of the same name as a handle in one
//! and as anything else in the other (`trace::no_alternative_types_a_field_two_ways` holds the
//! schema to it), so a field a value carries is a handle in every alternative or in none.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use flui_protocol::dialog::DialogId;
use flui_protocol::error::HandleKind;
use flui_protocol::inspect::InspectHandle;
use flui_protocol::method::{
    EventsSubscribe, EventsUnsubscribe, Method as _, PerfStart, PerfStop, RecordingStart,
    RecordingStop,
};
use flui_protocol::trail::TrailEntryId;
use flui_protocol::tree::{ElementId, ElementRef, WindowId};
use serde_json::{Map, Value};

/// The definitions of a handle's schema.
pub(crate) const HANDLES: [&str; 6] = [
    "WindowId",
    "ElementId",
    "ElementRef",
    "TrailEntryId",
    "InspectHandle",
    "DialogId",
];

/// What `handle` names, a window, an element of one, an entry of the application's trail or a node of
/// an inspected tree; `None` when it is no handle.
pub(crate) fn kind_of(handle: &str) -> Option<HandleKind> {
    if handle.parse::<WindowId>().is_ok() {
        return Some(HandleKind::Window);
    }
    if handle.parse::<TrailEntryId>().is_ok() {
        return Some(HandleKind::TrailEntry);
    }
    if handle.parse::<DialogId>().is_ok() {
        return Some(HandleKind::Dialog);
    }
    if handle.parse::<InspectHandle>().is_ok() {
        return Some(HandleKind::InspectNode);
    }
    let is_element = handle.parse::<ElementId>().is_ok() || handle.parse::<ElementRef>().is_ok();
    is_element.then_some(HandleKind::Element)
}

/// The definition of what an act is aimed at.
const TARGET: &str = "Target";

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
    /// The definitions that have an `x` and a `y` and no extent: a point, or an input event at one.
    points: Vec<String>,
}

impl WireSchema {
    /// The schema of every method of the protocol's table, made once.
    pub(crate) fn of_the_protocol() -> &'static Self {
        static SCHEMA: LazyLock<WireSchema> = LazyLock::new(WireSchema::generate);
        &SCHEMA
    }

    fn generate() -> Self {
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
        let definitions = generator.take_definitions(true);
        let has = |schema: &Value, field: &str| schema["properties"].get(field).is_some();
        let points = definitions
            .iter()
            .filter(|(_, schema)| has(schema, "x") && has(schema, "y") && !has(schema, "width"))
            .map(|(name, _)| name.clone())
            .collect();
        Self {
            methods,
            event,
            definitions,
            points,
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
        let mut found = self.places_of(&HANDLES, method, output, value);
        found.retain(|place| value.pointer(place).is_some_and(Value::is_string));
        found
    }

    /// The JSON pointers of what `params`, the parameters of `method`, are aimed at: an element, a
    /// locator or a point; none for a method the table does not have.
    pub(crate) fn targets(&self, method: &str, params: &Value) -> BTreeSet<String> {
        self.places_of(&[TARGET], method, false, params)
    }

    /// The JSON pointers of the points of a window that `params`, the parameters of `method`, name:
    /// the one a target is, and each that raw input goes to. A rectangle is none, as the part of a
    /// window a picture is taken of.
    pub(crate) fn points(&self, method: &str, params: &Value) -> BTreeSet<String> {
        let points: Vec<&str> = self.points.iter().map(String::as_str).collect();
        self.places_of(&points, method, false, params)
    }

    /// The JSON pointers of what one of `definitions` describes in `value`, `method`'s output when
    /// `output`, else its parameters.
    fn places_of(
        &self,
        definitions: &[&str],
        method: &str,
        output: bool,
        value: &Value,
    ) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        if let Some((params, result)) = self.methods.get(method) {
            let schema = if output { result } else { params };
            self.walk(definitions, value, schema, String::new(), 0, &mut found);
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
        definitions: &[&str],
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
            .and_then(|reference| reference.strip_prefix("#/$defs/"))
            .is_some_and(|name| definitions.contains(&name))
        {
            found.insert(pointer);
            return;
        }
        let schema = self.resolve(schema);
        for key in ["anyOf", "oneOf", "allOf"] {
            if let Some(options) = schema.get(key).and_then(Value::as_array) {
                for option in options {
                    self.walk(
                        definitions,
                        value,
                        option,
                        pointer.clone(),
                        depth + 1,
                        found,
                    );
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
                            definitions,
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
                            definitions,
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
                // A type that takes no other field has none here.
                .or_else(|| {
                    schema
                        .get("additionalProperties")
                        .filter(|extra| **extra != Value::Bool(false))
                })
        }))
    }

    /// The place of an item of the list that stands here.
    pub(crate) fn item(&self) -> Place<'a> {
        self.wire
            .place(self.schemas.iter().filter_map(|schema| schema.get("items")))
    }

    /// Whether the protocol describes what stands here.
    pub(crate) fn is_known(&self) -> bool {
        !self.schemas.is_empty()
    }

    /// Whether the protocol describes all of `value`, which stands here: reading it drops a field that is not
    /// described, and what was asked is then something else. A null says nothing, so it is described.
    pub(crate) fn describes(&self, value: &Value) -> bool {
        if value.is_null() || self.schemas.contains(&&Value::Bool(true)) {
            return true;
        }
        self.is_known()
            && match value {
                Value::Object(fields) => {
                    let kind = self.of_its_kind(fields);
                    fields
                        .iter()
                        .all(|(name, field)| kind.field(name).describes(field))
                }
                Value::Array(items) => {
                    let place = self.item();
                    items.iter().all(|item| place.describes(item))
                }
                _ => true,
            }
    }

    /// This place without the alternatives that `fields` are not: those whose tag (`type`, `match`) is another.
    fn of_its_kind(&self, fields: &serde_json::Map<String, Value>) -> Place<'a> {
        let is_another = |schema: &Value| {
            let properties = schema.get("properties").and_then(Value::as_object);
            properties.into_iter().flatten().any(|(name, property)| {
                let tag = property.get("const");
                tag.is_some_and(|tag| fields.get(name).is_some_and(|given| given != tag))
            })
        };
        let schemas = self.schemas.iter().copied();
        Place {
            wire: self.wire,
            schemas: schemas.filter(|schema| !is_another(schema)).collect(),
        }
    }

    /// Whether a text match stands here, whose `match` is a word of the protocol's.
    pub(crate) fn is_text_match(&self) -> bool {
        self.field("match").string() == Some(WireString::Closed)
    }

    /// What a string that stands here is; none when the protocol has no string here.
    pub(crate) fn string(&self) -> Option<WireString> {
        let mut found = None;
        for schema in &self.schemas {
            let closed = ["const", "pattern"]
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

/// A call that leaves something held until a later call names it: by the number its window minted,
/// which is the run's as a handle is, though its schema is a plain integer, or by the window
/// alone, which holds one.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Hold {
    /// The field its number stands in, in the answer that starts it and the parameters that stop
    /// it; none for a hold a window has once.
    pub(crate) number: Option<&'static str>,
    started_by: &'static str,
    stopped_by: &'static str,
}

const HOLDS: [Hold; 3] = [
    Hold {
        number: Some("recording"),
        started_by: RecordingStart::NAME,
        stopped_by: RecordingStop::NAME,
    },
    Hold {
        number: Some("subscription"),
        started_by: EventsSubscribe::NAME,
        stopped_by: EventsUnsubscribe::NAME,
    },
    Hold {
        number: None,
        started_by: PerfStart::NAME,
        stopped_by: PerfStop::NAME,
    },
];

/// One hold of a run.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct HeldAs {
    /// The method that starts it.
    pub(crate) started_by: &'static str,
    /// The window that holds it; none for a subscription to the app's events.
    pub(crate) window: Option<String>,
    /// Its number there, where it has one.
    pub(crate) number: Option<u64>,
}

impl Hold {
    /// The hold a call to `method` starts, when it starts one.
    pub(crate) fn started_by(method: &str) -> Option<&'static Self> {
        HOLDS.iter().find(|hold| hold.started_by == method)
    }

    /// The hold a call to `method` stops, when it stops one.
    pub(crate) fn stopped_by(method: &str) -> Option<&'static Self> {
        HOLDS.iter().find(|hold| hold.stopped_by == method)
    }

    /// What a start of `params` that answered `answer` left held.
    pub(crate) fn started(&self, params: &Value, answer: &Value) -> Option<HeldAs> {
        self.read(if self.number.is_some() {
            answer
        } else {
            params
        })
    }

    /// What a stop of `params` names.
    pub(crate) fn stopped(&self, params: &Value) -> Option<HeldAs> {
        self.read(params)
    }

    fn read(&self, value: &Value) -> Option<HeldAs> {
        let number = match self.number {
            Some(field) => Some(value.get(field)?.as_u64()?),
            None => None,
        };
        let window = value.get("window").and_then(Value::as_str);
        Some(HeldAs {
            started_by: self.started_by,
            window: window.map(str::to_owned),
            number,
        })
    }
}
