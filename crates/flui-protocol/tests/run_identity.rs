//! The names of a run of the app (ADR-0421 §5): each epoch and tag has one spelling, which
//! parses back, and a count of runs ends instead of starting over.

use std::collections::BTreeSet;
use std::convert::Infallible;

use flui_protocol::session::{Epoch, EpochUnavailable, RunTag, RunTagExhausted};

fn epoch(drawn: u32) -> Epoch {
    Epoch::try_new(|| Ok::<_, Infallible>(drawn)).expect("a drawn epoch is not zero")
}

#[test]
fn an_epoch_is_seven_characters_and_parses_back() {
    let table = [
        (1, "0000001"),
        (31, "000000z"),
        (32, "0000010"),
        (0x8000_0000, "2000000"),
        (u32::MAX, "3zzzzzz"),
    ];
    for (drawn, text) in table {
        assert_eq!(epoch(drawn).to_string(), text);
        assert_eq!(text.parse(), Ok(epoch(drawn)), "{text}");
    }
    let refused = [
        ("", "nothing"),
        ("0000000", "zero, which no host draws"),
        ("000001", "a character short"),
        ("00000001", "a character long"),
        ("4000000", "past 32 bits"),
        ("000000Z", "upper case, a second spelling"),
        ("000000l", "a letter the alphabet leaves out"),
        ("00000é", "two bytes that are one character"),
        (" 000001", "a space"),
    ];
    for (text, why) in refused {
        assert!(text.parse::<Epoch>().is_err(), "`{text}`: {why}");
    }
}

#[test]
fn a_tag_counts_every_run_once_and_then_refuses() {
    assert_eq!(RunTag::FIRST.to_string(), "1");
    let mut tag = RunTag::FIRST;
    let mut seen = BTreeSet::from([tag.to_string()]);
    while let Ok(next) = tag.next() {
        assert!(tag < next, "{tag} comes before {next}");
        assert_eq!(next.to_string().parse(), Ok(next));
        assert!(seen.insert(next.to_string()), "{next} was given before");
        tag = next;
    }
    assert_eq!(tag.to_string(), "zzz");
    assert_eq!(tag.next(), Err(RunTagExhausted));
    assert_eq!(seen.len(), 46_655, "every spelling of three characters");
    for spelling in ["9", "a", "z", "10", "zz", "100"] {
        assert!(seen.contains(spelling), "{spelling}");
    }
}

#[test]
fn a_text_that_is_not_a_tag_is_refused() {
    let refused = [
        ("", "nothing"),
        ("0", "zero"),
        ("01", "a leading zero, a second spelling"),
        ("A", "upper case, a second spelling"),
        ("1000", "four characters"),
        ("1/w", "a separator"),
        ("+1", "a sign"),
        ("é", "a letter of another alphabet"),
    ];
    for (text, why) in refused {
        assert!(text.parse::<RunTag>().is_err(), "`{text}`: {why}");
    }
}

#[test]
fn a_zero_is_drawn_again_and_a_source_that_gives_no_run_gives_no_epoch() {
    let mut drawn = [0, 0, 32, 7].into_iter();
    let first = Epoch::try_new(|| drawn.next().ok_or("ran dry"));
    assert_eq!(first, Ok(epoch(32)), "the first draw that is not zero");
    assert_eq!(drawn.next(), Some(7), "and nothing is drawn after it");

    let mut draws = 0;
    let zeros = Epoch::try_new(|| {
        draws += 1;
        Ok::<_, Infallible>(0)
    });
    assert_eq!(zeros, Err(EpochUnavailable::OnlyZeros));
    assert!(
        (2..=16).contains(&draws),
        "a source of zeros is asked again, and not for ever: {draws}"
    );

    let mut dry = [0].into_iter();
    let failed = Epoch::try_new(|| dry.next().ok_or("ran dry"));
    assert_eq!(failed, Err(EpochUnavailable::Source("ran dry")));
}
