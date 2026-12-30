//! A drag's data object that another thread serves: how its reads leave the
//! owner thread free, and how long its source keeps the data. Everything runs
//! on COM alone, with no window but the one a case closes; the drop through a
//! real window is among `drag::windows::tests`.

use std::cell::Cell;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

use flui_foundation::DataTransferId;
use flui_platform::transfer::data::{
    DragTransport as _, DropConclusion, RepresentationIndex, TransferError, TransferLimits,
    TransferPayload, TransferRequest,
};
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_MOVE, DROPEFFECT_NONE};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, HWND_MESSAGE, IsWindow, WINDOW_EX_STYLE, WINDOW_STYLE,
};
use windows_core::w;

use super::testing::{Conduct, OperationCall, SourceThread, TEXT, object_of};
use super::{ForeignReads, is_foreign};
use crate::drag::windows::{OleTransfer, describe};
use crate::host::MAX_TRANSFERS;
use crate::owner::windows::com_apartment::ComApartment;

fn poll(request: &mut TransferRequest) -> Poll<Result<TransferPayload, TransferError>> {
    Future::poll(Pin::new(request), &mut Context::from_waker(Waker::noop()))
}

/// The answer to `request`, waited for on a thread that serves nothing
/// meanwhile.
fn answer(mut request: TransferRequest) -> Result<TransferPayload, TransferError> {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        if let Poll::Ready(answer) = poll(&mut request) {
            return answer;
        }
        assert!(Instant::now() < until, "a request is never answered");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn is_text(answer: &Result<TransferPayload, TransferError>) -> bool {
    matches!(answer, Ok(TransferPayload::Text(text)) if text == TEXT)
}

/// The offer a drag of `object` mints as it enters a window.
fn offered(transfer: &OleTransfer, object: IDataObject) -> DataTransferId {
    let described = describe(&object);
    let offer = transfer.open_offer(object, described);
    assert_eq!(offer.representations().len(), 1, "it offers text");
    offer.id()
}

fn ask(transfer: &OleTransfer, offer: DataTransferId) -> TransferRequest {
    transfer.request(offer, RepresentationIndex(0), TransferLimits::default())
}

/// Drop the drag behind `offer`, whose source serves past it, for a move: what the drop
/// answers once its window has waited for the source to say so.
fn drop_outlived(transfer: &OleTransfer, offer: DataTransferId) -> DROPEFFECT {
    let source = transfer.begin_drop(offer, DROPEFFECT_MOVE);
    transfer.foreign.wait(|| transfer.is_settled(offer));
    assert!(transfer.is_settled(offer));
    source.answer(DROPEFFECT_MOVE)
}

/// A request returns while the source is still inside the fetch, and is
/// answered with what it serves once it does.
fn a_fetch_from_another_thread_leaves_the_owner_free() {
    let _apartment = ComApartment::enter().expect("an apartment");
    let thread = SourceThread::start(Conduct {
        held: true,
        ..Conduct::default()
    });
    let transfer = OleTransfer::new();
    let offer = offered(&transfer, thread.proxy());

    let mut request = ask(&transfer, offer);
    thread.source.wait_for("fetched");
    assert!(
        poll(&mut request).is_pending(),
        "the source has not served it"
    );
    thread.source.release();
    let answered = answer(request);
    assert!(is_text(&answered), "{answered:?}");
    assert!(!transfer.foreign.owes(offer));
    transfer.conclude_drop(offer, DropConclusion::Taken);
    assert!(matches!(
        answer(ask(&transfer, offer)),
        Err(TransferError::StaleOffer(stale)) if stale == offer
    ));
}

/// An object this thread serves is read as it is asked: from a thread of its
/// own the fetch would come back here, to a thread that waits for it.
fn an_object_of_the_owner_thread_is_read_at_once() {
    let _apartment = ComApartment::enter().expect("an apartment");
    let object = object_of(&Arc::default());
    assert!(!is_foreign(&object));
    let transfer = OleTransfer::new();
    let offer = offered(&transfer, object);
    let Poll::Ready(answered) = poll(&mut ask(&transfer, offer)) else {
        panic!("answered as it is asked");
    };
    assert!(is_text(&answered), "{answered:?}");
}

/// A source whose thread refuses the call for now, as an application's
/// message filter may while it runs its drag, is asked again.
fn a_busy_source_is_asked_again() {
    let _apartment = ComApartment::enter().expect("an apartment");
    let thread = SourceThread::start(Conduct {
        refusals: 3,
        ..Conduct::default()
    });
    let transfer = OleTransfer::new();
    let offer = offered(&transfer, thread.proxy());
    let answered = answer(ask(&transfer, offer));
    assert!(is_text(&answered), "{answered:?}");
    assert_eq!(thread.source.log(), ["fetched"; 4]);
}

/// A drop concluded while its read still waits for a place answers it at once,
/// and the reads of another drop that hold the places are served as before.
fn a_concluded_drop_answers_the_read_it_no_longer_wants() {
    let _apartment = ComApartment::enter().expect("an apartment");
    let thread = SourceThread::start(Conduct {
        held: true,
        ..Conduct::default()
    });
    let transfer = OleTransfer::new();
    let reading = offered(&transfer, thread.proxy());
    let concluded = offered(&transfer, thread.proxy());
    let places: Vec<TransferRequest> = (0..MAX_TRANSFERS)
        .map(|_| ask(&transfer, reading))
        .collect();
    let mut waiting = ask(&transfer, concluded);
    assert!(poll(&mut waiting).is_pending(), "every place is taken");
    transfer.conclude_drop(concluded, DropConclusion::Taken);
    assert!(matches!(
        poll(&mut waiting),
        Poll::Ready(Err(TransferError::SourceGone))
    ));
    thread.source.release();
    for request in places {
        let answered = answer(request);
        assert!(is_text(&answered), "{answered:?}");
    }
}

/// The application's own waker, which posts its loop a turn.
struct Turn(ForeignReads);

impl Wake for Turn {
    fn wake(self: Arc<Self>) {
        self.0.look_again();
    }
}

/// A drop waits for its target to be done with it, its thread answering the
/// messages it is sent: the source serves the target's read only once the owner thread
/// has closed a window for it.
fn a_drop_waits_for_its_target_and_answers_messages() {
    let _apartment = ComApartment::enter().expect("an apartment");
    // SAFETY: a message-only window of a class the system registers, with
    // literals for its strings and no parameter; its thread is this one.
    let window = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!(""),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
    }
    .expect("a window");
    let thread = SourceThread::start(Conduct {
        closes: Some(window.0 as isize),
        ..Conduct::default()
    });
    let transfer = OleTransfer::new();
    let offer = offered(&transfer, thread.proxy());
    let source = transfer.begin_drop(offer, DROPEFFECT_MOVE);
    let asked = Cell::new(Some(ask(&transfer, offer)));
    let answered = Cell::new(None);
    let waker = Waker::from(Arc::new(Turn(transfer.foreign.clone())));
    transfer.foreign.wait(|| {
        if let Some(mut request) = asked.take() {
            match Pin::new(&mut request).poll(&mut Context::from_waker(&waker)) {
                Poll::Ready(answer) => {
                    answered.set(Some(answer));
                    transfer.conclude_drop(offer, DropConclusion::Taken);
                }
                Poll::Pending => asked.set(Some(request)),
            }
        }
        transfer.is_settled(offer)
    });
    assert_eq!(source.answer(DROPEFFECT_MOVE), DROPEFFECT_MOVE);
    // SAFETY: asks about a window by its handle, which may be gone.
    assert!(!unsafe { IsWindow(Some(window)) }.as_bool());
    let answered = answered.take().expect("the drop waited for its target");
    assert!(is_text(&answered), "{answered:?}");
    assert_eq!(thread.source.log(), ["fetched"]);
}

/// A source that serves past its drag is told when the drop is done with it:
/// an operation starts as the drag drops, a later request is still
/// served, and the operation ends, with the drop's effect, before the object is
/// let go of. The drop does not wait for it.
fn a_source_that_outlives_its_drag_is_told_when_the_drop_is_done() {
    let _apartment = ComApartment::enter().expect("an apartment");
    let mut thread = SourceThread::start(Conduct {
        outlives_drop: true,
        ..Conduct::default()
    });
    let transfer = OleTransfer::new();
    let offer = offered(&transfer, thread.proxy());
    assert_eq!(drop_outlived(&transfer, offer), DROPEFFECT_MOVE);
    assert_eq!(thread.source.log(), ["started"]);
    thread.let_go();
    let answered = answer(ask(&transfer, offer));
    assert!(is_text(&answered), "{answered:?}");
    transfer.conclude_drop(offer, DropConclusion::Taken);
    thread.source.run_until("released");
    assert_eq!(
        thread.source.log(),
        [
            "started",
            "fetched",
            "ended HRESULT(0x00000000) 2",
            "released"
        ]
    );
}

/// A source hears of a move only where the target has the data, by the drop's own answer
/// or, where it serves on, by its operation's end: one told of a move deletes its own.
/// Red-check: answer every drop with its effect, and a failed move is told as done.
/// ```diff windows
/// src/drag/windows.rs
/// -        match self.conclusion.get() {
/// -            Some(DropConclusion::Taken) => effect,
/// -            None if outlives => effect,
/// -            Some(DropConclusion::Failed) | None => DROPEFFECT_NONE,
/// -        }
/// +        let _ = outlives;
/// +        effect
/// ```
fn a_source_is_told_what_became_of_its_drop() {
    use DropConclusion::{Failed, Taken};
    let _apartment = ComApartment::enter().expect("an apartment");
    let moved = "ended HRESULT(0x00000000) 2";
    let aborted = "ended HRESULT(0x80004004) 0";
    // Whether the source outlives its drag, how the target concludes before the drop
    // returns and after it, the drop's answer, and how the source's operation ends.
    for (outlives_drop, before, after, answer, ended) in [
        (false, Some(Taken), None, DROPEFFECT_MOVE, None),
        (false, Some(Failed), None, DROPEFFECT_NONE, None),
        (false, None, Some(Taken), DROPEFFECT_NONE, None),
        (true, Some(Taken), None, DROPEFFECT_MOVE, Some(moved)),
        (true, Some(Failed), None, DROPEFFECT_NONE, Some(aborted)),
        (true, None, Some(Taken), DROPEFFECT_MOVE, Some(moved)),
        (true, None, Some(Failed), DROPEFFECT_MOVE, Some(aborted)),
        (true, None, None, DROPEFFECT_MOVE, Some(aborted)),
    ] {
        let row = format!("outlives {outlives_drop}, {before:?} then {after:?}");
        let mut thread = SourceThread::start(Conduct {
            outlives_drop,
            ..Conduct::default()
        });
        let transfer = OleTransfer::new();
        let offer = offered(&transfer, thread.proxy());
        let source = transfer.begin_drop(offer, DROPEFFECT_MOVE);
        if outlives_drop {
            thread.source.wait_for("started");
            transfer.foreign.wait(|| transfer.is_settled(offer));
        }
        if let Some(conclusion) = before {
            transfer.conclude_drop(offer, conclusion);
        }
        assert_eq!(source.answer(DROPEFFECT_MOVE), answer, "{row}");
        if let Some(conclusion) = after {
            transfer.conclude_drop(offer, conclusion);
        }
        drop(transfer);
        thread.let_go();
        thread.source.run_until("released");
        let mut told = Vec::new();
        told.extend(ended.map(|_| "started"));
        told.extend(ended);
        told.push("released");
        assert_eq!(thread.source.log(), told, "{row}");
    }
}

/// A source that refuses calls for now is asked again whether it outlives its
/// drag, until the drop returns, and keeps serving once it said so.
/// Red-check: take the refusal for a no, and no operation starts.
/// ```diff windows
/// src/drag/windows/foreign.rs
/// -        let started = unless_busy(unsettled, || {
/// +        let mut once = true;
/// +        let started = unless_busy(|| unsettled() && std::mem::take(&mut once), || {
/// ```
fn a_busy_source_is_asked_again_whether_it_outlives_its_drag() {
    let _apartment = ComApartment::enter().expect("an apartment");
    let thread = SourceThread::start(Conduct {
        outlives_drop: true,
        busy_questions: 3,
        ..Conduct::default()
    });
    let transfer = OleTransfer::new();
    let offer = offered(&transfer, thread.proxy());
    assert_eq!(drop_outlived(&transfer, offer), DROPEFFECT_MOVE);
    assert_eq!(thread.source.log(), ["busy", "busy", "busy", "started"]);
    transfer.conclude_drop(offer, DropConclusion::Taken);
}

/// A drop its target is done with at once returns without the source's answer. A
/// source that then says it would have served on starts no operation, and one that was
/// starting it hears of the drop as its operation ends.
/// Red-check: start the operation whatever became of the drop, and the first
/// source is told of a move it has already finished.
/// ```diff windows
/// src/drag/windows/foreign.rs
/// -                let starts = capability.GetAsyncMode()?.as_bool() && unsettled();
/// +                let starts = capability.GetAsyncMode()?.as_bool();
/// ```
fn an_operation_answered_after_the_drop_returned_ends_as_the_drop_did() {
    let _apartment = ComApartment::enter().expect("an apartment");
    let (asked, started) = (OperationCall::Question, OperationCall::Start);
    for (held_call, conclusion, told) in [
        (asked, DropConclusion::Taken, vec!["asked", "released"]),
        (
            started,
            DropConclusion::Taken,
            vec!["started", "ended HRESULT(0x00000000) 2", "released"],
        ),
        (
            started,
            DropConclusion::Failed,
            vec!["started", "ended HRESULT(0x80004004) 0", "released"],
        ),
    ] {
        let mut thread = SourceThread::start(Conduct {
            outlives_drop: true,
            held_call: Some(held_call),
            ..Conduct::default()
        });
        let transfer = OleTransfer::new();
        let offer = offered(&transfer, thread.proxy());
        let source = transfer.begin_drop(offer, DROPEFFECT_MOVE);
        transfer.conclude_drop(offer, conclusion);
        thread.source.wait_for(told[0]);
        assert!(transfer.is_settled(offer), "nobody reads it");
        drop(source);
        thread.let_go();
        thread.source.release();
        thread.source.run_until("released");
        assert_eq!(thread.source.log(), told);
    }
}

/// Sources that never answer hold a bounded number of threads: a drop past them
/// asks its source nothing.
fn sources_that_never_answer_hold_a_few_threads() {
    let _apartment = ComApartment::enter().expect("an apartment");
    let hung = SourceThread::start(Conduct {
        outlives_drop: true,
        held_call: Some(OperationCall::Question),
        ..Conduct::default()
    });
    let transfer = OleTransfer::new();
    // Offered before the first question: a source inside it describes no drag.
    let offers: Vec<_> = (0..MAX_TRANSFERS)
        .map(|_| offered(&transfer, hung.proxy()))
        .collect();
    let waiting: Vec<_> = offers
        .iter()
        .map(|offer| transfer.begin_drop(*offer, DROPEFFECT_MOVE))
        .collect();
    let thread = SourceThread::start(Conduct {
        outlives_drop: true,
        ..Conduct::default()
    });
    let offer = offered(&transfer, thread.proxy());
    let unasked = transfer.begin_drop(offer, DROPEFFECT_MOVE);
    assert_eq!(thread.source.log(), Vec::<String>::new(), "not asked");
    hung.source.release();
    drop((waiting, unasked));
}

#[test]
fn a_drop_served_by_another_thread() {
    crate::table_test::run_table(
        "a_drop_served_by_another_thread",
        &[
            (
                "a_fetch_from_another_thread_leaves_the_owner_free",
                a_fetch_from_another_thread_leaves_the_owner_free,
            ),
            (
                "an_object_of_the_owner_thread_is_read_at_once",
                an_object_of_the_owner_thread_is_read_at_once,
            ),
            ("a_busy_source_is_asked_again", a_busy_source_is_asked_again),
            (
                "a_concluded_drop_answers_the_read_it_no_longer_wants",
                a_concluded_drop_answers_the_read_it_no_longer_wants,
            ),
            (
                "a_drop_waits_for_its_target_and_answers_messages",
                a_drop_waits_for_its_target_and_answers_messages,
            ),
            (
                "a_source_that_outlives_its_drag_is_told_when_the_drop_is_done",
                a_source_that_outlives_its_drag_is_told_when_the_drop_is_done,
            ),
            (
                "a_source_is_told_what_became_of_its_drop",
                a_source_is_told_what_became_of_its_drop,
            ),
            (
                "a_busy_source_is_asked_again_whether_it_outlives_its_drag",
                a_busy_source_is_asked_again_whether_it_outlives_its_drag,
            ),
            (
                "an_operation_answered_after_the_drop_returned_ends_as_the_drop_did",
                an_operation_answered_after_the_drop_returned_ends_as_the_drop_did,
            ),
            (
                "sources_that_never_answer_hold_a_few_threads",
                sources_that_never_answer_hold_a_few_threads,
            ),
        ],
    );
}

/// A read nobody waits for is taken out of a source that stays inside its
/// fetch: concluding the drop answers its request at once, and the read's
/// thread comes back while the source is still held, which frees its place.
#[test]
fn a_fetch_nobody_waits_for_is_cancelled() {
    let _apartment = ComApartment::enter().expect("an apartment");
    let thread = SourceThread::start(Conduct {
        held: true,
        ..Conduct::default()
    });
    let transfer = OleTransfer::new();
    let offer = offered(&transfer, thread.proxy());
    let mut request = ask(&transfer, offer);
    thread.source.wait_for("fetched");
    assert_eq!(transfer.foreign.inside(), 1);
    transfer.conclude_drop(offer, DropConclusion::Taken);
    assert!(matches!(
        poll(&mut request),
        Poll::Ready(Err(TransferError::SourceGone))
    ));
    let until = Instant::now() + Duration::from_secs(5);
    while transfer.foreign.inside() > 0 {
        assert!(Instant::now() < until, "the read is never cancelled");
        std::thread::sleep(Duration::from_millis(1));
    }
}
