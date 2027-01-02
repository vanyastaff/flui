//! Describing elements instead of holding them (ADR-0238 §4): the [`Locator`] a caller writes,
//! what [`element.locate`](crate::method::ElementLocate) answers, and the [`Target`] an
//! action takes.
//!
//! A locator is re-resolved at every use, in the app, over the published semantics tree. It
//! never caches a node, so it cannot act on one that has since been replaced.

use std::borrow::Cow;

use crate::geometry::LogicalPoint;
use crate::tree::{ElementRef, Node, TreeRevision, WindowId};
use crate::wire::{CheckedState, Role};

/// How a locator's text criterion compares with a node's text.
///
/// `"Save"`, or in full `{"match": "exact", "text": "Save"}`: a bare string is the whole text,
/// case-sensitive, and reads the same. `ignore_case` folds both sides by Unicode case
/// first. There is no regular expression, so no regex engine enters a debug app (ADR-0238,
/// "Alternatives").
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(
        tag = "match",
        rename_all = "snake_case",
        remote = "Self",
        deny_unknown_fields
    )
)]
#[cfg_attr(
    feature = "schemars",
    derive(schemars::JsonSchema),
    schemars(transform = or_the_whole_text)
)]
#[non_exhaustive]
pub enum TextMatch {
    /// The whole text.
    Exact {
        /// The text to compare with.
        text: String,
        /// Compare after Unicode case folding.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "std::ops::Not::not")
        )]
        ignore_case: bool,
    },
    /// Anywhere in the text.
    Contains {
        /// The text to look for.
        text: String,
        /// Compare after Unicode case folding.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "std::ops::Not::not")
        )]
        ignore_case: bool,
    },
    /// At the start of the text.
    Prefix {
        /// The text it starts with.
        text: String,
        /// Compare after Unicode case folding.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "std::ops::Not::not")
        )]
        ignore_case: bool,
    },
}

#[cfg(feature = "serde")]
impl serde::Serialize for TextMatch {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Self::serialize(self, s)
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for TextMatch {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Whole;

        impl<'de> serde::de::Visitor<'de> for Whole {
            type Value = TextMatch;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(
                    "the text, or {\"match\": \"exact\" | \"contains\" | \"prefix\", \"text\": …}",
                )
            }

            fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<TextMatch, E> {
                Ok(TextMatch::exact(text))
            }

            fn visit_string<E: serde::de::Error>(self, text: String) -> Result<TextMatch, E> {
                Ok(TextMatch::exact(text))
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                map: A,
            ) -> Result<TextMatch, A::Error> {
                TextMatch::deserialize(serde::de::value::MapAccessDeserializer::new(map))
            }
        }

        d.deserialize_any(Whole)
    }
}

/// The schema of a [`TextMatch`] with the bare string it also reads: one more of the forms it is one of, so
/// that what an older schema said of the others still stands.
#[cfg(feature = "schemars")]
#[expect(
    clippy::expect_used,
    reason = "schemars emits an internally tagged enum schema with a oneOf array"
)]
fn or_the_whole_text(schema: &mut schemars::Schema) {
    let text = schemars::json_schema!({
        "type": "string",
        "description": "The whole text, case-sensitive.",
    });
    schema
        .get_mut("oneOf")
        .and_then(|forms| forms.as_array_mut())
        .expect("BUG: a tagged enum is one of its variants")
        .push(text.into());
}

impl TextMatch {
    /// The whole text, case-sensitive.
    #[must_use]
    pub fn exact(text: impl Into<String>) -> Self {
        Self::Exact {
            text: text.into(),
            ignore_case: false,
        }
    }

    /// Anywhere in the text, case-sensitive.
    #[must_use]
    pub fn contains(text: impl Into<String>) -> Self {
        Self::Contains {
            text: text.into(),
            ignore_case: false,
        }
    }

    /// At the start of the text, case-sensitive.
    #[must_use]
    pub fn prefix(text: impl Into<String>) -> Self {
        Self::Prefix {
            text: text.into(),
            ignore_case: false,
        }
    }

    /// The same comparison after Unicode case folding.
    #[must_use]
    pub fn ignoring_case(self) -> Self {
        match self {
            Self::Exact { text, .. } => Self::Exact {
                text,
                ignore_case: true,
            },
            Self::Contains { text, .. } => Self::Contains {
                text,
                ignore_case: true,
            },
            Self::Prefix { text, .. } => Self::Prefix {
                text,
                ignore_case: true,
            },
        }
    }

    /// Whether `text` satisfies this comparison.
    ///
    /// Case-insensitive comparison folds both sides by Unicode case first: each character is
    /// upper-cased and the result lower-cased, so `ß` meets `SS` and a final `ς` meets `σ`, which
    /// a plain lower-casing leaves apart. Nothing else is normalised, so `é` composed and
    /// decomposed differ.
    #[must_use]
    pub fn matches(&self, text: &str) -> bool {
        let (needle, ignore_case) = match self {
            Self::Exact { text, ignore_case }
            | Self::Contains { text, ignore_case }
            | Self::Prefix { text, ignore_case } => (text.as_str(), *ignore_case),
        };
        if !ignore_case {
            return match self {
                Self::Exact { .. } => text == needle,
                Self::Contains { .. } => text.contains(needle),
                Self::Prefix { .. } => text.starts_with(needle),
            };
        }
        if needle.is_ascii() && text.is_ascii() {
            return match self {
                Self::Exact { .. } => text.eq_ignore_ascii_case(needle),
                Self::Contains { .. } => {
                    needle.is_empty()
                        || text
                            .as_bytes()
                            .windows(needle.len())
                            .any(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
                }
                Self::Prefix { .. } => {
                    text.len() >= needle.len()
                        && text.as_bytes()[..needle.len()].eq_ignore_ascii_case(needle.as_bytes())
                }
            };
        }
        match self {
            Self::Exact { .. } => folded_chars(text).eq(folded_chars(needle)),
            Self::Prefix { .. } => {
                let mut haystack = folded_chars(text);
                folded_chars(needle).all(|expected| haystack.next() == Some(expected))
            }
            Self::Contains { .. } => {
                needle.is_empty() || fold_case(text).contains(&fold_case(needle))
            }
        }
    }

    /// The text this comparison looks for.
    #[must_use]
    pub fn needle(&self) -> &str {
        match self {
            Self::Exact { text, .. } | Self::Contains { text, .. } | Self::Prefix { text, .. } => {
                text
            }
        }
    }
}

/// The states a locator or an expectation requires; a state left `None` is not compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct StateFilter {
    /// The checked state.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub checked: Option<CheckedState>,
    /// Disabled, itself or through an ancestor.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub disabled: Option<bool>,
    /// Holding keyboard focus.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub focused: Option<bool>,
    /// Expanded.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub expanded: Option<bool>,
    /// Selected.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub selected: Option<bool>,
}

impl StateFilter {
    /// Whether nothing is required.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Which of several matches a locator means.
///
/// `"strict"`, `"first"`, `"last"` or `{"nth": 2}` (from 0). Strict is the default: an action
/// through a locator with more than one match fails `ambiguous` instead of guessing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum Pick {
    /// Exactly one match, or `ambiguous`.
    #[default]
    Strict,
    /// The first match in tree order.
    First,
    /// The last match in tree order.
    Last,
    /// The match at this index in tree order, from 0.
    Nth(u32),
}

/// A description of the elements meant: every criterion given must hold.
///
/// Built from one criterion and refined: `Locator::role(Role::Button).name("Increment")`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Locator {
    /// Only this window; every window of the session when `None`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub window: Option<WindowId>,
    /// Only a window's root element, the node its published tree starts at.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub root: bool,
    /// The role.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub role: Option<Role>,
    /// The accessible name.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub name: Option<TextMatch>,
    /// The value.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub value: Option<TextMatch>,
    /// The description.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub description: Option<TextMatch>,
    /// The author's identifier (ADR-0240), compared exactly.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub identifier: Option<String>,
    /// The states required.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "StateFilter::is_empty")
    )]
    pub state: StateFilter,
    /// Only under an element this locator matches.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub within: Option<Box<Locator>>,
    /// Only elements with a descendant this locator matches.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub has: Option<Box<Locator>>,
    /// Which match is meant.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub pick: Pick,
}

/// What a [`Locator`] asks of one element. The tree an app holds and the [`Node`] it sends both answer it, so an
/// element is matched by one rule wherever it is read.
pub trait LocatorSubject {
    /// Its role.
    fn role(&self) -> Role;
    /// Its accessible name.
    fn name(&self) -> Option<Cow<'_, str>>;
    /// Its current value.
    fn value(&self) -> Option<Cow<'_, str>>;
    /// Its description.
    fn description(&self) -> Option<Cow<'_, str>>;
    /// The identifier its author gave it.
    fn identifier(&self) -> Option<&str>;
    /// Its checked state, where it has one.
    fn checked(&self) -> Option<CheckedState>;
    /// Whether it is disabled, itself or through an ancestor its reader knows of.
    fn disabled(&self) -> bool;
    /// Whether it holds the keyboard focus.
    fn focused(&self) -> bool;
    /// Whether it is expanded, where it can be.
    fn expanded(&self) -> Option<bool>;
    /// Whether it is selected, where it can be.
    fn selected(&self) -> Option<bool>;
}

/// A node says of itself what the app wrote of it. It names no ancestor, so one that is disabled through an
/// ancestor alone does not say so.
impl LocatorSubject for Node {
    fn role(&self) -> Role {
        self.role
    }

    fn name(&self) -> Option<Cow<'_, str>> {
        self.name.as_deref().map(Cow::Borrowed)
    }

    fn value(&self) -> Option<Cow<'_, str>> {
        self.value.as_deref().map(Cow::Borrowed)
    }

    fn description(&self) -> Option<Cow<'_, str>> {
        self.description.as_deref().map(Cow::Borrowed)
    }

    fn identifier(&self) -> Option<&str> {
        self.identifier.as_deref()
    }

    fn checked(&self) -> Option<CheckedState> {
        self.checked
    }

    fn disabled(&self) -> bool {
        self.disabled
    }

    fn focused(&self) -> bool {
        self.focused
    }

    fn expanded(&self) -> Option<bool> {
        self.expanded
    }

    fn selected(&self) -> Option<bool> {
        self.selected
    }
}

/// Whether `text` is there and what `criterion` asks for, when it asks for any.
fn reads<'t>(criterion: Option<&TextMatch>, text: impl FnOnce() -> Option<Cow<'t, str>>) -> bool {
    criterion.is_none_or(|criterion| text().is_some_and(|text| criterion.matches(&text)))
}

impl Locator {
    /// The root element of each window, or of the window [`Self::in_window`] names.
    #[must_use]
    pub fn root() -> Self {
        Self {
            root: true,
            ..Self::default()
        }
    }

    /// Elements of `role`.
    #[must_use]
    pub fn role(role: Role) -> Self {
        Self {
            role: Some(role),
            ..Self::default()
        }
    }

    /// The element whose identifier is `identifier`.
    #[must_use]
    pub fn identifier(identifier: impl Into<String>) -> Self {
        Self {
            identifier: Some(identifier.into()),
            ..Self::default()
        }
    }

    /// Elements whose name is exactly `name`.
    #[must_use]
    pub fn named(name: impl Into<String>) -> Self {
        Self::default().name(name)
    }

    /// Also: the name is exactly `name`.
    #[must_use]
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(TextMatch::exact(name));
        self
    }

    /// Also: the name matches `name`.
    #[must_use]
    pub fn name_matching(mut self, name: TextMatch) -> Self {
        self.name = Some(name);
        self
    }

    /// Also: the value matches `value`.
    #[must_use]
    pub fn value(mut self, value: TextMatch) -> Self {
        self.value = Some(value);
        self
    }

    /// Also: the description matches `description`.
    #[must_use]
    pub fn description(mut self, description: TextMatch) -> Self {
        self.description = Some(description);
        self
    }

    /// Also: the states in `state` hold.
    #[must_use]
    pub fn state(mut self, state: StateFilter) -> Self {
        self.state = state;
        self
    }

    /// Also: in `window` only.
    #[must_use]
    pub fn in_window(mut self, window: WindowId) -> Self {
        self.window = Some(window);
        self
    }

    /// Also: under an element `ancestor` matches.
    #[must_use]
    pub fn within(mut self, ancestor: Locator) -> Self {
        self.within = Some(Box::new(ancestor));
        self
    }

    /// Also: with a descendant `descendant` matches.
    #[must_use]
    pub fn has(mut self, descendant: Locator) -> Self {
        self.has = Some(Box::new(descendant));
        self
    }

    /// The match `pick` names instead of exactly one.
    #[must_use]
    pub fn pick(mut self, pick: Pick) -> Self {
        self.pick = pick;
        self
    }

    /// Whether `element` meets each criterion that is told by the element alone: every one but
    /// `window`, `root`, `within`, `has` and the `pick`, which [`Self::asks_of_one_element`] says there are none
    /// of. Those that read a word come before those that read text.
    #[must_use]
    pub fn describes(&self, element: &impl LocatorSubject) -> bool {
        let StateFilter {
            checked,
            disabled,
            focused,
            expanded,
            selected,
        } = self.state;
        self.role.is_none_or(|role| role == element.role())
            && self
                .identifier
                .as_deref()
                .is_none_or(|identifier| element.identifier() == Some(identifier))
            && disabled.is_none_or(|disabled| disabled == element.disabled())
            && focused.is_none_or(|focused| focused == element.focused())
            && (checked.is_none() || checked == element.checked())
            && (expanded.is_none() || expanded == element.expanded())
            && (selected.is_none() || selected == element.selected())
            && reads(self.name.as_ref(), || element.name())
            && reads(self.value.as_ref(), || element.value())
            && reads(self.description.as_ref(), || element.description())
    }

    /// Whether nothing is asked of where the element stands among others, so [`Self::describes`] says all there is
    /// to say.
    #[must_use]
    pub fn asks_of_one_element(&self) -> bool {
        self.window.is_none()
            && !self.root
            && self.within.is_none()
            && self.has.is_none()
            && self.pick == Pick::Strict
    }
}

/// What an action is aimed at.
///
/// `{"element": "w3/e12"}`, `{"locator": {…}}` or `{"point": {"window": "w3", "at": {…}}}`.
/// A point is the explicit last resort (ADR-0238, "Consequences"): codegen never writes one
/// from a locator-based trace.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case", deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum Target {
    /// An element already resolved.
    Element(ElementRef),
    /// The element a locator resolves to at the time of the action.
    Locator(Locator),
    /// A point in a window.
    Point {
        /// The window.
        window: WindowId,
        /// Where, in the window's logical surface coordinates.
        at: LogicalPoint,
    },
}

impl From<ElementRef> for Target {
    fn from(element: ElementRef) -> Self {
        Self::Element(element)
    }
}

impl From<Locator> for Target {
    fn from(locator: Locator) -> Self {
        Self::Locator(locator)
    }
}

/// `element.locate`: the elements a locator matches now.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct LocateParams {
    /// What to look for. A strict locator lists every match, so a caller can see what is
    /// ambiguous; `first`, `last` and `nth` narrow the list to the one match they name.
    /// Strictness bites where one element is needed: an action through the locator answers
    /// `ambiguous` when a strict locator has several.
    pub locator: Locator,
    /// Matches to report at most; the rest are counted in `omitted`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub max_matches: Option<u32>,
}

impl LocateParams {
    /// Every match of `locator`.
    #[must_use]
    pub fn new(locator: Locator) -> Self {
        Self {
            locator,
            max_matches: None,
        }
    }
}

/// One element a locator matched.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Match {
    /// The element, across windows.
    pub element: ElementRef,
    /// The revision of its window's tree the match was made on.
    pub revision: TreeRevision,
    /// The node as matched, without children.
    pub node: Node,
}

impl Match {
    /// `node` in `element`'s window at `revision`.
    #[must_use]
    pub fn new(element: ElementRef, revision: TreeRevision, node: Node) -> Self {
        Self {
            element,
            revision,
            node,
        }
    }
}

/// What `element.locate` answers: the matches in tree order, window by window.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Matches {
    /// The matches reported.
    pub matches: Vec<Match>,
    /// Matches past `max_matches`, not reported.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub omitted: u32,
}

impl Matches {
    /// `matches`, all reported.
    #[must_use]
    pub fn new(matches: Vec<Match>) -> Self {
        Self {
            matches,
            omitted: 0,
        }
    }
}

/// `element.locator`: the element to find a locator for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct LocatorParams {
    /// The element.
    pub element: ElementRef,
}

impl LocatorParams {
    /// A locator for `element`.
    #[must_use]
    pub const fn new(element: ElementRef) -> Self {
        Self { element }
    }
}

/// What `element.locator` answers: a locator that resolves to the element asked about and to no
/// other, so what was done by a handle can be written down for another run to do.
///
/// It names no window and reads no state and no value, which a run changes. Its `pick` is strict
/// unless nothing the tree says tells the element from another like it: then it is the element's
/// place among them (`nth`), which one more of them before it moves.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DerivedLocator {
    /// The locator.
    #[cfg_attr(
        feature = "serde",
        serde(deserialize_with = "deserialize_open_locator")
    )]
    pub locator: Locator,
    /// The revision of the window's tree it was derived on.
    pub revision: TreeRevision,
}

#[cfg(feature = "serde")]
fn deserialize_open_locator<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Locator, D::Error> {
    #[derive(serde::Deserialize)]
    #[serde(tag = "match", rename_all = "snake_case", remote = "TextMatch")]
    enum OpenTextMatchTag {
        Exact {
            text: String,
            #[serde(default)]
            ignore_case: bool,
        },
        Contains {
            text: String,
            #[serde(default)]
            ignore_case: bool,
        },
        Prefix {
            text: String,
            #[serde(default)]
            ignore_case: bool,
        },
    }

    struct OpenTextMatch(TextMatch);

    impl<'de> serde::Deserialize<'de> for OpenTextMatch {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct OpenVisitor;

            impl<'de> serde::de::Visitor<'de> for OpenVisitor {
                type Value = OpenTextMatch;

                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("a string or a tagged text match object")
                }

                fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Self::Value, E> {
                    Ok(OpenTextMatch(TextMatch::exact(text)))
                }

                fn visit_string<E: serde::de::Error>(self, text: String) -> Result<Self::Value, E> {
                    Ok(OpenTextMatch(TextMatch::exact(text)))
                }

                fn visit_map<A: serde::de::MapAccess<'de>>(
                    self,
                    map: A,
                ) -> Result<Self::Value, A::Error> {
                    OpenTextMatchTag::deserialize(serde::de::value::MapAccessDeserializer::new(map))
                        .map(OpenTextMatch)
                }
            }

            d.deserialize_any(OpenVisitor)
        }
    }

    #[derive(serde::Deserialize, Default)]
    struct OpenStateFilter {
        #[serde(default)]
        checked: Option<CheckedState>,
        #[serde(default)]
        disabled: Option<bool>,
        #[serde(default)]
        focused: Option<bool>,
        #[serde(default)]
        expanded: Option<bool>,
        #[serde(default)]
        selected: Option<bool>,
    }

    impl From<OpenStateFilter> for StateFilter {
        fn from(open: OpenStateFilter) -> Self {
            Self {
                checked: open.checked,
                disabled: open.disabled,
                focused: open.focused,
                expanded: open.expanded,
                selected: open.selected,
            }
        }
    }

    #[derive(serde::Deserialize)]
    struct OpenLocator {
        #[serde(default)]
        window: Option<WindowId>,
        #[serde(default)]
        root: bool,
        #[serde(default)]
        role: Option<Role>,
        #[serde(default)]
        name: Option<OpenTextMatch>,
        #[serde(default)]
        value: Option<OpenTextMatch>,
        #[serde(default)]
        description: Option<OpenTextMatch>,
        #[serde(default)]
        identifier: Option<String>,
        #[serde(default)]
        state: OpenStateFilter,
        #[serde(default)]
        within: Option<Box<Self>>,
        #[serde(default)]
        has: Option<Box<Self>>,
        #[serde(default)]
        pick: Pick,
    }

    impl From<OpenLocator> for Locator {
        fn from(open: OpenLocator) -> Self {
            Self {
                window: open.window,
                root: open.root,
                role: open.role,
                name: open.name.map(|m| m.0),
                value: open.value.map(|m| m.0),
                description: open.description.map(|m| m.0),
                identifier: open.identifier,
                state: open.state.into(),
                within: open.within.map(|inner| Box::new((*inner).into())),
                has: open.has.map(|inner| Box::new((*inner).into())),
                pick: open.pick,
            }
        }
    }

    <OpenLocator as serde::Deserialize>::deserialize(d).map(Into::into)
}

impl DerivedLocator {
    /// `locator`, derived on the tree at `revision`.
    #[must_use]
    pub const fn new(locator: Locator, revision: TreeRevision) -> Self {
        Self { locator, revision }
    }
}

/// How many candidates a strict locator that matches several elements names (ADR-0238 §3), and so
/// the most matches a resolver needs reported ([`LocateParams::max_matches`]) to tell one match
/// from several and name them: [`resolve_strict`] counts the rest from
/// [`Matches::omitted`].
pub const STRICT_CANDIDATES: u32 = 10;

/// A strict locator matched more than one element: it is refused, never resolved to the first.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Ambiguity {
    /// How many elements it matched, those not reported included.
    pub matched: usize,
    /// The outline line of each of the first [`STRICT_CANDIDATES`] matches
    /// ([`element_line`](fn@crate::tree::element_line)), a long text cut, to tell them apart.
    pub candidates: Vec<String>,
}

/// The one match a strict locator resolves to among `reported`, the matches reported in tree
/// order, when `left_out` more matched and were not reported: `None` when nothing matched, the
/// match when exactly one did, and the [`Ambiguity`] when more did, which counts every match and
/// names the first [`STRICT_CANDIDATES`]. The one rule a strict pick follows, wherever it is
/// resolved. `reported` holds a match whenever one matched: it is read with a `max_matches` of
/// at least one.
///
/// # Errors
///
/// The [`Ambiguity`] when more than one element matched.
pub fn resolve_strict<'m>(
    mut reported: impl ExactSizeIterator<Item = &'m Match>,
    left_out: u32,
) -> Result<Option<&'m Match>, Ambiguity> {
    let matched = reported
        .len()
        .saturating_add(usize::try_from(left_out).unwrap_or(usize::MAX));
    if matched <= 1 {
        return Ok(reported.next());
    }
    let shown = usize::try_from(STRICT_CANDIDATES).unwrap_or(usize::MAX);
    let candidates = reported
        .take(shown)
        .map(|found| {
            let line = crate::tree::element_line(&found.node, None, crate::tree::TextLimit::LEAST);
            line.trim_end().to_owned()
        })
        .collect::<Vec<String>>();
    Err(Ambiguity {
        matched,
        candidates,
    })
}

/// Characters of `text` folded for a case-insensitive comparison: upper-cased, then lower-cased,
/// per character, which is Unicode's full case folding for the scripts that have case.
fn folded_chars(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars()
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
}

/// `text` folded into an owned `String` for substring search across non-ASCII text.
fn fold_case(text: &str) -> String {
    folded_chars(text).collect()
}
