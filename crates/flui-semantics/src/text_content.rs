//! A text field's text as assistive technology reads it: runs of characters
//! with their positions, word starts and lines, and the selection between
//! them (ADR-0204, the semantics-model text model).
//!
//! AccessKit reads text through `TextRun` children of the field. A run is a
//! stretch of one line in one direction, of at most
//! [`MAX_RUN_CHARACTERS`] characters, each character a `u8` byte length of
//! UTF-8. A position in that model, `(run, character)`, is a
//! [`TextRunPosition`]; the field's editor works in byte offsets of its value
//! ([`TextSelection`](crate::TextSelection)). The two are different types, and
//! [`TextContent`] converts between them.
//!
//! Runs are published under synthetic identities the pipeline assigns
//! ([`TextContent::with_run_identities`]); content without them is withheld
//! as a whole, runs and selection together, and reported.

use std::ops::Range;
use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Offset, Rect};
use smol_str::SmolStr;

use crate::identity::AccessibilityNodeId;
use crate::regions::SemanticsRegionId;
use flui_foundation::TextDirection;

/// The most characters one run holds: AccessKit's word starts are `u8`
/// indices into the run's characters.
pub const MAX_RUN_CHARACTERS: usize = 256;

/// A place in a field's runs: before character `character` of run `run`, or
/// at the run's end when `character` is its character count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextRunPosition {
    /// The run, in the field's order.
    pub run: usize,
    /// The character within the run.
    pub character: usize,
}

impl TextRunPosition {
    /// Before character `character` of run `run`.
    #[must_use]
    pub const fn new(run: usize, character: usize) -> Self {
        Self { run, character }
    }
}

/// A selection in a field's runs: `anchor` stays put while the selection
/// grows, `focus` is the caret.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextRunSelection {
    /// Where the selection starts.
    pub anchor: TextRunPosition,
    /// Where it ends: the caret.
    pub focus: TextRunPosition,
}

impl TextRunSelection {
    /// From `anchor` to `focus`.
    #[must_use]
    pub const fn new(anchor: TextRunPosition, focus: TextRunPosition) -> Self {
        Self { anchor, focus }
    }

    /// A caret at `at`.
    #[must_use]
    pub const fn collapsed(at: TextRunPosition) -> Self {
        Self {
            anchor: at,
            focus: at,
        }
    }
}

/// What a run is built from: the layout's account of one stretch of a line.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct TextRunParts {
    /// The run's text: the mask, for a field that hides its input. Read
    /// through [`PlacedTextRun::text`] once the run is built.
    pub(crate) text: SmolStr,
    /// Where the run starts, in bytes of what it is counted from: a [`TextBlock`], or the whole
    /// value for [`TextContent::try_new`].
    pub start: usize,
    /// The visual line the run lies on, counted from the same place.
    pub line: usize,
    /// The run's direction.
    pub direction: TextDirection,
    /// The run's bounds, from the same origin.
    pub rect: Rect<f64>,
    /// Each character's length in UTF-8 bytes, in logical order.
    pub character_lengths: Vec<u8>,
    /// Each character's offset from the run's start edge, in the run's
    /// direction.
    pub character_positions: Vec<f32>,
    /// Each character's advance.
    pub character_widths: Vec<f32>,
    /// The characters that start a word, ascending.
    pub word_starts: Vec<u8>,
}

impl TextRunParts {
    /// A run of `text` starting at byte `start` of the field's value, on line
    /// `line`, with no characters described yet.
    #[must_use]
    pub fn new(
        text: impl AsRef<str>,
        start: usize,
        line: usize,
        direction: TextDirection,
        rect: Rect<f64>,
    ) -> Self {
        Self {
            text: SmolStr::new(text),
            start,
            line,
            direction,
            rect,
            character_lengths: Vec::new(),
            character_positions: Vec::new(),
            character_widths: Vec::new(),
            word_starts: Vec::new(),
        }
    }
}

/// Why a run, a field's content or a position in it was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TextRunError {
    /// The character lengths do not add up to the run's text.
    #[error("the character lengths add up to {lengths} bytes, the run's text has {text}")]
    LengthsDoNotCoverText {
        /// The sum of the lengths.
        lengths: usize,
        /// The text's length in bytes.
        text: usize,
    },
    /// A character is empty or ends inside a `char`.
    #[error("character {character} is empty or ends inside a UTF-8 sequence")]
    SplitsCharacter {
        /// The character.
        character: usize,
    },
    /// The run holds more than [`MAX_RUN_CHARACTERS`] characters.
    #[error("a run holds {count} characters, more than {MAX_RUN_CHARACTERS}")]
    TooManyCharacters {
        /// How many it holds.
        count: usize,
    },
    /// Positions or widths are not one per character.
    #[error("{characters} characters, {positions} positions and {widths} widths")]
    MetricsMismatch {
        /// The characters.
        characters: usize,
        /// The positions.
        positions: usize,
        /// The widths.
        widths: usize,
    },
    /// A position, width or bound is not finite.
    #[error("a run's geometry is not finite")]
    NonFiniteGeometry,
    /// Word starts are not ascending, or name a character the run lacks.
    #[error("word start {index} is out of order or past the run's characters")]
    InvalidWordStart {
        /// Its index in the word starts.
        index: usize,
    },
    /// A field has no run: an empty field has one empty run.
    #[error("a field's text has no run")]
    NoRuns,
    /// A run does not start where the one before it ends, or the first run
    /// does not start at the value's start.
    #[error("run {run} does not start where the previous run ends")]
    RunsNotContiguous {
        /// The run.
        run: usize,
    },
    /// A run lies on an earlier line than the one before it.
    #[error("run {run} lies on an earlier line than the run before it")]
    LinesDecrease {
        /// The run.
        run: usize,
    },
    /// A block without text stands before another: a byte would be the start of both.
    #[error("the block of run {run} holds no text and another follows it")]
    EmptyBlock {
        /// Its first run.
        run: usize,
    },
    /// A position names a run or a character the content lacks.
    #[error("position ({run}, {character}) is outside the text")]
    PositionOutOfRange {
        /// The run.
        run: usize,
        /// The character.
        character: usize,
    },
    /// The identities are not one per run.
    #[error("{identities} identities for {runs} runs")]
    IdentityCountMismatch {
        /// The runs.
        runs: usize,
        /// The identities.
        identities: usize,
    },
}

/// One run a field publishes: built with [`TextRun::try_new`], which checks
/// it against AccessKit's model, and read where its text places it
/// ([`PlacedTextRun`]).
#[derive(Debug, Clone, PartialEq)]
pub struct TextRun {
    parts: TextRunParts,
}

impl TextRun {
    /// Checks `parts`: the lengths cover the text on `char` boundaries, at
    /// most [`MAX_RUN_CHARACTERS`] characters, one finite position and width
    /// each, and ascending word starts within the characters.
    ///
    /// # Errors
    ///
    /// The [`TextRunError`] naming the first violation.
    pub fn try_new(parts: TextRunParts) -> Result<Self, TextRunError> {
        let count = parts.character_lengths.len();
        if count > MAX_RUN_CHARACTERS {
            return Err(TextRunError::TooManyCharacters { count });
        }
        let mut end = 0usize;
        for (character, &length) in parts.character_lengths.iter().enumerate() {
            end += usize::from(length);
            if length == 0 || !parts.text.is_char_boundary(end.min(parts.text.len())) {
                return Err(TextRunError::SplitsCharacter { character });
            }
        }
        if end != parts.text.len() {
            return Err(TextRunError::LengthsDoNotCoverText {
                lengths: end,
                text: parts.text.len(),
            });
        }
        if parts.character_positions.len() != count || parts.character_widths.len() != count {
            return Err(TextRunError::MetricsMismatch {
                characters: count,
                positions: parts.character_positions.len(),
                widths: parts.character_widths.len(),
            });
        }
        let finite_rect = [
            parts.rect.left(),
            parts.rect.top(),
            parts.rect.right(),
            parts.rect.bottom(),
        ]
        .iter()
        .all(|edge| edge.is_finite());
        if !finite_rect
            || !parts
                .character_positions
                .iter()
                .chain(&parts.character_widths)
                .all(|metric| metric.is_finite())
        {
            return Err(TextRunError::NonFiniteGeometry);
        }
        let mut previous: Option<u8> = None;
        for (index, &start) in parts.word_starts.iter().enumerate() {
            if usize::from(start) >= count || previous.is_some_and(|previous| start <= previous) {
                return Err(TextRunError::InvalidWordStart { index });
            }
            previous = Some(start);
        }
        Ok(Self { parts })
    }

    fn byte_range(&self) -> Range<usize> {
        self.parts.start..self.parts.start + self.parts.text.len()
    }
}

/// A stretch of whole lines of a text as runs, counted from its own first byte, line and origin.
///
/// It is shared and never changes: a text that is edited describes itself again by the blocks
/// the edit left alone and new ones for the rest, and a block it holds as before costs no look at
/// its runs, whether they are given identities or published.
#[derive(Debug, Clone)]
pub struct TextBlock(Arc<Runs>);

#[derive(Debug)]
struct Runs {
    runs: Box<[TextRun]>,
    /// The box around every run.
    bounds: Rect<f64>,
}

impl TextBlock {
    /// The block of `runs`.
    ///
    /// # Errors
    ///
    /// [`TextRunError::NoRuns`], [`TextRunError::RunsNotContiguous`] or
    /// [`TextRunError::LinesDecrease`].
    pub fn try_new(runs: Vec<TextRun>) -> Result<Self, TextRunError> {
        let bounds = runs
            .iter()
            .map(|run| run.parts.rect)
            .reduce(|one, other| {
                Rect::from_ltrb(
                    one.left().min(other.left()),
                    one.top().min(other.top()),
                    one.right().max(other.right()),
                    one.bottom().max(other.bottom()),
                )
            })
            .ok_or(TextRunError::NoRuns)?;
        let mut end = 0;
        let mut line = 0;
        for (run, text) in runs.iter().enumerate() {
            if text.parts.start != end {
                return Err(TextRunError::RunsNotContiguous { run });
            }
            if text.parts.line < line {
                return Err(TextRunError::LinesDecrease { run });
            }
            end = text.byte_range().end;
            line = text.parts.line;
        }
        Ok(Self(Arc::new(Runs {
            runs: runs.into_boxed_slice(),
            bounds,
        })))
    }

    /// How many runs it holds, one at least.
    #[must_use]
    pub fn run_count(&self) -> usize {
        self.0.runs.len()
    }

    /// The text of each run, in order.
    pub fn texts(&self) -> impl Iterator<Item = &str> {
        self.0.runs.iter().map(|run| run.parts.text.as_str())
    }

    /// Whether `self` and `other` are one block, as two texts that share it hold it. Two blocks
    /// built apart are not, though their runs be equal.
    #[must_use]
    pub fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    fn last(&self) -> &TextRun {
        let last = self.0.runs.last();
        last.expect("BUG: a block holds a run")
    }
}

impl PartialEq for TextBlock {
    fn eq(&self, other: &Self) -> bool {
        self.is(other) || self.0.runs == other.0.runs
    }
}

/// A [`TextBlock`] where a text has it.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedTextBlock {
    block: TextBlock,
    /// The byte of the text its runs count from.
    start: usize,
    /// The line of the text its runs count from.
    line: usize,
    offset: Offset,
    /// How many runs of the text are before it.
    first_run: usize,
}

impl PlacedTextBlock {
    /// The block.
    #[must_use]
    pub fn block(&self) -> &TextBlock {
        &self.block
    }

    fn runs(&self) -> impl DoubleEndedIterator<Item = PlacedTextRun<'_>> + Clone {
        let at = move |run| PlacedTextRun { run, at: self };
        self.block.0.runs.iter().map(at)
    }

    /// The block `by` further, or `None` where an edge of it is not finite.
    fn moved(&self, by: Offset) -> Option<Self> {
        let offset = self.offset + by;
        let bounds = self.block.0.bounds.translate_offset(offset);
        [bounds.left(), bounds.top(), bounds.right(), bounds.bottom()]
            .iter()
            .all(|edge| edge.is_finite())
            .then(|| Self {
                offset,
                ..self.clone()
            })
    }
}

/// A run of a text, where the text has it.
#[derive(Debug, Clone, Copy)]
pub struct PlacedTextRun<'a> {
    run: &'a TextRun,
    at: &'a PlacedTextBlock,
}

impl<'a> PlacedTextRun<'a> {
    /// The run's text.
    #[must_use]
    pub fn text(&self) -> &'a str {
        &self.run.parts.text
    }

    /// Its bytes in the field's value.
    #[must_use]
    pub fn byte_range(&self) -> Range<usize> {
        let range = self.run.byte_range();
        self.at.start + range.start..self.at.start + range.end
    }

    /// The visual line it lies on.
    #[must_use]
    pub fn line(&self) -> usize {
        self.at.line + self.run.parts.line
    }

    /// Its direction.
    #[must_use]
    pub fn direction(&self) -> TextDirection {
        self.run.parts.direction
    }

    /// Its bounds in the field's coordinate space.
    #[must_use]
    pub fn rect(&self) -> Rect<f64> {
        self.run.parts.rect.translate_offset(self.at.offset)
    }

    /// Each character's length in UTF-8 bytes.
    #[must_use]
    pub fn character_lengths(&self) -> &'a [u8] {
        &self.run.parts.character_lengths
    }

    /// Each character's offset from the run's start edge.
    #[must_use]
    pub fn character_positions(&self) -> &'a [f32] {
        &self.run.parts.character_positions
    }

    /// Each character's advance.
    #[must_use]
    pub fn character_widths(&self) -> &'a [f32] {
        &self.run.parts.character_widths
    }

    /// The characters that start a word.
    #[must_use]
    pub fn word_starts(&self) -> &'a [u8] {
        &self.run.parts.word_starts
    }

    /// How many characters it holds.
    #[must_use]
    pub fn character_count(&self) -> usize {
        self.run.parts.character_lengths.len()
    }

    /// The byte of the field's value before `character`, or after the last
    /// character when `character` is the count.
    fn byte_offset(&self, character: usize) -> Option<usize> {
        let lengths = self.character_lengths().get(..character)?;
        let before: usize = lengths.iter().map(|&length| usize::from(length)).sum();
        Some(self.byte_range().start + before)
    }

    /// The character that starts at byte `byte` of the field's value, or the
    /// count when `byte` is the run's end. `None` inside a character or
    /// outside the run.
    fn character_at(&self, byte: usize) -> Option<usize> {
        let mut at = self.byte_range().start;
        for (character, &length) in self.character_lengths().iter().enumerate() {
            if at == byte {
                return Some(character);
            }
            at += usize::from(length);
        }
        (at == byte).then_some(self.character_count())
    }
}

/// A field's text as runs, and its selection.
///
/// Runs cover the value from its first byte without gaps, on lines that
/// never go back. An empty field holds one empty run, so its caret has a
/// node to sit on.
#[derive(Debug, Clone, PartialEq)]
pub struct TextContent {
    /// One at least.
    blocks: Box<[PlacedTextBlock]>,
    selection: Option<TextRunSelection>,
    /// A list a block.
    identities: Option<Box<[Arc<[SemanticsRegionId]>]>>,
}

impl TextContent {
    /// The content of `runs`, with no selection.
    ///
    /// # Errors
    ///
    /// Those of [`TextBlock::try_new`].
    pub fn try_new(runs: Vec<TextRun>) -> Result<Self, TextRunError> {
        Self::of_blocks([(TextBlock::try_new(runs)?, Offset::ZERO)])
    }

    /// The content of `blocks`, each with where its origin lies, one after the other: the bytes
    /// and the lines of a block follow those of the one before it. With no selection.
    ///
    /// # Errors
    ///
    /// [`TextRunError::NoRuns`] for no block, [`TextRunError::NonFiniteGeometry`], and
    /// [`TextRunError::EmptyBlock`] for a block without text that another follows.
    pub fn of_blocks(
        blocks: impl IntoIterator<Item = (TextBlock, Offset)>,
    ) -> Result<Self, TextRunError> {
        let blocks = blocks.into_iter();
        let mut placed: Vec<PlacedTextBlock> = Vec::with_capacity(blocks.size_hint().0);
        for (block, offset) in blocks {
            let (start, line, first_run) = match placed.last() {
                None => (0, 0, 0),
                Some(before) => {
                    let last = before.block.last();
                    let end = before.start + last.byte_range().end;
                    if end == before.start {
                        let run = before.first_run;
                        return Err(TextRunError::EmptyBlock { run });
                    }
                    let runs = before.first_run + before.block.run_count();
                    (end, before.line + last.parts.line + 1, runs)
                }
            };
            let block = PlacedTextBlock {
                block,
                start,
                line,
                offset,
                first_run,
            };
            if block.moved(Offset::ZERO).is_none() {
                return Err(TextRunError::NonFiniteGeometry);
            }
            placed.push(block);
        }
        if placed.is_empty() {
            return Err(TextRunError::NoRuns);
        }
        Ok(Self {
            blocks: placed.into_boxed_slice(),
            selection: None,
            identities: None,
        })
    }

    /// This content with `selection`.
    ///
    /// # Errors
    ///
    /// [`TextRunError::PositionOutOfRange`] when either end names a run or a
    /// character past the run's end.
    pub fn with_selection(mut self, selection: TextRunSelection) -> Result<Self, TextRunError> {
        self.byte_offset(selection.anchor)?;
        self.byte_offset(selection.focus)?;
        self.selection = Some(selection);
        Ok(self)
    }

    /// This content published under `identities`, a list a block with one per
    /// run in order: the pipeline assigns them from the presentation's identity
    /// source, and gives a block it had before the list it had.
    ///
    /// # Errors
    ///
    /// [`TextRunError::IdentityCountMismatch`].
    pub fn with_run_identities(
        mut self,
        identities: Vec<Arc<[SemanticsRegionId]>>,
    ) -> Result<Self, TextRunError> {
        let counts = self.blocks.iter().map(|block| block.block.run_count());
        if !counts.eq(identities.iter().map(|ids| ids.len())) {
            return Err(TextRunError::IdentityCountMismatch {
                runs: self.run_count(),
                identities: identities.iter().map(|ids| ids.len()).sum(),
            });
        }
        self.identities = Some(identities.into_boxed_slice());
        Ok(self)
    }

    /// The blocks, in order.
    #[must_use]
    pub fn blocks(&self) -> &[PlacedTextBlock] {
        &self.blocks
    }

    /// The runs, in order.
    pub fn runs(&self) -> impl DoubleEndedIterator<Item = PlacedTextRun<'_>> + Clone {
        self.blocks.iter().flat_map(PlacedTextBlock::runs)
    }

    /// How many runs it holds, one at least.
    #[must_use]
    pub fn run_count(&self) -> usize {
        let last = self.blocks.last();
        last.map_or(0, |block| block.first_run + block.block.run_count())
    }

    /// Run `index`, or `None` past the last one.
    #[must_use]
    pub fn run(&self, index: usize) -> Option<PlacedTextRun<'_>> {
        let (at, within) = self.place_of(index)?;
        let at = &self.blocks[at];
        let run = &at.block.0.runs[within];
        Some(PlacedTextRun { run, at })
    }

    /// The block that holds run `index`, and the run in it.
    fn place_of(&self, index: usize) -> Option<(usize, usize)> {
        let after = self
            .blocks
            .partition_point(|block| block.first_run <= index);
        let at = after.checked_sub(1)?;
        let within = index - self.blocks[at].first_run;
        (within < self.blocks[at].block.run_count()).then_some((at, within))
    }

    /// The selection, if any.
    #[must_use]
    pub fn selection(&self) -> Option<TextRunSelection> {
        self.selection
    }

    /// The identities the runs publish under, in order, once assigned.
    pub fn run_identities(
        &self,
    ) -> Option<impl DoubleEndedIterator<Item = AccessibilityNodeId> + Clone + '_> {
        let identities = self.identities.as_deref()?;
        let ids = identities.iter().flat_map(|ids| ids.iter());
        Some(ids.map(|id| id.accessibility_id()))
    }

    /// The identity run `index` publishes under, once assigned.
    #[must_use]
    pub fn run_identity(&self, index: usize) -> Option<AccessibilityNodeId> {
        let (block, within) = self.place_of(index)?;
        let ids = self.identities.as_deref()?.get(block)?;
        Some(ids.get(within)?.accessibility_id())
    }

    /// The runs whose nodes may differ from the ones they had in `before`, with their
    /// identities: all but those of a block that both hold under the same identities in the
    /// same place.
    pub(crate) fn runs_since<'a>(
        &'a self,
        before: Option<&'a Self>,
    ) -> impl Iterator<Item = (usize, PlacedTextRun<'a>)> {
        let same = |at: usize, was: usize| {
            let Some(before) = before else { return false };
            let (Some(ids), Some(old_ids)) = (&self.identities, &before.identities) else {
                return false;
            };
            let (block, old) = (&self.blocks[at], &before.blocks[was]);
            block.block.is(&old.block)
                && block.offset == old.offset
                && Arc::ptr_eq(&ids[at], &old_ids[was])
        };
        let (count, old_count) = (self.blocks.len(), before.map_or(0, |old| old.blocks.len()));
        let shorter = count.min(old_count);
        let head = (0..shorter).take_while(|&at| same(at, at)).count();
        let tail = (1..=shorter - head)
            .take_while(|from_end| same(count - from_end, old_count - from_end))
            .count();
        self.blocks[head..count - tail]
            .iter()
            .flat_map(|block| (block.first_run..).zip(block.runs()))
    }

    /// The byte of the field's value at `position`.
    ///
    /// # Errors
    ///
    /// [`TextRunError::PositionOutOfRange`].
    pub fn byte_offset(&self, position: TextRunPosition) -> Result<usize, TextRunError> {
        self.run(position.run)
            .and_then(|run| run.byte_offset(position.character))
            .ok_or(TextRunError::PositionOutOfRange {
                run: position.run,
                character: position.character,
            })
    }

    /// The runs of the last block that starts at or before byte `byte`, and those after it,
    /// each with its index.
    fn runs_from(&self, byte: usize) -> impl Iterator<Item = (usize, PlacedTextRun<'_>)> {
        // Each block but the last holds text (`of_blocks`), so no two start at one byte.
        let after = self.blocks.partition_point(|block| block.start <= byte);
        self.blocks[after.saturating_sub(1)..]
            .iter()
            .flat_map(|block| (block.first_run..).zip(block.runs()))
    }

    /// The position of byte `byte` of the field's value: the start of the run
    /// that begins there, or the end of the last run at the value's end.
    /// `None` inside a character or past the end.
    #[must_use]
    pub fn position_at(&self, byte: usize) -> Option<TextRunPosition> {
        let last = self.run_count() - 1;
        self.runs_from(byte)
            .take_while(|(_, run)| run.byte_range().start <= byte)
            .find_map(|(index, run)| {
                let range = run.byte_range();
                let reaches = range.contains(&byte)
                    || (byte == range.end && (index == last || range.is_empty()));
                reaches
                    .then(|| run.character_at(byte))
                    .flatten()
                    .map(|character| TextRunPosition::new(index, character))
            })
    }

    /// The position of the published character boundary at or before byte
    /// `byte`: a byte inside a character snaps to that character's start, and
    /// one past the text's end to the end. `None` only for content with no
    /// runs.
    #[must_use]
    pub fn position_at_or_before(&self, byte: usize) -> Option<TextRunPosition> {
        let (index, run) = self
            .runs_from(byte)
            .take_while(|(_, run)| run.byte_range().start <= byte)
            .last()?;
        let mut at = run.byte_range().start;
        let mut character = 0;
        for &length in run.character_lengths() {
            let next = at.saturating_add(usize::from(length));
            if next > byte {
                break;
            }
            at = next;
            character += 1;
        }
        Some(TextRunPosition::new(index, character))
    }

    /// `selection` in bytes of the field's value.
    ///
    /// # Errors
    ///
    /// [`TextRunError::PositionOutOfRange`].
    pub fn selection_bytes(
        &self,
        selection: TextRunSelection,
    ) -> Result<crate::TextSelection, TextRunError> {
        Ok(crate::TextSelection {
            anchor: self.byte_offset(selection.anchor)?,
            focus: self.byte_offset(selection.focus)?,
        })
    }

    /// This content with its geometry carried through `transform`, from the
    /// space of the render object that declared it into the space its node
    /// is published in: each run's bounds become the box around its moved
    /// corners, and positions and widths scale with the transform's
    /// horizontal scale. `None` when the moved geometry is not finite.
    ///
    /// A translation keeps the blocks; another transform builds them again.
    #[must_use]
    pub fn transformed(&self, transform: &Matrix4) -> Option<Self> {
        let blocks: Option<Box<[_]>> = match transform.as_translation() {
            Some((x, y)) => {
                let by = Offset::new(x, y);
                self.blocks.iter().map(|block| block.moved(by)).collect()
            }
            None => self
                .blocks
                .iter()
                .map(|block| transformed(block, transform))
                .collect(),
        };
        Some(Self {
            blocks: blocks?,
            selection: self.selection,
            identities: self.identities.clone(),
        })
    }

    /// Moves every run by `by`.
    pub(crate) fn translate(&mut self, by: Offset) {
        for block in &mut self.blocks {
            block.offset += by;
        }
    }
}

/// `block` with every run carried through `transform`.
fn transformed(block: &PlacedTextBlock, transform: &Matrix4) -> Option<PlacedTextBlock> {
    let point = |x: f64, y: f64| {
        let (x, y) = transform.transform_point(x, y);
        (x.is_finite() && y.is_finite()).then_some((x, y))
    };
    let (origin_x, origin_y) = point(0.0, 0.0)?;
    let (unit_x, unit_y) = point(1.0, 0.0)?;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "AccessKit's character metrics are f32; the scale is checked finite after"
    )]
    let scale = (unit_x - origin_x).hypot(unit_y - origin_y) as f32;
    if !scale.is_finite() {
        return None;
    }
    let mut runs = Vec::with_capacity(block.block.run_count());
    for run in block.runs() {
        let rect = run.rect();
        let corners = [
            point(rect.left(), rect.top())?,
            point(rect.right(), rect.top())?,
            point(rect.right(), rect.bottom())?,
            point(rect.left(), rect.bottom())?,
        ];
        let (mut left, mut top, mut right, mut bottom) = (
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        );
        for (x, y) in corners {
            left = left.min(x);
            top = top.min(y);
            right = right.max(x);
            bottom = bottom.max(y);
        }
        let mut parts = run.run.parts.clone();
        parts.rect = Rect::from_ltrb(left, top, right, bottom);
        for metric in parts
            .character_positions
            .iter_mut()
            .chain(&mut parts.character_widths)
        {
            *metric *= scale;
            if !metric.is_finite() {
                return None;
            }
        }
        runs.push(TextRun { parts });
    }
    Some(PlacedTextBlock {
        block: TextBlock::try_new(runs).ok()?,
        offset: Offset::ZERO,
        ..block.clone()
    })
}
