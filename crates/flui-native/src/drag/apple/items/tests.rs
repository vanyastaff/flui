use std::fmt::Debug;
use std::sync::Arc;
use std::time::{Duration, Instant};

use flui_platform::transfer::data::{
    Mime, TransferError, TransferFormat, TransferLimits, TransferPayload,
};

use super::{Arrivals, Offered, offered, parts_of, payload};

/// `TransferError` is not compared, so both sides are, as they are written out.
#[track_caller]
fn assert_told<T: Debug>(got: Result<T, TransferError>, expected: Result<T, TransferError>) {
    assert_eq!(format!("{got:?}"), format!("{expected:?}"));
}

fn names(types: &[&str]) -> Vec<String> {
    types.iter().map(|name| (*name).to_owned()).collect()
}

fn data(bytes: &'static [u8]) -> (u64, impl FnOnce() -> Arc<[u8]>) {
    (bytes.len() as u64, move || Arc::from(bytes))
}

fn now() -> Instant {
    Instant::now()
}

#[test]
fn the_items_offer_each_format_once_and_every_link() {
    let png = TransferFormat::Image {
        mime: Mime::new("image/png"),
    };
    let items = [
        names(&[
            "public.url",
            "text/uri-list",
            "public.utf8-plain-text",
            "com.example.private",
        ]),
        names(&["public.png", "public.file-url"]),
        names(&["public.url", "public.utf8-plain-text"]),
    ];
    let link = |item| (item, "public.url".to_owned());
    assert_eq!(
        offered(&items),
        [
            Offered {
                format: TransferFormat::UriList,
                parts: vec![link(0), link(2)],
            },
            Offered {
                format: TransferFormat::Text,
                parts: vec![(0, "public.utf8-plain-text".to_owned())],
            },
            Offered {
                format: png,
                parts: vec![(1, "public.png".to_owned())],
            },
        ],
        "a file's path names nothing outside its application"
    );

    // Offered when the drag held its first item alone, and dropped with one more link and no text.
    let at_the_drop = [names(&["public.url"]), names(&["public.url"])];
    assert_eq!(
        parts_of(
            &[TransferFormat::Text, TransferFormat::UriList],
            &at_the_drop
        ),
        [vec![], vec![link(0), link(1)]]
    );
}

#[test]
fn a_representation_is_answered_once_all_its_parts_arrived() {
    let arrivals = Arrivals::new([2, 0]);
    let limits = TransferLimits::default();
    arrivals.arrive(0, 1, Some(data(b"https://b.example/")));
    assert_told(
        arrivals.wait(0, limits, now()),
        Err(TransferError::TimedOut),
    );
    std::thread::scope(|scope| {
        let read = scope.spawn(|| arrivals.wait(0, limits, now() + Duration::from_secs(60)));
        arrivals.arrive(0, 0, Some(data(b"https://a.example/")));
        let parts = read.join().expect("the read ends").expect("both arrived");
        assert_told(
            payload(&TransferFormat::UriList, &parts),
            Ok(TransferPayload::Custom {
                mime: Mime::new("text/uri-list"),
                bytes: Arc::from(&b"https://a.example/\r\nhttps://b.example/\r\n"[..]),
            }),
        );
    });
    assert_told(
        arrivals.wait(1, limits, now()),
        Err(TransferError::SourceGone),
    );
}

#[test]
fn a_part_is_copied_only_within_its_limit() {
    let default = TransferLimits::default().max_bytes;
    let within = |max| TransferLimits::default().with_max_bytes(max);
    let takes = |len: u64| Some((len, || Arc::<[u8]>::from(&b"kept"[..])));
    let refuses = |len: u64| Some((len, || -> Arc<[u8]> { panic!("copied past its limit") }));
    let too_large = |actual, limit| Err(TransferError::TooLarge { actual, limit });

    // What was asked for is kept within the largest limit asked, and takes nothing of the rest.
    let arrivals = Arrivals::new([1, 1, 1]);
    arrivals.ask(0, within(default * 2));
    arrivals.ask(0, within(4));
    arrivals.arrive(0, 0, takes(default * 2));
    assert!(arrivals.wait(0, within(default * 2), now()).is_ok());
    assert_told(
        arrivals.wait(0, within(4), now()),
        too_large(default * 2, 4),
    );
    // Those nobody asked for share one limit.
    arrivals.arrive(1, 0, takes(default - 1));
    arrivals.arrive(2, 0, refuses(2));
    assert_told(arrivals.wait(2, within(default), now()), too_large(2, 1));
    assert_told(arrivals.wait(2, within(0), now()), too_large(2, 0));

    // One that will not arrive whole gives back what it took, and once.
    for last in [None, Some(1)] {
        let arrivals = Arrivals::new([2, 1, 1]);
        arrivals.arrive(0, 0, takes(default));
        arrivals.arrive(0, 1, last.and_then(refuses));
        arrivals.ask(0, within(0));
        arrivals.arrive(1, 0, takes(default));
        arrivals.arrive(2, 0, refuses(1));
        assert!(arrivals.wait(1, within(default), now()).is_ok());
    }

    // Asked for once it arrived, a representation gives back what it took of that limit.
    let arrivals = Arrivals::new([1, 1]);
    arrivals.arrive(0, 0, takes(default));
    arrivals.ask(0, within(default));
    arrivals.arrive(1, 0, takes(default));
    assert!(arrivals.wait(1, within(default), now()).is_ok());

    // A request too small for what comes leaves it to a larger one.
    let arrivals = Arrivals::new([1]);
    arrivals.ask(0, within(4));
    arrivals.arrive(0, 0, takes(5));
    assert_told(arrivals.wait(0, within(4), now()), too_large(5, 4));
    assert!(arrivals.wait(0, within(5), now()).is_ok());
}

#[test]
fn a_failed_load_and_a_concluded_drop_answer_that_the_source_is_gone() {
    let arrivals = Arrivals::new([2, 1]);
    let late = now() + Duration::from_secs(60);
    let limits = TransferLimits::default();
    arrivals.arrive(0, 0, None::<(u64, fn() -> Arc<[u8]>)>);
    arrivals.arrive(0, 1, Some(data(b"https://b.example/")));
    assert_told(
        arrivals.wait(0, limits, late),
        Err(TransferError::SourceGone),
    );
    std::thread::scope(|scope| {
        let read = scope.spawn(|| arrivals.wait(1, limits, late));
        arrivals.close();
        assert_told(
            read.join().expect("the read ends"),
            Err(TransferError::SourceGone),
        );
    });
    arrivals.arrive(1, 0, Some(data(b"late")));
    assert_told(
        arrivals.wait(1, limits, late),
        Err(TransferError::SourceGone),
    );
}

#[test]
fn bytes_that_are_not_what_they_were_offered_as_are_refused() {
    let one = |bytes: &'static [u8]| [Arc::<[u8]>::from(bytes)];
    for (format, bytes) in [
        (TransferFormat::Text, &b"\xff"[..]),
        (TransferFormat::Html, b"\xff"),
        (TransferFormat::UriList, b"bplist00\x01"),
        (TransferFormat::UriList, b""),
    ] {
        assert_told(
            payload(&format, &one(bytes)),
            Err(TransferError::Decode {
                format: format.clone(),
            }),
        );
    }
    assert_told(
        payload(&TransferFormat::Text, &one(b"words")),
        Ok(TransferPayload::Text("words".to_owned())),
    );
}
