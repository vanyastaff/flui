//! A frame whose text sizes are answered before its delivery ends is drawn in that delivery.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::{PresentationAddress, TextSize};
use flui_painting::{TextSizing, TextSizingAdmission, typography::TextStyle};
use flui_runtime::owner::{OwnerHost, TextSizingFrontier};
use flui_runtime::testing::ScriptedHost;
use flui_runtime::ui_runtime::TextSizingSettlement;
use flui_view::prelude::*;

use crate::owner_publication::runtime_with_wake;

/// What the host does with a frontier it is asked about.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Answer {
    /// Admits the sizes and settles before it returns.
    AtOnce,
    /// Keeps the frontier for [`Host::answer_kept`].
    Later,
    /// As [`Self::AtOnce`], and a newer frame of the window waits behind the answer.
    BeforeNewerFrame,
    /// Says it answered, and admitted nothing.
    Empty,
}

/// A host that serves the sizes a runtime's text asks for, as [`Answer`] says.
struct Host {
    script: ScriptedHost,
    sizes: Rc<Sizes>,
    wakes: Arc<AtomicUsize>,
}

struct Sizes {
    admission: RefCell<TextSizingAdmission>,
    answer: Cell<Answer>,
    kept: RefCell<Option<TextSizingFrontier>>,
    newer: RefCell<Option<flui_runtime::owner::FrameDispatcher>>,
    asked: Cell<usize>,
    scenes: Cell<usize>,
}

struct Sink<'a>(&'a Cell<usize>);

impl flui_runtime::sink::FrameSink for Sink<'_> {
    fn surface_size(&mut self) -> (u32, u32) {
        (400, 400)
    }
    fn submit(
        &mut self,
        _: flui_foundation::FrameEpoch,
        _: flui_layer::ScenePublication,
    ) -> flui_runtime::sink::SubmitVerdict {
        self.0.set(self.0.get() + 1);
        flui_runtime::sink::SubmitVerdict::Presented
    }
}

impl Sizes {
    fn admit(&self, frontier: &TextSizingFrontier) {
        let answers = frontier.requests().iter().map(|request| {
            let size = TextSize::try_new(request.size.value() * 1.5).expect("a finite size");
            (*request, size)
        });
        self.admission
            .borrow_mut()
            .admit(answers)
            .expect("the host admits into its own source");
    }

    fn answer(
        &self,
        host: &ScriptedHost,
        frontier: TextSizingFrontier,
    ) -> Option<TextSizingFrontier> {
        self.asked.set(self.asked.get() + 1);
        assert_eq!(self.scenes.get(), 0, "no scene is drawn with sizes missing");
        match self.answer.get() {
            Answer::AtOnce => {
                self.admit(&frontier);
                settle(host, frontier);
            }
            Answer::BeforeNewerFrame => {
                self.admit(&frontier);
                settle(host, frontier);
                if self.asked.get() == 2 {
                    let newer = self.newer.take().expect("the frame dispatcher");
                    newer.deliver(crate::VSYNC, host).expect("queued");
                }
            }
            Answer::Later => {
                self.kept.replace(Some(frontier));
            }
            Answer::Empty => settle(host, frontier),
        }
        None
    }
}

fn settle(host: &ScriptedHost, frontier: TextSizingFrontier) {
    frontier
        .settle(TextSizingSettlement::Ready, host)
        .expect("the owner takes the answer");
}

impl Host {
    fn frames(&self) -> usize {
        self.script.frames().len()
    }

    fn answer_kept(&self) {
        let frontier = self.sizes.kept.take().expect("a frontier was kept");
        self.sizes.admit(&frontier);
        settle(&self.script, frontier);
    }
}

/// A text, and one a layout builder makes once the first is measured: two rounds of sizes.
#[derive(Clone, StatelessView)]
struct TwoRounds;

impl StatelessView for TwoRounds {
    fn build(&self, _: &dyn BuildContext) -> impl IntoView {
        let text = |text, size| {
            flui_widgets::Text::new(text).style(TextStyle::default().with_font_size(size))
        };
        flui_widgets::Column::new(vec![
            text("first round", 18.5).boxed(),
            flui_widgets::LayoutBuilder::new(move |_, _| text("second round", 27.5)).boxed(),
        ])
    }
}

/// A runtime showing [`TwoRounds`] over a source `answer` serves, before its first frame.
fn host(answer: Answer) -> (OwnerHost, PresentationAddress, Host) {
    let wakes = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&wakes);
    let runtime = runtime_with_wake(Arc::new(move || {
        counted.fetch_add(1, Ordering::SeqCst);
    }));
    runtime.attach_root_widget(&TwoRounds).expect("mount");
    let owner = OwnerHost::new();
    let address = owner
        .publication(owner.prepare_runtime(runtime))
        .expect("publish the runtime")
        .commit();
    let (_, admission) = TextSizing::captured();
    let source = admission.source();
    let sizes = Rc::new(Sizes {
        admission: RefCell::new(admission),
        answer: Cell::new(answer),
        kept: RefCell::new(None),
        newer: RefCell::new(owner.frame_dispatcher(address).ok()),
        asked: Cell::new(0),
        scenes: Cell::new(0),
    });
    let (drawing, answering) = (Rc::clone(&sizes), Rc::clone(&sizes));
    let script = ScriptedHost::new()
        .on_frame(move |_, _, runtime| {
            let _ = runtime.pump(
                &mut flui_runtime::pump::SampledClock(web_time::Instant::now()),
                &mut Sink(&drawing.scenes),
            );
        })
        .on_text_sizing(move |host, frontier, _| answering.answer(host, frontier));
    let host = Host {
        script,
        sizes,
        wakes,
    };
    owner
        .presentation_dispatcher(address)
        .expect("the installed presentation")
        .install_captured_text_sizing(source, &host.script)
        .expect("install the source");
    host.wakes.store(0, Ordering::SeqCst);
    (owner, address, host)
}

fn deliver(owner: &OwnerHost, address: PresentationAddress, host: &Host) {
    owner
        .frame_dispatcher(address)
        .expect("the installed presentation")
        .deliver(crate::VSYNC, &host.script)
        .expect("the frame is taken");
}

#[test]
fn sizes_answered_at_once_draw_the_frame_in_its_own_delivery() {
    let (owner, address, host) = host(Answer::AtOnce);
    deliver(&owner, address, &host);
    assert_eq!(
        host.sizes.asked.get(),
        2,
        "the builder's text asks a second time"
    );
    assert_eq!(host.sizes.scenes.get(), 1, "one refresh, one whole frame");
    assert_eq!(host.frames(), 3);
}

#[test]
fn sizes_answered_after_the_delivery_ask_the_window_for_the_frame() {
    let (owner, address, host) = host(Answer::Later);
    deliver(&owner, address, &host);
    assert_eq!((host.frames(), host.sizes.scenes.get()), (1, 0));
    host.wakes.store(0, Ordering::SeqCst);
    host.answer_kept();
    assert_eq!(host.frames(), 1, "no frame outside a refresh");
    assert!(host.wakes.load(Ordering::SeqCst) > 0, "the window is asked");
    host.sizes.answer.set(Answer::AtOnce);
    deliver(&owner, address, &host);
    assert_eq!(host.sizes.scenes.get(), 1);
}

#[test]
fn a_source_that_answers_nothing_is_not_asked_without_end() {
    let (owner, address, host) = host(Answer::Empty);
    deliver(&owner, address, &host);
    assert_eq!(host.sizes.scenes.get(), 0);
    assert_eq!(host.frames(), 9, "the frame and eight runs more");
    assert!(
        host.wakes.load(Ordering::SeqCst) > 0,
        "the next try is left to the window's next refresh"
    );
    host.sizes.answer.set(Answer::AtOnce);
    deliver(&owner, address, &host);
    assert_eq!(
        host.sizes.scenes.get(),
        1,
        "an answer still heals the frame"
    );
}

/// The newer frame draws what the answer made ready, so the one held for it has nothing left to do.
#[test]
fn a_held_frame_does_not_repeat_the_newer_one_that_drew_its_content() {
    let (owner, address, host) = host(Answer::BeforeNewerFrame);
    deliver(&owner, address, &host);
    assert_eq!(host.sizes.scenes.get(), 1);
    assert_eq!(host.frames(), 3, "first, resumed once, and the newer");
}
