//! What an exploration does to an app: one [`Step`], a [`Gesture`] on what a locator finds or a key
//! pressed to whatever holds the focus.
//!
//! A step names its element by a locator, never by a handle or a point, so the same list of steps
//! means the same thing in a fresh run of the app, in a shorter list, and in a test written from it.

use std::fmt;
use std::time::Duration;

use flui_protocol::act::ActOutcome;
use flui_protocol::input::Direction;
use flui_protocol::locator::{Locator, Pick};
use flui_protocol::method::{self, Method as _};
use flui_protocol::wire::ActionName;
use serde_json::{Value, json};

use super::shrink::Shrink;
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
    /// The command the element offers under this label, done as an assistive technology does it.
    Command(String),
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
}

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
            Act::Press(_) => None,
        }
    }

    /// Do it in `window`, waiting for its element for as long as `within`.
    pub(super) fn take(&self, window: &mut Window<'_>, within: Duration) -> Result<ActOutcome> {
        let (element, gesture) = match &self.act {
            Act::On(element, gesture) => (element, gesture),
            Act::Press(chord) => return window.press_keys(&[chord]),
        };
        let mut element = window.locate(Locator::clone(element)).timeout(within);
        match gesture {
            Gesture::Tap => element.tap(),
            Gesture::DoubleTap => element.double_tap(),
            Gesture::LongPress => element.long_press(None),
            Gesture::Swipe(direction) => element.swipe(*direction),
            Gesture::DragTo(to) => element.drag_to(Locator::clone(to)),
            Gesture::Type(text) => element.type_text(text),
            Gesture::Command(label) => element.command(label),
        }
    }

    /// The method of the table it is, and its parameters.
    pub(super) fn call(&self) -> (&'static str, Value) {
        let (element, gesture) = match &self.act {
            Act::On(element, gesture) => (element, gesture),
            Act::Press(chord) => {
                return (method::ElementPressKeys::NAME, json!({ "keys": [chord] }));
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
            Gesture::Command(label) => (
                method::ElementPerformAction::NAME,
                json!({ "action": ActionName::Command, "command": label }),
            ),
        };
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
            let plain = match gesture {
                Gesture::DoubleTap
                | Gesture::LongPress
                | Gesture::Swipe(_)
                | Gesture::DragTo(_) => Some(Gesture::Tap),
                Gesture::Type(text) if text.len() > PLAIN_TEXT.len() => {
                    Some(Gesture::Type(PLAIN_TEXT.to_owned()))
                }
                Gesture::Tap | Gesture::Type(_) | Gesture::Command(_) => None,
            };
            plainer.extend(plain.map(|gesture| self.with_gesture(element, gesture)));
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
            Act::On(element, gesture) => {
                let on = Named(element);
                match gesture {
                    Gesture::Tap => write!(f, "tap {on}")?,
                    Gesture::DoubleTap => write!(f, "tap twice {on}")?,
                    Gesture::LongPress => write!(f, "press and hold {on}")?,
                    Gesture::Swipe(direction) => write!(f, "swipe {} on {on}", direction.name())?,
                    Gesture::DragTo(to) => write!(f, "drag {on} to {}", Named(to))?,
                    Gesture::Type(text) => write!(f, "type {text:?} into {on}")?,
                    Gesture::Command(label) => write!(f, "do {label:?} on {on}")?,
                }
            }
        }
        if self.hurried {
            f.write_str(", and at once")?;
        }
        Ok(())
    }
}

/// What a locator looks for, in words.
pub(super) struct Named<'l>(pub(super) &'l Locator);

impl fmt::Display for Named<'_> {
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
            write!(f, " in {}", Named(within))?;
        }
        Ok(())
    }
}
