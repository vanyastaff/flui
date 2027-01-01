//! How a description of an element reads in a message: `button "Buy" in list "Cart"`, as the outline of
//! a tree writes the element itself, where the JSON of it takes a line of braces.
//!
//! Every text is quoted with its control characters escaped, so what an app shows cannot end a line of
//! the message or colour it.

use std::fmt::{self, Display, Formatter};

use crate::locator::{Locator, Pick, StateFilter, Target, TextMatch};
use crate::wait::{Condition, Expectation};
use crate::wire::CheckedState;

impl Display for TextMatch {
    /// `"Buy"`, `containing "Buy"`, `starting with "Buy"`, each with `in any case` where it is
    /// compared so.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let (how, ignore_case) = match self {
            Self::Exact { ignore_case, .. } => ("", *ignore_case),
            Self::Contains { ignore_case, .. } => ("containing ", *ignore_case),
            Self::Prefix { ignore_case, .. } => ("starting with ", *ignore_case),
        };
        write!(f, "{how}{:?}", self.needle())?;
        f.write_str(if ignore_case { " in any case" } else { "" })
    }
}

impl StateFilter {
    /// The states required, in the words the outline has for them.
    fn words(&self) -> impl Iterator<Item = &'static str> {
        let either = |is: Option<bool>, so, not| is.map(|is| if is { so } else { not });
        [
            self.checked.map(CheckedState::word),
            either(self.disabled, "disabled", "enabled"),
            either(self.focused, "focused", "not focused"),
            either(self.expanded, "expanded", "collapsed"),
            either(self.selected, "selected", "not selected"),
        ]
        .into_iter()
        .flatten()
    }
}

impl Display for StateFilter {
    /// The states required, `checked, enabled`.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        for (nth, state) in self.words().enumerate() {
            f.write_str(if nth > 0 { ", " } else { "" })?;
            f.write_str(state)?;
        }
        Ok(())
    }
}

impl Display for Locator {
    /// `the first button "Buy" [identifier="buy"] [enabled] in list "Cart"`.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self.pick {
            Pick::Strict => {}
            Pick::First => f.write_str("the first ")?,
            Pick::Last => f.write_str("the last ")?,
            Pick::Nth(place) => write!(f, "number {} of ", u64::from(place) + 1)?,
        }
        match self.role {
            Some(role) => f.write_str(role.name())?,
            None => f.write_str(if self.root { "root" } else { "element" })?,
        }
        if self.root && self.role.is_some() {
            f.write_str(" [root]")?;
        }
        match &self.name {
            Some(name @ TextMatch::Exact { .. }) => write!(f, " {name}")?,
            Some(name) => write!(f, " [name {name}]")?,
            None => {}
        }
        if let Some(identifier) = &self.identifier {
            write!(f, " [identifier={identifier:?}]")?;
        }
        for (field, text) in [("value", &self.value), ("description", &self.description)] {
            if let Some(text) = text {
                let is = if matches!(text, TextMatch::Exact { .. }) {
                    "="
                } else {
                    " "
                };
                write!(f, " [{field}{is}{text}]")?;
            }
        }
        for state in self.state.words() {
            write!(f, " [{state}]")?;
        }
        if let Some(inside) = &self.has {
            if inside.asks_of_one_element() {
                write!(f, " with {inside} inside")?;
            } else {
                write!(f, " with ({inside}) inside")?;
            }
        }
        if let Some(around) = &self.within {
            write!(f, " in {around}")?;
        }
        match self.window {
            Some(window) => write!(f, " in {window}"),
            None => Ok(()),
        }
    }
}

impl Display for Target {
    /// The element by its handle, the locator in words, or `120, 48 in w1`.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Element(element) => element.fmt(f),
            Self::Locator(locator) => locator.fmt(f),
            Self::Point { window, at } => write!(f, "{}, {} in {window}", at.x, at.y),
        }
    }
}

impl Display for Expectation {
    /// What the element must show, after its locator: `has name "Count: 1"`, `is focused`.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name(name) => write!(f, "has name {name}"),
            Self::Value(value) => write!(f, "has value {value}"),
            Self::Description(description) => write!(f, "has description {description}"),
            Self::State(state) if state.is_empty() => f.write_str("is in any state"),
            Self::State(state) => write!(f, "is {state}"),
            Self::Count(1) => f.write_str("matches 1 element"),
            Self::Count(count) => write!(f, "matches {count} elements"),
            Self::Focused => f.write_str("is focused"),
            Self::Visible => f.write_str("is visible"),
        }
    }
}

impl Display for Condition {
    /// What is waited for, after "until": `button "Saved" appears`, `the app is settled`.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let all = |f: &mut Formatter<'_>, conditions: &[Self], between: &str| {
            for (nth, condition) in conditions.iter().enumerate() {
                f.write_str(if nth > 0 { between } else { "" })?;
                match condition {
                    Self::All(_) | Self::Any(_) => write!(f, "({condition})")?,
                    _ => condition.fmt(f)?,
                }
            }
            Ok(())
        };
        match self {
            Self::Appears(locator) => write!(f, "{locator} appears"),
            Self::Gone(locator) => write!(f, "{locator} is gone"),
            Self::Matches { locator, expect } => write!(f, "{locator} {expect}"),
            Self::Settled => f.write_str("the app is settled"),
            Self::Frames(1) => f.write_str("1 frame is shown"),
            Self::Frames(frames) => write!(f, "{frames} frames are shown"),
            Self::Event(filter) => {
                write!(f, "`{}` comes", filter.event.name())?;
                match filter.window {
                    Some(window) => write!(f, " from {window}"),
                    None => Ok(()),
                }
            }
            Self::Input(input) => {
                write!(f, "`{}` has come {} times", input.kind.name(), input.count)
            }
            Self::Typed(units) => write!(f, "{units} units of text are typed"),
            Self::Dialog(true) => f.write_str("a dialog is open"),
            Self::Dialog(false) => f.write_str("no dialog is open"),
            Self::All(conditions) => all(f, conditions, " and "),
            Self::Any(conditions) => all(f, conditions, " or "),
        }
    }
}
