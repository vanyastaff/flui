//! A drag's source on a thread of its own, as another application's is: its
//! data object is served there, behind the proxy COM hands every other thread.

use std::sync::Arc;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use flui_foundation::sync::{CrossThreadCondvar, CrossThreadMutex, WaitEnd};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MSG, PostThreadMessageW, SMTO_NORMAL, SendMessageTimeoutW,
    WM_CLOSE, WM_QUIT,
};

use super::ForeignObject;
use crate::owner::windows::com_apartment::ComApartment;
use crate::owner::windows::control::wake::OwnerWake;
use crate::owner::windows::deadline_wait::{timeout_milliseconds, wait_running_messages};

/// What a [`SourceThread`]'s object serves as text.
pub(in crate::drag::windows) const TEXT: &str = "served elsewhere";

/// How long a case waits for the source, or the source for the case.
const PATIENCE: Duration = Duration::from_secs(10);

/// What a drop asks its source as it starts an operation.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::drag::windows) enum OperationCall {
    /// `GetAsyncMode`: whether it outlives its drag.
    Question,
    /// `StartOperation`.
    Start,
}

/// How the source of a case behaves.
#[derive(Clone, Copy, Default)]
pub(in crate::drag::windows) struct Conduct {
    /// Whether it serves the data past the end of its `DoDragDrop`.
    pub(in crate::drag::windows) outlives_drop: bool,
    /// Whether a fetch stays inside it until [`Source::release`].
    pub(in crate::drag::windows) held: bool,
    /// How often it refuses as busy the question whether it outlives its drag.
    pub(in crate::drag::windows) busy_questions: usize,
    /// The call about its operation that stays inside it until
    /// [`Source::release`].
    pub(in crate::drag::windows) held_call: Option<OperationCall>,
    /// How many fetches it refuses as busy before it serves one.
    pub(in crate::drag::windows) refusals: u32,
    /// A window of the target's thread, by its address: a fetch closes it
    /// before it is served, which that thread has to answer.
    pub(in crate::drag::windows) closes: Option<isize>,
}

/// The source of a case: its conduct, and what it was asked.
#[derive(Default)]
pub(in crate::drag::windows) struct Source {
    conduct: Conduct,
    source_calls: CrossThreadMutex<SourceCalls>,
    changed: CrossThreadCondvar,
}

#[derive(Default)]
struct SourceCalls {
    /// Whether [`Source::release`] was called.
    released: bool,
    /// What it was asked, in order.
    log: Vec<String>,
}

impl Source {
    /// Serve the fetches held inside the source and every later one.
    pub(in crate::drag::windows) fn release(&self) {
        self.source_calls.lock().released = true;
        self.changed.notify_all();
    }

    fn note(&self, what: impl Into<String>) {
        self.source_calls.lock().log.push(what.into());
        self.changed.notify_all();
    }

    /// What the source was asked, in order.
    pub(in crate::drag::windows) fn log(&self) -> Vec<String> {
        self.source_calls.lock().log.clone()
    }

    /// Wait until the source was asked `what`.
    pub(in crate::drag::windows) fn wait_for(&self, what: &str) {
        let mut source_calls = self.source_calls.lock();
        let waited = self.changed.wait_while_until(
            &mut source_calls,
            |source_calls| !source_calls.log.iter().any(|entry| entry == what),
            Instant::now() + PATIENCE,
        );
        assert_eq!(
            waited,
            WaitEnd::Woken,
            "never {what}: {:?}",
            source_calls.log
        );
    }

    /// [`Self::wait_for`], with the calling thread running its messages
    /// meanwhile, as the owner's loop does: what an apartment entered into COM's
    /// table is let go of there.
    pub(in crate::drag::windows) fn run_until(&self, what: &str) {
        let never = OwnerWake::try_new().expect("an event");
        let until = Instant::now() + PATIENCE;
        while !self.log().iter().any(|entry| entry == what) {
            let ran = wait_running_messages(never.handle(), Duration::from_millis(10));
            assert!(
                ran || Instant::now() < until,
                "never {what}: {:?}",
                self.log()
            );
        }
    }

    /// Keep the call the source is in until [`Self::release`].
    fn hold(&self) {
        let _: WaitEnd = self.changed.wait_while_until(
            &mut self.source_calls.lock(),
            |source_calls| !source_calls.released,
            Instant::now() + PATIENCE,
        );
    }

    /// The source is asked whether it outlives its drag; `None` while it refuses
    /// the question as busy.
    fn outlives_drop(&self) -> Option<bool> {
        let refused = self.log().iter().filter(|entry| *entry == "busy").count();
        if refused < self.conduct.busy_questions {
            self.note("busy");
            return None;
        }
        if self.conduct.held_call == Some(OperationCall::Question) {
            self.note("asked");
            self.hold();
        }
        Some(self.conduct.outlives_drop)
    }

    /// One fetch, on the source's thread: `true` when it is served, `false`
    /// when the source is busy.
    fn fetched(&self) -> bool {
        self.note("fetched");
        let fetches = self.source_calls.lock().log.len();
        if fetches <= self.conduct.refusals as usize {
            return false;
        }
        if self.conduct.held {
            self.hold();
        }
        if let Some(window) = self.conduct.closes {
            let window = HWND(window as *mut _);
            // SAFETY: the message carries no pointer, and a window that is
            // gone refuses it; the wait for its answer is bounded.
            unsafe {
                SendMessageTimeoutW(
                    window,
                    WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                    SMTO_NORMAL,
                    timeout_milliseconds(PATIENCE),
                    None,
                )
            };
        }
        true
    }
}

/// The source's thread, in a single-threaded apartment of its own, serving
/// until it is dropped.
pub(in crate::drag::windows) struct SourceThread {
    pub(in crate::drag::windows) source: Arc<Source>,
    object: Option<ForeignObject>,
    id: u32,
    thread: Option<JoinHandle<()>>,
}

impl SourceThread {
    pub(in crate::drag::windows) fn start(conduct: Conduct) -> Self {
        let source = Arc::new(Source {
            conduct,
            ..Source::default()
        });
        let (ready, started) = mpsc::channel();
        let serving = Arc::clone(&source);
        let thread = std::thread::spawn(move || {
            let _apartment = ComApartment::enter().expect("an apartment");
            let object = ForeignObject::try_new(&object_of(&serving)).expect("the table");
            // SAFETY: no arguments; the number of the calling thread.
            let id = unsafe { GetCurrentThreadId() };
            ready.send((object, id)).expect("the case waits");
            let mut msg = MSG::default();
            // SAFETY: `msg` is a live local the call fills before it is
            // dispatched on this thread.
            unsafe {
                while GetMessageW(&raw mut msg, None, 0, 0).as_bool() {
                    DispatchMessageW(&raw const msg);
                }
            }
        });
        let (object, id) = started.recv().expect("the source starts");
        Self {
            source,
            object: Some(object),
            id,
            thread: Some(thread),
        }
    }

    /// The source's data object as the calling thread is handed it.
    pub(in crate::drag::windows) fn proxy(&self) -> IDataObject {
        self.object
            .as_ref()
            .expect("BUG: held until the source is dropped or let go of")
            .object()
            .expect("a proxy")
    }

    /// The source lets go of its own reference to the object, as it does once
    /// its drag ends.
    pub(in crate::drag::windows) fn let_go(&mut self) {
        self.object = None;
    }
}

impl Drop for SourceThread {
    fn drop(&mut self) {
        self.source.release();
        // SAFETY: the message carries no pointer; the thread, joined below,
        // has a queue, since it entered an apartment before it was named.
        let _ = unsafe { PostThreadMessageW(self.id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(thread) = self.thread.take() {
            let ended = thread.join();
            assert!(
                ended.is_ok() || std::thread::panicking(),
                "the source's thread panicked"
            );
        }
    }
}

/// The data object of `source`, served by the calling thread.
pub(in crate::drag::windows) fn object_of(source: &Arc<Source>) -> IDataObject {
    served::Served(Arc::clone(source)).into()
}

#[expect(
    clippy::ref_as_ptr,
    clippy::inline_always,
    raw_borrows_via_references,
    reason = "code generated by windows-core's #[implement]"
)]
mod served {
    use std::mem::ManuallyDrop;
    use std::sync::Arc;

    use windows::Win32::Foundation::{
        DV_E_FORMATETC, E_NOTIMPL, RPC_E_SERVERCALL_RETRYLATER, S_OK,
    };
    use windows::Win32::System::Com::{
        FORMATETC, IAdviseSink, IBindCtx, IDataObject, IDataObject_Impl, IEnumFORMATETC,
        IEnumSTATDATA, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
    };
    use windows::Win32::System::Ole::CF_UNICODETEXT;
    use windows::Win32::UI::Shell::{
        IDataObjectAsyncCapability, IDataObjectAsyncCapability_Impl, SHCreateStdEnumFmtEtc,
    };
    use windows_core::{BOOL, HRESULT, Ref, implement};

    use super::{OperationCall, Source, TEXT};
    use crate::drag::windows::crossing::encode_text;
    use crate::drag::windows::{global_format, write_global};

    #[implement(IDataObject, IDataObjectAsyncCapability, Agile = false)]
    pub(super) struct Served(pub(super) Arc<Source>);

    static_assertions::assert_impl_all!(Served: Send, Sync);

    impl Drop for Served {
        fn drop(&mut self) {
            self.0.note("released");
        }
    }

    impl IDataObject_Impl for Served_Impl {
        fn GetData(&self, format: *const FORMATETC) -> windows_core::Result<STGMEDIUM> {
            // SAFETY: the caller passes a live `FORMATETC`, or null.
            let format = unsafe { format.as_ref() }.ok_or(DV_E_FORMATETC)?;
            if format.cfFormat != CF_UNICODETEXT.0 {
                return Err(DV_E_FORMATETC.into());
            }
            if !self.0.fetched() {
                return Err(RPC_E_SERVERCALL_RETRYLATER.into());
            }
            Ok(STGMEDIUM {
                tymed: TYMED_HGLOBAL.0 as u32,
                u: STGMEDIUM_0 {
                    hGlobal: write_global(&encode_text(TEXT))?,
                },
                pUnkForRelease: ManuallyDrop::new(None),
            })
        }
        fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> windows_core::Result<()> {
            Err(E_NOTIMPL.into())
        }
        fn QueryGetData(&self, _: *const FORMATETC) -> HRESULT {
            S_OK
        }
        fn GetCanonicalFormatEtc(&self, _: *const FORMATETC, _: *mut FORMATETC) -> HRESULT {
            E_NOTIMPL
        }
        fn SetData(
            &self,
            _: *const FORMATETC,
            _: *const STGMEDIUM,
            _: BOOL,
        ) -> windows_core::Result<()> {
            Err(E_NOTIMPL.into())
        }
        fn EnumFormatEtc(&self, _: u32) -> windows_core::Result<IEnumFORMATETC> {
            // SAFETY: the call copies the one format of the live slice.
            unsafe { SHCreateStdEnumFmtEtc(&[global_format(CF_UNICODETEXT.0)]) }
        }
        fn DAdvise(
            &self,
            _: *const FORMATETC,
            _: u32,
            _: Ref<'_, IAdviseSink>,
        ) -> windows_core::Result<u32> {
            Err(E_NOTIMPL.into())
        }
        fn DUnadvise(&self, _: u32) -> windows_core::Result<()> {
            Err(E_NOTIMPL.into())
        }
        fn EnumDAdvise(&self) -> windows_core::Result<IEnumSTATDATA> {
            Err(E_NOTIMPL.into())
        }
    }

    impl IDataObjectAsyncCapability_Impl for Served_Impl {
        fn SetAsyncMode(&self, _: BOOL) -> windows_core::Result<()> {
            Err(E_NOTIMPL.into())
        }
        fn GetAsyncMode(&self) -> windows_core::Result<BOOL> {
            self.0
                .outlives_drop()
                .map(BOOL::from)
                .ok_or_else(|| RPC_E_SERVERCALL_RETRYLATER.into())
        }
        fn StartOperation(&self, _: Ref<'_, IBindCtx>) -> windows_core::Result<()> {
            self.0.note("started");
            if self.0.conduct.held_call == Some(OperationCall::Start) {
                self.0.hold();
            }
            Ok(())
        }
        fn InOperation(&self) -> windows_core::Result<BOOL> {
            Err(E_NOTIMPL.into())
        }
        fn EndOperation(
            &self,
            result: HRESULT,
            _: Ref<'_, IBindCtx>,
            effects: u32,
        ) -> windows_core::Result<()> {
            self.0.note(format!("ended {result:?} {effects}"));
            Ok(())
        }
    }
}
