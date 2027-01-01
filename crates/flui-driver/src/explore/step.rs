//! What an exploration does to an app: one [`Step`], a [`Gesture`] on what a locator finds or a key
//! pressed to whatever holds the focus.
//!
//! A step names its element by a locator, never by a handle or a point, so the same list of steps
//! means the same thing in a fresh run of the app, in a shorter list, and in a test written from it.

use std::fmt;
use std::time::Duration;

use flui_protocol::arguments::{ArgumentForm, ArgumentValues};
use flui_protocol::emulation::{EmulatedPreferences, TextScale};
use flui_protocol::input::Direction;
use flui_protocol::locator::{Locator, Pick, Target};
use flui_protocol::method::{self, Method as _};
use flui_protocol::tree::Node;
use flui_protocol::wire::ActionName;
use serde_json::{Value, json};

use super::sample::Samples;
use super::shrink::Shrink;
use crate::compose;
use crate::error::Result;
use crate::window::Window;

/// The text tried in place of a longer one.
const PLAIN_TEXT: &str = "a";

/// What a [`Step`] does to an element.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Gesture {
    /// A tap.
    Tap,
    /// Two taps, as one double tap.
    DoubleTap,
    /// A press held for the long-press delay.
    LongPress,
    /// A stroke that ends slowly.
    Swipe(Direction),
    /// A press on the element, a move to the one this locator finds, a release.
    DragTo(Box<Locator>),
    /// The text takes the place of what the field holds.
    Type(String),
    /// A command the element offers, done as an assistive technology does it.
    Command {
        /// The label it is offered under.
        label: String,
        /// The arguments it is given.
        #[serde(default, skip_serializing_if = "Samples::is_empty")]
        given: Samples,
    },
    /// An action the element offers, asked for as an agent does with these arguments: the press of a button
    /// that takes some.
    Action {
        /// Which of its actions.
        action: ActionName,
        /// The arguments it is given.
        given: Samples,
    },
}

/// What a [`Step`] does.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Act {
    /// A gesture on the element the locator finds.
    On(Box<Locator>, Gesture),
    /// A key chord (`"Control+a"`) pressed to whatever holds the focus.
    Press(String),
    /// The user's preference for the size of text, as the settings of the system change it under the app: every
    /// text of the window this many times its size, or as the system has it.
    TextScale(Option<TextScale>),
}

/// What an element is asked for with arguments: an action and, for a command, its label.
pub(super) type Operation<'a> = (ActionName, Option<&'a str>);

/// One step of an exploration, which [`Explore::replay`](super::Explore::replay) takes again.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct Step {
    /// What is done.
    pub act: Act,
    /// Whether the next step comes at once, before what this one began has ended: a second press
    /// while the first one's animation still runs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hurried: bool,
}

impl Step {
    /// `gesture` on the element `locator` finds, the window left to settle after it.
    #[must_use]
    pub fn on(locator: Locator, gesture: Gesture) -> Self {
        Self::of(Act::On(Box::new(locator), gesture))
    }

    /// `chord` pressed to whatever holds the focus, the window left to settle after it.
    #[must_use]
    pub fn press(chord: impl Into<String>) -> Self {
        Self::of(Act::Press(chord.into()))
    }

    /// The user's preference for the size of text set to `scale`, or left to the system again.
    #[must_use]
    pub const fn text_scale(scale: Option<TextScale>) -> Self {
        Self::of(Act::TextScale(scale))
    }

    const fn of(act: Act) -> Self {
        Self {
            act,
            hurried: false,
        }
    }

    /// The same, with the next step coming at once.
    #[must_use]
    pub const fn hurried(mut self) -> Self {
        self.hurried = true;
        self
    }

    /// The element it is done to; none for keys, which go to the focus.
    #[must_use]
    pub const fn element(&self) -> Option<&Locator> {
        match &self.act {
            Act::On(element, _) => Some(element),
            Act::Press(_) | Act::TextScale(_) => None,
        }
    }

    /// The operation it asks for with samples, on which element: none for a step that gives nothing.
    pub(super) fn operation(&self) -> Option<(&Locator, Operation<'_>, &Samples)> {
        let (element, operation, given) = match &self.act {
            Act::On(element, Gesture::Command { label, given }) => {
                (element, (ActionName::Command, Some(label.as_str())), given)
            }
            Act::On(element, Gesture::Action { action, given }) => {
                (element, (*action, None), given)
            }
            _ => return None,
        };
        (!given.is_empty()).then_some((&**element, operation, given))
    }

    /// What its samples come to on its element in `window` now, waited for as long as `within`: nothing for a
    /// step that has none, which asks the app nothing. A sample of an argument that is gone is left out.
    pub(super) fn values(
        &self,
        window: &mut Window<'_>,
        within: Duration,
    ) -> Result<ArgumentValues> {
        let Some((element, operation, given)) = self.operation() else {
            return Ok(ArgumentValues::new());
        };
        let on = Target::Locator(element.clone().in_window(window.id()));
        let one = compose::resolve(window.driver, &on, within)?;
        let matches = window.matches(element.clone())?;
        let node = matches.iter().find(|found| found.element == one);
        let takes = node.map_or(&[][..], |found| arguments_of(&found.node, operation));
        let values = given.iter().filter_map(|(name, sample)| {
            let form = takes.iter().find(|form| form.name == *name)?;
            Some((name, sample.value(form)?))
        });
        Ok(values.fold(ArgumentValues::new(), |values, (name, value)| {
            values.with(name, value)
        }))
    }

    /// Do it in `window` with `values` for its arguments, waiting for its element for as long as `within`.
    pub(super) fn take(
        &self,
        window: &mut Window<'_>,
        values: &ArgumentValues,
        within: Duration,
    ) -> Result<()> {
        if let Act::TextScale(scale) = self.act {
            return window.set_text_scale(scale).map(drop);
        }
        let (method, mut params) = self.call(values);
        if self.element().is_some() {
            params["target"]["locator"]["window"] = json!(window.id());
            params["timeout_ms"] = json!(u64::try_from(within.as_millis()).unwrap_or(u64::MAX));
        } else {
            params["window"] = json!(window.id());
        }
        window.act_by_name(method, params).map(drop)
    }

    /// The method of the table it is, and its parameters, `values` for its arguments among them.
    pub(super) fn call(&self, values: &ArgumentValues) -> (&'static str, Value) {
        let (element, gesture) = match &self.act {
            Act::On(element, gesture) => (element, gesture),
            Act::Press(chord) => {
                return (method::ElementPressKeys::NAME, json!({ "keys": [chord] }));
            }
            Act::TextScale(scale) => {
                let own = EmulatedPreferences::new();
                let set = scale.map_or(own, |scale| own.text_scale(scale));
                return (method::EmulationSetPreferences::NAME, json!(set));
            }
        };
        let (method, mut params) = match gesture {
            Gesture::Tap => (method::ElementTap::NAME, json!({})),
            Gesture::DoubleTap => (method::ElementDoubleTap::NAME, json!({})),
            Gesture::LongPress => (method::ElementLongPress::NAME, json!({})),
            Gesture::Swipe(direction) => (
                method::ElementSwipe::NAME,
                json!({ "direction": direction }),
            ),
            Gesture::DragTo(to) => (
                method::ElementDragTo::NAME,
                json!({ "to": { "locator": to } }),
            ),
            Gesture::Type(text) => (method::ElementTypeText::NAME, json!({ "text": text })),
            Gesture::Command { label, .. } => (
                method::ElementPerformAction::NAME,
                json!({ "action": ActionName::Command, "command": label }),
            ),
            Gesture::Action { action, .. } => (
                method::ElementPerformAction::NAME,
                json!({ "action": action }),
            ),
        };
        if !values.is_empty() {
            params["arguments"] = json!(values);
        }
        params["target"] = json!({ "locator": element });
        (method, params)
    }

    /// The same at the same pace, doing `gesture` in place of its own.
    fn with_gesture(&self, element: &Locator, gesture: Gesture) -> Self {
        Self {
            act: Act::On(Box::new(element.clone()), gesture),
            hurried: self.hurried,
        }
    }
}

impl Shrink for Step {
    fn plainer(&self) -> Vec<Self> {
        let mut plainer = Vec::new();
        if self.hurried {
            plainer.push(Self::of(self.act.clone()));
        }
        if let Act::On(element, gesture) = &self.act {
            let plainer_gestures = match gesture {
                Gesture::DoubleTap
                | Gesture::LongPress
                | Gesture::Swipe(_)
                | Gesture::DragTo(_) => vec![Gesture::Tap],
                Gesture::Type(text) if text.len() > PLAIN_TEXT.len() => {
                    vec![Gesture::Type(PLAIN_TEXT.to_owned())]
                }
                Gesture::Tap | Gesture::Type(_) => Vec::new(),
                Gesture::Command { label, given } => {
                    let with = |given| Gesture::Command {
                        label: label.clone(),
                        given,
                    };
                    fewer(given).map(with).collect()
                }
                Gesture::Action { action, given } => {
                    let asked = fewer(given).filter(|given| !given.is_empty());
                    let asked = asked.map(|given| Gesture::Action {
                        action: *action,
                        given,
                    });
                    std::iter::once(Gesture::Tap).chain(asked).collect()
                }
            };
            let gestures = plainer_gestures.into_iter();
            plainer.extend(gestures.map(|gesture| self.with_gesture(element, gesture)));
        }
        plainer
    }

    fn text(&self) -> Option<&str> {
        match &self.act {
            Act::On(_, Gesture::Type(text)) => Some(text),
            _ => None,
        }
    }

    fn with_text(&self, text: String) -> Self {
        match &self.act {
            Act::On(element, Gesture::Type(_)) => self.with_gesture(element, Gesture::Type(text)),
            _ => self.clone(),
        }
    }
}

impl fmt::Display for Step {
    /// `tap button "Save"`, `type "hi" into text_input "Name"`, `press Tab`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.act {
            Act::Press(chord) => write!(f, "press {}", if chord == " " { "Space" } else { chord })?,
            Act::TextScale(Some(scale)) => write!(f, "set the text to {scale} times its size")?,
            Act::TextScale(None) => f.write_str("set the text to its own size")?,
            Act::On(element, gesture) => {
                let on = LocatorName(element);
                match gesture {
                    Gesture::Tap => write!(f, "tap {on}")?,
                    Gesture::DoubleTap => write!(f, "tap twice {on}")?,
                    Gesture::LongPress => write!(f, "press and hold {on}")?,
                    Gesture::Swipe(direction) => write!(f, "swipe {} on {on}", direction.name())?,
                    Gesture::DragTo(to) => write!(f, "drag {on} to {}", LocatorName(to))?,
                    Gesture::Type(text) => write!(f, "type {text:?} into {on}")?,
                    Gesture::Command { label, given } => {
                        write!(f, "do {label:?}{} on {on}", With(given))?;
                    }
                    Gesture::Action { action, given } => {
                        write!(f, "{} {on}{}", action.name(), With(given))?;
                    }
                }
            }
        }
        if self.hurried {
            f.write_str(", and at once")?;
        }
        Ok(())
    }
}

/// The samples, in words: ` with count at its most, note not in ASCII`.
struct With<'s>(&'s Samples);

impl fmt::Display for With<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (at, (name, sample)) in self.0.iter().enumerate() {
            let before = if at == 0 { " with" } else { "," };
            write!(f, "{before} {name} {}", sample.name())?;
        }
        Ok(())
    }
}

/// What a locator looks for, in words.
pub(super) struct LocatorName<'l>(pub(super) &'l Locator);

impl fmt::Display for LocatorName<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let locator = self.0;
        if locator.root {
            return f.write_str("the window");
        }
        f.write_str(locator.role.map_or("element", |role| role.name()))?;
        if let Some(identifier) = &locator.identifier {
            write!(f, " #{identifier}")?;
        }
        let texts = [&locator.name, &locator.value, &locator.description];
        for text in texts.into_iter().flatten() {
            write!(f, " {:?}", text.needle())?;
        }
        match locator.pick {
            Pick::First => f.write_str(", the first")?,
            Pick::Last => f.write_str(", the last")?,
            Pick::Nth(index) => write!(f, ", number {}", index + 1)?,
            _ => {}
        }
        if let Some(within) = &locator.within {
            write!(f, " in {}", LocatorName(within))?;
        }
        Ok(())
    }
}

/// What `node` lets be set of the operation of this action, and of the command of this label.
pub(super) fn arguments_of<'node>(
    node: &'node Node,
    (action, command): Operation<'_>,
) -> &'node [ArgumentForm] {
    let mut forms = node.forms.iter();
    let form = forms.find(|form| form.action == action && form.command.as_deref() == command);
    form.map_or(&[], |form| &form.arguments)
}

/// `given` with fewer samples: none of them, then each left out alone.
fn fewer(given: &Samples) -> impl Iterator<Item = Samples> + '_ {
    let none = (!given.is_empty()).then(Samples::new);
    let without = |name: &String| {
        let mut fewer = given.clone();
        fewer.remove(name);
        fewer
    };
    let alone = given.keys().map(without);
    none.into_iter()
        .chain(alone.filter(|fewer| !fewer.is_empty()))
}

/// The size `steps` leave the text at; none where that is the system's.
pub(super) fn text_scale_after(steps: &[Step]) -> Option<TextScale> {
    let mut last_first = steps.iter().rev();
    last_first
        .find_map(|step| match step.act {
            Act::TextScale(scale) => Some(scale),
            _ => None,
        })
        .flatten()
}
