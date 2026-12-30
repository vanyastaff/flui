//! What stays of `WebKit`'s menu over a page.

/// An entry of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Entry {
    /// By the name `WebKit` gives it.
    Named(String),
    /// One without a name, by the number of what it does (`ContextMenuAction` in `WebKit`).
    Unnamed(isize),
    Separator,
}

/// Of the entries that `WebKit` gives no name: cut, which is before paste, and a word's spellings,
/// that there are none, to ignore the word and to learn it.
const CUT_AND_SPELLINGS: [isize; 5] = [13, 15, 16, 17, 18];

/// Whether each of `entries` stays. A separator does between two that do, one for them all.
///
/// Over a text the ways back and on and the reload go: `WebKit` has no text in its history, so its own
/// ones lead past the page behind the text and to an empty page.
pub(super) fn left(entries: Vec<Entry>, is_of_a_text: bool) -> Vec<bool> {
    let mut stays: Vec<bool> = Vec::with_capacity(entries.len());
    // Where the separator is that stays if an entry after it does.
    let mut between = None;
    let mut follows_an_entry = false;
    for (at, entry) in entries.iter().enumerate() {
        let is_left = match entry {
            Entry::Named(name) => is_a_readers(name) && !(is_of_a_text && moves_the_page(name)),
            Entry::Unnamed(action) => CUT_AND_SPELLINGS.contains(action),
            Entry::Separator => {
                if follows_an_entry && between.is_none() {
                    between = Some(at);
                }
                false
            }
        };
        stays.push(is_left);
        if is_left {
            follows_an_entry = true;
            if let Some(between) = between.take() {
                stays[between] = true;
            }
        }
    }
    stays
}

fn moves_the_page(name: &str) -> bool {
    matches!(
        name,
        "WKMenuItemIdentifierGoBack"
            | "WKMenuItemIdentifierGoForward"
            | "WKMenuItemIdentifierReload"
    )
}

/// Whether the entry `name` is what a page's reader does with the text and the page. `WebKit`'s
/// others open windows, save, share, show the page's source, or ask a service.
fn is_a_readers(name: &str) -> bool {
    let name = name.strip_prefix("WKMenuItemIdentifier");
    matches!(
        name,
        Some(
            "GoBack"
                | "GoForward"
                | "Reload"
                | "OpenLink"
                | "Copy"
                | "CopyImage"
                | "CopyLink"
                | "CopyMediaLink"
                | "Paste"
                | "SpellingMenu"
                | "ShowSpellingPanel"
                | "CheckSpelling"
                | "CheckSpellingWhileTyping"
                | "CheckGrammarWithSpelling"
                | "SpeechMenu"
                | "ShowHideMediaControls"
                | "PlayAllAnimations"
                | "PauseAllAnimations"
                | "PlayAnimation"
                | "PauseAnimation"
        )
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Red-check: whatever `WebKit` adds to its menu is shown.
    /// ```diff
    /// src/webkit/menu.rs
    /// -            Entry::Named(name) => is_a_readers(name) && !(is_of_a_text && moves_the_page(name)),
    /// +            Entry::Named(name) => !(is_of_a_text && moves_the_page(name)),
    /// ```
    #[test]
    fn the_menu_keeps_what_a_reader_does() {
        let named = |name: &str| Entry::Named(format!("WKMenuItemIdentifier{name}"));
        let menu = vec![
            Entry::Separator,
            named("OpenLink"),
            named("OpenLinkInNewWindow"),
            named("DownloadLinkedFile"),
            Entry::Separator,
            named("ShareMenu"),
            Entry::Separator,
            named("Copy"),
            Entry::Unnamed(13),
            Entry::Unnamed(75),
            Entry::Named("com.example.other".to_owned()),
            Entry::Separator,
            named("InspectElement"),
        ];
        let kept = [
            false, true, false, false, true, false, false, true, true, false, false, false, false,
        ];
        assert_eq!(left(menu, false), kept);
        assert_eq!(left(Vec::new(), false), [] as [bool; 0]);

        let menu = || vec![named("GoBack"), named("Reload"), named("Copy")];
        assert_eq!(left(menu(), false), [true, true, true]);
        assert_eq!(left(menu(), true), [false, false, true], "of a text");
    }
}
