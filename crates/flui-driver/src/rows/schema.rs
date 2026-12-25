//! A walk over the JSON schema of a method's parameters: its properties, the type each names,
//! and what a value holds that the schema does not know.

use serde_json::Value;

/// A schema with its references followed: the type's name, when the protocol names it, and
/// what the type is.
#[derive(Debug, Clone, Copy)]
pub struct Shape<'a> {
    root: &'a Value,
    body: &'a Value,
    /// The type's name in the protocol.
    pub name: Option<&'a str>,
}

/// One property of an object.
#[derive(Debug, Clone, Copy)]
pub struct Property<'a> {
    /// Its name on the wire.
    pub name: &'a str,
    /// What the property says of itself, else what its type does.
    description: Option<&'a str>,
    /// Whether a value must have it.
    pub required: bool,
    /// What it is.
    pub shape: Shape<'a>,
}

impl Property<'_> {
    /// What it is, in one line of the help.
    #[must_use]
    pub fn help(&self) -> String {
        plain(self.description.unwrap_or_default())
    }
}

/// One alternative of a choice.
#[derive(Debug, Clone)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a front end spells each kind, and one it does not know is a value it cannot take"
)]
pub enum Alternative<'a> {
    /// A word, and what it stands for.
    Word(&'a str, String),
    /// An object of this one property.
    Member(Property<'a>),
}

impl<'a> Shape<'a> {
    /// The whole of `schema`.
    #[must_use]
    pub fn root(schema: &'a Value) -> Self {
        Self {
            root: schema,
            body: schema,
            name: None,
        }
    }

    /// `body` with its references followed, and the `null` beside a value that may be left out
    /// passed over.
    fn at(root: &'a Value, mut body: &'a Value) -> Self {
        let mut name = None;
        loop {
            if let Some(reference) = body["$ref"].as_str() {
                let named = reference.rsplit('/').next().unwrap_or(reference);
                name = Some(named);
                body = &root["$defs"][named];
                continue;
            }
            let null = |schema: &Value| schema["type"] == "null";
            if let Some([first, second]) = body["anyOf"].as_array().map(Vec::as_slice)
                && null(first) != null(second)
            {
                body = if null(first) { second } else { first };
                continue;
            }
            return Self { root, body, name };
        }
    }

    /// The JSON type, `null` beside it passed over.
    #[must_use]
    pub fn kind(&self) -> Option<&'a str> {
        match &self.body["type"] {
            Value::String(kind) => Some(kind),
            Value::Array(kinds) => kinds
                .iter()
                .filter_map(Value::as_str)
                .find(|kind| *kind != "null"),
            _ => None,
        }
    }

    /// The words of a vocabulary: a choice of constants, each a text.
    #[must_use]
    pub fn words(&self) -> Option<Vec<String>> {
        let listed = self.body["oneOf"].as_array()?;
        listed
            .iter()
            .map(|word| word["const"].as_str().map(str::to_owned))
            .collect()
    }

    /// What each item of a list is.
    #[must_use]
    pub fn item(&self) -> Option<Self> {
        (self.kind() == Some("array")).then(|| Self::at(self.root, &self.body["items"]))
    }

    /// The properties of an object.
    pub fn properties(self) -> impl Iterator<Item = Property<'a>> {
        let required = self.body["required"].as_array();
        self.body["properties"]
            .as_object()
            .into_iter()
            .flatten()
            .map(move |(name, body)| {
                let shape = Self::at(self.root, body);
                Property {
                    name,
                    description: body["description"]
                        .as_str()
                        .or_else(|| shape.body["description"].as_str()),
                    required: required.is_some_and(|names| names.iter().any(|one| one == name)),
                    shape,
                }
            })
    }

    /// The alternatives of a choice that are a word or an object of one property.
    pub fn alternatives(self) -> impl Iterator<Item = Alternative<'a>> {
        let listed = self.body["oneOf"].as_array().into_iter().flatten();
        listed.filter_map(move |body| {
            let help = plain(body["description"].as_str().unwrap_or_default());
            if let Some(word) = body["const"].as_str() {
                return Some(Alternative::Word(word, help));
            }
            let mut members = Self::at(self.root, body).properties();
            let (mut member, None) = (members.next()?, members.next()) else {
                return None;
            };
            // The alternative says what it means; its property only repeats the type.
            member.description = body["description"].as_str().or(member.description);
            Some(Alternative::Member(member))
        })
    }

    /// Where `value` holds a key the schema does not have, as a path from the root: what a
    /// misspelt parameter is, which the protocol passes over without a word.
    #[must_use]
    pub fn unknown_key(&self, value: &Value) -> Option<String> {
        match value {
            Value::Object(entries) => {
                let choices: Vec<Self> = self.choices().collect();
                if !choices.is_empty() {
                    // It is one of the choices: a key none of them has is unknown, and the
                    // nearest is the one that knows the most of it.
                    let mut unknown = choices.iter().map(|choice| choice.unknown_key(value));
                    let first = unknown.next()??;
                    return unknown.try_fold(first, |longest, one| {
                        one.map(|one| {
                            if one.len() > longest.len() {
                                one
                            } else {
                                longest
                            }
                        })
                    });
                }
                // A map takes any key; an object with no properties, none.
                if self.kind() != Some("object") || self.body["additionalProperties"].is_object() {
                    return None;
                }
                entries.iter().find_map(|(key, value)| {
                    let known = self.properties().find(|property| property.name == key);
                    match known {
                        None => Some(key.clone()),
                        Some(property) => property
                            .shape
                            .unknown_key(value)
                            .map(|below| format!("{key}.{below}")),
                    }
                })
            }
            Value::Array(items) => {
                let item = self.item()?;
                items.iter().enumerate().find_map(|(at, value)| {
                    item.unknown_key(value).map(|below| format!("{at}.{below}"))
                })
            }
            _ => None,
        }
    }

    /// The schemas of objects a value may match one of.
    fn choices(self) -> impl Iterator<Item = Self> {
        ["oneOf", "anyOf"]
            .into_iter()
            .filter_map(move |key| self.body[key].as_array())
            .flatten()
            .map(move |body| Self::at(self.root, body))
            .filter(|choice| {
                ["properties", "oneOf", "anyOf"]
                    .iter()
                    .any(|key| !choice.body[*key].is_null())
            })
    }
}

/// The first sentence of `doc` as plain text, without its full stop: [`unlinked`] text cut there.
#[must_use]
pub fn plain(doc: &str) -> String {
    let text = unlinked(doc);
    // A sentence ends at a full stop and a space.
    let end = text.find(". ").unwrap_or(text.len());
    text[..end].trim_end_matches('.').to_owned()
}

/// The first paragraph of `doc` as plain text: rustdoc's links lose their brackets, and a line
/// break is a space.
#[must_use]
pub fn unlinked(doc: &str) -> String {
    let paragraph = doc.trim().split("\n\n").next().unwrap_or_default();
    let mut text = String::with_capacity(paragraph.len());
    let mut rest = paragraph;
    while let Some(open) = rest.find('[') {
        text.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find(']') else {
            rest = &rest[open..];
            break;
        };
        let link = &after[..close];
        rest = &after[close + 1..];
        // `[text](target)` and `[text][target]`: the target is for rustdoc.
        for (opening, closing) in [('(', ')'), ('[', ']')] {
            if let Some(target) = rest.strip_prefix(opening)
                && let Some(end) = target.find(closing)
            {
                rest = &target[end + 1..];
            }
        }
        // A parenthesis that holds a link alone sends a reader of the source elsewhere.
        let before = text.strip_suffix(" (").map(str::len);
        match (before, rest.strip_prefix(')')) {
            (Some(before), Some(after)) => {
                text.truncate(before);
                rest = after;
            }
            _ => text.push_str(link),
        }
    }
    text.push_str(rest);
    // So does one that cites a record.
    while let Some(open) = text.find(" (ADR-") {
        let Some(close) = text[open..].find(')') else {
            break;
        };
        text.replace_range(open..=open + close, "");
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_documentation_comment_is_its_first_sentence_without_links() {
        let table = [
            ("The window.", "The window"),
            (
                "Which match [`Pick`](crate::Pick) means,\nfrom [the first][Self::First]. More.",
                "Which match `Pick` means, from the first",
            ),
            (
                "At most a day ([`Self::MAX`]), as `x`.",
                "At most a day, as `x`",
            ),
            (
                "The first (ADR-0240), exactly (ADR-0238 §5).",
                "The first, exactly",
            ),
            ("One paragraph.\n\nAnother.", "One paragraph"),
            ("An open [bracket", "An open [bracket"),
            ("", ""),
        ];
        for (doc, text) in table {
            assert_eq!(plain(doc), text);
        }
    }

    #[test]
    fn a_key_the_schema_does_not_have_is_found_wherever_it_is() {
        let schema = schemars::schema_for!(flui_protocol::wait::WaitParams).to_value();
        let wait = |condition: Value| json!({ "window": "w1", "condition": condition });
        let known = [
            wait(json!("settled")),
            wait(
                json!({ "appears": { "role": "button", "name": { "match": "exact", "text": "S" } } }),
            ),
            wait(json!({ "all": [{ "gone": { "identifier": "x" } }, { "frames": 2 }] })),
            json!({ "window": "w1", "condition": "settled", "timeout_ms": null }),
        ];
        for params in known {
            assert_eq!(Shape::root(&schema).unknown_key(&params), None, "{params}");
        }
        let unknown = [
            (json!({ "windows": "w1" }), "windows"),
            (wait(json!({ "shown": {} })), "condition.shown"),
            (
                wait(json!({ "appears": { "rol": "button" } })),
                "condition.appears.rol",
            ),
            (
                wait(json!({ "any": [{ "frames": 1 }, { "gone": { "within": { "x": 1 } } }] })),
                "condition.any.1.gone.within.x",
            ),
        ];
        for (params, key) in unknown {
            assert_eq!(
                Shape::root(&schema).unknown_key(&params).as_deref(),
                Some(key),
                "{params}"
            );
        }
    }
}
