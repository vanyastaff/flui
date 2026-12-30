//! What an engine was told to load, by the words it reports the start of it in.

use std::collections::VecDeque;

use flui_platform::http::HttpUrl;
use flui_platform::web_page::{GoingBy, PageTarget};

/// The most that is kept.
const MAX_KEPT: usize = 16;

/// What the engine was told to load, by the application or for a window the page asked for.
#[derive(Debug, PartialEq, Eq)]
enum Order {
    Address(HttpUrl),
    Text,
}

/// What the engine was told to load and did not report the start of yet, the oldest first.
///
/// An engine reports a navigation that was ordered as it does one of the page's or the user's own,
/// so they are told apart here.
#[derive(Debug, Default)]
pub(crate) struct Orders(VecDeque<(Order, GoingBy)>);

impl Orders {
    /// The application asked for `target`.
    pub(crate) fn target(&mut self, target: &PageTarget) {
        let order = match target {
            PageTarget::Address(address) => Order::Address(address.clone()),
            _ => Order::Text,
        };
        // A window's is behind it, and never begins where it led to a place in the same document.
        self.0.retain(|(_, by)| *by == GoingBy::Other);
        self.put(order, GoingBy::Other);
    }

    /// The page asked for a window at `address`, which the main frame goes to in its place.
    /// `false` where it asks for more than are kept: one that is forgotten would begin as a link
    /// the user pressed.
    pub(crate) fn window(&mut self, address: HttpUrl, by: GoingBy) -> bool {
        let is_taken = self.0.len() < MAX_KEPT;
        if is_taken {
            self.put(Order::Address(address), by);
        }
        is_taken
    }

    fn put(&mut self, order: Order, by: GoingBy) {
        if self.0.len() == MAX_KEPT {
            self.0.pop_front();
        }
        self.0.push_back((order, by));
    }

    /// The last one was refused by the call that ordered it.
    pub(crate) fn take_back(&mut self) {
        self.0.pop_back();
    }

    /// Where the ordered navigation to `uri` is, which is the engine's word for a text if
    /// `is_a_text`.
    fn position(&self, uri: &str, is_a_text: bool) -> Option<usize> {
        self.0.iter().position(|(order, _)| match order {
            Order::Address(address) => HttpUrl::try_new(uri).is_ok_and(|uri| uri == *address),
            Order::Text => is_a_text,
        })
    }

    /// What began the ordered navigation to `uri`, which is the engine's word for a text if
    /// `is_a_text`; `None` for one nobody ordered. Those ordered before it were replaced and begin
    /// no more.
    pub(crate) fn begins(&mut self, uri: &str, is_a_text: bool) -> Option<GoingBy> {
        let at = self.position(uri, is_a_text)?;
        self.0.drain(..=at).next_back().map(|(_, by)| by)
    }

    /// Whether [`begins`](Self::begins) would find one.
    #[cfg(any(target_vendor = "apple", test))]
    pub(crate) fn has(&self, uri: &str, is_a_text: bool) -> bool {
        self.position(uri, is_a_text).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(url: &str) -> HttpUrl {
        HttpUrl::try_new(url).expect("an address")
    }

    /// Red-check: a window outlives the target that replaced its page.
    /// ```diff
    /// src/orders.rs
    /// -        self.0.retain(|(_, by)| *by == GoingBy::Other);
    /// ```
    #[test]
    fn what_was_ordered_is_told_from_a_link_the_user_pressed() {
        let mut orders = Orders::default();
        orders.target(&PageTarget::Address(address("https://flui.rs")));
        orders.target(&PageTarget::Text("<p>one</p>".into()));
        let pressed = GoingBy::Link { pressed: true };
        assert!(orders.window(address("https://flui.rs/window"), pressed));

        assert_eq!(orders.begins("https://flui.rs/other", false), None);
        // An engine writes the path that was left out.
        assert!(orders.has("https://flui.rs/", false));
        assert_eq!(
            orders.begins("https://flui.rs/", false),
            Some(GoingBy::Other)
        );
        // A second one like it is the page's.
        assert_eq!(orders.begins("https://flui.rs/", false), None);
        assert_eq!(
            orders.begins("https://flui.rs/window", false),
            Some(pressed)
        );
        // The text was asked for before the window, and begins no more.
        assert_eq!(orders.begins("data:text/html,words", true), None);

        orders.target(&PageTarget::Text("".into()));
        assert_eq!(orders.begins("about:blank", false), None, "a page's own");
        orders.take_back();
        assert_eq!(orders.begins("data:text/html,", true), None);

        // A window that led to a place in the document never began.
        assert!(orders.window(address("https://flui.rs/"), pressed));
        orders.target(&PageTarget::Address(address("https://flui.rs/")));
        assert_eq!(
            orders.begins("https://flui.rs/", false),
            Some(GoingBy::Other)
        );
    }

    /// Red-check: the windows of a page push out each other.
    /// ```diff
    /// src/orders.rs
    /// -        let is_taken = self.0.len() < MAX_KEPT;
    /// +        let is_taken = true;
    /// ```
    #[test]
    fn a_page_asks_for_no_more_windows_than_are_told_apart() {
        let mut orders = Orders::default();
        let by = GoingBy::Link { pressed: false };
        for at in 0..MAX_KEPT {
            assert!(orders.window(address(&format!("https://flui.rs/{at}")), by));
        }
        assert!(!orders.window(address("https://flui.rs/more"), by));
        assert_eq!(orders.begins("https://flui.rs/0", false), Some(by));
        assert!(orders.window(address("https://flui.rs/more"), by));
    }
}
