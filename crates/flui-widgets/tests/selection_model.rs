//! The texts of a `SelectionArea`, selected by a mouse, by keys and through a controller while the
//! application rewords, reorders, adds and removes them, held to a model: two ends, each a text
//! and a byte of it.
//!
//! After each step the area holds the model's ends and the text between them, its listener heard
//! each change with what made it, and at rest each paragraph highlights its part and no other
//! byte.
//!
//! Where a paragraph has a point, which word a byte is in and which way a line reads are the
//! painter's answers, which its own tests hold; the model says what the area makes of them.
//!
//! Not here: a text in a widget among another's words, a line that wraps, the keys that go a line
//! up or down, touch and its handles.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::{Offset, Rect};
use flui_foundation::testing::goals::{Goal, Goals, cases};
use flui_foundation::{TextDirection, ValueKey};
use flui_objects::RenderParagraph;
use flui_painting::text_boundaries;
use flui_painting::typography::{InlineSpan, TextPosition};
use flui_platform::TargetPlatform;
use flui_protocol::geometry::LogicalPoint;
use flui_semantics::{DocumentPosition, DocumentSelection, SemanticsAnchor};
use flui_testing::scenario::gesture::{Gesture, Keys, Pointer};
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec};
use flui_view::ViewExt;
use flui_view::prelude::*;
use flui_widgets::{
    Column, Directionality, SelectionArea, SelectionChangeCause, SelectionController,
    SelectionInput, Text, WidgetsApp,
};
use proptest::collection::vec;
use proptest::option::weighted;
use proptest::prelude::*;
use proptest::sample::select;

/// What a text can say: words of both directions, characters of several scalars, lines, nothing.
const WORDS: [&str; 9] = [
    "one two",
    "three, four... five",
    "",
    "אחת שתיים",
    "one אחת two",
    "e\u{301}te\u{301} 👨‍👩‍👧 x",
    "first\nsecond line",
    "x",
    "שלום\nabc",
];
const MOST: usize = 5;

type Heard = Rc<RefCell<Vec<(Option<String>, SelectionChangeCause)>>>;

/// One text of the area, which keeps its state wherever it goes.
#[derive(Clone, StatelessView)]
struct Line {
    #[view(key)]
    key: ValueKey<u32>,
    words: &'static str,
}

impl StatelessView for Line {
    fn build(&self, _: &dyn BuildContext) -> impl IntoView {
        Text::new(self.words)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Unit {
    Character,
    Word,
    Text,
}

/// A place the mouse goes to: a text, a line of it and one of the points read along the line.
type Spot = (usize, usize, usize);

#[derive(Clone, Debug)]
enum Step {
    /// The mouse clicks this many times.
    Click(Spot, usize),
    ShiftClick(Spot),
    /// It clicks this many times, holds the last and moves.
    Drag(Spot, usize, Spot),
    Move(Spot),
    Release(Spot),
    Cancel,
    Key(KeyName),
    SelectAll,
    Escape,
    /// The controller selects from a character of a text to one of another.
    Select((usize, usize), (usize, usize)),
    SelectWhole,
    Clear,
    Reword(usize, usize),
    Insert(usize, usize),
    /// A text goes. Two of the others may change places in the same build: then the text of an end
    /// goes.
    Remove(usize, Option<(usize, usize)>),
    /// Every text but one goes.
    Keep(usize),
    Swap(usize, usize),
}

/// What a key asks with Shift.
#[derive(Clone, Copy, Debug, PartialEq)]
enum KeyName {
    /// Left or Right, by character or by word.
    Arrow {
        right: bool,
        word: bool,
    },
    LineEnd {
        right: bool,
    },
    TextEnd {
        forward: bool,
    },
}

fn step() -> impl Strategy<Value = Step> {
    let text = || 0..MOST;
    let words = || 0..WORDS.len();
    let spot = || (0..MOST, 0_usize..2, 0..POINTS);
    let clicks = || prop_oneof![3 => Just(1_usize), 1 => Just(2), 1 => Just(3)];
    let key = prop_oneof![
        6 => (any::<bool>(), any::<bool>()).prop_map(|(right, word)| KeyName::Arrow { right, word }),
        2 => any::<bool>().prop_map(|right| KeyName::LineEnd { right }),
        1 => any::<bool>().prop_map(|forward| KeyName::TextEnd { forward }),
    ];
    prop_oneof![
        2 => (spot(), clicks()).prop_map(|(at, count)| Step::Click(at, count)),
        1 => spot().prop_map(Step::ShiftClick),
        5 => (spot(), clicks(), spot()).prop_map(|(at, count, to)| Step::Drag(at, count, to)),
        5 => spot().prop_map(Step::Move),
        3 => spot().prop_map(Step::Release),
        1 => Just(Step::Cancel),
        10 => key.prop_map(Step::Key),
        1 => Just(Step::SelectAll),
        1 => Just(Step::Escape),
        3 => ((text(), 0_usize..12), (text(), 0_usize..12))
            .prop_map(|(from, to)| Step::Select(from, to)),
        1 => Just(Step::SelectWhole),
        1 => Just(Step::Clear),
        2 => (text(), words()).prop_map(|(at, words)| Step::Reword(at, words)),
        2 => (text(), words()).prop_map(|(at, words)| Step::Insert(at, words)),
        3 => (text(), weighted(0.4, (text(), text())))
            .prop_map(|(at, swap)| Step::Remove(at, swap)),
        1 => text().prop_map(Step::Keep),
        3 => (text(), text()).prop_map(|(from, to)| Step::Swap(from, to)),
    ]
}

/// The points read along a line: past its start, past its end and some between.
const POINTS: usize = 12;

/// What a paragraph's painter answers.
struct Laid {
    text: String,
    highlighted: Option<Range<usize>>,
    /// Of each line, how far down its middle is, and how far along each point is with the byte
    /// there.
    lines: Vec<(f64, Vec<(f64, usize)>)>,
    /// The word around each byte, and the way its line reads.
    words: Vec<Range<usize>>,
    reads: Vec<TextDirection>,
}

fn read(paragraph: &RenderParagraph) -> Laid {
    let painter = paragraph.painter();
    let text = painter.text().map_or_default(InlineSpan::to_plain_text);
    let width = painter.width();
    let point = |nth: u8| match nth {
        0 => 0.0,
        1 => width,
        _ => (width * (f64::from(nth) - 1.5) / 10.0).round(),
    };
    let lines = painter.line_metrics();
    let lines = lines.iter().map(|line| {
        let middle = line.baseline - line.ascent + line.height / 2.0;
        let points = (0..12).map(|nth| {
            let along = point(nth);
            let at = painter.position_for_offset(Offset::new(along, middle));
            (along, at.offset)
        });
        (middle, points.collect::<Vec<_>>())
    });
    let bytes = 0..=text.len();
    let here = TextPosition::downstream;
    let on_character = |byte: &usize| text.is_char_boundary(*byte);
    let floor = |byte: usize| (0..=byte).rev().find(on_character).unwrap_or(0);
    let word = |byte| {
        let word = painter.word_boundary(here(floor(byte)));
        word.start..word.end
    };
    Laid {
        highlighted: paragraph.selection(),
        lines: lines.collect(),
        words: bytes.clone().map(word).collect(),
        reads: bytes
            .map(|byte| painter.reading_direction(here(floor(byte))))
            .collect(),
        text: text.to_string(),
    }
}

/// An end of the selection: a byte of the text with this name.
type End = (u32, usize);

/// The bytes covered of a text with this name.
type Part = (u32, Range<usize>);

#[derive(Clone, Copy, Debug)]
struct Drag {
    unit: Unit,
    from: End,
    to: End,
}

struct Reached {
    across: Goal,
    backward: Goal,
    words: Goal,
    into_other: Goal,
    end_left: Goal,
    end_left_reordered: Goal,
    both_left: Goal,
    drag_left: Goal,
    split: Goal,
    reordered: Goal,
    apple_end: Goal,
    ends_swapped: Goal,
}

struct Run<'a> {
    tester: Tester,
    controller: SelectionController,
    heard: Heard,
    /// How much of what was heard was read.
    read: usize,
    platform: TargetPlatform,
    direction: TextDirection,
    texts: Vec<(u32, &'static str)>,
    next: u32,
    /// The anchor and the end that moves.
    ends: Option<(End, End)>,
    /// Which way Left and Right go, once a key moved the end.
    sides: Option<TextDirection>,
    focused: bool,
    /// Where the mouse is, while its button is down.
    held: Option<LogicalPoint>,
    drag: Option<Drag>,
    expected: Vec<(Option<String>, SelectionChangeCause)>,
    reached: &'a Reached,
}

const POINTER: SelectionChangeCause = SelectionChangeCause::User(SelectionInput::Pointer);
const KEYBOARD: SelectionChangeCause = SelectionChangeCause::User(SelectionInput::Keyboard);

fn app(
    texts: &[(u32, &'static str)],
    direction: TextDirection,
    controller: &SelectionController,
    heard: &Heard,
) -> WidgetsApp {
    let heard = Rc::clone(heard);
    let line = |&(name, words): &(u32, &'static str)| {
        let key = ValueKey::new(name);
        Line { key, words }.into_view().boxed()
    };
    let texts = Column::new(texts.iter().map(line).collect::<Vec<_>>());
    let area = SelectionArea::new(texts)
        .controller(controller.clone())
        .on_selection_changed(move |_, change| {
            let text = change.selected.as_ref().map(|it| it.text.clone());
            heard.borrow_mut().push((text, change.cause));
        });
    WidgetsApp::new(Directionality::new(direction, area))
}

impl<'a> Run<'a> {
    fn open(
        words: &[usize],
        platform: TargetPlatform,
        direction: TextDirection,
        reached: &'a Reached,
    ) -> Self {
        let texts: Vec<_> = (0..).zip(words.iter().map(|&at| WORDS[at])).collect();
        let (controller, heard) = (SelectionController::new(), Heard::default());
        let window = TestWindow::new(WindowSpec::new(600, 500).platform(platform));
        let mut tester = Tester::mount_in(app(&texts, direction, &controller, &heard), window);
        tester.settle();
        Self {
            tester,
            controller,
            heard,
            read: 0,
            platform,
            direction,
            next: u32::try_from(texts.len()).expect("a few texts"),
            texts,
            ends: None,
            sides: None,
            focused: false,
            held: None,
            drag: None,
            expected: Vec::new(),
            reached,
        }
    }

    fn laid(&mut self) -> Vec<(Rect<f64>, Laid)> {
        let laid = self.tester.frame().read_all::<RenderParagraph, _>(read);
        let laid: Vec<_> = laid
            .into_iter()
            .map(|(at, laid)| (at.rect().expect("a text is placed"), laid))
            .collect();
        let shown: Vec<_> = laid.iter().map(|(_, laid)| laid.text.as_str()).collect();
        let texts: Vec<_> = self.texts.iter().map(|&(_, words)| words).collect();
        assert_eq!(shown, texts, "the texts as laid out");
        laid
    }

    fn rank(&self, name: u32) -> Option<usize> {
        self.texts.iter().position(|&(it, _)| it == name)
    }

    fn words(&self, name: u32) -> &'static str {
        self.texts[self.rank(name).expect("a text of the area")].1
    }

    /// The end where its text has a character's edge now.
    fn snapped(&self, (name, byte): End) -> Option<End> {
        let words = self.texts[self.rank(name)?].1;
        Some((name, text_boundaries::grapheme_floor(words, byte)))
    }

    fn place(&self, (name, byte): End) -> Option<(usize, usize)> {
        Some((self.rank(name)?, byte))
    }

    /// The part of each text between two ends, and whether the second reads first.
    fn parts(&self, (anchor, focus): (End, End)) -> Option<(Vec<Part>, bool)> {
        let (anchor, focus) = (self.place(anchor)?, self.place(focus)?);
        if anchor == focus {
            return None;
        }
        let (from, to) = (anchor.min(focus), anchor.max(focus));
        let part = |rank: usize| {
            let (name, words) = self.texts[rank];
            let start = if rank == from.0 { from.1 } else { 0 };
            let end = if rank == to.0 { to.1 } else { words.len() };
            (name, start..end)
        };
        Some(((from.0..=to.0).map(part).collect(), focus < anchor))
    }

    fn runs_back(&self) -> bool {
        self.ends
            .is_some_and(|(a, b)| self.place(b) < self.place(a))
    }

    /// The parts the selection has now.
    fn covered(&self) -> Vec<Part> {
        let ends = (self.ends).and_then(|(a, b)| Some((self.snapped(a)?, self.snapped(b)?)));
        ends.and_then(|ends| self.parts(ends))
            .map_or_default(|(parts, _)| parts)
    }

    fn selected(&self) -> Option<String> {
        let part = |(name, range): &Part| &self.words(*name)[range.clone()];
        let parts = self.covered();
        let texts: Vec<_> = parts.iter().map(part).collect();
        (!texts.is_empty()).then(|| texts.join("\n"))
    }

    /// The area takes a selection, and says so if it is another one.
    fn commit(
        &mut self,
        ends: Option<(End, End)>,
        cause: SelectionChangeCause,
        sides: Option<TextDirection>,
    ) {
        let ends = ends.map(|(anchor, focus)| {
            let snapped = (self.snapped(anchor)).zip(self.snapped(focus));
            snapped.expect("the ends are in texts of the area")
        });
        self.sides = sides;
        if self.ends == ends {
            return;
        }
        self.ends = ends;
        if let Some((parts, backward)) = ends.and_then(|ends| self.parts(ends)) {
            self.reached.across.reach_if(parts.len() > 2);
            self.reached.backward.reach_if(backward);
        }
        self.expected.push((self.selected(), cause));
    }

    /// Where a spot is in the window, and the byte the painter has there.
    fn find(&mut self, (text, line, point): Spot) -> Option<(LogicalPoint, End, Range<usize>)> {
        if self.texts.is_empty() {
            return None;
        }
        let rank = text % self.texts.len();
        let laid = self.laid();
        let (rect, laid) = &laid[rank];
        let (down, points) = &laid.lines[line % laid.lines.len()];
        let (along, byte) = points[point];
        // The first two points are off the text, beside it.
        let off = [-3.0, 3.0].get(point).copied().unwrap_or(0.0);
        let at = LogicalPoint::new(rect.left() + along + off, rect.top() + down);
        let word = laid.words[byte].clone();
        Some((at, (self.texts[rank].0, byte), word))
    }

    /// The unit around an end.
    fn unit(&self, unit: Unit, at: End, word: &Range<usize>) -> (End, End) {
        let (name, _) = at;
        match unit {
            Unit::Character => (at, at),
            Unit::Word => ((name, word.start), (name, word.end)),
            Unit::Text => ((name, 0), (name, self.words(name).len())),
        }
    }

    /// Clicks up to `count`, the last of them held if it is to be; what the last one selects by.
    fn clicks(&mut self, at: LogicalPoint, count: usize, hold: bool) {
        let mouse = HeldPointer::mouse();
        for nth in 1..=count {
            mouse.press(&mut self.tester, at);
            if nth < count || !hold {
                mouse.release(&mut self.tester);
                self.tester.pump_for(Duration::from_millis(40));
            }
        }
    }

    /// What the `nth` click at an end selects.
    fn clicked(&mut self, nth: usize, at: End, word: &Range<usize>) {
        self.focused = true;
        let ends = (nth > 1).then(|| self.unit(unit_of(nth), at, word));
        self.commit(ends, POINTER, None);
    }

    /// The drag goes to an end.
    fn dragged(&mut self, at: End, word: &Range<usize>) {
        self.focused = true;
        let Some(drag) = self.drag else {
            return;
        };
        let (start, end) = self.unit(drag.unit, at, word);
        self.reached.words.reach_if(drag.unit == Unit::Word);
        let ends = if self.place(start) < self.place(drag.from) {
            (drag.to, start)
        } else {
            (drag.from, end)
        };
        self.commit(Some(ends), POINTER, None);
    }

    fn drag(&mut self, from: Spot, count: usize, to: Spot) {
        if self.held.is_some() {
            return;
        }
        let Some((pressed, at, word)) = self.find(from) else {
            return;
        };
        let (moved, there, other) = self.find(to).expect("there are texts");
        // Closer, and the press may still be a click.
        if (pressed.x - moved.x).abs() + (pressed.y - moved.y).abs() < 6.0 {
            return;
        }
        self.clicks(pressed, count, true);
        HeldPointer::mouse().move_to(&mut self.tester, moved);
        for nth in 1..count {
            self.clicked(nth, at, &word);
        }
        self.held = Some(moved);
        let unit = unit_of(count);
        let (from, to) = self.unit(unit, at, &word);
        self.drag = Some(Drag { unit, from, to });
        self.commit(Some((from, to)), POINTER, None);
        self.dragged(there, &other);
    }

    fn move_to(&mut self, to: Spot, release: bool) {
        if self.held.is_none() {
            return;
        }
        let mouse = HeldPointer::mouse();
        if let Some((moved, there, word)) = self.find(to) {
            // Where it is already it reports nothing until it is released.
            if self.held.replace(moved) == Some(moved) && !release {
                return;
            }
            mouse.move_to(&mut self.tester, moved);
            self.dragged(there, &word);
        }
        if release {
            mouse.release(&mut self.tester);
            self.let_go();
        }
    }

    /// The mouse is up; the next click counts anew.
    fn let_go(&mut self) {
        self.held = None;
        self.drag = None;
        self.tester.pump_for(Duration::from_millis(700));
    }

    fn shift_click(&mut self, spot: Spot) {
        if self.held.is_some() {
            return;
        }
        let Some((point, at, _)) = self.find(spot) else {
            return;
        };
        let frame = Duration::from_millis(16);
        let mouse = Pointer::mouse(point).hold(frame).down().up();
        let shift = Keys::new().down("Shift").hold(frame * 3).up("Shift");
        self.tester
            .perform(&Gesture::new().pointer(mouse).keys(shift).build());
        self.focused = true;
        let ends = self.ends.map(|(anchor, _)| (anchor, at));
        self.commit(ends, POINTER, None);
        self.let_go();
    }

    fn is_apple(&self) -> bool {
        self.platform == TargetPlatform::MacOS
    }

    fn chord(&self, key: KeyName) -> &'static str {
        match (self.is_apple(), key) {
            (_, KeyName::Arrow { right, word: false }) => {
                ["Shift+ArrowLeft", "Shift+ArrowRight"][usize::from(right)]
            }
            (true, KeyName::Arrow { right, word: true }) => {
                ["Alt+Shift+ArrowLeft", "Alt+Shift+ArrowRight"][usize::from(right)]
            }
            (false, KeyName::Arrow { right, word: true }) => {
                ["Control+Shift+ArrowLeft", "Control+Shift+ArrowRight"][usize::from(right)]
            }
            (true, KeyName::LineEnd { right }) => {
                ["Meta+Shift+ArrowLeft", "Meta+Shift+ArrowRight"][usize::from(right)]
            }
            (false, KeyName::LineEnd { right }) => ["Shift+Home", "Shift+End"][usize::from(right)],
            (true, KeyName::TextEnd { forward }) => {
                ["Meta+Shift+ArrowUp", "Shift+End"][usize::from(forward)]
            }
            (false, KeyName::TextEnd { forward }) => {
                ["Control+Shift+Home", "Control+Shift+End"][usize::from(forward)]
            }
        }
    }

    /// The end a character or a word on from `at`, into the next text at the end of one.
    fn along(&self, at: End, word: bool, forward: bool) -> Option<End> {
        let (rank, byte) = self.place(at)?;
        let words = self.texts[rank].1;
        if forward && byte == words.len() {
            return Some((self.texts.get(rank + 1)?.0, 0));
        }
        if !forward && byte == 0 {
            let (name, words) = self.texts[rank.checked_sub(1)?];
            return Some((name, words.len()));
        }
        let go = match (word, forward, self.is_apple()) {
            (false, true, _) => text_boundaries::next_grapheme_boundary,
            (false, false, _) => text_boundaries::previous_grapheme_boundary,
            (true, true, false) => text_boundaries::next_word_start,
            (true, false, false) => text_boundaries::previous_word_start,
            (true, true, true) => text_boundaries::next_lettered_word_end,
            (true, false, true) => text_boundaries::previous_lettered_word_start,
        };
        Some((at.0, go(words, byte)))
    }

    fn key(&mut self, key: KeyName) {
        let chord = self.chord(key);
        let laid = self.laid();
        self.tester.press_keys(&[chord]);
        let Some((anchor, focus)) = self.ends.filter(|_| self.focused) else {
            return;
        };
        let read = |(rank, byte): (usize, usize)| {
            let reads = &laid[rank].1.reads;
            reads[byte.min(reads.len() - 1)]
        };
        let sides = (self.sides).unwrap_or_else(|| read(self.place(anchor).expect("in a text")));
        let on = |right: bool| right == (sides == TextDirection::Ltr);
        // A key that goes to an end keeps all that is selected on Apple's: the end on its side goes.
        let (kept, moving) = match key {
            KeyName::LineEnd { right } if self.is_apple() => self.toward(anchor, focus, on(right)),
            KeyName::TextEnd { forward } if self.is_apple() => self.toward(anchor, focus, forward),
            _ => (anchor, focus),
        };
        let moving = self.snapped(moving).expect("it is in a text");
        let words = self.words(moving.0);
        let to = match key {
            KeyName::Arrow { right, word } => self.along(moving, word, on(right)),
            KeyName::LineEnd { right } => {
                // Home and End go along the text.
                let forward = if self.is_apple() { on(right) } else { right };
                let byte = moving.1;
                Some((
                    moving.0,
                    if forward {
                        words[byte..].find('\n').map_or(words.len(), |at| byte + at)
                    } else {
                        words[..byte].rfind('\n').map_or(0, |at| at + 1)
                    },
                ))
            }
            KeyName::TextEnd { forward: false } => Some((self.texts[0].0, 0)),
            KeyName::TextEnd { forward: true } => (self.texts.last()).map(|&(it, w)| (it, w.len())),
        };
        let Some(to) = to else {
            return;
        };
        self.reached.into_other.reach_if(to.0 != moving.0);
        let other = self.snapped(focus) != Some(moving);
        self.reached.apple_end.reach_if(other);
        if other && to == moving {
            return;
        }
        self.commit(Some((kept, to)), KEYBOARD, Some(sides));
    }

    /// The end that stays and the one that goes for a key to the end or the start.
    fn toward(&self, anchor: End, focus: End, forward: bool) -> (End, End) {
        if (self.place(anchor) <= self.place(focus)) == forward {
            (anchor, focus)
        } else {
            (focus, anchor)
        }
    }

    fn whole(&self) -> Option<(End, End)> {
        let (&(first, _), &(last, words)) = (self.texts.first()?, self.texts.last()?);
        Some(((first, 0), (last, words.len())))
    }

    /// The names of the texts by the area's own.
    fn anchors(&self) -> Vec<SemanticsAnchor> {
        let anchors = self.controller.texts();
        assert_eq!(anchors.len(), self.texts.len(), "the texts of the area");
        anchors
    }

    fn select(&mut self, from: (usize, usize), to: (usize, usize)) {
        if self.texts.is_empty() {
            return;
        }
        let end = |(text, character): (usize, usize)| {
            let rank = text % self.texts.len();
            let (name, words) = self.texts[rank];
            let edges: Vec<_> = (text_boundaries::graphemes(words).map(|it| it.start))
                .chain([words.len()])
                .collect();
            (rank, (name, edges[character % edges.len()]))
        };
        let ((from, anchor), (to, focus)) = (end(from), end(to));
        let anchors = self.anchors();
        let at = |rank: usize, byte| DocumentPosition::new(anchors[rank].clone(), byte);
        let selection = DocumentSelection::new(at(from, anchor.1), at(to, focus.1));
        self.controller.select(selection).expect("it is there");
        self.commit(
            Some((anchor, focus)),
            SelectionChangeCause::Programmatic,
            None,
        );
    }

    /// The application shows other texts.
    fn show(&mut self, texts: Vec<(u32, &'static str)>) {
        let highlighted = self.covered();
        let (ends, runs_back) = (self.ends, self.runs_back());
        self.texts = texts;
        let area = app(&self.texts, self.direction, &self.controller, &self.heard);
        self.tester.replace_root(area);
        let split = |end| self.snapped(end).is_some_and(|snapped| snapped.1 < end.1);
        let inside = ends.is_some_and(|(a, b)| split(a) || split(b));
        self.reached.split.reach_if(inside);
        let is_here = |(name, _): End| self.rank(name).is_some();
        let Some((anchor, focus)) = ends.filter(|&(a, b)| !is_here(a) || !is_here(b)) else {
            // A drag whose first text is gone goes on from the end that stays.
            if self.drag.is_some_and(|drag| !is_here(drag.from)) {
                self.reached.drag_left.reach();
                self.rebase_drag();
            }
            return;
        };
        let (anchor_here, focus_here) = (is_here(anchor), is_here(focus));
        // The ends that left go to the edges of what is still selected.
        let mut left: Vec<_> = highlighted
            .iter()
            .filter(|(name, part)| !part.is_empty() && self.rank(*name).is_some())
            .collect();
        let changed_places = !left.is_sorted_by_key(|(name, _)| self.rank(*name));
        left.sort_by_key(|(name, _)| self.rank(*name));
        let edges = left.first().zip(left.last());
        let ends = edges.map(|((first, start), (last, end))| {
            let (first, last) = ((*first, start.start), (*last, end.end));
            if anchor_here {
                (anchor, if runs_back { first } else { last })
            } else if focus_here {
                (if runs_back { last } else { first }, focus)
            } else if runs_back {
                (last, first)
            } else {
                (first, last)
            }
        });
        // The end that stays can stand past all of it now, which leaves nothing on its side.
        let ends = ends.filter(|&(anchor, focus)| {
            let (anchor, focus) = (self.place(anchor), self.place(focus));
            if runs_back {
                focus < anchor
            } else {
                anchor < focus
            }
        });
        self.reached.end_left.reach_if(anchor_here || focus_here);
        self.reached
            .end_left_reordered
            .reach_if(changed_places && anchor_here != focus_here);
        self.reached
            .both_left
            .reach_if(ends.is_some() && !anchor_here && !focus_here);
        self.commit(ends, SelectionChangeCause::TextRemoved, None);
        if self
            .drag
            .is_some_and(|drag| self.rank(drag.from.0).is_none())
        {
            self.reached.drag_left.reach();
            self.rebase_drag();
        }
    }

    fn rebase_drag(&mut self) {
        self.drag = self.ends.map(|(anchor, _)| Drag {
            unit: Unit::Character,
            from: anchor,
            to: anchor,
        });
    }

    fn follow(&mut self, step: &Step) {
        let mut texts = self.texts.clone();
        match *step {
            Step::Click(spot, count) => {
                if self.held.is_some() {
                    return;
                }
                if let Some((point, at, word)) = self.find(spot) {
                    self.clicks(point, count, false);
                    for nth in 1..=count {
                        self.clicked(nth, at, &word);
                    }
                    self.let_go();
                }
            }
            Step::ShiftClick(spot) => self.shift_click(spot),
            Step::Drag(from, count, to) => self.drag(from, count, to),
            Step::Move(to) => self.move_to(to, false),
            Step::Release(to) => self.move_to(to, true),
            Step::Cancel => {
                if self.held.is_some() {
                    HeldPointer::mouse().cancel(&mut self.tester);
                    self.let_go();
                }
            }
            Step::Key(key) => self.key(key),
            Step::SelectAll => {
                let chord = if self.is_apple() {
                    "Meta+a"
                } else {
                    "Control+a"
                };
                self.tester.press_keys(&[chord]);
                if let Some(whole) = self.whole().filter(|_| self.focused) {
                    self.commit(Some(whole), KEYBOARD, None);
                }
            }
            Step::Escape => {
                self.tester.press_keys(&["Escape"]);
                if self.focused && self.ends.is_some() {
                    self.commit(None, KEYBOARD, None);
                }
            }
            Step::Select(from, to) => self.select(from, to),
            Step::SelectWhole => {
                self.controller.select_all().expect("it is attached");
                if let Some(whole) = self.whole() {
                    self.commit(Some(whole), SelectionChangeCause::Programmatic, None);
                }
            }
            Step::Clear => {
                self.controller.clear().expect("it is attached");
                self.commit(None, SelectionChangeCause::Programmatic, None);
            }
            Step::Reword(at, words) => {
                if let Some(text) = texts.get_mut(at) {
                    text.1 = WORDS[words];
                    self.show(texts);
                }
            }
            Step::Insert(at, words) => {
                if texts.len() < MOST {
                    texts.insert(at.min(texts.len()), (self.next, WORDS[words]));
                    self.next += 1;
                    self.show(texts);
                }
            }
            Step::Remove(at, swap) => {
                // With two that change places, one that holds an end goes and two of the others
                // that are selected swap, where there are any.
                let end = self.ends.filter(|_| swap.is_some());
                let end = end.map(|(anchor, focus)| if at % 2 == 0 { anchor } else { focus });
                let at = end.and_then(|(name, _)| self.rank(name)).unwrap_or(at);
                if at < texts.len() {
                    let (gone, _) = texts.remove(at);
                    if let Some((from, to)) = swap {
                        let covered = self.covered().into_iter();
                        let selected: Vec<usize> = covered
                            .filter(|(name, part)| *name != gone && !part.is_empty())
                            .filter_map(|(name, _)| texts.iter().position(|it| it.0 == name))
                            .collect();
                        if let &[first, .., last] = &*selected {
                            let from = selected[from % selected.len()];
                            texts.swap(from, if from == last { first } else { last });
                        } else if from.max(to) < texts.len() {
                            texts.swap(from, to);
                        }
                    }
                    self.show(texts);
                }
            }
            Step::Keep(at) => {
                // One between the ends, where there is one.
                let covered = self.covered();
                let between = covered.get(1..covered.len().saturating_sub(1));
                let name = between.and_then(|it| Some(it.get(at % it.len().max(1))?.0));
                let kept = name.and_then(|name| self.rank(name)).unwrap_or(at);
                if let Some(&kept) = texts.get(kept) {
                    self.show(vec![kept]);
                }
            }
            Step::Swap(from, to) => {
                if from.max(to) < texts.len() && from != to {
                    texts.swap(from, to);
                    let across = self.covered().len() > 1;
                    self.reached.reordered.reach_if(across);
                    let backward = self.runs_back();
                    self.show(texts);
                    self.reached
                        .ends_swapped
                        .reach_if(backward != self.runs_back());
                }
            }
        }
    }

    fn step(&mut self, step: &Step, rests: bool) {
        self.follow(step);
        if rests {
            self.tester.settle();
        } else {
            self.tester.pump();
        }
        let heard = self.heard.borrow()[self.read..].to_vec();
        self.read += heard.len();
        let expected = std::mem::take(&mut self.expected);
        assert_eq!(heard, expected, "what was told at {step:?}");
        let anchors = self.anchors();
        let end = |at: &DocumentPosition| {
            let rank = anchors.iter().position(|it| it == at.text());
            (rank.expect("an end is in a text"), at.byte())
        };
        let held = self.controller.selection();
        let held = held.map(|held| (end(held.anchor()), end(held.focus())));
        let ends = self
            .ends
            .and_then(|(a, b)| self.place(a).zip(self.place(b)));
        assert_eq!(held, ends, "the ends at {step:?}");
        let selected = self.controller.selected_text().map(|it| it.text);
        assert_eq!(selected, self.selected(), "what is selected at {step:?}");
        if rests {
            let laid = self.laid();
            let shown: Vec<_> = laid.into_iter().map(|(_, it)| it.highlighted).collect();
            let parts = self.covered();
            let part = |&(name, _): &(u32, &str)| {
                let part = parts.iter().find(|(it, _)| *it == name);
                part.map(|(_, part)| part.clone())
                    .filter(|part| !part.is_empty())
            };
            let expected: Vec<_> = self.texts.iter().map(part).collect();
            assert_eq!(shown, expected, "what is highlighted at {step:?}");
        }
    }
}

fn unit_of(clicks: usize) -> Unit {
    [Unit::Character, Unit::Word, Unit::Text][clicks - 1]
}

#[test]
fn a_selection_is_what_the_model_of_its_ends_says() {
    let goals = Goals::new();
    let reached = Reached {
        across: goals.must("a selection took a whole text between two others"),
        backward: goals.must("a selection ran back"),
        words: goals.must("a drag went by word"),
        into_other: goals.must("a key took the end into another text"),
        end_left: goals.must("the text of one end left and the other stayed"),
        end_left_reordered: goals.must("one end left as the texts between changed places"),
        both_left: goals.must("the texts of both ends left and one between them stayed"),
        drag_left: goals.must("the text a drag began in left under it"),
        split: goals.must("new words left an end inside a character or past them"),
        reordered: goals.must("two texts changed places under a selection of several"),
        apple_end: goals.must("a key to an end moved the end that did not move last"),
        ends_swapped: goals.must("the texts of the two ends changed places"),
    };
    let platforms = vec![TargetPlatform::Linux, TargetPlatform::MacOS];
    let directions = vec![TextDirection::Ltr, TextDirection::Rtl];
    proptest!(ProptestConfig::with_cases(cases(512)), |(
        words in vec(0..WORDS.len(), 1..=MOST),
        platform in select(platforms),
        direction in select(directions),
        steps in vec((step(), any::<bool>()), 1..30),
    )| {
        let mut run = Run::open(&words, platform, direction, &reached);
        for (step, rests) in &steps {
            run.step(step, *rests);
        }
        run.step(&Step::Cancel, true);
        run.tester.finish();
    });
}
