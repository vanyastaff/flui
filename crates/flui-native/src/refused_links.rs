//! What the running instance of an application says of a later launch's
//! links it does not open (ADR-0339 §7).

use std::borrow::Cow;

use flui_platform::MAX_OPENED_ITEMS;

/// The longest reason kept of one another process sent.
#[cfg(any(all(any(linux_host, windows), feature = "single-instance"), test))]
pub(crate) const MAX_REASON_LEN: usize = 128;

/// The links of a launch that the application does not open, each by why: a
/// scheme or a domain it does not declare, text that is no URL. A link itself
/// is not carried, since it may hold what its sender keeps private.
///
/// The running application answers a later launch with it
/// ([`AppHandler::refused_links`](crate::AppHandler::refused_links)), and the
/// later process hears it as `HostStart::Refused`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RefusedLinks {
    reasons: Vec<Cow<'static, str>>,
}

impl RefusedLinks {
    /// One link refused for each of `reasons`; a launch carries at most
    /// [`MAX_OPENED_ITEMS`] links, and a reason past them is dropped.
    #[must_use]
    pub fn new(reasons: impl IntoIterator<Item = &'static str>) -> Self {
        Self {
            reasons: reasons
                .into_iter()
                .take(MAX_OPENED_ITEMS)
                .map(Cow::Borrowed)
                .collect(),
        }
    }

    /// The refusal another process sent as `reasons`, read as untrusted text:
    /// as many as a launch carries links, each cut to [`MAX_REASON_LEN`]
    /// bytes, with no control character, which a terminal would obey. One
    /// that arrived with no reason is still a refusal, of one link.
    #[cfg(any(all(any(linux_host, windows), feature = "single-instance"), test))]
    pub(crate) fn heard(reasons: impl IntoIterator<Item = String>) -> Self {
        let mut reasons: Vec<Cow<'static, str>> = reasons
            .into_iter()
            .take(MAX_OPENED_ITEMS)
            .map(|mut reason| {
                reason.truncate(reason.floor_char_boundary(MAX_REASON_LEN));
                reason.retain(|c| !c.is_control());
                Cow::Owned(reason)
            })
            .collect();
        if reasons.is_empty() {
            reasons.push(Cow::Borrowed("no reason given"));
        }
        Self { reasons }
    }

    /// Whether every link of the launch is one the application opens.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.reasons.is_empty()
    }

    /// How many links the application does not open.
    #[must_use]
    pub fn len(&self) -> usize {
        self.reasons.len()
    }

    /// Why each was refused, in the launch's order.
    pub fn reasons(&self) -> impl Iterator<Item = &str> {
        self.reasons.iter().map(|reason| &**reason)
    }
}

/// Each reason once, in the order it first came: `undeclared scheme, not a
/// URL`.
impl std::fmt::Display for RefusedLinks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (at, reason) in self.reasons.iter().enumerate() {
            if self.reasons[..at].contains(reason) {
                continue;
            }
            if at > 0 {
                f.write_str(", ")?;
            }
            f.write_str(reason)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use flui_platform::MAX_OPENED_ITEMS;

    use super::{MAX_REASON_LEN, RefusedLinks};

    /// What another process sent is bounded and holds nothing a terminal
    /// obeys, and a refusal with no reason stays a refusal.
    #[test]
    fn a_refusal_from_another_process_is_read_as_untrusted_text() {
        let long = "é".repeat(MAX_REASON_LEN);
        let heard = RefusedLinks::heard(vec![long; MAX_OPENED_ITEMS + 1]);
        assert_eq!(heard.len(), MAX_OPENED_ITEMS);
        assert!(heard.reasons().all(|reason| reason.len() == MAX_REASON_LEN));
        let heard = RefusedLinks::heard(["a\u{1b}[31mb\n".to_owned()]);
        assert_eq!(heard.reasons().collect::<Vec<&str>>(), ["a[31mb"]);
        assert_eq!(RefusedLinks::heard([]).len(), 1);
    }

    /// The text names each reason once, however many links share it.
    #[test]
    fn a_refusal_names_each_reason_once() {
        let refused = RefusedLinks::new(["not a URL", "undeclared scheme", "not a URL"]);
        assert_eq!(refused.to_string(), "not a URL, undeclared scheme");
        assert_eq!(refused.len(), 3);
    }
}
