//! What a press in a field does: how much of the text it selects by its place in a run of
//! clicks, and what its contact does as it moves.

use std::time::Duration;

use flui_foundation::geometry::Offset;
use flui_interaction::gesture::GestureSettingsProvider;
use flui_platform::input::pointer::{PointerId, PointerPress, PointerSource};
use flui_platform::{EventTime, TargetPlatform};

/// The contact a press in the field put down, while the field follows it.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct SelectionDrag {
    pub(super) contact: PointerId,
    /// Whether the contact is a touch, whose release shows the handles.
    pub(super) touch: bool,
    /// What its press selected, and it selects by as it moves.
    pub(super) unit: PressUnit,
    pub(super) motion: ContactMotion,
}

impl SelectionDrag {
    /// Whether the contact is the field's once it leaves a tap's reach: it selects, and what is
    /// around the field gets none of it. A finger that did not tap twice is not: it scrolls the
    /// page, or the field.
    pub(super) fn takes_its_contact(&self) -> bool {
        match self.motion {
            ContactMotion::Selects { held_at, .. } => !self.touch && held_at.is_none(),
            ContactMotion::DragsWord { held_at, .. } => held_at.is_none(),
            ContactMotion::Scrolls { .. } => false,
        }
    }
}

/// What a contact in the field does as it moves.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum ContactMotion {
    /// Extends the selection from the `anchor` its press left, which stays selected: the
    /// start and the end of a word or more, or twice where it placed the caret. A press at
    /// `held_at` that a widget of a placeholder takes selects nothing while it
    /// can still be that widget's tap: `None` for any other, and once it moved
    /// out of a tap's reach.
    Selects {
        anchor: (usize, usize),
        held_at: Option<Offset<f64>>,
    },
    /// Goes on by word from the `word` a touch's double tap selected, as a long press of it
    /// does ([`FieldHandles::word_drag_started`](super::handles::FieldHandles::word_drag_started)).
    /// While it is within a tap's reach of `held_at`, where it went down, it moves nothing: a
    /// finger is seldom still between down and up. `None` once it left that reach.
    DragsWord {
        word: (usize, usize),
        held_at: Option<Offset<f64>>,
    },
    /// Scrolls a field of many lines. It places the caret when it lifts within
    /// a tap's reach of `tap`, where it went down: `None` once it left that
    /// reach, and for a contact that caught the field still scrolling.
    Scrolls { tap: Option<Offset<f64>> },
}

/// How much of the text a press selects: by its place in a run of clicks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PressUnit {
    /// Nothing: it places the caret.
    Character,
    Word,
    /// The line as it is wrapped.
    Line,
    /// The text up to a break and the break; in a field of one line all of it.
    Paragraph,
}

impl PressUnit {
    /// What the press at place `count` of a run, from 1, selects. A run longer than three goes
    /// on by paragraph on Apple platforms, by word and by paragraph in turn on Windows, and
    /// begins again elsewhere (Flutter 3.50.2, `_getEffectiveConsecutiveTapCount`). Linux
    /// takes a line where the others take a paragraph.
    pub(super) fn of(count: u32, platform: TargetPlatform, one_line: bool) -> Self {
        let place = match platform {
            TargetPlatform::MacOS | TargetPlatform::iOS => count.min(3),
            TargetPlatform::Windows if count > 3 => 2 + count % 2,
            TargetPlatform::Windows => count,
            _ => count.saturating_sub(1) % 3 + 1,
        };
        match place {
            0 | 1 => Self::Character,
            2 => Self::Word,
            _ if platform == TargetPlatform::Linux && !one_line => Self::Line,
            _ => Self::Paragraph,
        }
    }
}

/// The last press of a run of clicks in one place. The double-tap recognizer finds the second,
/// and the field counts on from it.
#[derive(Clone, Copy)]
pub(super) struct PressRun {
    /// The place of the press in the run, from 1.
    pub(super) count: u32,
    pub(super) pointer: PointerSource,
    pub(super) position: Offset<f64>,
    pub(super) down: EventTime,
    /// When it was let go: when it went down, until then.
    pub(super) up: EventTime,
    /// Whether it extended the selection with Shift. Such a press selects nothing by its place.
    pub(super) extends: bool,
}

impl PressRun {
    pub(super) fn new(
        count: u32,
        press: &PointerPress,
        position: Offset<f64>,
        extends: bool,
    ) -> Self {
        Self {
            count,
            pointer: press.pointer,
            position,
            down: press.sample.time,
            up: press.sample.time,
            extends,
        }
    }

    /// Whether `press` is the next of this run. The run begins at the second click, which the
    /// double-tap recognizer finds, so nothing goes on with a single one.
    pub(super) fn goes_on_with(
        &self,
        press: &PointerPress,
        position: Offset<f64>,
        settings: &GestureSettingsProvider,
    ) -> bool {
        let kind = press.pointer.kind;
        let since = |time: EventTime| {
            Duration::from_nanos(press.sample.time.as_nanos().saturating_sub(time.as_nanos()))
        };
        self.count > 1
            && kind == self.pointer.kind
            && press.pointer.device == self.pointer.device
            && settings.snapshot_for(kind).continues_taps(
                kind,
                since(self.down),
                since(self.up),
                position - self.position,
            )
    }
}
