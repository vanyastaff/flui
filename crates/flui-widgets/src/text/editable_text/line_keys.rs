//! The keys that act by the lines of a field (ADR-0485): which line breaks it
//! takes, and the ones that move the caret by line, by page, by paragraph and
//! to the ends of a line or of the text, each by what the last layout shows.

use std::borrow::Cow;
use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::TextDirection;
use flui_interaction::focus::KeyEventResult;
use flui_objects::{FieldLines, LineStep, RenderEditable, SubtreeAnchor};
use flui_painting::text_boundaries::{
    graphemes, next_grapheme_boundary, next_lettered_word_end, next_word_start,
    previous_grapheme_boundary, previous_lettered_word_start, previous_word_start,
};
use flui_painting::typography::{LineSide, TextPosition};
use flui_platform::TargetPlatform;
use flui_platform::input::keyboard::{Modifiers, NamedKey};
use flui_platform::text::store::EnterAction;
use flui_rendering::pipeline::PipelineCell;

use crate::ScrollController;
use crate::text::controller::TextEditingController;
use crate::text::text_store::with_editable_global;

/// `text` as a field of `lines` takes it from outside (a paste, assistive
/// technology, an input method): without its line breaks in a field of one line, and with
/// each of them a line feed in a field of many, so one Backspace removes a
/// break that came as `\r\n`.
pub(in crate::text) fn admitted(text: &str, lines: FieldLines) -> Cow<'_, str> {
    if lines.is_one() {
        if !text.contains(['\n', '\r']) {
            return Cow::Borrowed(text);
        }
        return Cow::Owned(text.replace(['\n', '\r'], ""));
    }
    if !text.contains('\r') {
        return Cow::Borrowed(text);
    }
    Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// Whether an Enter held with `modifiers` breaks the line in a field of
/// `lines` whose Enter key is labelled `action`: every Enter where the key
/// has no other meaning, and with Shift where it has one. A command chord
/// is left to the shortcuts above the field.
pub(super) fn enter_breaks_line(
    lines: FieldLines,
    action: EnterAction,
    modifiers: Modifiers,
) -> bool {
    !lines.is_one()
        && !modifiers.is_command()
        && (action == EnterAction::Default || modifiers.contains(Modifiers::SHIFT))
}

/// What a key asks of a field's lines, before its layout is asked
/// where that is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineIntent {
    /// Move the caret up or down by a line or a page.
    Step(LineStep),
    /// Move the caret to an end of the line it is painted on.
    LineEnd { forward: bool },
    /// Move the caret to an end of the text.
    TextEnd { forward: bool },
    /// Move the caret by paragraph: on Apple platforms to an end of its own, or of the
    /// next one that way when it stands at that end; elsewhere to a paragraph's start.
    Paragraph { forward: bool },
    /// Scroll by a page and leave the caret.
    ScrollPage { forward: bool },
    /// Scroll to an end of the text and leave the caret.
    ScrollEnd { forward: bool },
}

pub(crate) const fn is_apple(platform: TargetPlatform) -> bool {
    matches!(platform, TargetPlatform::MacOS | TargetPlatform::iOS)
}

/// The command modifiers among `modifiers`, Shift aside.
pub(super) fn commands(modifiers: Modifiers) -> Modifiers {
    [Modifiers::CONTROL, Modifiers::ALT, Modifiers::META]
        .into_iter()
        .filter(|&command| modifiers.contains(command))
        .fold(Modifiers::NONE, Modifiers::union)
}

/// What `key` asks on `platform`, held with the command modifiers
/// `modifiers`; `None` for a key the field answers as one of one line does,
/// or leaves to what encloses it.
///
/// | Key | macOS, iOS | elsewhere |
/// |---|---|---|
/// | Up, Down | a line; the text's end in a field of one line | a line |
/// | Page Up, Page Down | scroll a page; with Shift, select by a page | a page |
/// | Home, End | scroll to the text's end; with Shift, select to it | the line's end |
/// | Cmd+Left, Cmd+Right | the line's end | |
/// | Cmd+Up, Cmd+Down | the text's end | |
/// | Option+Up, Option+Down | the paragraph's end | |
/// | Ctrl+Up, Ctrl+Down | | the paragraph's start, or the one on that side of it |
/// | Ctrl+Home, Ctrl+End | | the text's end |
fn line_intent(
    key: NamedKey,
    modifiers: Modifiers,
    platform: TargetPlatform,
    direction: TextDirection,
) -> Option<LineIntent> {
    let shift = modifiers.contains(Modifiers::SHIFT);
    let commands = commands(modifiers);
    let plain = commands.is_empty();
    let apple = is_apple(platform);
    let command = apple && commands == Modifiers::META;
    let control = !apple && commands == Modifiers::CONTROL;
    let step = |up, down, forward: bool| LineIntent::Step(if forward { down } else { up });
    Some(match key {
        NamedKey::ArrowUp | NamedKey::ArrowDown => {
            let forward = key == NamedKey::ArrowDown;
            if plain {
                step(LineStep::LineUp, LineStep::LineDown, forward)
            } else if command {
                LineIntent::TextEnd { forward }
            } else if (apple && commands == Modifiers::ALT) || control {
                LineIntent::Paragraph { forward }
            } else {
                return None;
            }
        }
        NamedKey::ArrowLeft | NamedKey::ArrowRight if command => LineIntent::LineEnd {
            forward: (key == NamedKey::ArrowRight) == (direction == TextDirection::Ltr),
        },
        NamedKey::PageUp | NamedKey::PageDown if plain => {
            let forward = key == NamedKey::PageDown;
            if apple && !shift {
                LineIntent::ScrollPage { forward }
            } else {
                step(LineStep::PageUp, LineStep::PageDown, forward)
            }
        }
        NamedKey::Home | NamedKey::End => {
            let forward = key == NamedKey::End;
            match (plain, apple) {
                (true, true) if shift => LineIntent::TextEnd { forward },
                (true, true) => LineIntent::ScrollEnd { forward },
                (true, false) => LineIntent::LineEnd { forward },
                (false, _) if control => LineIntent::TextEnd { forward },
                (false, _) => return None,
            }
        }
        _ => return None,
    })
}

/// Fraction of what the field shows that a key scrolls it by, so the last
/// line in view before the key stays in view after it.
const SCROLL_PAGE: f64 = 0.8;

/// Where a run of steps by line aims, for as long as nothing but the run
/// moves the caret or edits the text.
#[derive(Clone, Copy, Debug)]
struct Aim {
    x: f64,
    /// The controller's revision the run's last step left.
    revision: u64,
}

/// The keys of one mounted field that act by its lines.
pub(super) struct LineKeys {
    pub(super) lines: Rc<Cell<FieldLines>>,
    pub(super) pipeline: Option<PipelineCell>,
    pub(super) inner_anchor: SubtreeAnchor,
    pub(super) scroll: ScrollController,
    aim: Cell<Option<Aim>>,
}

impl LineKeys {
    pub(super) fn new(
        lines: Rc<Cell<FieldLines>>,
        pipeline: Option<PipelineCell>,
        inner_anchor: SubtreeAnchor,
        scroll: ScrollController,
    ) -> Self {
        Self {
            lines,
            pipeline,
            inner_anchor,
            scroll,
            aim: Cell::new(None),
        }
    }

    /// Answers `key` when it acts by the field's lines; `None` leaves it to
    /// the keys that act by characters and words.
    pub(super) fn answer(
        &self,
        controller: &TextEditingController,
        key: NamedKey,
        modifiers: Modifiers,
        platform: TargetPlatform,
        direction: TextDirection,
    ) -> Option<KeyEventResult> {
        let extend = modifiers.contains(Modifiers::SHIFT);
        let apple = is_apple(platform);
        let intent = line_intent(key, modifiers, platform, direction)?;
        if self.lines.get().is_one() {
            match intent {
                // No line that way: an Apple field goes on to the end of the
                // text, and leaves the key to what encloses it once it is there. The
                // field answers before a scroll view around it, as in a form.
                LineIntent::Step(step) if apple => {
                    let before = controller.revision();
                    let forward = is_forward(step);
                    let to = text_end(controller, forward);
                    move_to_end(controller, to, forward, extend, apple);
                    return (controller.revision() != before).then_some(KeyEventResult::Handled);
                }
                LineIntent::Step(_)
                | LineIntent::ScrollPage { .. }
                | LineIntent::ScrollEnd { .. } => return None,
                LineIntent::LineEnd { .. }
                | LineIntent::TextEnd { .. }
                | LineIntent::Paragraph { .. } => {}
            }
        }
        match intent {
            LineIntent::Step(step) => self.step(controller, step, extend, platform),
            LineIntent::LineEnd { forward } => {
                let to = self.line_end(controller, forward);
                move_to_end(controller, to, forward, extend, apple);
            }
            LineIntent::TextEnd { forward } => {
                let to = text_end(controller, forward);
                move_to_end(controller, to, forward, extend, apple);
            }
            LineIntent::Paragraph { forward } => {
                let to = if apple {
                    next_paragraph_end(controller, forward, extend)
                } else {
                    next_paragraph_start(controller, forward)
                };
                move_by_unit(controller, to, extend, apple);
            }
            LineIntent::ScrollPage { forward } => {
                let page = self.scroll.viewport_dimension_pixels() * SCROLL_PAGE;
                let by = if forward { page } else { -page };
                return Some(self.scroll_to(self.scroll.pixels() + by));
            }
            LineIntent::ScrollEnd { forward } => {
                return Some(self.scroll_to(if forward {
                    self.scroll.max_scroll_extent()
                } else {
                    self.scroll.min_scroll_extent()
                }));
            }
        }
        Some(KeyEventResult::Handled)
    }

    /// Scrolls the field to `pixels`. A field already there leaves the key
    /// to the scroll view around it.
    fn scroll_to(&self, pixels: f64) -> KeyEventResult {
        let before = self.scroll.pixels();
        let pixels = pixels.clamp(
            self.scroll.min_scroll_extent(),
            self.scroll.max_scroll_extent(),
        );
        // Refused only while the UI builds, when no key arrives.
        if pixels == before || self.scroll.jump_to(pixels).is_err() {
            return KeyEventResult::Ignored;
        }
        KeyEventResult::Handled
    }

    fn step(
        &self,
        controller: &TextEditingController,
        step: LineStep,
        extend: bool,
        platform: TargetPlatform,
    ) {
        let forward = is_forward(step);
        let selection = controller.selection();
        // Without Shift a selection collapses: an Apple field steps from its
        // near end, any other from its caret.
        let from = if !extend && is_apple(platform) && !selection.is_empty() {
            TextPosition::downstream(if forward {
                selection.end
            } else {
                selection.start
            })
        } else {
            controller.caret_position()
        };
        let before = controller.revision();
        let aim = self.aim.get().filter(|aim| aim.revision == before);
        let x = aim.map(|aim| aim.x);
        let (to, x) = match self
            .with_layout(controller, |editable| editable.step_by_line(from, step, x))
        {
            Some(Some(moved)) => (moved.position, Some(moved.x)),
            // No line that way: an Apple or an Android field goes on to the
            // end of the text, any other stays. The column of an Apple
            // field is where it stands then.
            Some(None) if is_apple(platform) => (text_end(controller, forward), None),
            Some(None) if platform == TargetPlatform::Android => (text_end(controller, forward), x),
            Some(None) => (from, x),
            None => (
                TextPosition::downstream(step_in_text(
                    controller.value().as_str(),
                    from.offset,
                    forward,
                )),
                None,
            ),
        };
        controller.move_caret_to(to, extend);
        // A listener that edited in reply ends the run.
        let revision = controller.revision();
        self.aim.set(
            x.filter(|_| revision == before || revision == before.wrapping_add(1))
                .map(|x| Aim { x, revision }),
        );
    }

    /// Which way on in the text is where the key goes: as the paragraph of the caret reads, or of
    /// the anchor for a key that `extend`s the selection, whose moving end crosses paragraphs of
    /// either direction. `None` for an edit no frame has laid out yet.
    pub(super) fn reading_direction(
        &self,
        controller: &TextEditingController,
        extend: bool,
    ) -> Option<TextDirection> {
        let caret = controller.caret_position();
        let selection = controller.selection();
        let at = if !extend || selection.is_empty() {
            caret
        } else if caret.offset == selection.start {
            TextPosition::upstream(selection.end)
        } else {
            TextPosition::downstream(selection.start)
        };
        self.with_layout(controller, |editable| editable.reading_direction(at))
            .flatten()
    }

    /// Moves the caret to `side` of the screen by a character or a word, over the text painted
    /// there. A character leaves a selection at its end on that side; a word goes on from the
    /// caret, or on Apple platforms from that end. `false` for an edit no frame has laid out yet.
    pub(super) fn step_to_side(
        &self,
        controller: &TextEditingController,
        side: LineSide,
        by_word: bool,
        apple: bool,
    ) -> bool {
        let selection = controller.selection();
        let caret = controller.caret_position();
        let character = |text: &str, from: usize, on: bool| {
            if on {
                next_grapheme_boundary(text, from)
            } else {
                previous_grapheme_boundary(text, from)
            }
        };
        let word = |text: &str, from: usize, on: bool| match (apple, on) {
            (true, true) => next_lettered_word_end(text, from),
            (true, false) => previous_lettered_word_start(text, from),
            (false, true) => next_word_start(text, from),
            (false, false) => previous_word_start(text, from),
        };
        let to = self.with_layout(controller, |editable| {
            let leaves = !selection.is_empty() && (apple || !by_word);
            let from =
                if leaves {
                    let on = (side == LineSide::Right)
                        == (editable.reading_direction(caret)? == TextDirection::Ltr);
                    editable.painted_edge(selection.clone(), side).unwrap_or(
                        TextPosition::downstream(if on { selection.end } else { selection.start }),
                    )
                } else {
                    caret
                };
            if by_word {
                editable.step_to_side(from, side, word)
            } else if leaves {
                Some(from)
            } else {
                editable.step_to_side(from, side, character)
            }
        });
        let Some(to) = to.flatten() else {
            return false;
        };
        controller.move_caret_to(to, false);
        true
    }

    /// Deletes back to the start of the line the caret is painted on:
    /// Cmd+Backspace. A caret there deletes nothing, as in the system's own
    /// text view.
    pub(super) fn delete_to_line_start(&self, controller: &TextEditingController) {
        let start = self.line_end(controller, false).offset;
        controller.delete(|_, caret| start.min(caret)..caret);
    }

    /// Deletes on to the end of the line the caret is painted on: Cmd+Delete, which leaves
    /// the break at a line's end.
    pub(super) fn delete_to_line_end(&self, controller: &TextEditingController) {
        let end = self.line_end(controller, true).offset;
        controller.delete(|_, caret| caret..end.max(caret));
    }

    /// The end of the line the caret is painted on.
    fn line_end(&self, controller: &TextEditingController, forward: bool) -> TextPosition {
        if self.lines.get().is_one() {
            return text_end(controller, forward);
        }
        let caret = controller.caret_position();
        let line = self
            .with_layout(controller, |editable| editable.line_range_at(caret))
            .flatten()
            .unwrap_or_else(|| {
                let text = controller.value();
                line_start(text.as_str(), caret.offset)
                    ..line_break_after(text.as_str(), caret.offset)
            });
        if forward && !line.is_empty() {
            // Upstream keeps the caret at the end of a wrapped line, whose
            // offset is the start of the next one too.
            TextPosition::upstream(line.end)
        } else {
            TextPosition::downstream(line.start)
        }
    }

    /// Asks the laid-out field, when what it shows is the controller's text;
    /// `None` for an edit no frame has laid out yet.
    fn with_layout<R>(
        &self,
        controller: &TextEditingController,
        ask: impl FnOnce(&RenderEditable) -> R,
    ) -> Option<R> {
        let text = controller.value();
        with_editable_global(
            self.pipeline.as_ref()?,
            &self.inner_anchor,
            |editable, _| {
                (editable.has_layout() && *editable.plain_text() == *text.as_str())
                    .then(|| ask(editable))
            },
        )
    }
}

const fn is_forward(step: LineStep) -> bool {
    matches!(step, LineStep::LineDown | LineStep::PageDown)
}

/// The end of the paragraph that holds `offset`, the text between two line
/// breaks however many lines it wraps into.
pub(super) fn paragraph_end(text: &str, offset: usize, forward: bool) -> usize {
    if forward {
        line_break_after(text, offset)
    } else {
        line_start(text, offset)
    }
}

/// Where Option+Up and Option+Down go: a character on, over the break at a
/// paragraph's end, then to the end of the paragraph there. A selection the
/// key does not extend collapses to its near end in place of that character.
fn next_paragraph_end(
    controller: &TextEditingController,
    forward: bool,
    extend: bool,
) -> TextPosition {
    let text = controller.value();
    let selection = controller.selection();
    let from = match (extend || selection.is_empty(), forward) {
        (true, true) => next_grapheme_boundary(text.as_str(), controller.caret_byte_offset()),
        (true, false) => previous_grapheme_boundary(text.as_str(), controller.caret_byte_offset()),
        (false, true) => selection.end,
        (false, false) => selection.start,
    };
    TextPosition::downstream(paragraph_end(text.as_str(), from, forward))
}

/// Where Ctrl+Up and Ctrl+Down go: the start of the caret's paragraph, or of the one before
/// when it stands there, and the start of the paragraph after. The first and the last lead to
/// the text's ends.
fn next_paragraph_start(controller: &TextEditingController, forward: bool) -> TextPosition {
    let text = controller.value();
    let text = text.as_str();
    let caret = controller.caret_byte_offset();
    TextPosition::downstream(if forward {
        let end = line_break_after(text, caret);
        text.len().min(end + 1)
    } else {
        line_start(text, previous_grapheme_boundary(text, caret))
    })
}

/// Moves the caret to `to`, a word or a paragraph away. On Apple platforms a key that takes
/// back what it `extend`ed stops at the anchor, where the selection began, before it goes on.
pub(super) fn move_by_unit(
    controller: &TextEditingController,
    to: TextPosition,
    extend: bool,
    apple: bool,
) {
    if !(extend && apple) {
        controller.move_caret_to(to, extend);
        return;
    }
    let selection = controller.selection();
    let caret = controller.caret_byte_offset();
    let offset = if caret < selection.end {
        to.offset.min(selection.end)
    } else if caret > selection.start {
        to.offset.max(selection.start)
    } else {
        to.offset
    };
    controller.move_caret_to(TextPosition { offset, ..to }, true);
}

fn text_end(controller: &TextEditingController, forward: bool) -> TextPosition {
    TextPosition::downstream(if forward { controller.text_len() } else { 0 })
}

/// Moves the caret to `to`, an end of its line or of the text. A selection
/// an Apple field extends that way keeps all of what was selected, whichever
/// of its ends the caret was.
fn move_to_end(
    controller: &TextEditingController,
    to: TextPosition,
    forward: bool,
    extend: bool,
    apple: bool,
) {
    if extend && apple {
        let selection = controller.selection();
        let anchor = if forward {
            selection.start
        } else {
            selection.end
        };
        controller.select_to(anchor, to);
    } else {
        controller.move_caret_to(to, extend);
    }
}

/// The start of the line of `text` that holds `offset`, wrapping aside.
fn line_start(text: &str, offset: usize) -> usize {
    text[..offset].rfind('\n').map_or(0, |at| at + 1)
}

/// The break that ends the line of `text` holding `offset`, or its end.
fn line_break_after(text: &str, offset: usize) -> usize {
    text[offset..]
        .find('\n')
        .map_or(text.len(), |at| offset + at)
}

/// Where a step from `offset` goes in a text no frame has laid out yet: to
/// the same character of the next line that way, wrapping aside. A key that
/// follows an edit in the same frame still moves the caret.
fn step_in_text(text: &str, offset: usize, forward: bool) -> usize {
    let start = line_start(text, offset);
    let line = if forward {
        let end = line_break_after(text, offset);
        if end == text.len() {
            return offset;
        }
        end + 1
    } else {
        if start == 0 {
            return offset;
        }
        line_start(text, start - 1)
    };
    let column = graphemes(&text[start..offset]).count();
    let next = &text[line..line_break_after(text, line)];
    line + graphemes(next)
        .nth(column)
        .map_or(next.len(), |cluster| cluster.start)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_takes_the_breaks_its_lines_allow() {
        let pasted = "one\r\ntwo\rthree\nfour";
        assert_eq!(admitted(pasted, FieldLines::ONE), "onetwothreefour");
        assert_eq!(
            admitted(pasted, FieldLines::many(..)),
            "one\ntwo\nthree\nfour"
        );
    }

    #[test]
    fn enter_breaks_a_line_unless_it_has_another_meaning() {
        let many = FieldLines::many(..);
        let breaks = |action, modifiers| enter_breaks_line(many, action, modifiers);
        assert!(breaks(EnterAction::Default, Modifiers::NONE));
        assert!(breaks(EnterAction::Default, Modifiers::SHIFT));
        assert!(!breaks(EnterAction::SendMessage, Modifiers::NONE));
        assert!(breaks(EnterAction::SendMessage, Modifiers::SHIFT));
        for chord in [Modifiers::CONTROL, Modifiers::META] {
            assert!(!breaks(EnterAction::Default, chord));
            assert!(!breaks(EnterAction::Default, chord | Modifiers::SHIFT));
        }
        assert!(!enter_breaks_line(
            FieldLines::ONE,
            EnterAction::Default,
            Modifiers::SHIFT
        ));
    }

    #[test]
    fn each_platform_reads_the_line_keys_its_own_way() {
        use LineIntent::{LineEnd, ScrollEnd, ScrollPage, Step, TextEnd};
        use TargetPlatform::{Linux, MacOS, Windows, iOS};
        let none = Modifiers::NONE;
        let (shift, control, meta) = (Modifiers::SHIFT, Modifiers::CONTROL, Modifiers::META);
        let forward = true;
        let (up, down) = (Step(LineStep::LineUp), Step(LineStep::LineDown));
        let page_down = Step(LineStep::PageDown);
        for (platforms, key, modifiers, expected) in [
            ([MacOS, Linux], NamedKey::ArrowUp, none, Some(up)),
            ([MacOS, Linux], NamedKey::ArrowDown, shift, Some(down)),
            (
                [iOS, MacOS],
                NamedKey::ArrowDown,
                meta,
                Some(TextEnd { forward }),
            ),
            (
                [Linux, Windows],
                NamedKey::ArrowDown,
                control,
                Some(LineIntent::Paragraph { forward }),
            ),
            ([Linux, Windows], NamedKey::ArrowDown, meta, None),
            ([Linux, Windows], NamedKey::ArrowRight, meta, None),
            (
                [iOS, MacOS],
                NamedKey::ArrowDown,
                Modifiers::ALT,
                Some(LineIntent::Paragraph { forward }),
            ),
            ([Linux, Windows], NamedKey::ArrowDown, Modifiers::ALT, None),
            (
                [iOS, MacOS],
                NamedKey::ArrowRight,
                meta,
                Some(LineEnd { forward }),
            ),
            ([Linux, Windows], NamedKey::ArrowRight, control, None),
            (
                [iOS, MacOS],
                NamedKey::PageDown,
                none,
                Some(ScrollPage { forward }),
            ),
            ([iOS, MacOS], NamedKey::PageDown, shift, Some(page_down)),
            ([Linux, Windows], NamedKey::PageDown, none, Some(page_down)),
            ([Linux, Windows], NamedKey::PageDown, control, None),
            (
                [iOS, MacOS],
                NamedKey::End,
                none,
                Some(ScrollEnd { forward }),
            ),
            (
                [iOS, MacOS],
                NamedKey::End,
                shift,
                Some(TextEnd { forward }),
            ),
            ([iOS, MacOS], NamedKey::End, control, None),
            (
                [Linux, Windows],
                NamedKey::End,
                shift,
                Some(LineEnd { forward }),
            ),
            (
                [Linux, Windows],
                NamedKey::End,
                control,
                Some(TextEnd { forward }),
            ),
            ([Linux, Windows], NamedKey::End, meta, None),
        ] {
            for platform in platforms {
                assert_eq!(
                    line_intent(key, modifiers, platform, TextDirection::Ltr),
                    expected,
                    "{key:?} with {modifiers:?} on {platform:?}"
                );
            }
        }
        assert_eq!(
            line_intent(NamedKey::ArrowRight, meta, MacOS, TextDirection::Rtl),
            Some(LineEnd { forward: false }),
            "the right end of a right-to-left line is its start"
        );
    }

    #[test]
    fn a_step_before_layout_keeps_its_character() {
        let text = "ab\n\u{1F1FA}\u{1F1F8}xy\n\nlast";
        let second = 3;
        let flag = second + 8;
        assert_eq!(
            step_in_text(text, 1, true),
            flag,
            "past the flag, one character"
        );
        assert_eq!(step_in_text(text, flag, false), 1);
        let empty = text.len() - 5;
        assert_eq!(
            step_in_text(text, flag, true),
            empty,
            "a shorter line ends it"
        );
        assert_eq!(step_in_text(text, empty, true), empty + 1);
        assert_eq!(step_in_text(text, empty + 1, false), empty);
        assert_eq!(step_in_text(text, empty, false), second, "over one break");
        assert_eq!(step_in_text(text, 2, false), 2, "no line above");
        assert_eq!(step_in_text(text, text.len(), true), text.len());
    }
}
