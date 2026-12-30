//! A method's flags, read off the JSON schema of its parameters, so a parameter the protocol
//! gains is a flag with no line written here.
//!
//! A property is `--<name>` with `-` for `_`. What it takes follows from its schema: a word of
//! a vocabulary, a number, a text, or, for the types [`notation`](super::notation) spells
//! briefly, their short form. An object whose every property may be left out is written as
//! those properties (`--max-depth`), a choice as one flag for each alternative that a word or a
//! short form says (`--appears`, `--settled`), and what is left as JSON.
//!
//! The element a gesture acts on, or a locator searches for, is the method's *subject*: it is
//! written whole (`--target`, `--locator`) or by its parts (`--role button --name Save`).

use clap::builder::{PossibleValuesParser, TypedValueParser as _, ValueParser};
use clap::{Arg, ArgAction, ArgGroup, ArgMatches, Command};
use serde_json::{Map, Value, json};

use super::notation;
use flui_driver::rows::schema::{Alternative, Property, Shape};

/// What a flag's value is written as.
#[derive(Debug, Clone)]
enum Notation {
    /// The flag alone: `true` where it is written.
    Switch,
    /// `true` or `false`, of a choice, where the flag alone would not say which.
    Bool,
    /// The flag alone, standing for this value.
    Constant(Value),
    /// One of these words.
    Words(Vec<String>),
    Integer,
    Number,
    Text,
    Window,
    Element,
    /// An element of the window the call names beside it.
    ElementId,
    /// An entry of the application's trail.
    TrailEntry,
    /// A change of a golden or a layout.
    Change,
    /// A dialog of a window.
    Dialog,
    /// A node of an inspected tree.
    InspectNode,
    Locator,
    Target,
    TextMatch,
    Point,
    Rect,
    /// A file of the machine this runs on, given by its path.
    File,
    /// The value of this one property of an object.
    Keyed(String, Box<Notation>),
    Json,
}

impl Notation {
    /// The notation of the type the protocol names `name`, for those with a short form.
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "WindowId" => Self::Window,
            "ElementId" => Self::ElementId,
            "ElementRef" => Self::Element,
            "TrailEntryId" => Self::TrailEntry,
            "InspectHandle" => Self::InspectNode,
            "DialogId" => Self::Dialog,
            "ChangeId" => Self::Change,
            "Locator" => Self::Locator,
            "Target" => Self::Target,
            "TextMatch" => Self::TextMatch,
            "LogicalPoint" => Self::Point,
            "LogicalRect" => Self::Rect,
            "FileGiven" => Self::File,
            "SaveAs" => Self::Keyed("name".to_owned(), Box::new(Self::Text)),
            _ => return None,
        })
    }

    /// The notation of `shape`: its type's short form, or what its schema says it is.
    fn of(shape: &Shape<'_>) -> Self {
        if let Some(named) = shape.name.and_then(Self::named) {
            return named;
        }
        if let Some(words) = shape.words() {
            return Self::Words(words);
        }
        match shape.kind() {
            Some("boolean") => Self::Switch,
            Some("integer") => Self::Integer,
            Some("number") => Self::Number,
            Some("string") => Self::Text,
            _ => Self::keyed(shape).unwrap_or(Self::Json),
        }
    }

    /// An object that needs one property, a word, is written as the word.
    fn keyed(shape: &Shape<'_>) -> Option<Self> {
        let mut needed = shape.properties().filter(|property| property.required);
        let (property, None) = (needed.next()?, needed.next()) else {
            return None;
        };
        let words = property.shape.words()?;
        Some(Self::Keyed(
            property.name.to_owned(),
            Box::new(Self::Words(words)),
        ))
    }

    /// What the value is called in the help.
    fn placeholder(&self) -> &'static str {
        match self {
            Self::Switch | Self::Constant(_) => "",
            Self::Words(_) => "WORD",
            Self::Bool => "true|false",
            Self::Integer => "N",
            Self::Number => "NUMBER",
            Self::Text | Self::TextMatch => "TEXT",
            Self::Window => "WINDOW",
            Self::Element | Self::ElementId => "ELEMENT",
            Self::TrailEntry => "ENTRY",
            Self::InspectNode => "NODE",
            Self::Dialog => "DIALOG",
            Self::Change => "CHANGE",
            Self::Locator => "LOCATOR",
            Self::Target => "TARGET",
            Self::Point => "X,Y",
            Self::Rect => "X,Y,WIDTH,HEIGHT",
            Self::File => "FILE",
            Self::Keyed(_, inner) => inner.placeholder(),
            Self::Json => "JSON",
        }
    }

    /// Whether a value may open with a minus sign, as `--at -3,8`.
    fn may_be_negative(&self) -> bool {
        matches!(self, Self::Number | Self::Point | Self::Rect)
    }

    /// Reads a value written in this notation.
    fn parser(&self) -> ValueParser {
        match self {
            Self::Switch | Self::Constant(_) => clap::value_parser!(bool),
            Self::Words(words) => words_parser(words, Value::String),
            Self::Keyed(key, inner) => {
                let key = key.clone();
                match &**inner {
                    Self::Words(words) => {
                        words_parser(words, move |word| json!({ key.as_str(): word }))
                    }
                    Self::Text => ValueParser::new(move |text: &str| {
                        Ok::<_, String>(json!({ key.as_str(): text }))
                    }),
                    _ => unreachable!("BUG: a keyed notation is made of words or a text"),
                }
            }
            Self::Bool => ValueParser::new(|text: &str| {
                text.parse::<bool>()
                    .map(Value::from)
                    .map_err(|error| error.to_string())
            }),
            Self::Integer => ValueParser::new(|text: &str| {
                text.parse::<u64>()
                    .map(Value::from)
                    .map_err(|error| error.to_string())
            }),
            Self::Number => ValueParser::new(|text: &str| {
                text.parse::<f64>()
                    .ok()
                    .and_then(serde_json::Number::from_f64)
                    .map(Value::Number)
                    .ok_or_else(|| format!("`{text}` is not a finite number"))
            }),
            Self::Text => ValueParser::new(|text: &str| Ok::<_, String>(Value::from(text))),
            Self::Window => ValueParser::new(notation::window),
            Self::Element => ValueParser::new(notation::element),
            Self::ElementId => ValueParser::new(notation::element_id),
            Self::TrailEntry => ValueParser::new(notation::trail_entry),
            Self::InspectNode => ValueParser::new(notation::inspect_node),
            Self::Dialog => ValueParser::new(notation::dialog),
            Self::Change => ValueParser::new(notation::change),
            Self::Locator => ValueParser::new(notation::locator),
            Self::Target => ValueParser::new(notation::target),
            Self::TextMatch => ValueParser::new(notation::text_match),
            Self::Point => ValueParser::new(notation::point),
            Self::Rect => ValueParser::new(notation::rect),
            Self::File => ValueParser::new(notation::file),
            Self::Json => ValueParser::new(notation::json_text),
        }
    }
}

/// Reads one of `words`, listed in the help and by the completions, as what `written` makes of
/// it.
fn words_parser(
    words: &[String],
    written: impl Fn(String) -> Value + Clone + Send + Sync + 'static,
) -> ValueParser {
    ValueParser::new(PossibleValuesParser::new(words.to_vec()).map(written))
}

/// One flag, and where in the parameters its value goes.
#[derive(Debug)]
struct Flag {
    /// Its long name, which is its id too.
    name: String,
    path: Vec<String>,
    notation: Notation,
    /// Repeated for each item of a list.
    many: bool,
    /// The call needs a value: a switch left out is `false`.
    required: bool,
    help: String,
    /// The flags it is an alternative of.
    choice: Option<String>,
    /// The flag it only makes sense beside.
    beside: Option<String>,
}

impl Flag {
    fn arg(&self) -> Arg {
        let arg = Arg::new(self.name.clone())
            .long(self.name.clone())
            .help(self.help.clone());
        let arg = match &self.notation {
            Notation::Switch | Notation::Constant(_) => arg.action(ArgAction::SetTrue),
            notation => {
                let arg = arg
                    .value_name(notation.placeholder())
                    .value_parser(notation.parser())
                    .required(self.required && self.choice.is_none())
                    // A text that opens with `-` is written `--text=-x`.
                    .allow_hyphen_values(notation.may_be_negative());
                if self.many {
                    arg.action(ArgAction::Append).num_args(1..)
                } else {
                    arg.action(ArgAction::Set)
                }
            }
        };
        match &self.beside {
            Some(other) => arg.requires(other.clone()),
            None => arg,
        }
    }

    /// The value written for it, if any.
    fn value(&self, matches: &ArgMatches) -> Option<Value> {
        match &self.notation {
            Notation::Switch => {
                let written = matches.get_flag(&self.name);
                (written || self.required).then_some(Value::Bool(written))
            }
            Notation::Constant(value) => matches.get_flag(&self.name).then(|| value.clone()),
            _ if self.many => {
                let mut items = Vec::new();
                for item in matches.get_many::<Value>(&self.name)? {
                    match item {
                        // `--reports @runs.json` may hold the whole list.
                        Value::Array(list) => items.extend(list.iter().cloned()),
                        one => items.push(one.clone()),
                    }
                }
                Some(Value::Array(items))
            }
            _ => matches.get_one::<Value>(&self.name).cloned(),
        }
    }
}

/// The element a method acts on or searches for: the property that names it, and the parts it
/// may be written by.
#[derive(Debug)]
struct Subject {
    /// `target`, which an element or a point can be too, or `locator`.
    property: &'static str,
    required: bool,
    /// The parts of a locator the method takes no flag of that name for.
    parts: Vec<Part>,
}

/// A part of a subject: its flag, and how it is read.
#[derive(Debug, Clone, Copy)]
struct Part {
    name: &'static str,
    notation: fn() -> Notation,
    help: &'static str,
    /// Whether it says what the subject is by itself, so none of the others goes with it.
    alone: bool,
}

const PARTS: [Part; 7] = [
    Part {
        name: "element",
        notation: || Notation::Element,
        help: "The element, as `flui drive window snapshot` names it",
        alone: true,
    },
    Part {
        name: "at",
        notation: || Notation::Point,
        help: "A point of the window, when nothing names the element",
        alone: true,
    },
    Part {
        name: "role",
        notation: || {
            let names = flui_protocol::wire::Role::ALL.iter();
            Notation::Words(names.map(|role| role.name().to_owned()).collect())
        },
        help: "The element's role",
        alone: false,
    },
    Part {
        name: "name",
        notation: || Notation::TextMatch,
        help: "The element's whole accessible name",
        alone: false,
    },
    Part {
        name: "identifier",
        notation: || Notation::Text,
        help: "The identifier the author gave the element",
        alone: false,
    },
    Part {
        name: "value",
        notation: || Notation::TextMatch,
        help: "The element's whole value",
        alone: false,
    },
    Part {
        name: "window",
        notation: || Notation::Window,
        help: "The window it is in; the app's only window when left out",
        alone: false,
    },
];

impl Subject {
    /// The subject `property` of a method whose own properties are `taken`.
    fn new(property: &'static str, required: bool, taken: &[&str]) -> Self {
        let parts = PARTS
            .into_iter()
            .filter(|part| !taken.contains(&part.name))
            .filter(|part| property == "target" || !matches!(part.name, "element" | "at"))
            .collect();
        Self {
            property,
            required,
            parts,
        }
    }

    fn whole(&self) -> Notation {
        if self.property == "target" {
            Notation::Target
        } else {
            Notation::Locator
        }
    }

    /// The parts that say which element, not only where to look.
    fn naming(&self) -> impl Iterator<Item = &Part> {
        self.parts.iter().filter(|part| part.name != "window")
    }

    fn args(&self, command: Command) -> Command {
        let whole = self.whole();
        let help = if self.property == "target" {
            "What to act on: an element (`w3/e12@7f2m`), a locator (`role=button,name=Save`) or JSON; \
             or say it by the flags below"
        } else {
            "What to look for: `role=button,name*=Save`, or JSON; or say it by the flags below"
        };
        let mut command = command.arg(
            Arg::new(self.property)
                .long(self.property)
                .help(help)
                .value_name(whole.placeholder())
                .value_parser(whole.parser())
                .conflicts_with_all(self.parts.iter().map(|part| part.name)),
        );
        for part in &self.parts {
            let notation = (part.notation)();
            // A point is in a window; an element's handle names its own.
            let rivals = self
                .parts
                .iter()
                .filter(|other| part.alone && other.name != part.name)
                .filter(|other| (part.name, other.name) != ("at", "window"))
                .map(|other| other.name);
            command = command.arg(
                Arg::new(part.name)
                    .long(part.name)
                    .help(part.help)
                    .value_name(notation.placeholder())
                    .value_parser(notation.parser())
                    .hide_possible_values(true)
                    .allow_hyphen_values(notation.may_be_negative())
                    .conflicts_with_all(rivals),
            );
        }
        command.group(
            ArgGroup::new("subject")
                .args(std::iter::once(self.property).chain(self.naming().map(|part| part.name)))
                .multiple(true)
                .required(self.required),
        )
    }

    fn value(&self, matches: &ArgMatches) -> Option<Value> {
        let written = |name: &str| matches.get_one::<Value>(name).cloned();
        if let Some(whole) = written(self.property) {
            return Some(whole);
        }
        let mut parts: Map<String, Value> = self
            .parts
            .iter()
            .filter_map(|part| Some((part.name.to_owned(), written(part.name)?)))
            .collect();
        if let Some(element) = parts.remove("element") {
            return Some(json!({ "element": element }));
        }
        if let Some(at) = parts.remove("at") {
            parts.insert("at".to_owned(), at);
            return Some(json!({ "point": parts }));
        }
        if parts.is_empty() {
            return None;
        }
        Some(if self.property == "target" {
            json!({ "locator": parts })
        } else {
            Value::Object(parts)
        })
    }
}

/// The flags of one method.
#[derive(Debug)]
pub(super) struct Flags {
    each: Vec<Flag>,
    subject: Option<Subject>,
    /// Flags exactly one of which is written: each choice's name, and whether it is needed.
    choices: Vec<(String, bool)>,
}

impl Flags {
    /// The flags of a method whose parameters are `schema`.
    pub(super) fn of(schema: &Value) -> Self {
        let root = Shape::root(schema);
        let taken: Vec<&str> = root.properties().map(|property| property.name).collect();
        let mut flags = Self {
            each: Vec::new(),
            subject: None,
            choices: Vec::new(),
        };
        for property in root.properties() {
            match (property.name, property.shape.name) {
                ("target", Some("Target")) => {
                    flags.subject = Some(Subject::new("target", property.required, &taken));
                }
                ("locator", Some("Locator")) => {
                    flags.subject = Some(Subject::new("locator", property.required, &taken));
                }
                _ => flags.add(&property, &[]),
            }
        }
        flags
    }

    /// The flags of `property`, inside the object at `within`.
    fn add(&mut self, property: &Property<'_>, within: &[String]) {
        let shape = &property.shape;
        let path: Vec<String> = within
            .iter()
            .cloned()
            .chain([property.name.to_owned()])
            .collect();
        let flag = |notation| Flag {
            name: property.name.replace('_', "-"),
            path: path.clone(),
            notation,
            many: false,
            required: property.required,
            help: property.help(),
            choice: None,
            beside: None,
        };
        // The path a gesture takes, and whether another may stand in for it.
        if shape.name == Some("InputPolicy") {
            let named = |name: &str| {
                let member = shape.properties().find(|member| member.name == name);
                member.expect("BUG: an input policy prefers a path and may require it")
            };
            let (prefer, require) = (named("prefer"), named("require"));
            let at = |name: &str| path.iter().cloned().chain([name.to_owned()]).collect();
            self.each.push(Flag {
                path: at(prefer.name),
                required: false,
                help: prefer.help(),
                ..flag(Notation::of(&prefer.shape))
            });
            self.each.push(Flag {
                name: "require".to_owned(),
                path: at(require.name),
                required: false,
                help: format!("With --{}: {}", property.name, require.help()),
                beside: Some(property.name.replace('_', "-")),
                ..flag(Notation::Switch)
            });
            return;
        }
        if let Some(item) = shape.item() {
            self.each.push(Flag {
                many: true,
                ..flag(Notation::of(&item))
            });
            return;
        }
        let notation = Notation::of(shape);
        if !matches!(notation, Notation::Json) {
            // A window left out is the app's only one, which the call finds.
            let required = property.required && !matches!(notation, Notation::Window);
            self.each.push(Flag {
                required,
                ..flag(notation)
            });
            return;
        }
        let members: Vec<_> = shape.properties().collect();
        if !members.is_empty() && members.iter().all(|member| !member.required) {
            for member in &members {
                self.add(member, &path);
            }
            return;
        }
        let whole = property.name.replace('_', "-");
        for alternative in shape.alternatives() {
            let mut many = false;
            let (name, value, help) = match alternative {
                Alternative::Word(word, help) => {
                    (word, Notation::Constant(Value::from(word)), help)
                }
                Alternative::Member(member) => {
                    // A list of files is a flag repeated; any other list is JSON.
                    let file = (member.shape.item().map(|item| Notation::of(&item)))
                        .filter(|item| matches!(item, Notation::File));
                    many = file.is_some();
                    let value = file.unwrap_or_else(|| Notation::of(&member.shape));
                    let value = match value {
                        Notation::Json => continue,
                        Notation::Switch => Notation::Bool,
                        value => value,
                    };
                    (member.name, value, member.help())
                }
            };
            let path = match &value {
                Notation::Constant(_) => path.clone(),
                _ => path.iter().cloned().chain([name.to_owned()]).collect(),
            };
            self.each.push(Flag {
                name: name.replace('_', "-"),
                path,
                help,
                many,
                choice: Some(whole.clone()),
                ..flag(value)
            });
        }
        let choice = self
            .each
            .iter()
            .any(|flag| flag.choice.as_deref() == Some(&whole));
        if choice {
            self.choices.push((whole.clone(), property.required));
        }
        self.each.push(Flag {
            choice: choice.then_some(whole),
            ..flag(Notation::Json)
        });
    }

    /// `command` with these flags.
    pub(super) fn args(&self, mut command: Command) -> Command {
        if let Some(subject) = &self.subject {
            command = subject.args(command);
        }
        for flag in &self.each {
            command = command.arg(flag.arg());
        }
        for (choice, required) in &self.choices {
            let members = self
                .each
                .iter()
                .filter(|flag| flag.choice.as_ref() == Some(choice));
            command = command.group(
                ArgGroup::new(format!("{choice}-choice"))
                    .args(members.map(|flag| flag.name.clone()))
                    .required(*required),
            );
        }
        command
    }

    /// The parameters written on the command line.
    pub(super) fn params(&self, matches: &ArgMatches) -> Value {
        let mut params = Map::new();
        if let Some(subject) = &self.subject
            && let Some(value) = subject.value(matches)
        {
            params.insert(subject.property.to_owned(), value);
        }
        for flag in &self.each {
            let Some(value) = flag.value(matches) else {
                continue;
            };
            let (last, parents) = flag
                .path
                .split_last()
                .expect("BUG: a flag names at least its property");
            let mut object = &mut params;
            for parent in parents {
                object = object
                    .entry(parent.clone())
                    .or_insert_with(|| Value::Object(Map::new()))
                    .as_object_mut()
                    .expect("BUG: a flag's parents are objects");
            }
            object.insert(last.clone(), value);
        }
        Value::Object(params)
    }

    /// The properties of the parameters some flag writes, for the test that none is missing.
    #[cfg(test)]
    pub(super) fn written(&self) -> std::collections::BTreeSet<String> {
        let subject = self
            .subject
            .iter()
            .map(|subject| subject.property.to_owned());
        let flags = self.each.iter().map(|flag| flag.path[0].clone());
        subject.chain(flags).collect()
    }
}
