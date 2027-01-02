//! What a session makes of the clipboard's bytes and stamps, with no clipboard
//! open.

use std::time::Duration;

use flui_platform::ClipboardExpiry;

use super::*;

/// Text decodes up to its NUL, pairs of surrogates and an unpaired one
/// included, and its size is asked about, in UTF-8, before it is made.
#[test]
fn text_is_measured_before_it_is_decoded() {
    let bytes =
        |units: &[u16]| -> Vec<u8> { units.iter().flat_map(|unit| unit.to_le_bytes()).collect() };
    // (memory, text)
    let cases: [(&[u16], &str); 4] = [
        (&[0x61, 0x44a, 0x20ac, 0, 0x62], "a\u{44a}\u{20ac}"),
        (&[0xd83d, 0xde00, 0], "\u{1F600}"),
        (&[0xd800, 0x61, 0], "\u{FFFD}a"),
        (&[0], ""),
    ];
    for (units, text) in cases {
        let mut measured = None;
        let decoded = decode_text(&bytes(units), |len| {
            measured = Some(len);
            Ok(())
        });
        assert_eq!(decoded.as_deref(), Ok(text));
        assert_eq!(measured, Some(text.len()), "{text:?}");
    }
    assert_eq!(
        decode_text(&bytes(&[0x61, 0]), |_| Err(ClipboardError::TooLarge)),
        Err(ClipboardError::TooLarge)
    );
    for unterminated in [&[][..], &[0x61], &[0x61, 0]] {
        assert_eq!(
            decode_text(unterminated, |_| Ok(())),
            Err(ClipboardError::Malformed),
            "{unterminated:?}"
        );
    }
}

/// Only an owner that did not render in time answers `Timeout`.
#[test]
fn only_an_owner_that_did_not_render_in_time_answers_timeout() {
    let timeout = windows::core::Error::from_hresult(ERROR_TIMEOUT.to_hresult());
    assert_eq!(read_failure(&timeout), ClipboardError::Timeout);
    let other = windows::core::Error::from_hresult(
        windows::Win32::Foundation::ERROR_ACCESS_DENIED.to_hresult(),
    );
    assert_eq!(read_failure(&other), ClipboardError::Unavailable);
}

/// The text is encoded into the clipboard's memory whole, NUL-terminated,
/// a pair of surrogates and an empty text included.
#[test]
fn a_writes_text_is_encoded_straight_into_its_memory() {
    for text in ["", "plain", "a \u{1F980} crab"] {
        let prepared_format =
            PreparedFormat::utf16(CF_UNICODETEXT.0 as u32, text).expect("memory for it");
        let expected: Vec<u8> = text
            .encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(u16::to_le_bytes)
            .collect();
        // SAFETY: `prepared_format` owns the allocation, unlocked, which this test
        // alone reaches; it is locked for the copy and unlocked after.
        let held = unsafe {
            let ptr = GlobalLock(prepared_format.global);
            assert!(!ptr.is_null());
            let held = std::slice::from_raw_parts(ptr.cast::<u8>(), expected.len()).to_vec();
            let _ = GlobalUnlock(prepared_format.global);
            held
        };
        assert_eq!(held, expected, "{text:?}");
    }
}

/// The clear's decision over the stamps Win32 answers, scripted: the entry
/// is cleared only while the sequence number is the one its write left and
/// the thread's window owns the clipboard. Another process's copy moves both,
/// an ordinary write of this application moves the sequence number, and an
/// entry the stamp missed once is not cleared later.
#[test]
fn an_expiring_entry_is_cleared_only_under_its_stamp() {
    let ours = |sequence| Stamp {
        sequence,
        owned: true,
    };
    let theirs = |sequence| Stamp {
        sequence,
        owned: false,
    };
    let entry = expiring_write("secret").entry().expect("an expiring write");
    let other = expiring_write("other").entry().expect("an expiring write");
    for (name, now, which, decision) in [
        (
            "unchanged",
            ours(10),
            ExpiredEntry::Entry(entry),
            ClearDecision::Clear,
        ),
        (
            "at a lock",
            ours(10),
            ExpiredEntry::Any,
            ClearDecision::Clear,
        ),
        (
            "another process copied",
            theirs(12),
            ExpiredEntry::Entry(entry),
            ClearDecision::NotHeld,
        ),
        (
            "another process emptied it",
            theirs(11),
            ExpiredEntry::Any,
            ClearDecision::NotHeld,
        ),
        (
            "an ordinary write of ours",
            ours(12),
            ExpiredEntry::Entry(entry),
            ClearDecision::NotHeld,
        ),
        (
            "another entry's clear",
            ours(10),
            ExpiredEntry::Entry(other),
            ClearDecision::NotHeld,
        ),
    ] {
        let mut record = ExpiringRecord::<Stamp>::default();
        record.landed(Some(entry), ours(10));
        assert_eq!(record.decide(which, &now), decision, "{name}");
    }
    let mut record = ExpiringRecord::<Stamp>::default();
    record.landed(Some(entry), ours(10));
    assert_eq!(
        record.decide(ExpiredEntry::Entry(entry), &theirs(11)),
        ClearDecision::NotHeld
    );
    assert_eq!(
        record.decide(ExpiredEntry::Entry(entry), &ours(10)),
        ClearDecision::NotHeld,
        "a missed entry stays forgotten"
    );
}

fn expiring_write(text: &str) -> ClipboardWrite {
    ClipboardWrite::text(text).expires_after(
        ClipboardExpiry::try_new(Duration::from_secs(30)).expect("thirty seconds expire"),
    )
}
