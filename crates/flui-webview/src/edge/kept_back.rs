//! The requests of navigations that were not to go on.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How long after its navigation a request may come. Edge sends it within milliseconds, or never:
/// a frame of the page may ask for the same address later, and is to have it.
const LAPSE: Duration = Duration::from_secs(1);

/// The most that are kept: older ones go out.
const MAX_KEPT: usize = 8;

/// Where the main frame was not to go, and Edge may ask the server all the same: it asks while it
/// waits for the answer. A link that is good for one time would be used up before the user's
/// browser opens it.
#[derive(Debug, Default)]
pub(super) struct KeptBack(VecDeque<(String, Instant)>);

impl KeptBack {
    /// The page does not go to `uri`.
    pub(super) fn keep(&mut self, uri: String, now: Instant) {
        if self.0.len() == MAX_KEPT {
            self.0.pop_front();
        }
        self.0.push_back((uri, now));
    }

    /// The page goes to `uri`, whatever became of it before.
    pub(super) fn release(&mut self, uri: &str) {
        self.0.retain(|(kept, _)| !is_one_request(kept, uri));
    }

    /// Whether the request for `uri` is of a navigation that was not to go on. It is so once.
    pub(super) fn takes(&mut self, uri: &str, now: Instant) -> bool {
        (self.0).retain(|(_, since)| now.saturating_duration_since(*since) < LAPSE);
        let at = self
            .0
            .iter()
            .position(|(kept, _)| is_one_request(kept, uri));
        at.and_then(|at| self.0.remove(at)).is_some()
    }
}

/// Whether the two addresses are one to a server, which is told no fragment.
fn is_one_request(one: &str, other: &str) -> bool {
    let sent = |uri: &str| {
        uri.split_once('#')
            .map_or(uri.len(), |(sent, _)| sent.len())
    };
    one[..sent(one)] == other[..sent(other)]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Red-check: a request is kept back whenever it comes.
    /// ```diff
    /// src/edge/kept_back.rs
    /// -        (self.0).retain(|(_, since)| now.saturating_duration_since(*since) < LAPSE);
    /// ```
    #[test]
    fn the_request_of_a_refused_navigation_is_kept_back_once() {
        let mut kept = KeptBack::default();
        let start = Instant::now();
        kept.keep("https://flui.rs/a#part".to_owned(), start);
        kept.keep("https://flui.rs/b".to_owned(), start);
        assert!(!kept.takes("https://flui.rs/ab", start));
        // One that was refused since does not let it out.
        assert!(kept.takes("https://flui.rs/a", start));
        assert!(!kept.takes("https://flui.rs/a", start), "a frame's");
        assert!(!kept.takes("https://flui.rs/b", start + LAPSE), "too late");
    }

    /// Red-check: what the page may go to now is refused for what it asked before.
    /// ```diff
    /// src/edge/kept_back.rs
    /// -        self.0.retain(|(kept, _)| !is_one_request(kept, uri));
    /// ```
    #[test]
    fn a_navigation_that_goes_on_is_asked_for() {
        let mut kept = KeptBack::default();
        let now = Instant::now();
        kept.keep("https://flui.rs/a".to_owned(), now);
        kept.release("https://flui.rs/a#part");
        assert!(!kept.takes("https://flui.rs/a", now));
    }
}
