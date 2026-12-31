//! The Android drag and drop state (`drag::android::drops`, ADR-0211,
//! ADR-0348): the offers a drag over the view mints, the drops it takes and
//! where their representations are read from, what a read of a URI names, and
//! drops that overlap. The JNI side, the view's reads of the
//! held clip and the URI permissions run on a device.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};
use std::time::Instant;

use flui_foundation::DataTransferId;
use flui_platform::DragDropEvent;
use flui_platform::transfer::data::{
    DropConclusion::{Failed, Taken},
    DropFeedback, RepresentationIndex, TransferActions, TransferError, TransferFormat,
    TransferLimits, TransferPayload, TransferRequest,
};

use super::super::clip::ClipSource;
use super::{
    ACTION_DRAG_ENDED, ACTION_DRAG_ENTERED, ACTION_DRAG_LOCATION, ACTION_DRAG_STARTED, After,
    Drops, Requested, UriRead, java_key,
};

const IMAGE: RepresentationIndex = RepresentationIndex(0);

/// A drag from another app offering `types` enters the view and its target
/// accepts it: the offer it minted.
fn hovering(drops: &mut Drops, types: &[&str]) -> DataTransferId {
    let types: Vec<String> = types.iter().map(|mime| (*mime).to_owned()).collect();
    let mut events = Vec::new();
    assert!(drops.drag(ACTION_DRAG_STARTED, (0.0, 0.0), &types, false, &mut events));
    assert!(drops.drag(ACTION_DRAG_ENTERED, (0.0, 0.0), &[], false, &mut events));
    let [DragDropEvent::Entered { offer, allowed, .. }] = events.as_slice() else {
        panic!("one offer enters, not {events:?}");
    };
    assert_eq!(*allowed, TransferActions::COPY, "a foreign drag is a copy");
    let id = offer.id();
    drops.update_feedback(
        id,
        DropFeedback {
            accept: Some(TransferActions::COPY),
        },
    );
    id
}

/// The hovering offer `id` drops and is taken.
fn dropped(drops: &mut Drops, id: DataTransferId) {
    assert_eq!(
        drops.hover_key(),
        java_key(id),
        "the view holds the clip under the offer's key"
    );
    let (event, taken) = drops
        .take_drop(java_key(id), (4.0, 8.0), false)
        .expect("an offer hovers");
    assert!(matches!(
        event,
        DragDropEvent::Dropped { id: dropped, action: TransferActions::COPY, .. } if dropped == id
    ));
    assert!(taken);
}

/// The byte ceiling every URI read of these tests asks for.
const MAX_BYTES: u64 = 4096;

/// A request at `now` for the bytes of the image of `id`, which waits for a
/// read.
fn wanted(
    drops: &mut Drops,
    id: DataTransferId,
    now: Instant,
    after: &mut After<UriRead>,
) -> TransferRequest {
    match drops.request(
        id,
        IMAGE,
        TransferLimits::default().with_max_bytes(MAX_BYTES),
        now,
        after,
    ) {
        Requested::Request(request) => request,
        other @ Requested::Clip { .. } => {
            panic!("an image is read from its URI on a thread, not {other:?}")
        }
    }
}

fn poll(request: &mut TransferRequest) -> Poll<Result<TransferPayload, TransferError>> {
    Pin::new(request).poll(&mut Context::from_waker(Waker::noop()))
}

fn answered_now(requested: Requested) -> Result<TransferPayload, TransferError> {
    let Requested::Request(mut request) = requested else {
        panic!("answered at once, not {requested:?}");
    };
    match poll(&mut request) {
        Poll::Ready(result) => result,
        Poll::Pending => panic!("answered at once"),
    }
}

/// A drop reads nothing when it is taken: its text, HTML and URI list are read
/// from the held clip when requested, under the view's key, and before the
/// drop the clip is out of reach.
fn a_drop_is_read_when_requested() {
    let mut drops = Drops::default();
    let id = hovering(&mut drops, &["text/plain", "text/html", "text/uri-list"]);
    let limits = TransferLimits::default();
    let mut after = After::default();
    assert!(
        matches!(
            answered_now(drops.request(
                id,
                RepresentationIndex(0),
                limits,
                Instant::now(),
                &mut after
            )),
            Err(TransferError::SourceGone)
        ),
        "before the drop the clip's data is out of reach"
    );
    dropped(&mut drops, id);
    let sources = [ClipSource::Text, ClipSource::Html, ClipSource::UriList];
    for (index, expected) in (0_u16..).zip(sources) {
        match drops.request(
            id,
            RepresentationIndex(index),
            limits,
            Instant::now(),
            &mut after,
        ) {
            Requested::Clip {
                key,
                source,
                descriptor,
            } => {
                assert_eq!(key, java_key(id));
                assert_eq!(source, expected);
                assert_eq!(
                    descriptor.declared_len, None,
                    "no length is known before the read"
                );
            }
            other @ Requested::Request(_) => panic!("read from the held clip, not {other:?}"),
        }
    }
    assert!(matches!(
        answered_now(drops.request(
            id,
            RepresentationIndex(3),
            limits,
            Instant::now(),
            &mut after
        )),
        Err(TransferError::UnknownRepresentation { .. })
    ));
    assert!(after.is_empty(), "nothing is read on a thread");
}

/// A drop whose key is not the hovering offer's changes nothing; one the
/// target did not accept is refused, the offer exits and retires, and nothing
/// is left for the view to hold.
fn a_drop_is_taken_as_the_offer_it_names() {
    let mut drops = Drops::default();
    let types = ["image/png".to_owned()];
    let mut events = Vec::new();
    assert_eq!(drops.hover_key(), 0, "no offer hovers");
    assert!(drops.take_drop(0, (0.0, 0.0), false).is_none());
    assert!(drops.drag(ACTION_DRAG_ENTERED, (0.0, 0.0), &types, false, &mut events));
    assert!(drops.drag(ACTION_DRAG_LOCATION, (2.0, 3.0), &[], false, &mut events));
    let id = match events.as_slice() {
        [
            DragDropEvent::Entered { offer, .. },
            DragDropEvent::Moved { id, .. },
        ] => {
            assert_eq!(offer.id(), *id);
            *id
        }
        other => panic!("an offer enters and moves, not {other:?}"),
    };
    assert!(
        drops
            .take_drop(java_key(id).wrapping_add(1), (2.0, 3.0), false)
            .is_none(),
        "another key takes nothing"
    );
    assert_eq!(drops.hover_key(), java_key(id), "the offer still hovers");
    let (event, taken) = drops
        .take_drop(java_key(id), (2.0, 3.0), false)
        .expect("an offer hovers");
    assert!(matches!(event, DragDropEvent::Exited { id: exited } if exited == id));
    assert!(!taken);
    let mut after = After::default();
    assert!(matches!(
        answered_now(drops.request(id, IMAGE, TransferLimits::default(), Instant::now(), &mut after)),
        Err(TransferError::StaleOffer(stale)) if stale == id
    ));
    assert!(
        !drops.conclude(id, Taken, &mut after).releases,
        "a refused drop has nothing to let go of"
    );
    assert!(drops.take_drop(java_key(id), (0.0, 0.0), false).is_none());
}

/// An image is read from its URI on a thread: the read names the drop's key,
/// the representation and the request's limits. Concluding the drop answers
/// its reads alone and lets go of its clip once; another drop's go on.
fn a_concluded_drop_answers_its_reads() {
    let mut drops = Drops::default();
    let first = hovering(&mut drops, &["image/png"]);
    dropped(&mut drops, first);
    let mut events = Vec::new();
    assert!(drops.drag(ACTION_DRAG_ENDED, (0.0, 0.0), &[], false, &mut events));
    assert!(
        events.is_empty(),
        "a taken drop does not exit at the drag's end"
    );
    let second = hovering(&mut drops, &["image/png"]);
    assert_ne!(first, second, "each drag mints its own offer");
    dropped(&mut drops, second);

    let mut after = After::default();
    let mut ours = wanted(&mut drops, first, Instant::now(), &mut after);
    let mut theirs = wanted(&mut drops, second, Instant::now(), &mut after);
    let started: Vec<UriRead> = std::mem::take(&mut after.start)
        .into_iter()
        .map(|read| read.job)
        .collect();
    assert!(
        started
            .iter()
            .map(|read| read.key)
            .eq([java_key(first), java_key(second)])
    );
    assert!(started.iter().all(|read| read.limits.max_bytes == MAX_BYTES
        && matches!(&read.descriptor.format, TransferFormat::Image { mime } if mime.as_str() == "image/png")));

    assert!(
        drops.conclude(first, Taken, &mut after).releases,
        "a taken drop lets go of its clip"
    );
    for completer in std::mem::take(&mut after.gone) {
        completer.complete(Err(TransferError::SourceGone));
    }
    assert!(matches!(
        poll(&mut ours),
        Poll::Ready(Err(TransferError::SourceGone))
    ));
    assert!(poll(&mut theirs).is_pending(), "the other drop reads on");

    assert!(
        !drops.conclude(first, Taken, &mut after).releases,
        "a concluded drop lets go of nothing again"
    );
    assert!(matches!(
        answered_now(drops.request(first, IMAGE, TransferLimits::default(), Instant::now(), &mut after)),
        Err(TransferError::StaleOffer(stale)) if stale == first
    ));
    assert!(drops.conclude(second, Taken, &mut after).releases);
}

/// FLUI's own drag dropped on FLUI's own target ends once the drag is over and
/// the target has concluded the drop, whichever comes first, and only once: a
/// source told of a move before that deletes what the target may never get.
fn our_own_drag_ends_as_its_target_took_the_data() {
    let types = ["text/plain".to_owned()];
    for conclusion in [Taken, Failed] {
        for ended_first in [true, false] {
            let case = format!("{conclusion:?}, ended first: {ended_first}");
            let mut drops = Drops::default();
            let mut after = After::default();
            drops.set_own(Some(TransferActions::COPY | TransferActions::MOVE));
            let mut events = Vec::new();
            assert!(drops.drag(ACTION_DRAG_ENTERED, (0.0, 0.0), &types, true, &mut events));
            let [DragDropEvent::Entered { offer, allowed, .. }] = events.as_slice() else {
                panic!("one offer enters, not {events:?}");
            };
            assert_eq!(*allowed, TransferActions::COPY | TransferActions::MOVE);
            let id = offer.id();
            drops.update_feedback(
                id,
                DropFeedback {
                    accept: Some(TransferActions::MOVE),
                },
            );
            drops
                .take_drop(java_key(id), (0.0, 0.0), true)
                .expect("an offer hovers");
            if ended_first {
                assert!(!drops.own_ended(), "{case}: the target still reads");
            }
            let concluded = drops.conclude(id, conclusion, &mut after);
            assert_eq!(concluded.ends_own, ended_first, "{case}");
            if !ended_first {
                assert!(drops.own_ended(), "{case}: concluded already");
            }
            assert!(
                !drops.conclude(id, conclusion, &mut after).ends_own,
                "{case}: once"
            );
            assert_eq!(
                drops.take_own_drop(),
                Some((TransferActions::MOVE, conclusion)),
                "{case}"
            );
            assert_eq!(drops.take_own_drop(), None, "{case}: taken once");
        }
    }
    let mut drops = Drops::default();
    drops.set_own(Some(TransferActions::COPY));
    assert!(
        drops.own_ended(),
        "a drag that dropped elsewhere ends at once"
    );
}

fn concluding_a_hovering_offer_clears_hover() {
    let mut drops = Drops::default();
    let id = hovering(&mut drops, &["text/plain"]);
    let key = java_key(id);
    assert_eq!(drops.hover_key(), key);

    let mut after = After::default();
    let _ = drops.conclude(id, Failed, &mut after);
    assert_eq!(
        drops.hover_key(),
        0,
        "concluding a hovering offer must clear hover state"
    );

    let mut events = Vec::new();
    drops.drag(ACTION_DRAG_LOCATION, (20.0, 20.0), &[], false, &mut events);
    drops.drag(
        super::ACTION_DRAG_EXITED,
        (20.0, 20.0),
        &[],
        false,
        &mut events,
    );
    assert!(
        events.is_empty(),
        "retired hovering offer must emit no Moved or Exited events: {events:?}"
    );
    assert!(
        drops.take_drop(key, (20.0, 20.0), false).is_none(),
        "retired hovering offer must not accept a drop"
    );
}

#[test]
fn android_drop_state() {
    crate::table_test::run_table(
        "android_drop_state",
        &[
            (
                "a_drop_is_read_when_requested",
                a_drop_is_read_when_requested,
            ),
            (
                "a_drop_is_taken_as_the_offer_it_names",
                a_drop_is_taken_as_the_offer_it_names,
            ),
            (
                "a_concluded_drop_answers_its_reads",
                a_concluded_drop_answers_its_reads,
            ),
            (
                "our_own_drag_ends_as_its_target_took_the_data",
                our_own_drag_ends_as_its_target_took_the_data,
            ),
            (
                "concluding_a_hovering_offer_clears_hover",
                concluding_a_hovering_offer_clears_hover,
            ),
        ],
    );
}
