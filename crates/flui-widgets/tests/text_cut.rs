//! [`TextCut`] mounted as an application mounts it: what is built from it shows while a text given
//! it is cut, and a frame that changes nothing of that builds nothing.

use std::cell::RefCell;
use std::rc::Rc;

use flui_painting::typography::{TextOverflow, TextSpan};
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_testing::scenario::matcher::{exists, gone};
use flui_testing::scenario::{Tester, find};
use flui_testing::widgets::SharedSignal;
use flui_view::prelude::*;
use flui_view::{BoxedView, ViewExt};
use flui_widgets::{Column, Padding, SizedBox, Text, TextCut};

const LONG: &str = "A review with much more to say than its one line has room for";

/// The texts of a page, given its two handles.
type Texts = Rc<dyn Fn(&TextCut, &TextCut) -> Vec<BoxedView>>;

/// A page of texts that says "more" while its first handle is cut, and keeps what each of its
/// builds read of both.
#[derive(Clone, StatefulView)]
#[view(always_rebuild)]
struct Page {
    texts: SharedSignal<Texts>,
    read: Rc<RefCell<Vec<[bool; 2]>>>,
}

struct PageState {
    texts: Signal<Texts>,
    first: TextCut,
    second: TextCut,
}

impl StatefulView for Page {
    type State = PageState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        PageState {
            texts: self.texts.bind(ctx),
            first: TextCut::new(ctx),
            second: TextCut::new(ctx),
        }
    }
}

impl ViewState<Page> for PageState {
    fn build(&self, view: &Page, ctx: &dyn BuildContext) -> impl IntoView {
        let read = [self.first.is_cut(ctx), self.second.is_cut(ctx)];
        view.read.borrow_mut().push(read);
        let mut column = self.texts.get(ctx)(&self.first, &self.second);
        if read[0] {
            column.push(Text::new("more").boxed());
        }
        Column::new(column)
    }
}

fn texts(texts: impl Fn(&TextCut, &TextCut) -> Vec<BoxedView> + 'static) -> Texts {
    Rc::new(texts)
}

/// A window with a [`Page`] of `first`, what sets its texts, and what its builds read.
struct Mounted {
    t: Tester,
    texts: SharedSignal<Texts>,
    read: Rc<RefCell<Vec<[bool; 2]>>>,
}

impl Mounted {
    fn new(first: Texts) -> Self {
        let (texts, read) = (SharedSignal::new(first), Rc::default());
        let page = Page {
            texts: texts.clone(),
            read: Rc::clone(&read),
        };
        let mut t = Tester::mount(page);
        t.settle();
        Self { t, texts, read }
    }

    /// Shows `next`, and answers what each build since read.
    fn show(&mut self, next: Texts) -> Vec<[bool; 2]> {
        self.read.borrow_mut().clear();
        self.texts.set(next);
        self.t.settle();
        self.read.take()
    }
}

/// `text` in a box 120 px wide.
fn narrow(text: impl IntoView) -> BoxedView {
    SizedBox::width(120.0).child(text).boxed()
}

fn one_line(text: &str) -> Text {
    Text::new(text.to_owned())
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis)
}

/// A button under a text stands while the text is cut: from the frame after the first, until the
/// text is given room, and not beside a text that never was. Each change builds the page once more.
#[test]
fn what_is_built_from_a_cut_text_stands_while_it_is_cut() {
    let of = |text: &'static str, lines| {
        texts(move |cut, _| vec![narrow(one_line(text).max_lines(lines).report_cut(cut))])
    };
    let mut page = Mounted::new(of(LONG, 1));
    page.t.expect(&find::text("more"), exists());
    assert_eq!(page.read.take(), [[false, false], [true, false]]);
    page.t.pump();
    assert!(
        page.read.borrow().is_empty(),
        "a frame that changes nothing"
    );

    assert_eq!(page.show(of(LONG, 0)), [[true, false], [false, false]]);
    page.t.expect(&find::text("more"), gone());
    assert_eq!(page.show(of("Short", 1)), [[false, false]]);
    assert_eq!(page.show(of(LONG, 1)), [[false, false], [true, false]]);
    page.t.finish();
}

/// A text whose links open reports as any other.
#[test]
fn a_text_with_links_says_that_it_is_cut() {
    let mut page = Mounted::new(texts(|cut, _| {
        let spans =
            TextSpan::new(LONG).with_child(TextSpan::new(" terms").with_link("app://terms"));
        let text = Text::rich(spans).max_lines(1).report_cut(cut);
        vec![narrow(text.on_link(|_ctx, _link| {}))]
    }));
    page.t.expect(&find::text("more"), exists());
    page.t.expect_finding(
        flui_protocol::audit::AuditRule::TextCut,
        "the line limit drops lines and no ellipsis says so",
    );
    page.t.finish();
}

/// Of the texts given one handle any that is cut makes the answer, and one that goes, or is given
/// another handle, no longer counts.
#[test]
fn a_handle_answers_for_the_texts_that_hold_it_now() {
    let cut_text = |cut: &TextCut| narrow(one_line(LONG).report_cut(cut));
    let short = |cut: &TextCut| narrow(one_line("Short").report_cut(cut));
    let mut page = Mounted::new(texts(move |first, _| vec![short(first), cut_text(first)]));
    assert_eq!(page.read.take().last(), Some(&[true, false]));

    let one = page.show(texts(move |first, _| {
        vec![cut_text(first), cut_text(first)]
    }));
    assert_eq!(one, [[true, false]], "two for one");
    let gone = page.show(texts(move |first, _| vec![cut_text(first)]));
    assert_eq!(gone, [[true, false]], "one of the two is left");
    let other = page.show(texts(move |_, second| vec![cut_text(second)]));
    assert_eq!(other, [[true, false], [false, true]], "another handle");
    let none = page.show(texts(move |_, _| vec![narrow(one_line(LONG))]));
    assert_eq!(none, [[false, true], [false, false]], "no handle");
    let _ = page.show(texts(move |first, _| vec![cut_text(first)]));
    let empty = page.show(texts(|_, _| Vec::new()));
    assert_eq!(empty, [[true, false], [false, false]], "no text");
    page.t.finish();
}

/// A cut text that another replaces in one frame leaves the answer as it was, in every build.
#[test]
fn a_replaced_text_leaves_no_build_with_another_answer() {
    let mut page = Mounted::new(texts(|cut, _| vec![narrow(one_line(LONG).report_cut(cut))]));
    assert_eq!(page.read.take().last(), Some(&[true, false]));
    // A box of another type under the column mounts a text of its own.
    let replaced = page.show(texts(|cut, _| {
        vec![
            Padding::all(0.0)
                .child(narrow(one_line(LONG).report_cut(cut)))
                .boxed(),
        ]
    }));
    assert_eq!(replaced, [[true, false]]);
    page.t.finish();
}

/// A text in another window than the one that reads its cut asks for the frame of the reader, which
/// has nothing else to draw.
#[test]
fn a_text_in_another_window_reports_its_cut() {
    let read = Rc::default();
    let given = Rc::new(RefCell::new(None));
    let texts = {
        let given = Rc::clone(&given);
        texts(move |cut, _| {
            *given.borrow_mut() = Some(cut.clone());
            Vec::new()
        })
    };
    let page = Page {
        texts: SharedSignal::new(texts),
        read: Rc::clone(&read),
    };
    let frame = std::time::Duration::from_millis(16);
    let mut host = HeadlessHost::new(HeadlessWindow::new(400, 400));
    let other = host.open_window(HeadlessWindow::new(100, 100));
    host.attach(&page).expect("a fresh window");
    for _ in 0..4 {
        let _ = host.pump(frame);
    }
    let cut = given.borrow_mut().take().expect("the page is built");
    host.attach_to(other, &Text::new(LONG).max_lines(1).report_cut(&cut))
        .expect("a fresh window");
    for _ in 0..4 {
        let _ = host.pump(frame);
    }
    let read = read.borrow();
    assert_eq!(*read, [[false, false], [true, false]]);
}
