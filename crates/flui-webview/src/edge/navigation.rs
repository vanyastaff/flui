//! What Edge's words for a navigation mean, with no call of its.

use std::collections::VecDeque;

use flui_platform::http::HttpUrl;
use flui_platform::web_page::NavigationId;

/// The most that is kept: older ones are forgotten.
const MAX_KEPT: usize = 16;

/// Whether Edge calls the start of a text it was handed `uri`. No page goes to such an address by
/// itself.
pub(super) fn names_a_text(uri: &str) -> bool {
    uri.starts_with("data:text/html")
}

/// The page's own title: Edge calls a page without one by its address, as it would show that to the
/// user: with what is encoded in it read, and without `http://`.
pub(super) fn title<'a>(title: &'a str, source: &str) -> &'a str {
    let is_the_address = || {
        if title.bytes().any(|byte| byte.is_ascii_whitespace()) {
            return Some(false);
        }
        let source = HttpUrl::try_new(source).ok()?;
        if HttpUrl::try_new(title).is_ok_and(|named| named == source) {
            return Some(true);
        }
        let prefixed = format!("http://{title}");
        Some(HttpUrl::try_new(&prefixed).is_ok_and(|named| named == source))
    };
    if title == source
        || title == "about:blank"
        || names_a_text(title)
        || is_the_address() == Some(true)
    {
        ""
    } else {
        title
    }
}

/// A navigation that went on.
#[derive(Debug)]
struct Going {
    /// Edge's number, which its redirects have too.
    edge: u64,
    page: NavigationId,
    /// Its document came, and it is not Edge's page of an error.
    has_come: bool,
}

/// The page's numbers for the navigations Edge is on.
#[derive(Debug, Default)]
pub(super) struct Navigations(VecDeque<Going>);

impl Navigations {
    /// Edge's navigation `edge`, or what its server sent it on to, is `page` now.
    pub(super) fn record_navigation(&mut self, edge: u64, page: NavigationId) {
        self.0.retain(|going| going.edge != edge);
        if self.0.len() == MAX_KEPT {
            self.0.pop_front();
        }
        self.0.push_back(Going {
            edge,
            page,
            has_come: false,
        });
    }

    pub(super) fn page(&self, edge: u64) -> Option<NavigationId> {
        let going = self.0.iter().find(|going| going.edge == edge);
        going.map(|going| going.page)
    }

    /// The document of `edge` came: its number.
    pub(super) fn commit(&mut self, edge: u64) -> Option<NavigationId> {
        let going = self.0.iter_mut().find(|going| going.edge == edge)?;
        going.has_come = true;
        Some(going.page)
    }

    /// `edge` is over: its number, and whether its document had come.
    pub(super) fn finish(&mut self, edge: u64) -> Option<(NavigationId, bool)> {
        let at = self.0.iter().position(|going| going.edge == edge)?;
        self.0.remove(at).map(|going| (going.page, going.has_come))
    }
}

/// Whether an entry of Edge's menu stays: what a page's reader does with the text and the page.
/// Edge's others open windows, save, print, share, or ask a service.
pub(super) fn stays_in_the_menu(name: &str) -> bool {
    matches!(
        name,
        "back"
            | "forward"
            | "reload"
            | "undo"
            | "redo"
            | "cut"
            | "copy"
            | "paste"
            | "pasteAndMatchStyle"
            | "selectAll"
            | "copyLinkLocation"
            | "copyImage"
            | "copyImageLocation"
            | "spellCheck"
            | "emoji"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_without_a_title_has_none() {
        assert_eq!(title("Help", "https://flui.rs/"), "Help");
        assert_eq!(title("https://flui.rs/", "https://flui.rs/"), "");
        assert_eq!(title("about:blank", "about:blank"), "");
        assert_eq!(title("flui.rs/a", "http://flui.rs/a"), "");
        assert_eq!(title("flui.rs/ж", "http://flui.rs/%D0%B6"), "");
        assert_eq!(title("flui.rs", "https://docs.flui.rs/"), "flui.rs");
    }
}
