//! What a key held with Shift asks of the end of a [`SelectionArea`](super::SelectionArea)'s
//! selection that moves, on each platform.

use flui_foundation::TextDirection;
use flui_platform::TargetPlatform;
use flui_platform::input::keyboard::{Modifiers, NamedKey};

use super::order::StepSize;
use crate::command_modifiers::has_any_command_modifier;
use crate::text::editable_text::{is_apple, is_word_jump_modifier};

/// Where a key moves the end of a selection. `forward` is the way the texts read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum KeyStep {
    /// Over a character or a word, into the next text at the end of one.
    Along { size: StepSize, forward: bool },
    /// To an end of the line.
    LineEnd { forward: bool },
    /// To a line above or below.
    Line { down: bool },
    /// To an end of all the texts.
    TextEnd { forward: bool },
}

impl KeyStep {
    /// What `key` asks with Shift and `modifiers`; `None` for a key the area leaves to what is
    /// around it. `direction` says which way Left and Right go: toward a side of a line that
    /// reads that way.
    ///
    /// | Keys | macOS, iOS | Elsewhere |
    /// |---|---|---|
    /// | Home, End | the end of the texts | the end of the line |
    /// | Cmd+Left, Cmd+Right | the end of the line | |
    /// | Cmd+Up, Cmd+Down | the end of the texts | |
    /// | Ctrl+Home, Ctrl+End | | the end of the texts |
    pub(super) fn of(
        key: NamedKey,
        modifiers: Modifiers,
        platform: TargetPlatform,
        direction: TextDirection,
    ) -> Option<Self> {
        let apple = is_apple(platform);
        let plain = !has_any_command_modifier(modifiers);
        let only = |modifier: Modifiers| {
            [Modifiers::CONTROL, Modifiers::ALT, Modifiers::META]
                .into_iter()
                .all(|other| modifiers.contains(other) == (other == modifier))
        };
        let command = apple && only(Modifiers::META);
        let control = !apple && only(Modifiers::CONTROL);
        Some(match key {
            NamedKey::ArrowLeft | NamedKey::ArrowRight => {
                let forward = (key == NamedKey::ArrowRight) == (direction == TextDirection::Ltr);
                let size = if plain {
                    StepSize::Character
                } else if is_word_jump_modifier(modifiers, platform) {
                    if apple {
                        StepSize::LetteredWord
                    } else {
                        StepSize::Word
                    }
                } else if command {
                    return Some(Self::LineEnd { forward });
                } else {
                    return None;
                };
                Self::Along { size, forward }
            }
            NamedKey::ArrowUp | NamedKey::ArrowDown => {
                let down = key == NamedKey::ArrowDown;
                if plain {
                    Self::Line { down }
                } else if command {
                    Self::TextEnd { forward: down }
                } else {
                    return None;
                }
            }
            NamedKey::Home | NamedKey::End => {
                let forward = key == NamedKey::End;
                if control || (plain && apple) {
                    Self::TextEnd { forward }
                } else if plain {
                    Self::LineEnd { forward }
                } else {
                    return None;
                }
            }
            _ => return None,
        })
    }
}
