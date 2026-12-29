//! How a key is written in a menu.

use flui_platform::TargetPlatform;
use flui_platform::input::keyboard::{Key, Modifiers, NamedKey};
use flui_platform::menu::MenuKey;

use super::shortcuts::SingleActivator;

impl SingleActivator {
    /// The key as a menu of `platform` writes it: `⇧⌘S` on macOS and iOS,
    /// `Ctrl+Shift+S` elsewhere.
    ///
    /// ```
    /// use flui_platform::TargetPlatform;
    /// use flui_widgets::SingleActivator;
    ///
    /// let save_as = SingleActivator::character("s").meta().shift();
    /// assert_eq!(save_as.label(TargetPlatform::MacOS), "⇧⌘S");
    /// let save_as = SingleActivator::character("s").control().shift();
    /// assert_eq!(save_as.label(TargetPlatform::Windows), "Ctrl+Shift+S");
    /// ```
    #[must_use]
    pub fn label(&self, platform: TargetPlatform) -> String {
        let apple = matches!(platform, TargetPlatform::MacOS | TargetPlatform::iOS);
        let shift = self.shift == Some(true);
        let mut label = String::new();
        // The orders are the systems' own: Control, Option, Shift, Command on
        // Apple's; elsewhere the system's key, Control, Alt, Shift.
        let modifiers = if apple {
            [
                (self.control, "⌃"),
                (self.alt, "⌥"),
                (shift, "⇧"),
                (self.meta, "⌘"),
            ]
        } else {
            let meta = match platform {
                TargetPlatform::Windows => "Win+",
                TargetPlatform::Linux => "Super+",
                _ => "Meta+",
            };
            [
                (self.meta, meta),
                (self.control, "Ctrl+"),
                (self.alt, "Alt+"),
                (shift, "Shift+"),
            ]
        };
        let trigger = match &self.trigger {
            Key::Named(key) => named(*key, apple).to_owned(),
            Key::Character(text) if text.as_str() == " " => "Space".to_owned(),
            Key::Character(text) => text.as_str().to_uppercase(),
            Key::Dead(accent) => accent.iter().collect(),
            _ => String::new(),
        };
        // A key without a name says nothing, not its modifiers alone.
        if trigger.is_empty() {
            return trigger;
        }
        for (_, name) in modifiers.into_iter().filter(|(held, _)| *held) {
            label.push_str(name);
        }
        label.push_str(&trigger);
        label
    }
}

impl SingleActivator {
    /// The key for a menu the system draws, which writes it itself.
    pub(crate) fn menu_key(&self) -> MenuKey {
        let held = [
            (self.control, Modifiers::CONTROL),
            (self.shift == Some(true), Modifiers::SHIFT),
            (self.alt, Modifiers::ALT),
            (self.meta, Modifiers::META),
        ];
        let held = held.into_iter().filter(|(is_held, _)| *is_held);
        let modifiers = held.fold(Modifiers::NONE, |all, (_, one)| all | one);
        MenuKey::new(self.trigger.clone(), modifiers)
    }

    /// `keys` as `aria-keyshortcuts` lists them, one space between two. A key it has no name for is
    /// left out.
    pub(crate) fn aria_list(keys: &[Self]) -> String {
        let mut list = String::new();
        for name in keys.iter().map(Self::aria).filter(|name| !name.is_empty()) {
            if !list.is_empty() {
                list.push(' ');
            }
            list.push_str(&name);
        }
        list
    }

    /// The key in the `aria-keyshortcuts` grammar, the same on every platform: `Control+Shift+S`.
    fn aria(&self) -> String {
        let trigger = match &self.trigger {
            Key::Named(key) => key.as_str().to_owned(),
            Key::Character(text) => match text.as_str() {
                " " => "Space".to_owned(),
                "+" => "Plus".to_owned(),
                text => text.to_uppercase(),
            },
            _ => return String::new(),
        };
        let held = [
            (self.control, "Control+"),
            (self.alt, "Alt+"),
            (self.shift == Some(true), "Shift+"),
            (self.meta, "Meta+"),
        ];
        held.into_iter()
            .filter(|(held, _)| *held)
            .map(|(_, name)| name)
            .chain([trigger.as_str()])
            .collect()
    }
}

/// The name of `key`: a sign on Apple's systems where they have one, the
/// word on the key cap elsewhere.
fn named(key: NamedKey, apple: bool) -> &'static str {
    let (sign, word) = match key {
        NamedKey::ArrowLeft => ("←", "←"),
        NamedKey::ArrowRight => ("→", "→"),
        NamedKey::ArrowUp => ("↑", "↑"),
        NamedKey::ArrowDown => ("↓", "↓"),
        NamedKey::Enter => ("↩", "Enter"),
        NamedKey::Tab => ("⇥", "Tab"),
        NamedKey::Escape => ("⎋", "Esc"),
        NamedKey::Backspace => ("⌫", "Backspace"),
        NamedKey::Delete => ("⌦", "Del"),
        NamedKey::Insert => ("Insert", "Ins"),
        NamedKey::Home => ("↖", "Home"),
        NamedKey::End => ("↘", "End"),
        NamedKey::PageUp => ("⇞", "Page Up"),
        NamedKey::PageDown => ("⇟", "Page Down"),
        other => return other.as_str(),
    };
    if apple { sign } else { word }
}
