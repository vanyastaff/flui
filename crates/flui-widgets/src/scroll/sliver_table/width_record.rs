//! The content widths of a table's columns: what they were measured by, and when they close.

use std::any::Any;
use std::cell::RefCell;
use std::rc::{Rc, Weak};

use flui_foundation::TextDirection;
use flui_objects::{ColumnContent, SubtreeAnchor, TrackSize};
use flui_painting::TextSizing;
use flui_painting::typography::TextOverflow;
use flui_platform::Locale;
use flui_rendering::layout::Source as _;
use flui_rendering::pipeline::PipelineCell;
use flui_scheduler::PostFrameHandle;
use flui_view::BuildContext;
use flui_view::environment::MediaQuery;
use flui_view::prelude::*;

use crate::text::{AmbientText, TextBreaks};
use crate::{
    DefaultTextBreaks, DefaultTextLimits, DefaultTextStyle, Directionality, Localizations,
};

/// A value the columns were measured by, compared with the one of the next build.
pub(super) trait MeasuredBy: Any {
    fn is_same(&self, other: &dyn MeasuredBy) -> bool;
}

impl<T: PartialEq + 'static> MeasuredBy for T {
    fn is_same(&self, other: &dyn MeasuredBy) -> bool {
        let other = (other as &dyn Any).downcast_ref::<T>(); // the caller's type is erased by `SliverTable::measured_by`
        other.is_some_and(|other| self == other)
    }
}

/// Whether a column is as wide as its content.
pub(super) fn is_by_content(columns: &[TrackSize]) -> bool {
    columns.iter().any(TrackSize::reads_content)
}

/// Everything the widths of one record depend on, the content of the cells apart.
struct Inputs {
    columns: Rc<[TrackSize]>,
    /// None where no column is as wide as its content.
    cells: Option<CellInputs>,
}

/// What the cells are laid out by.
struct CellInputs {
    given: Rc<[Rc<dyn MeasuredBy>]>,
    /// Whether there are cells that are only measured. They are views, which nothing compares.
    has_widest: bool,
    text: Option<AmbientText>,
    /// The width a text needs at least has room for an ellipsis. The line limit changes no width.
    text_overflow: Option<TextOverflow>,
    /// The width a text needs at least is of its longest part.
    text_breaks: Option<TextBreaks>,
    text_sizing: Option<TextSizing>,
    font_weight_adjustment: Option<i32>,
    locale: Option<Locale>,
    text_direction: Option<TextDirection>,
}

impl Inputs {
    fn read(
        columns: &Rc<[TrackSize]>,
        given: &[Rc<dyn MeasuredBy>],
        has_widest: bool,
        ctx: &dyn BuildContext,
    ) -> Self {
        let is_by_content = is_by_content(columns);
        Self {
            columns: Rc::clone(columns),
            cells: is_by_content.then(|| CellInputs::read(given, has_widest, ctx)),
        }
    }

    fn is_same(&self, other: &Self) -> bool {
        self.columns == other.columns
            && match (&self.cells, &other.cells) {
                (Some(one), Some(another)) => one.is_same(another),
                (None, None) => true,
                _ => false,
            }
    }
}

impl CellInputs {
    fn read(given: &[Rc<dyn MeasuredBy>], has_widest: bool, ctx: &dyn BuildContext) -> Self {
        Self {
            given: given.into(),
            has_widest,
            text: ctx.depend_on::<DefaultTextStyle, _>(DefaultTextStyle::ambient),
            text_overflow: ctx
                .depend_on::<DefaultTextLimits, _>(DefaultTextLimits::limits)
                .and_then(|limits| limits.overflow),
            text_breaks: ctx.depend_on::<DefaultTextBreaks, _>(DefaultTextBreaks::breaks),
            text_sizing: MediaQuery::text_sizing_of(ctx),
            font_weight_adjustment: MediaQuery::font_weight_adjustment_of(ctx),
            locale: Localizations::maybe_locale_of(ctx),
            text_direction: Directionality::maybe_of(ctx),
        }
    }

    fn is_same(&self, other: &Self) -> bool {
        let same_given = self.given.len() == other.given.len()
            && std::iter::zip(&*self.given, &*other.given)
                .all(|(one, another)| (**one).is_same(&**another));
        same_given
            && self.has_widest == other.has_widest
            && self.text == other.text
            && self.text_overflow == other.text_overflow
            && self.text_breaks == other.text_breaks
            && self.text_sizing == other.text_sizing
            && self.font_weight_adjustment == other.font_weight_adjustment
            && self.locale == other.locale
            && self.text_direction == other.text_direction
    }
}

/// The record of the present [`Inputs`], open until the rows that measured it filled a window, and
/// closed from the start where no column is as wide as its content.
pub(super) struct WidthRecord(Rc<Shared>);

struct Shared {
    present: RefCell<Option<(Rc<Inputs>, ColumnContent)>>,
    /// The sliver of the data rows.
    rows: SubtreeAnchor,
    pipeline: Option<PipelineCell>,
    post_frame: Option<PostFrameHandle>,
}

impl WidthRecord {
    pub(super) fn new(pipeline: Option<PipelineCell>, post_frame: Option<PostFrameHandle>) -> Self {
        Self(Rc::new(Shared {
            present: RefCell::new(None),
            rows: SubtreeAnchor::new(),
            pipeline,
            post_frame,
        }))
    }

    /// Where the sliver of the data rows publishes itself.
    pub(super) fn rows(&self) -> SubtreeAnchor {
        self.0.rows.clone()
    }

    /// The record the rows of this build lay their columns out by: the one there is, or a new one
    /// when something it was measured by changed.
    pub(super) fn content(
        &self,
        columns: &Rc<[TrackSize]>,
        given: &[Rc<dyn MeasuredBy>],
        has_widest: bool,
        ctx: &dyn BuildContext,
    ) -> ColumnContent {
        let inputs = Inputs::read(columns, given, has_widest, ctx);
        // Cloned out, as the comparison runs code of the application.
        let present = self.0.present.borrow().clone();
        if let Some((measured_by, content)) = present
            && measured_by.is_same(&inputs)
        {
            return content;
        }
        let content = ColumnContent::new();
        if inputs.cells.is_some() {
            self.0.close_once_measured(&content);
        } else {
            content.close();
        }
        let present = (Rc::new(inputs), content.clone());
        // The value replaced is dropped last: its drop is code of the application.
        drop(self.0.present.replace(Some(present)));
        content
    }
}

impl Shared {
    /// Closes `content` after the frame that measured a window of rows by it. The rows may arrive
    /// by a scroll that rebuilds no table, so each frame is asked until then.
    fn close_once_measured(self: &Rc<Self>, content: &ColumnContent) {
        let Some(post_frame) = &self.post_frame else {
            return;
        };
        let (table, content): (Weak<Self>, _) = (Rc::downgrade(self), content.clone());
        // A refusal is the end of the runtime, and of the table with it.
        let _ = post_frame.schedule(move |_| {
            let Some(table) = table.upgrade() else {
                return;
            };
            let is_present = matches!(
                &*table.present.borrow(),
                Some((_, present)) if present.is_same(&content)
            );
            if !is_present {
                return;
            }
            if table.showed_a_window() {
                content.close();
            } else {
                table.close_once_measured(&content);
            }
        });
    }

    /// Whether the rows laid out are together as tall as the viewport, or all the rows there are,
    /// and nothing in the group failed: a cell that did counts for no
    /// width, or for the one it had.
    fn showed_a_window(&self) -> bool {
        let laid_out = self.rows.get().and_then(|rows| {
            self.pipeline
                .as_ref()?
                .try_with_layout(|owner| {
                    let table = owner.render_tree().parent(rows).unwrap_or(rows);
                    if owner.layout_failed_within(table) {
                        return None;
                    }
                    owner.sliver_layout(rows)
                })
                .flatten()
        });
        laid_out.is_some_and(|(constraints, geometry)| {
            let extent = geometry.cache_extent;
            extent > 0.0
                && (extent >= constraints.viewport_main_axis_extent
                    || extent >= geometry.scroll_extent)
        })
    }
}
