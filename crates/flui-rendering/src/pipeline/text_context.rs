//! The UI runtime's text context, lent to layout and paint (ADR-0416 §3).
//!
//! A UI runtime owns one [`TextContext`] over the app's font collection and every
//! presentation's [`PipelineOwner`](super::PipelineOwner) holds a
//! [`TextContextHandle`] to it. Layout, intrinsic, dry-layout and
//! dry-baseline contexts lend it to a render object as a [`TextContextMut`], a scoped
//! loan taken from `&mut` context. Raw query methods and erased layout hooks
//! receive the same complete mutable capability: a text loan cannot remain in
//! use across a child query through that context. Drivers keep [`TextSource`]
//! internally rather than exposing an independent source at those boundaries.
//! Paint contexts lend it the same way, and a custom painter's context lends
//! its node's; a paint hook holds no child query, so `paint_raw` receives the
//! opaque source the blanket hands to the `PaintContext`.
//!
//! The one `RefCell` sits between the UI runtime and its pipelines, not on a
//! render object: it is borrowed once per measurement, on the owner thread,
//! and an independently captured alias can still try to overlap a loan.
//! Acquisition then returns [`crate::RenderError::TextContextBusy`], without
//! poisoning the node or creating native preparation debt. No operation waits
//! for or automatically retries the competing loan.
//!
//! Every loan a pipeline's walk makes records the node it was made for
//! (a [`NodeRecord`]): those are the nodes whose layout or paint depends on the
//! font collection, and the ones the pipeline lays out and paints again when a
//! face is registered on it (`PipelineOwner::apply_font_change`). A render object
//! needs no code for this; measuring through the context is the opt-in.

use std::cell::{RefCell, RefMut};
use std::fmt;
use std::ops::Deref;
use std::rc::Rc;

use flui_foundation::RenderId;
use flui_foundation::geometry::DevicePixelRatio;
use flui_painting::typography::TextLanguage;
use flui_painting::{FontCollection, TextContext, TextMeasurement, TextSizing};

use super::node_record::NodeRecord;

/// A UI runtime's text context, shared with each presentation's pipeline.
///
/// Cloning shares the context. `!Send`, like the UI runtime and pipeline owners
/// that hold it. A render object measures through the [`TextContextMut`] its layout
/// context lends; `ptr_eq` and `with`, under the `testing` feature, let a
/// test compare handles and inspect the context.
#[derive(Clone)]
pub struct TextContextHandle(Rc<RefCell<TextContext>>);

impl TextContextHandle {
    /// A handle over `context`.
    #[must_use]
    pub fn new(context: TextContext) -> Self {
        Self(Rc::new(RefCell::new(context)))
    }

    /// A context over a font collection of its own, holding only the bundled
    /// faces, for a pipeline that is a UI runtime by itself: a hot-reload plugin
    /// image, or a test with no app behind it. A UI runtime's presentations share
    /// the context the UI runtime builds over the app's collection instead, so a
    /// face the app registers reaches their layout.
    #[must_use]
    pub fn standalone() -> Self {
        Self::new(TextContext::new(&FontCollection::new()))
    }

    /// The source a layout or query context lends this context through, so a
    /// test can drive a raw entry point such as
    /// [`RenderEntry::layout_leaf_only`](crate::storage::RenderEntry::layout_leaf_only).
    /// A loan through it records no node.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn source(&self) -> TextSource<'_> {
        TextSource::unrecorded(&self.0)
    }

    /// Whether `a` and `b` share one context.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn ptr_eq(a: &Self, b: &Self) -> bool {
        Rc::ptr_eq(&a.0, &b.0)
    }

    /// Runs `f` on the context.
    ///
    /// # Panics
    ///
    /// If the context is already lent, which only a measurement that
    /// re-enters another on the same UI runtime could cause.
    #[cfg(any(test, feature = "testing"))]
    pub fn with<R>(&self, f: impl FnOnce(&mut TextContext) -> R) -> R {
        f(&mut self.0.borrow_mut())
    }

    /// Runs `f` on the context, or returns `None` while it is lent: a caller
    /// outside layout, such as the scene assembly that shapes the performance
    /// overlay's readout, skips its work rather than wait or panic.
    ///
    /// The loan records no node, so a font change lays nothing out again on
    /// its account: a caller that shapes through it reshapes on its own
    /// schedule.
    pub fn try_with<R>(&self, f: impl FnOnce(&mut TextContext) -> R) -> Option<R> {
        let mut context = self.0.try_borrow_mut().ok()?;
        Some(f(&mut context))
    }

    /// The shared cell layout borrows from.
    pub(crate) fn cell(&self) -> &RefCell<TextContext> {
        &self.0
    }

    /// The generation of the collection the context was built over, or
    /// `None` while the context is lent: a caller outside a measurement
    /// asks again later rather than wait or panic.
    pub(crate) fn fonts_generation(&self) -> Option<u64> {
        self.0
            .try_borrow()
            .ok()
            .map(|context| context.fonts().generation())
    }
}

impl fmt::Debug for TextContextHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Format only copied metadata: the formatter can reenter measurement.
        let is_lent = self.0.try_borrow_mut().is_err();
        f.debug_struct("TextContextHandle")
            .field("id", &Rc::as_ptr(&self.0))
            .field("lent", &is_lent)
            .finish()
    }
}

/// A pipeline's hold on its UI runtime's text context, for as long as it has render objects that
/// measure through it. Dropped after them, it has the context let go of the texts they gave back:
/// no frame of theirs follows to do it, and another presentation's may not come for long.
pub(super) struct PipelineText(TextContextHandle);

impl PipelineText {
    pub(super) fn new(text: TextContextHandle) -> Self {
        Self(text)
    }

    /// [`TextContext::trim`], unless the context is lent: the next frame's trim does it then.
    pub(super) fn trim(&self) {
        self.0.try_with(TextContext::trim);
    }
}

impl Deref for PipelineText {
    type Target = TextContextHandle;

    fn deref(&self) -> &TextContextHandle {
        &self.0
    }
}

impl Drop for PipelineText {
    fn drop(&mut self) {
        self.trim();
    }
}

/// A pipeline's device pixel ratio and the record its reads go into (ADR-0425 §5).
#[derive(Clone, Copy)]
pub(crate) struct RatioLender<'a> {
    ratio: DevicePixelRatio,
    readers: &'a NodeRecord,
}

impl<'a> RatioLender<'a> {
    pub(crate) fn new(ratio: DevicePixelRatio, readers: &'a NodeRecord) -> Self {
        Self { ratio, readers }
    }
}

/// A pipeline's text context and device pixel ratio, with the records their reads
/// go into, as a layout, paint or query walk carries them: it mints a
/// [`TextSource`] per node.
#[derive(Clone, Copy)]
pub(crate) struct TextLender<'a> {
    cell: &'a RefCell<TextContext>,
    measurers: &'a NodeRecord,
    sizing: &'a TextSizing,
    ratio: RatioLender<'a>,
}

impl<'a> TextLender<'a> {
    pub(crate) fn new(
        cell: &'a RefCell<TextContext>,
        measurers: &'a NodeRecord,
        sizing: &'a TextSizing,
        ratio: RatioLender<'a>,
    ) -> Self {
        Self {
            cell,
            measurers,
            sizing,
            ratio,
        }
    }

    /// The source `node`'s contexts lend through; a loan and a read of the ratio
    /// record `node`.
    pub(crate) fn source(self, node: RenderId) -> TextSource<'a> {
        TextSource {
            cell: self.cell,
            measured: Some((self.measurers, node)),
            sizing: Some(self.sizing),
            ratio: self.ratio.ratio,
            ratio_readers: Some(self.ratio.readers),
        }
    }
}

/// The UI runtime's text context and the presentation's device pixel ratio, as a
/// layout or query walk carries them to a node.
///
/// Driver construction data, opaque outside this crate. Raw query and erased
/// layout hooks receive complete mutable contexts, without source extraction.
/// A separately constructed context can share this source; its text acquisition
/// refuses an overlap with [`crate::RenderError::TextContextBusy`].
///
/// `tests/compile_fail/text_source_lends_no_cell.rs` pins the diagnostic (`tests/compile_fail.rs`).
///
/// A driver can forward the opaque source without opening a loan:
///
/// ```
/// fn hold(source: flui_rendering::TextSource<'_>) {
///     let _loan = source;
/// }
/// ```
#[derive(Clone, Copy)]
pub struct TextSource<'a> {
    cell: &'a RefCell<TextContext>,
    /// The record a loan goes into and the node it is made for; `None` for a
    /// test's source, which belongs to no walk.
    measured: Option<(&'a NodeRecord, RenderId)>,
    sizing: Option<&'a TextSizing>,
    /// The ratio a layout context answers; [`DevicePixelRatio::ONE`] for a
    /// test's source.
    ratio: DevicePixelRatio,
    /// The record a read of `ratio` goes into, for the node `measured` names.
    ratio_readers: Option<&'a NodeRecord>,
}

impl<'a> TextSource<'a> {
    /// A source whose loans record nothing, at a ratio of one.
    #[cfg(any(test, feature = "testing"))]
    fn unrecorded(cell: &'a RefCell<TextContext>) -> Self {
        Self {
            cell,
            measured: None,
            sizing: None,
            ratio: DevicePixelRatio::ONE,
            ratio_readers: None,
        }
    }

    /// The cell a context borrows from.
    pub(crate) fn cell(self) -> &'a RefCell<TextContext> {
        self.cell
    }
}

impl fmt::Debug for TextSource<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextSource")
            .field("context", &std::ptr::from_ref(self.cell))
            .field("node", &self.measured.map(|(_, node)| node))
            .field("ratio", &self.ratio)
            .finish()
    }
}

/// The presentation's device pixel ratio, read by a layout context for its node:
/// the read records the node, so a change of ratio lays it out again
/// (`PipelineOwner::set_device_pixel_ratio`, ADR-0425 §5).
pub(crate) fn read_ratio(source: TextSource<'_>) -> DevicePixelRatio {
    if let (Some(readers), Some((_, node))) = (source.ratio_readers, source.measured) {
        readers.note(node);
    }
    source.ratio
}

/// The UI runtime's text context lent to one measurement.
///
/// Measurement binds the shared resources to this presentation's sizing policy.
/// Raw diagnostic shaping explicitly chooses fixed logical sizes.
pub struct TextContextMut<'a>(RefMut<'a, TextContext>, TextSizing, Option<TextLanguage>);

impl TextContextMut<'_> {
    /// The loan for text that is in `language` where it names none.
    pub(crate) fn in_language(mut self, language: Option<TextLanguage>) -> Self {
        self.2 = language;
        self
    }

    /// Measure through this presentation's explicit numeric authority, in the language of the loan
    /// where the text names none.
    pub fn measurement(&mut self) -> TextMeasurement<'_> {
        TextMeasurement::new(&mut self.0, &self.1).default_language(self.2)
    }

    /// Resolve one size through an explicit override or this presentation.
    /// This performs no native call and does not mutate shaping resources.
    pub fn resolve_size(
        &self,
        request: flui_foundation::TextSizeRequest,
        sizing: Option<&TextSizing>,
    ) -> Result<flui_painting::TextResolvedSize, flui_painting::TextMeasurementError> {
        self.1.resolve_with(request, sizing)
    }

    /// Shape explicitly fixed diagnostic typography without inherited growth.
    pub fn shape_fixed(
        &mut self,
        spec: &flui_painting::parley_text::ParagraphSpec<'_>,
    ) -> Result<flui_painting::parley_text::ParagraphLayout, flui_painting::TextLayoutError> {
        self.0.shape(spec)
    }
}

impl Deref for TextContextMut<'_> {
    type Target = TextContext;

    fn deref(&self) -> &TextContext {
        &self.0
    }
}

impl fmt::Debug for TextContextMut<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("TextContextMut").field(&**self).finish()
    }
}

/// Borrows the UI runtime's context for one measurement, and records the node it
/// is lent to.
pub(crate) fn lend(source: TextSource<'_>) -> crate::RenderResult<TextContextMut<'_>> {
    let context = source
        .cell()
        .try_borrow_mut()
        .map_err(|_| crate::RenderError::TextContextBusy)?;
    if let Some((measurers, node)) = source.measured {
        measurers.note(node);
    }
    Ok(TextContextMut(
        context,
        source.sizing.cloned().unwrap_or_default(),
        None,
    ))
}

#[cfg(test)]
mod tests {
    use static_assertions::assert_not_impl_any;

    use super::{TextContextHandle, lend};

    assert_not_impl_any!(TextContextHandle: Send, Sync);

    #[test]
    fn a_clone_shares_the_context() {
        let handle = TextContextHandle::standalone();
        assert!(TextContextHandle::ptr_eq(&handle, &handle.clone()));
        assert!(!TextContextHandle::ptr_eq(
            &handle,
            &TextContextHandle::standalone()
        ));
    }

    #[test]
    fn a_loan_holds_the_shared_context_until_it_drops() {
        let handle = TextContextHandle::standalone();
        let lent = lend(handle.source()).expect("uncontended loan");
        assert!(
            handle.cell().try_borrow_mut().is_err(),
            "the loan borrows the shared context"
        );
        drop(lent);
        assert!(
            handle.cell().try_borrow_mut().is_ok(),
            "the loan ends with the TextContextMut"
        );
    }

    /// `try_with` declines while a measurement holds the context, rather
    /// than panic, and runs once the loan ends.
    #[test]
    fn try_with_declines_while_the_context_is_lent() {
        let handle = TextContextHandle::standalone();
        let lent = lend(handle.source()).expect("uncontended loan");
        assert_eq!(handle.try_with(|_| ()), None, "the context is lent");
        drop(lent);
        assert_eq!(handle.try_with(|_| 7), Some(7), "the loan has ended");
    }
}
