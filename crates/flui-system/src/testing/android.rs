//! The Android providers' test kit: a host's side of the Activity that
//! takes requests and answers them as the test says, and a picker whose
//! documents live in the test, so the dialogs' whole path runs on every
//! host.

use flui_foundation::sync::CrossThreadMutex;
use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use flui_platform::capability::{IntentFrame, JniFrame, RequestKey, ResultKey};

use crate::android::documents::{
    Described, DocumentPicker, Interrupt, LetGo, PickedDocuments, PickerIntent, read_bounded,
};
use crate::dialog::DialogError;

pub(crate) use super::owner::TestOwner;
pub(crate) use super::window::window;
pub(crate) use flui_platform::testing::ScriptedActivity;

/// A frame that lends nothing: the stand-ins read no pointer of it.
fn empty_frame() -> JniFrame {
    let nothing = NonNull::<c_void>::dangling();
    JniFrame::new(nothing, nothing, nothing)
}

/// The Activity `owner` offers, as a registered provider reaches it.
pub(crate) fn reach_activity(owner: &TestOwner) -> flui_platform::capability::Activity {
    use flui_platform::capability::{Activity, Capability, CapabilityRegistrar, ProviderContext};

    /// A capability whose handle is the Activity its provider reached.
    enum Reached {}

    impl Capability for Reached {
        type Handle = Option<Activity>;
        const NAME: &'static str = "flui-system-test.activity";
    }

    let mut registrar = CapabilityRegistrar::new();
    registrar.provide::<Reached>(|ctx: &ProviderContext<'_>| {
        Ok::<_, flui_platform::Unsupported>(ctx.activity())
    });
    let provider = registrar
        .into_entries()
        .pop()
        .expect("one provider was registered");
    provider
        .provide(&owner.ctx(None))
        .expect("provided")
        .downcast::<Option<Activity>>()
        .expect("the handle")
        .expect("the owner offers an Activity")
}

/// The key `key` of the capability named `capability`.
pub(crate) fn key_of(capability: &'static str, key: ResultKey) -> RequestKey {
    let capability = ResultKey::try_new(capability).expect("a capability's name is a key");
    RequestKey::new(capability, key)
}

/// One document of a stand-in picker's answer.
#[derive(Clone, Debug, Default)]
pub(crate) struct Document {
    /// What its provider says of it.
    pub(crate) described: Described,
    /// What it holds.
    pub(crate) contents: Vec<u8>,
    /// What a write to it answers instead of writing.
    pub(crate) write_error: Option<DialogError>,
    /// What a read of it answers instead of reading.
    pub(crate) read_error: Option<DialogError>,
    /// Whether its provider offers a persistable permission, and the
    /// application holds it once kept.
    pub(crate) persisted: bool,
    /// The URI a kept document answers, when not the stand-in's own.
    pub(crate) uri: Option<String>,
}

impl Document {
    /// A document named `name` of `mime_type` holding `contents`, its size
    /// declared truthfully.
    pub(crate) fn new(name: &str, mime_type: &str, contents: &[u8]) -> Self {
        Self {
            described: Described {
                name: Some(name.to_owned()),
                mime_type: Some(mime_type.to_owned()),
                size: Some(u64::try_from(contents.len()).expect("a test's document is small")),
            },
            contents: contents.to_vec(),
            write_error: None,
            read_error: None,
            persisted: false,
            uri: None,
        }
    }
}

/// What a worker did with a stand-in answer's documents, and what the owner
/// did to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// It asked the provider about document `0`.
    Described(usize),
    /// It read at most `1` bytes of document `0`.
    Read(usize, u64),
    /// It wrote `1` to document `0`.
    Wrote(usize, Vec<u8>),
    /// It deleted document `0`.
    Discarded(usize),
    /// It persisted the read permission of document `0`.
    Kept(usize),
    /// It released the persisted read permission of document `0`.
    Released(usize),
    /// Its read of document `0` stopped, nobody waiting for it.
    Stopped(usize),
    /// The owner interrupted it.
    Interrupted,
}

/// The steps a stand-in answer's documents went through, in order.
#[derive(Clone, Default)]
pub(crate) struct Steps(Arc<CrossThreadMutex<Vec<Step>>>);

impl Steps {
    /// Record `step`.
    pub(crate) fn push(&self, step: Step) {
        self.0.lock().push(step);
    }

    /// The steps so far.
    pub(crate) fn taken(&self) -> Vec<Step> {
        self.0.lock().clone()
    }
}

/// The documents of one stand-in answer, as a worker reaches them.
pub(crate) struct DocumentsStandIn {
    documents: Vec<Document>,
    steps: Steps,
    /// When set, a read waits here until the test lets it go on.
    reads: Option<Receiver<()>>,
}

impl DocumentsStandIn {
    /// `documents`, whose worker's steps are recorded in `steps`.
    pub(crate) fn new(documents: Vec<Document>, steps: &Steps) -> Self {
        Self {
            documents,
            steps: steps.clone(),
            reads: None,
        }
    }

    /// The same documents, each read held until the returned sender sends,
    /// or drops.
    pub(crate) fn holding_reads(mut self) -> (Self, Sender<()>) {
        let (release, reads) = channel();
        self.reads = Some(reads);
        (self, release)
    }
}

impl PickedDocuments for DocumentsStandIn {
    fn len(&self) -> usize {
        self.documents.len()
    }

    fn describe(&mut self, index: usize) -> Described {
        self.steps.push(Step::Described(index));
        self.documents[index].described.clone()
    }

    fn read(&mut self, index: usize, at_most: u64, let_go: &LetGo) -> Result<Vec<u8>, DialogError> {
        self.steps.push(Step::Read(index, at_most));
        if let Some(reads) = &self.reads {
            // A dropped sender lets the read go on as well.
            let _ = reads.recv();
        }
        if let Some(error) = self.documents[index].read_error {
            return Err(error);
        }
        let read = read_bounded(self.documents[index].contents.as_slice(), at_most, let_go);
        if read == Err(DialogError::WindowClosed) {
            self.steps.push(Step::Stopped(index));
        }
        read
    }

    fn keep(&mut self, index: usize) -> Option<String> {
        let document = &self.documents[index];
        document.persisted.then(|| {
            self.steps.push(Step::Kept(index));
            document
                .uri
                .clone()
                .unwrap_or_else(|| format!("content://stand-in/document/{index}"))
        })
    }

    fn release(&mut self, index: usize) {
        self.steps.push(Step::Released(index));
    }

    fn is_kept(&mut self, index: usize) -> bool {
        self.documents[index].persisted
    }

    fn write(&mut self, index: usize, contents: &[u8]) -> Result<(), DialogError> {
        if let Some(error) = self.documents[index].write_error {
            return Err(error);
        }
        self.steps.push(Step::Wrote(index, contents.to_vec()));
        contents.clone_into(&mut self.documents[index].contents);
        Ok(())
    }

    fn discard(&mut self, index: usize) {
        self.steps.push(Step::Discarded(index));
    }
}

/// A picker whose answers the test writes: the types it maps extensions to,
/// the `Intent`s it filled, and the documents its next answer names.
#[derive(Default)]
pub(crate) struct PickerStandIn {
    /// The extension to MIME type pairs it knows.
    pub(crate) types: Vec<(&'static str, &'static str)>,
    /// The `Intent`s it was asked to fill, in order.
    pub(crate) filled: RefCell<Vec<PickerIntent>>,
    /// What its next answer names; `None` answers more than it reads.
    pub(crate) answer: RefCell<Option<Vec<Document>>>,
    /// What happened to its answers' documents.
    pub(crate) steps: Steps,
    /// The gate of the next answer's reads, when the test holds them.
    hold_reads: RefCell<Option<Receiver<()>>>,
}

impl PickerStandIn {
    /// A picker that maps `types`.
    pub(crate) fn mapping(types: &[(&'static str, &'static str)]) -> Self {
        Self {
            types: types.to_vec(),
            ..Self::default()
        }
    }

    /// The next answer names `documents`.
    pub(crate) fn will_answer(&self, documents: Vec<Document>) {
        self.answer.replace(Some(documents));
    }

    /// Hold the reads of the next answer's documents until the returned
    /// sender sends, or drops.
    pub(crate) fn hold_reads(&self) -> Sender<()> {
        let (release, reads) = channel();
        self.hold_reads.replace(Some(reads));
        release
    }
}

impl DocumentPicker for PickerStandIn {
    type Documents = DocumentsStandIn;

    fn mime_type_of(&self, extension: &str) -> Option<String> {
        self.types
            .iter()
            .find(|(known, _)| *known == extension)
            .map(|(_, mime_type)| (*mime_type).to_owned())
    }

    fn fill(&self, _frame: IntentFrame, intent: &PickerIntent) -> bool {
        self.filled.borrow_mut().push(intent.clone());
        true
    }

    fn picked(
        &self,
        _frame: JniFrame,
        max: usize,
    ) -> Result<(DocumentsStandIn, Interrupt), DialogError> {
        let documents = self
            .answer
            .take()
            .filter(|documents| documents.len() <= max)
            .ok_or(DialogError::Failed(
                flui_platform::SystemFailure::MalformedAnswer,
            ))?;
        let steps = self.steps.clone();
        let mut documents = DocumentsStandIn::new(documents, &self.steps);
        documents.reads = self.hold_reads.take();
        Ok((documents, Box::new(move || steps.push(Step::Interrupted))))
    }
}
