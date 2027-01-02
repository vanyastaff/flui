//! The rules of an input method's D-Bus input context, as the X11 host
//! speaks to IBus and Fcitx5: which daemon to ask, how a key waits for its
//! answer, and the protocols' values for what the field states.
//!
//! An X11 client hands each key to the input method and waits for it to say
//! whether it took the key. Nothing on the owner thread may block on the
//! bus, so a key asked about is held ([`KeyHold`]): keys behind it wait in
//! order, a key the input method did not take is delivered as typed, and a
//! key whose answer does not come within [`ANSWER_TIMEOUT`] is delivered as
//! not taken, its late answer dropped by its [`Ticket`]. A key is never
//! dropped and never overtakes one before it.
//!
//! Pure, so its rules run on every host; `text::linux::x11` binds it to the
//! bus and the X11 loop.

use std::collections::VecDeque;
use std::time::Duration;

use web_time::Instant;

use super::text_input::ContentType;

#[cfg(test)]
mod tests;

/// How long a key waits for the input method's answer before it is
/// delivered as not taken. An engine loads its dictionary at the first key
/// it is given, or at the first field: from a cold disk the real Fcitx5 once
/// took over a second, and a key that goes as typed meanwhile breaks the
/// word. IBus's own GTK client waits ten seconds. A daemon that hangs holds
/// the typing this long, until the context that replaces the silent one is
/// given up on in its turn (`CREATE_TIMEOUT` of `x11::bus`).
pub(crate) const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);

/// The most keys held at once. Past it the oldest key still waiting is
/// delivered as not taken, so an input method that never answers holds
/// neither the keys nor memory.
pub(crate) const MAX_HELD_KEYS: usize = 256;

/// Names one key asked of the input method, and its answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Ticket(u64);

/// Where a held key is in its wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fate {
    /// Asked, no answer yet.
    Asked {
        ticket: Ticket,
        deadline: Instant,
        /// The input method sent the window a key of its own while it
        /// decided on this one: the key's effect reached the window.
        forwarded: bool,
    },
    /// Delivered in its turn: not asked, not taken, or not answered in time.
    Deliver,
    /// The input method took it: it goes in its turn, undelivered.
    Taken,
}

/// The keys between the X server and the windows while the input method
/// decides on them, in the order the server sent them.
#[derive(Debug)]
pub(crate) struct KeyHold<K> {
    queue: VecDeque<(K, Fate)>,
    next: u64,
    /// How long each key waits for its answer.
    answer_timeout: Duration,
}

impl<K> KeyHold<K> {
    /// No key held; each asked about waits `answer_timeout` for its answer.
    pub(crate) fn new(answer_timeout: Duration) -> Self {
        Self {
            queue: VecDeque::new(),
            next: 0,
            answer_timeout,
        }
    }

    /// `key` waits for the input method's answer from `now`: the ticket its
    /// answer names. Past [`MAX_HELD_KEYS`] the oldest key still waiting
    /// stops waiting first, told to `evicted`: as with a key overdue, the
    /// input method that has it may still act on it.
    pub(crate) fn ask(&mut self, key: K, now: Instant, evicted: impl FnOnce(&K)) -> Ticket {
        if self.queue.len() >= MAX_HELD_KEYS
            && let Some((oldest, fate)) = self
                .queue
                .iter_mut()
                .find(|(_, fate)| matches!(fate, Fate::Asked { .. }))
        {
            *fate = Fate::Deliver;
            evicted(oldest);
        }
        let ticket = Ticket(self.next);
        self.next = self
            .next
            .checked_add(1)
            .expect("BUG: a process asks fewer than 2^64 keys");
        self.queue.push_back((
            key,
            Fate::Asked {
                ticket,
                deadline: now + self.answer_timeout,
                forwarded: false,
            },
        ));
        ticket
    }

    /// `key` is not asked: it is delivered in its turn, behind the keys held.
    pub(crate) fn pass(&mut self, key: K) {
        self.queue.push_back((key, Fate::Deliver));
    }

    /// The input method's answer for `ticket`, heard at `now`: whether it
    /// took the key. The keys behind it wait for their answers from then, as
    /// it is asked about one at a time. `false` when no key waits on
    /// `ticket` (it timed out, or its context went), and the answer is
    /// dropped.
    pub(crate) fn answer(&mut self, ticket: Ticket, taken: bool, now: Instant) -> bool {
        let next_due = now + self.answer_timeout;
        let mut waiting = self.queue.iter_mut().map(|(_, fate)| fate).skip_while(
            |fate| !matches!(fate, Fate::Asked { ticket: held, .. } if *held == ticket),
        );
        let Some(answered) = waiting.next() else {
            return false;
        };
        *answered = if taken { Fate::Taken } else { Fate::Deliver };
        for behind in waiting {
            if let Fate::Asked { deadline, .. } = behind {
                *deadline = next_due;
            }
        }
        true
    }

    /// The input method sent a key of its own while deciding on the oldest
    /// key `which` names that still waits: that key is marked, and `false`
    /// when none waits (it went as typed already, so the key sent would
    /// type it twice). An input method decides on its keys in order, so
    /// the oldest one waiting is the one it was deciding on.
    pub(crate) fn forward(&mut self, which: impl Fn(&K) -> bool) -> bool {
        let Some((_, Fate::Asked { forwarded, .. })) = self
            .queue
            .iter_mut()
            .find(|(key, fate)| matches!(fate, Fate::Asked { .. }) && which(key))
        else {
            return false;
        };
        *forwarded = true;
        true
    }

    /// Whether the input method sent a key of its own while deciding on the
    /// key still waiting on `ticket` ([`Self::forward`]).
    pub(crate) fn forwarded(&self, ticket: Ticket) -> bool {
        self.queue.iter().any(|(_, fate)| {
            matches!(fate, Fate::Asked { ticket: held, forwarded: true, .. } if *held == ticket)
        })
    }

    /// Every key whose answer is due by `now` is delivered as not taken,
    /// each told to `overdue`: the input method that left it unanswered may
    /// still act on it.
    pub(crate) fn expire(&mut self, now: Instant, mut overdue: impl FnMut(&K)) {
        for (key, fate) in &mut self.queue {
            if matches!(fate, Fate::Asked { deadline, .. } if *deadline <= now) {
                *fate = Fate::Deliver;
                overdue(key);
            }
        }
    }

    /// Every key `which` names stops waiting and is delivered as not taken:
    /// the input context it was asked of went, or its window lost the focus.
    pub(crate) fn release_where(&mut self, which: impl Fn(&K) -> bool) {
        for (key, fate) in &mut self.queue {
            if matches!(fate, Fate::Asked { .. }) && which(key) {
                *fate = Fate::Deliver;
            }
        }
    }

    /// Whether a key `which` names still waits for its answer.
    pub(crate) fn waits(&self, which: impl Fn(&K) -> bool) -> bool {
        self.queue
            .iter()
            .any(|(key, fate)| matches!(fate, Fate::Asked { .. }) && which(key))
    }

    /// The keys whose turn came, in order: the front of the queue up to the
    /// first key still waiting, those the input method took left out.
    pub(crate) fn ready(&mut self) -> Vec<K> {
        let mut ready = Vec::new();
        while let Some((_, fate)) = self.queue.front() {
            match fate {
                Fate::Asked { .. } => break,
                Fate::Deliver => {
                    let (key, _) = self
                        .queue
                        .pop_front()
                        .expect("BUG: the front was just read");
                    ready.push(key);
                }
                Fate::Taken => drop(self.queue.pop_front()),
            }
        }
        ready
    }

    /// When the first answer still awaited is due.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.queue
            .iter()
            .filter_map(|(_, fate)| match fate {
                Fate::Asked { deadline, .. } => Some(*deadline),
                _ => None,
            })
            .min()
    }
}

// ============================================================================
// Which input method
// ============================================================================

/// An input method an X11 client reaches over the session's D-Bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Daemon {
    /// IBus, through its portal.
    IBus,
    /// Fcitx5, by its own name or through its portal.
    Fcitx5,
}

/// An input method to try.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Endpoint {
    pub(crate) daemon: Daemon,
    /// Whether the environment names this one, rather than leaving it a guess.
    pub(crate) named: bool,
}

impl Endpoint {
    /// Whether the session bus is asked to start it where it does not run
    /// yet. IBus's portal ends at once where no IBus runs, so starting it for
    /// a session that names IBus starts nothing else.
    pub(crate) fn starts_when_asked(self) -> bool {
        self.named && self.daemon == Daemon::IBus
    }
}

/// The endpoints to try, in order, as the environment names them: the input
/// method `XMODIFIERS` names (`@im=fcitx`, `@im=ibus`), else the one
/// `GTK_IM_MODULE` or `QT_IM_MODULE` names, else IBus first.
pub(crate) fn endpoints(var: impl Fn(&str) -> Option<String>) -> [Endpoint; 2] {
    let named = |value: &str| {
        let value = value.to_ascii_lowercase();
        if value.contains("fcitx") {
            Some(Daemon::Fcitx5)
        } else if value.contains("ibus") {
            Some(Daemon::IBus)
        } else {
            None
        }
    };
    let asked = var("XMODIFIERS")
        .and_then(|modifiers| {
            modifiers
                .split('@')
                .find_map(|part| part.strip_prefix("im=").map(str::to_owned))
        })
        .and_then(|name| named(&name))
        .or_else(|| var("GTK_IM_MODULE").and_then(|name| named(&name)))
        .or_else(|| var("QT_IM_MODULE").and_then(|name| named(&name)));
    let first = asked.unwrap_or(Daemon::IBus);
    let second = match first {
        Daemon::IBus => Daemon::Fcitx5,
        Daemon::Fcitx5 => Daemon::IBus,
    };
    [first, second].map(|daemon| Endpoint {
        daemon,
        named: asked == Some(daemon),
    })
}

// ============================================================================
// What the field states, in each protocol's terms
// ============================================================================

/// `IBUS_CAP_PREEDIT_TEXT | IBUS_CAP_FOCUS | IBUS_CAP_SURROUNDING_TEXT`: the
/// client shows the preedit in the field, has the focus, and states the text
/// around the caret.
#[cfg(x11_host)]
pub(crate) const IBUS_CAPABILITIES: u32 = (1 << 0) | (1 << 3) | (1 << 5);

/// `IBUS_RELEASE_MASK`: the key is released.
#[cfg(x11_host)]
pub(crate) const IBUS_RELEASE: u32 = 1 << 30;

/// Fcitx5's `Preedit | FormattedPreedit | SurroundingText`.
const FCITX_BASE: u64 = (1 << 1) | (1 << 4) | (1 << 6);

/// The X server's key codes are the kernel's plus 8; IBus takes the
/// kernel's.
#[cfg(x11_host)]
pub(crate) const X_KEYCODE_OFFSET: u32 = 8;

/// IBus's `ContentType`, purpose and hints, of `content`.
pub(crate) fn ibus_content(content: ContentType) -> (u32, u32) {
    // IBusInputPurpose: FREE_FORM 0, DIGITS 2, NUMBER 3, PHONE 4, URL 5,
    // EMAIL 6, PASSWORD 8.
    let purpose = match content.purpose {
        ContentType::DIGITS => 2,
        ContentType::NUMBER => 3,
        ContentType::PHONE => 4,
        ContentType::URL => 5,
        ContentType::EMAIL => 6,
        ContentType::PASSWORD => 8,
        _ => 0,
    };
    // IBusInputHints: SPELLCHECK 1 << 0, WORD_COMPLETION 1 << 2,
    // UPPERCASE_CHARS 1 << 4, UPPERCASE_WORDS 1 << 5, UPPERCASE_SENTENCES
    // 1 << 6, PRIVATE 1 << 11, HIDDEN_TEXT 1 << 12, MULTILINE 1 << 14.
    let mut hints = 0;
    for (hint, ibus) in [
        (ContentType::HINT_SPELLCHECK, 1 << 0),
        (ContentType::HINT_COMPLETION, 1 << 2),
        (ContentType::HINT_UPPERCASE, 1 << 4),
        (ContentType::HINT_TITLECASE, 1 << 5),
        (ContentType::HINT_AUTO_CAPITALIZATION, 1 << 6),
    ] {
        if content.hint & hint != 0 {
            hints |= ibus;
        }
    }
    if content.hint & ContentType::HINT_SENSITIVE_DATA != 0 {
        hints |= 1 << 11;
    }
    if content.hint & ContentType::HINT_HIDDEN_TEXT != 0 {
        hints |= 1 << 12;
    }
    if content.hint & ContentType::HINT_MULTILINE != 0 {
        hints |= 1 << 14;
    }
    (purpose, hints)
}

/// Fcitx5's capability flags of a context serving a field of `content`:
/// the client's own capabilities with the field's purpose and hints.
pub(crate) fn fcitx_capability(content: ContentType) -> u64 {
    // fcitx::CapabilityFlag: Password 1 << 3, Email 1 << 7, Digit 1 << 8,
    // Uppercase 1 << 9, Url 1 << 12, Dialable 1 << 13, Number 1 << 14,
    // SpellCheck 1 << 16, WordCompletion 1 << 18, UppercaseWords 1 << 19,
    // UppercaseSentences 1 << 20, Multiline 1 << 35, Sensitive 1 << 36.
    let mut flags = FCITX_BASE
        | match content.purpose {
            ContentType::PASSWORD => 1 << 3,
            ContentType::EMAIL => 1 << 7,
            ContentType::DIGITS => 1 << 8,
            ContentType::URL => 1 << 12,
            ContentType::PHONE => 1 << 13,
            ContentType::NUMBER => 1 << 14,
            _ => 0,
        };
    for (hint, fcitx) in [
        (ContentType::HINT_UPPERCASE, 1 << 9),
        (ContentType::HINT_SPELLCHECK, 1 << 16),
        (ContentType::HINT_COMPLETION, 1 << 18),
        (ContentType::HINT_TITLECASE, 1 << 19),
        (ContentType::HINT_AUTO_CAPITALIZATION, 1 << 20),
    ] {
        if content.hint & hint != 0 {
            flags |= fcitx;
        }
    }
    if content.hint & ContentType::HINT_HIDDEN_TEXT != 0 {
        flags |= 1 << 3;
    }
    if content.hint & ContentType::HINT_MULTILINE != 0 {
        flags |= 1 << 35;
    }
    if content.hint & ContentType::HINT_SENSITIVE_DATA != 0 {
        flags |= 1 << 36;
    }
    flags
}

/// The characters of `text` before byte `byte`, which both daemons count
/// the surrounding text's cursor in. A byte inside a character counts it.
pub(crate) fn chars_before(text: &str, byte: usize) -> u32 {
    let count = text
        .char_indices()
        .take_while(|(at, _)| *at < byte.min(text.len()))
        .count();
    u32::try_from(count).unwrap_or(u32::MAX)
}

/// The byte where character `chars` of `text` starts; the text's end past
/// its last.
pub(crate) fn byte_of_char(text: &str, chars: u32) -> usize {
    usize::try_from(chars)
        .ok()
        .and_then(|chars| text.char_indices().nth(chars))
        .map_or(text.len(), |(at, _)| at)
}

/// The surrounding text the input method was last told: its text, and the
/// cursor and anchor as bytes of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SentSurroundingText {
    pub(crate) text: String,
    pub(crate) cursor: usize,
    pub(crate) anchor: usize,
}

/// A deletion as both daemons send it, `chars` characters from `offset`
/// characters past the cursor (negative before it), as the bytes before and
/// after the selection the text input client deletes. `None` where the span
/// does not reach the selection on both sides (it lies wholly before or
/// after it), which the client's deletion cannot state.
pub(crate) fn deletion(
    sent_surrounding_text: &SentSurroundingText,
    offset: i32,
    chars: u32,
) -> Option<(u32, u32)> {
    let cursor = i64::from(chars_before(
        &sent_surrounding_text.text,
        sent_surrounding_text.cursor,
    ));
    let start = cursor.checked_add(i64::from(offset))?;
    let end = start.checked_add(i64::from(chars))?;
    let (low, high) = (
        sent_surrounding_text
            .cursor
            .min(sent_surrounding_text.anchor),
        sent_surrounding_text
            .cursor
            .max(sent_surrounding_text.anchor),
    );
    let (low_chars, high_chars) = (
        i64::from(chars_before(&sent_surrounding_text.text, low)),
        i64::from(chars_before(&sent_surrounding_text.text, high)),
    );
    if start < 0 || start > low_chars || end < high_chars {
        return None;
    }
    let at = |chars: i64| {
        byte_of_char(
            &sent_surrounding_text.text,
            u32::try_from(chars).unwrap_or(u32::MAX),
        )
    };
    let before = low - at(start);
    let after = at(end).saturating_sub(high);
    Some((
        u32::try_from(before).unwrap_or(u32::MAX),
        u32::try_from(after).unwrap_or(u32::MAX),
    ))
}

/// A preedit's caret, in bytes of its text, from a count of characters
/// (IBus's `cursor_pos`).
pub(crate) fn preedit_caret(text: &str, chars: u32) -> i32 {
    i32::try_from(byte_of_char(text, chars)).unwrap_or(i32::MAX)
}
