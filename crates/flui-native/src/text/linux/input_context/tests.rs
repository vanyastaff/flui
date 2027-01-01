//! The input context's rules: the key hold, the daemon's choice and the
//! protocols' values.

use web_time::Instant;

use super::{
    ANSWER_TIMEOUT, ContentType, Daemon, Endpoint, KeyHold, MAX_HELD_KEYS, SentSurroundingText,
    byte_of_char, chars_before, deletion, endpoints, fcitx_capability, ibus_content, preedit_caret,
};

/// The variables set and the daemon they name.
type EnvironmentCase<'a> = (&'a [(&'a str, &'a str)], Option<Daemon>);

/// What the input method was told, its deletion, and the bytes deleted.
type DeletionCase = (SentSurroundingText, i32, u32, Option<(u32, u32)>);

#[test]
fn keys_behind_an_unanswered_key_wait_in_order() {
    let now = Instant::now();
    let mut hold = KeyHold::new(ANSWER_TIMEOUT);
    let first = hold.ask('a', now, |_| {});
    hold.pass('b');
    let third = hold.ask('c', now, |_| {});
    assert!(
        hold.ready().is_empty(),
        "nothing passes the first key's wait"
    );
    assert!(hold.answer(third, false, now));
    assert!(
        hold.ready().is_empty(),
        "an answer behind the wait delivers nothing yet"
    );
    assert!(hold.answer(first, false, now));
    assert_eq!(hold.ready(), ['a', 'b', 'c']);
    assert_eq!(hold.deadline(), None, "nothing is held");
}

#[test]
fn a_key_the_input_method_took_is_not_delivered() {
    let now = Instant::now();
    let mut hold = KeyHold::new(ANSWER_TIMEOUT);
    let taken = hold.ask('a', now, |_| {});
    hold.pass('b');
    assert!(hold.answer(taken, true, now));
    assert_eq!(hold.ready(), ['b']);
}

/// A key sent while the input method decides marks the oldest key still
/// waiting of those named, and nothing once none waits.
#[test]
fn a_forwarded_key_marks_the_oldest_key_still_waiting() {
    let now = Instant::now();
    let mut hold = KeyHold::new(ANSWER_TIMEOUT);
    let other = hold.ask('x', now, |_| {});
    let first = hold.ask('a', now, |_| {});
    let second = hold.ask('b', now, |_| {});
    assert!(hold.forward(|key| *key != 'x'));
    assert!(hold.forwarded(first), "the oldest of those named");
    assert!(!hold.forwarded(second));
    assert!(!hold.forwarded(other), "a key not named");
    assert!(hold.answer(first, true, now));
    assert!(!hold.forwarded(first), "an answered key waits no more");
    hold.release_where(|_| true);
    assert!(!hold.forward(|_| true), "no key waits");
}

/// The input method is asked about one key at a time, so a word typed fast
/// waits for each letter's answer in turn, and its last letter for them all.
#[test]
fn an_answer_starts_the_wait_of_the_keys_behind_it() {
    let now = Instant::now();
    let mut hold = KeyHold::new(ANSWER_TIMEOUT);
    let first = hold.ask('a', now, |_| {});
    hold.ask('b', now, |_| {});
    let answered = now + ANSWER_TIMEOUT / 2;
    assert!(hold.answer(first, true, answered));
    assert_eq!(hold.deadline(), Some(answered + ANSWER_TIMEOUT));
    hold.expire(now + ANSWER_TIMEOUT, |key| panic!("{key} is not due"));
}
#[test]
fn an_unanswered_key_is_delivered_at_its_deadline_and_its_late_answer_dropped() {
    let now = Instant::now();
    let mut hold = KeyHold::new(ANSWER_TIMEOUT);
    let slow = hold.ask('a', now, |_| {});
    let next = hold.ask('b', now + ANSWER_TIMEOUT / 2, |_| {});
    assert_eq!(hold.deadline(), Some(now + ANSWER_TIMEOUT));
    hold.expire(now + ANSWER_TIMEOUT / 2, |key| panic!("{key} is not due"));
    assert_eq!(hold.ready(), Vec::<char>::new(), "not due yet");
    let mut overdue = Vec::new();
    hold.expire(now + ANSWER_TIMEOUT, |key| overdue.push(*key));
    assert_eq!(overdue, ['a'], "the overdue key is told");
    assert_eq!(
        hold.ready(),
        ['a'],
        "the overdue key goes, the next still waits"
    );
    assert!(
        !hold.answer(slow, true, now + ANSWER_TIMEOUT),
        "an answer after the deadline names no waiting key"
    );
    assert!(hold.answer(next, false, now + ANSWER_TIMEOUT));
    assert_eq!(hold.ready(), ['b']);
}

#[test]
fn keys_of_a_context_that_went_are_delivered_in_order() {
    let now = Instant::now();
    let mut hold = KeyHold::new(ANSWER_TIMEOUT);
    hold.ask(('x', 1), now, |_| {});
    hold.ask(('y', 2), now, |_| {});
    hold.ask(('x', 3), now, |_| {});
    assert!(hold.waits(|(window, _)| *window == 'x'));
    hold.release_where(|(window, _)| *window == 'x');
    assert!(
        !hold.waits(|(window, _)| *window == 'x'),
        "no key of the window released still waits"
    );
    assert!(hold.waits(|(window, _)| *window == 'y'));
    assert_eq!(
        hold.ready(),
        [('x', 1)],
        "the other window's key still waits"
    );
    hold.release_where(|_| true);
    assert_eq!(hold.ready(), [('y', 2), ('x', 3)]);
}

#[test]
fn a_full_hold_lets_its_oldest_waiting_key_go() {
    let now = Instant::now();
    let mut hold = KeyHold::new(ANSWER_TIMEOUT);
    for key in 0..MAX_HELD_KEYS {
        hold.ask(key, now, |_| {});
    }
    let mut evicted = Vec::new();
    hold.ask(MAX_HELD_KEYS, now, |key| evicted.push(*key));
    assert_eq!(evicted, [0], "the input method is told which key went");
    assert_eq!(hold.ready(), [0], "the oldest key no longer waits");
}

#[test]
fn the_environment_names_the_input_method_to_ask_first() {
    let cases: &[EnvironmentCase<'_>] = &[
        (&[], None),
        (&[("XMODIFIERS", "@im=fcitx")], Some(Daemon::Fcitx5)),
        (&[("XMODIFIERS", "@im=ibus")], Some(Daemon::IBus)),
        (
            &[("XMODIFIERS", "@im=ibus"), ("GTK_IM_MODULE", "fcitx")],
            Some(Daemon::IBus),
        ),
        (&[("GTK_IM_MODULE", "fcitx5")], Some(Daemon::Fcitx5)),
        (&[("QT_IM_MODULE", "fcitx")], Some(Daemon::Fcitx5)),
        (
            &[("XMODIFIERS", "@im=none"), ("QT_IM_MODULE", "ibus")],
            Some(Daemon::IBus),
        ),
    ];
    for (vars, named) in cases {
        let var = |name: &str| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        };
        let [first, second] = endpoints(var);
        assert_eq!(first.daemon, named.unwrap_or(Daemon::IBus), "{vars:?}");
        assert_ne!(first.daemon, second.daemon, "{vars:?}");
        assert_eq!(first.named, named.is_some(), "{vars:?}");
        assert!(!second.named, "{vars:?}");
        assert_eq!(
            [first, second].map(Endpoint::starts_when_asked),
            [*named == Some(Daemon::IBus), false],
            "only IBus, and only where the session names it: {vars:?}"
        );
    }
}

#[test]
fn a_field_states_its_purpose_in_each_protocol() {
    let password = ContentType {
        hint: ContentType::HINT_HIDDEN_TEXT | ContentType::HINT_SENSITIVE_DATA,
        purpose: ContentType::PASSWORD,
    };
    assert_eq!(ibus_content(password), (8, (1 << 11) | (1 << 12)));
    let notes = ContentType {
        hint: ContentType::HINT_MULTILINE,
        purpose: ContentType::NORMAL,
    };
    assert_eq!(ibus_content(notes), (0, 1 << 14));
    let email = ContentType {
        hint: 0,
        purpose: ContentType::EMAIL,
    };
    assert_eq!(ibus_content(email), (6, 0));
    let base = (1 << 1) | (1 << 4) | (1 << 6);
    assert_eq!(fcitx_capability(email), base | (1 << 7));
    assert_eq!(
        fcitx_capability(password),
        base | (1 << 3) | (1 << 36),
        "a protected field is a password and sensitive"
    );
    assert_eq!(fcitx_capability(notes), base | (1 << 35));
    let digits = ContentType {
        hint: 0,
        purpose: ContentType::DIGITS,
    };
    assert_eq!(ibus_content(digits), (2, 0));
    assert_eq!(fcitx_capability(digits), base | (1 << 8));
}

#[test]
fn a_fields_capitalization_and_correction_reach_each_protocol() {
    let content = |hint| ContentType {
        hint,
        purpose: ContentType::NORMAL,
    };
    let base = (1 << 1) | (1 << 4) | (1 << 6);
    // (the text-input-v3 hint, IBus's hint, Fcitx5's capability)
    for (hint, ibus, fcitx) in [
        (ContentType::HINT_SPELLCHECK, 1 << 0, 1 << 16),
        (ContentType::HINT_COMPLETION, 1 << 2, 1 << 18),
        (ContentType::HINT_UPPERCASE, 1 << 4, 1 << 9),
        (ContentType::HINT_TITLECASE, 1 << 5, 1 << 19),
        (ContentType::HINT_AUTO_CAPITALIZATION, 1 << 6, 1 << 20),
    ] {
        assert_eq!(ibus_content(content(hint)), (0, ibus), "{hint:#x}");
        assert_eq!(fcitx_capability(content(hint)), base | fcitx, "{hint:#x}");
    }
}

#[test]
fn offsets_count_characters_where_the_daemons_do() {
    let text = "aé中😀b";
    assert_eq!(chars_before(text, 0), 0);
    assert_eq!(chars_before(text, 3), 2);
    assert_eq!(
        chars_before(text, 2),
        2,
        "a byte inside a character counts it"
    );
    assert_eq!(chars_before(text, text.len()), 5);
    assert_eq!(byte_of_char(text, 2), 3);
    assert_eq!(byte_of_char(text, 4), 10);
    assert_eq!(byte_of_char(text, 9), text.len());
    assert_eq!(preedit_caret("中文", 1), 3);
}

#[test]
fn a_deletion_in_characters_is_told_as_bytes_around_the_selection() {
    let told = |text: &str, cursor: usize, anchor: usize| SentSurroundingText {
        text: text.to_owned(),
        cursor,
        anchor,
    };
    let cases: &[DeletionCase] = &[
        // Two characters before the caret: "é中" is five bytes.
        (told("aé中b", 6, 6), -2, 2, Some((5, 0))),
        // One after it.
        (told("aé中b", 6, 6), 0, 1, Some((0, 1))),
        // Across it.
        (told("aé中b", 3, 3), -1, 2, Some((2, 3))),
        // A selection is kept: the span reaches both its ends.
        (told("abcd", 3, 1), -3, 4, Some((1, 1))),
        // Wholly before the caret, not touching it.
        (told("abcd", 4, 4), -3, 1, None),
        // Past the text's start.
        (told("ab", 1, 1), -2, 2, None),
        // Past its end: what is there is deleted.
        (told("ab", 1, 1), 0, 9, Some((0, 1))),
    ];
    for (told, offset, chars, expected) in cases {
        assert_eq!(
            deletion(told, *offset, *chars),
            *expected,
            "{told:?} {offset} {chars}"
        );
    }
}
