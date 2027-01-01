//! Where a Win32 window stands in the desktop's input, from what its messages
//! tell and which window is in front.
//!
//! Win32 keeps an active window and a focus for each thread, and tells a
//! window of both as its thread has them, whichever window is in front. A
//! window that opens behind another is told at once that it is active and has
//! the focus, though the keys go to the other; when the user brings it to the
//! front, its thread's part is unchanged, and `WM_NCACTIVATE`, which has its
//! title drawn as active, is all it is told. So each of these messages is
//! taken with the desktop's own answer beside it.
//!
//! The pure half: it names no OS type, so every host runs its tests.

#![forbid(unsafe_code)]
#![cfg_attr(
    not(windows),
    allow(
        dead_code,
        reason = "off Windows the standing is compiled for its tests alone"
    )
)]

use flui_platform::WindowFocus;

/// What one message tells a window of its thread's input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InputChange {
    /// `WM_ACTIVATE`: it is the thread's active window, or no longer.
    Active(bool),
    /// `WM_SETFOCUS` or `WM_KILLFOCUS`: it has the thread's focus, or no
    /// longer.
    Focus(bool),
    /// `WM_NCACTIVATE`: its title is to be drawn again. What it says to draw
    /// is no fact of the input: a flashing window is told both in turn.
    Title,
}

/// What became of the desktop's keyboard for a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Keyboard {
    Gained,
    Lost,
}

/// What the messages told so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Standing {
    /// Its thread's active window.
    active: bool,
    /// Its thread's focus.
    focus: bool,
    /// Another window was in front at the last message.
    behind: bool,
}

impl Standing {
    /// The standing after a message told `told` while another window was in
    /// front of the desktop, or (`behind` false) this one or none.
    #[must_use]
    pub(crate) fn after(mut self, told: InputChange, behind: bool) -> Self {
        self.behind = behind;
        match told {
            InputChange::Active(active) => self.active = active,
            InputChange::Focus(focus) => self.focus = focus,
            InputChange::Title => {}
        }
        self
    }

    /// The window's part in the desktop's input: none while another window is
    /// in front.
    #[must_use]
    pub(crate) fn focus(self) -> WindowFocus {
        if self.behind {
            WindowFocus::Inactive
        } else {
            WindowFocus::reported(self.focus, self.active)
        }
    }

    /// What the window's hooks hear of the keyboard once `told` moved the
    /// window from `before` to here. `WM_KILLFOCUS` is always a loss, though
    /// the window had no keyboard: which window is in front is known only as
    /// of the last message, and what is held in the window sees no release.
    #[must_use]
    pub(crate) fn heard(self, before: Self, told: InputChange) -> Option<Keyboard> {
        match (before.focus().is_focused(), self.focus().is_focused()) {
            (true, false) => Some(Keyboard::Lost),
            _ if told == InputChange::Focus(false) => Some(Keyboard::Lost),
            (false, true) => Some(Keyboard::Gained),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use flui_platform::WindowFocus::{self, Active, Focused, Inactive};

    use super::InputChange::{self, Focus, Title};
    use super::Keyboard::{self, Gained, Lost};
    use super::Standing;

    /// Which window is in front as a message comes.
    const OTHER: bool = true;
    const OURS: bool = false;

    /// What a window stands at after each message.
    fn stands(messages: &[(InputChange, bool)]) -> Vec<WindowFocus> {
        messages
            .iter()
            .scan(Standing::default(), |standing, &(told, behind)| {
                *standing = standing.after(told, behind);
                Some(standing.focus())
            })
            .collect()
    }

    /// The first two are the messages Windows Server 2025 sent, each with the
    /// window in front as it came (2026-12-23). Red-check: leave `behind` out,
    /// and the window that opened behind another has the keyboard from the
    /// start, so nothing changes when the user brings it to the front.
    /// ```diff
    /// src/window/windows/standing.rs
    /// -        self.behind = behind;
    /// +        let _ = behind;
    /// ```
    #[test]
    fn a_window_has_the_keyboard_only_in_front() {
        for (what, messages, expected) in [
            (
                "a window opens in front",
                &[
                    (Title, OURS),
                    (InputChange::Active(true), OURS),
                    (Focus(true), OURS),
                ] as &[_],
                &[Inactive, Active, Focused] as &[_],
            ),
            (
                "a window opens behind another, and a press on its title brings it to the front",
                &[
                    (Title, OTHER),
                    (InputChange::Active(true), OTHER),
                    (Focus(true), OTHER),
                    (Title, OURS),
                ],
                &[Inactive, Inactive, Inactive, Focused],
            ),
            (
                "the user leaves for another window and comes back",
                &[
                    (InputChange::Active(true), OURS),
                    (Focus(true), OURS),
                    (Title, OTHER),
                    (InputChange::Active(false), OTHER),
                    (Focus(false), OTHER),
                    (Title, OURS),
                    (InputChange::Active(true), OURS),
                    (Focus(true), OURS),
                ],
                &[
                    Active, Focused, Inactive, Inactive, Inactive, Inactive, Active, Focused,
                ],
            ),
        ] {
            assert_eq!(stands(messages), expected, "{what}");
        }
    }

    /// The hooks hear of the keyboard from whichever message tells of it: a
    /// screen reader's tree, a held pointer and a held button all end with it.
    /// Red-check: take the loss from `WM_KILLFOCUS` alone, and a window left
    /// with its thread's focus is never heard to lose it.
    /// ```diff
    /// src/window/windows/standing.rs
    /// -            (true, false) => Some(Keyboard::Lost),
    /// ```
    #[test]
    fn a_change_of_the_keyboard_is_heard_whichever_message_tells() {
        let hears = |messages: &[(InputChange, bool)]| -> Vec<Option<Keyboard>> {
            messages
                .iter()
                .scan(Standing::default(), |standing, &(told, behind)| {
                    let before = std::mem::replace(standing, standing.after(told, behind));
                    Some(standing.heard(before, told))
                })
                .collect()
        };
        for (what, messages, expected) in [
            (
                "a window opens behind another, comes to the front and is left with its thread's focus",
                &[
                    (InputChange::Active(true), OTHER),
                    (Focus(true), OTHER),
                    (Title, OURS),
                    (Title, OTHER),
                    (Title, OURS),
                ] as &[_],
                &[None, None, Some(Gained), Some(Lost), Some(Gained)] as &[_],
            ),
            (
                "the user leaves for another window",
                &[
                    (InputChange::Active(true), OURS),
                    (Focus(true), OURS),
                    (Title, OTHER),
                    (InputChange::Active(false), OTHER),
                    (Focus(false), OTHER),
                ],
                &[None, Some(Gained), Some(Lost), None, Some(Lost)],
            ),
            (
                "a child window takes the focus and gives it back",
                &[
                    (InputChange::Active(true), OURS),
                    (Focus(true), OURS),
                    (Focus(false), OURS),
                    (Focus(true), OURS),
                ],
                &[None, Some(Gained), Some(Lost), Some(Gained)],
            ),
            (
                "a window behind another is told that its thread's focus went",
                &[(Focus(true), OTHER), (Focus(false), OTHER)],
                &[None, Some(Lost)],
            ),
        ] {
            assert_eq!(hears(messages), expected, "{what}");
        }
    }

    #[test]
    fn a_title_that_flashes_moves_no_keyboard() {
        let behind = [
            (InputChange::Active(true), OTHER),
            (Focus(true), OTHER),
            (Title, OTHER),
            (Title, OTHER),
        ];
        assert_eq!(stands(&behind), [Inactive; 4]);
        let in_front = [
            (InputChange::Active(true), OURS),
            (Focus(true), OURS),
            (Title, OURS),
        ];
        assert_eq!(stands(&in_front), [Active, Focused, Focused]);
    }
}
