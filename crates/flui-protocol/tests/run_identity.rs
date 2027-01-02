//! The names of a run of the app (ADR-0421 §5, ADR-0502): each epoch has one spelling, which parses
//! back, and a handle that a front end shows says which run it is of, or is no such handle.

use std::convert::Infallible;

use flui_protocol::session::{Epoch, EpochUnavailable, QualifiedHandle, ReadQualifiedError};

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

#[test]
fn a_handle_names_its_run_in_five_characters_and_reads_back() {
    let table = [
        ("w1", 1, "w1@0001"),
        ("e12", 0x8000_0000, "e12@0000"),
        ("w1/e12", u32::MAX, "w1/e12@zzzz"),
        ("e12", 32 * 32 * 32 * 32 + 5, "e12@0005"),
    ];
    for (handle, drawn, text) in table {
        let run = epoch(drawn);
        let qualified_handle = QualifiedHandle::new(handle, run.mark());
        assert_eq!(qualified_handle.to_string(), text);
        assert_eq!(QualifiedHandle::read(text), Ok(qualified_handle), "{text}");
        assert!(
            run.to_string().ends_with(&run.mark().to_string()),
            "a reader of the hello finds the mark in it: {run}"
        );
    }
    let refused = [
        ("e12", ReadQualifiedError::Unmarked, "no run"),
        ("", ReadQualifiedError::Unmarked, "nothing"),
        ("e12@", ReadQualifiedError::NoMark, "an empty mark"),
        ("e12@7f2", ReadQualifiedError::NoMark, "a character short"),
        ("e12@07f2m", ReadQualifiedError::NoMark, "a character long"),
        ("e12@7F2M", ReadQualifiedError::NoMark, "upper case"),
        ("e12@7f2l", ReadQualifiedError::NoMark, "no such letter"),
        (
            "e12@7fé",
            ReadQualifiedError::NoMark,
            "bytes, not characters",
        ),
        (
            "w1@7f2m/e1@7f2m",
            ReadQualifiedError::MarkedTwice,
            "each part",
        ),
        ("e12@7f2m@7f2m", ReadQualifiedError::MarkedTwice, "again"),
    ];
    for (text, refusal, why) in refused {
        assert_eq!(QualifiedHandle::read(text), Err(refusal), "`{text}`: {why}");
    }
}
