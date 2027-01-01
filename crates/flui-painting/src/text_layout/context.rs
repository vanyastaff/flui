//! The Parley path's text context: what one UI runtime shapes with (ADR-0416 §2, §3).
//!
//! No FLUI lock guards it: a context is owner-thread state used through `&mut`, over the shared
//! [`FontCollection`].

use std::fmt;

use flui_foundation::memory::MemoryPressureLevel;

use super::FontCollection;
use super::drawn_faces::SeenClusters;
use crate::parley_text::NoBrush;
use crate::typography::{FontWeight, SharedText, TextStyle};

/// How many moderate trims a loaded font file may go unused before one drops it.
const TRIM_MAX_AGE: u64 = 4;

/// A measurement's resolved spans: each one's text, shared with the span it was authored in, and
/// its style merged over its ancestors', in order. A measurement hands its spans on several times, and
/// the context keeps their room for the next one ([`TextContext::keep_spans`]).
pub(crate) type AuthoredSpans = Vec<(SharedText, Option<TextStyle>)>;

/// The longest text whose room is kept for the next one: a paragraph of a few lines fits.
pub(crate) const SPARE_SPAN_TEXT: usize = 4096;

/// The spans [`TextContext::keep_spans`] keeps room for at most, 12 KB of them: a line of
/// highlighted code is measured again in the room it had.
pub(crate) const SPARE_SPANS: usize = 128;

/// One UI runtime's text service: Parley's font and layout contexts over a clone
/// of the app's [`FontCollection`].
///
/// Owner-thread state, used through `&mut`. It is `Send`, so a UI runtime can be
/// built on one thread and run on another, and it holds no lock: two UI runtimes
/// shape at the same time without waiting on each other, but for characters a host draws and none was drawn of.
pub struct TextContext {
    pub(crate) fonts: FontCollection,
    /// How many measurements this context was lent for; read by tests
    /// through `testing::text_context_lends`.
    #[cfg(any(test, feature = "testing"))]
    lent: u64,
    pub(crate) font_ctx: parley::FontContext,
    /// The clusters this context has looked for a face of ([`FontCollection::cover`]).
    seen: SeenClusters,
    pub(crate) layout_ctx: parley::LayoutContext<NoBrush>,
    /// The buffers a text is laid out in when its painter gives none: the painter keeps a copy
    /// that fits, and they stay for the next text.
    pub(crate) working_layout: Option<Box<parley::Layout<NoBrush>>>,
    /// The style properties of the paragraph being shaped, its root's and then
    /// each span's in order; empty between shapings, which keep its capacity.
    pub(crate) style_scratch: Vec<parley::StyleProperty<'static, NoBrush>>,
    /// Each span of the paragraph being shaped: its byte range and where its
    /// properties end in `style_scratch`; empty between shapings.
    pub(crate) span_scratch: Vec<(std::ops::Range<usize>, usize)>,
    /// The spans the last measurement resolved, given back ([`Self::keep_spans`]): empty, their
    /// room for the next one's.
    spare_spans: AuthoredSpans,
    /// The room a paragraph of several spans has its text joined in before it
    /// is shared ([`Self::joined_text`]); empty between shapings.
    text_scratch: String,
    /// Paragraphs laid out before, by everything they were laid out from, at
    /// the collection's current generation (`parley_text::shape_cache`).
    pub(crate) shape_cache: crate::parley_text::ShapeCache,
    /// The styles labels were set in, so that the next label in one has its letters shaped alone
    /// (`parley_text::shape::prepared`).
    pub(crate) prepared: crate::parley_text::PreparedStyles,
    /// How many times this context has shaped spans, a paragraph its cache
    /// held not counted; read by tests through `testing::text_context_shapings`.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) shaped: u64,
    /// How many times this context has broken text it had shaped into lines
    /// again; read by tests through `testing::text_context_rebreaks`.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) rebroken: u64,
}

impl TextContext {
    /// A context over `fonts`: it sees every face registered on the
    /// collection, before or after this call.
    #[must_use]
    pub fn new(fonts: &FontCollection) -> Self {
        Self {
            fonts: fonts.clone(),
            #[cfg(any(test, feature = "testing"))]
            lent: 0,
            font_ctx: fonts.font_context(),
            seen: SeenClusters::default(),
            layout_ctx: parley::LayoutContext::new(),
            working_layout: None,
            style_scratch: Vec::new(),
            span_scratch: Vec::new(),
            spare_spans: AuthoredSpans::new(),
            text_scratch: String::new(),
            shape_cache: crate::parley_text::ShapeCache::default(),
            prepared: crate::parley_text::PreparedStyles::new(),
            #[cfg(any(test, feature = "testing"))]
            shaped: 0,
            #[cfg(any(test, feature = "testing"))]
            rebroken: 0,
        }
    }

    /// The room of the spans the last measurement gave back, for the next one to resolve
    /// its spans into ([`Self::keep_spans`]).
    pub(crate) fn spare_spans(&mut self) -> AuthoredSpans {
        std::mem::take(&mut self.spare_spans)
    }

    /// Keep the room of `spans`, a measurement's resolved spans, for the next measurement: that of
    /// [`SPARE_SPANS`] of them, so one long tree's does not stay held.
    pub(crate) fn keep_spans(&mut self, mut spans: AuthoredSpans) {
        spans.clear();
        spans.shrink_to(SPARE_SPANS);
        self.spare_spans = spans;
    }

    /// `spans`' texts, one after another: the text the shaping
    /// and every paragraph painted from it hold, the span's own where there is one span. A
    /// paragraph of several joins them in the context's room first, kept while it is no larger
    /// than [`SPARE_SPAN_TEXT`].
    pub(crate) fn joined_text(&mut self, spans: &[(SharedText, Option<TextStyle>)]) -> SharedText {
        if let [(only, _)] = spans {
            return only.clone();
        }
        // The room is kept empty, so it holds only these spans.
        let mut joined = std::mem::take(&mut self.text_scratch);
        joined.extend(spans.iter().map(|(text, _)| text.as_str()));
        let text = SharedText::from(&*joined);
        if joined.capacity() <= SPARE_SPAN_TEXT {
            joined.clear();
            self.text_scratch = joined;
        }
        text
    }

    /// Has a face for every character of `spans` that the host can draw, before they are shaped. A span is
    /// of the weight its style asks for, else that of `default_style`, moved by `adjustment`.
    pub(crate) fn cover(
        &mut self,
        spans: &[(SharedText, Option<TextStyle>)],
        default_style: Option<&TextStyle>,
        adjustment: i32,
    ) {
        let weight = |style: Option<&TextStyle>| style.and_then(TextStyle::font_weight);
        for (text, style) in spans {
            let asked = weight(style.as_ref()).or_else(|| weight(default_style));
            let asked = i32::from(asked.unwrap_or(FontWeight::NORMAL).value());
            // Past the medium weight a family of two answers with its bold face.
            let is_bold = asked.saturating_add(adjustment) > 500;
            let collection = &mut self.font_ctx.collection;
            (self.fonts).cover(text, is_bold, &mut self.seen, collection);
        }
    }

    /// The collection this context was built from.
    #[must_use]
    pub fn fonts(&self) -> &FontCollection {
        &self.fonts
    }

    /// Give back what shaping can rebuild: the layout scratch buffers, the
    /// laid-out paragraphs the context keeps, and the loaded font files
    /// nothing holds.
    ///
    /// [`Moderate`](MemoryPressureLevel::Moderate) drops the scratch buffers,
    /// the kept paragraphs and the font files not used for a while.
    /// [`Critical`](MemoryPressureLevel::Critical) drops every font file as
    /// well. A face a [`FontRegistry`](crate::glyphs::FontRegistry) holds keeps
    /// its data and its keys; a face nothing holds loads again, under a new
    /// blob id, on its next use.
    pub fn reclaim(&mut self, level: MemoryPressureLevel) {
        self.layout_ctx = parley::LayoutContext::new();
        self.working_layout = None;
        self.style_scratch = Vec::new();
        self.span_scratch = Vec::new();
        self.spare_spans = AuthoredSpans::new();
        self.text_scratch = String::new();
        self.shape_cache.clear();
        self.prepared = crate::parley_text::PreparedStyles::new();
        match level {
            MemoryPressureLevel::Moderate => self.font_ctx.source_cache.prune(TRIM_MAX_AGE, false),
            _ => self.font_ctx.source_cache.prune(0, true),
        }
    }

    /// Lets go of the laid-out paragraphs nothing shows, past as many as the context keeps for a page
    /// that comes back. For the end of a frame's layout, and for when the painters of a tree go: until
    /// it is called the context may keep as many as it did in all the last time, since the texts of a
    /// page taken away are nobody's before those of the page shown in its place are taken back.
    pub fn trim(&mut self) {
        self.shape_cache.trim();
    }

    /// Records one measurement made through this context. Counted only in
    /// test builds, where it shows which context a layout measured on.
    #[inline]
    #[cfg_attr(
        not(any(test, feature = "testing")),
        expect(clippy::unused_self, reason = "only test builds count the loans")
    )]
    pub(crate) fn note_lent(&mut self) {
        #[cfg(any(test, feature = "testing"))]
        {
            self.lent += 1;
        }
    }

    /// How many measurements this context was lent for.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn lends(&self) -> u64 {
        self.lent
    }
}

impl fmt::Debug for TextContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextContext")
            .field("fonts", &self.fonts)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::{AuthoredSpans, FontCollection, MemoryPressureLevel, TextContext};
    use crate::parley_text::ParagraphSpec;
    use crate::typography::{SharedText, TextOverflow, TextStyle, TextWrap};
    use flui_foundation::TextDirection;

    fn owned(texts: &[&str]) -> AuthoredSpans {
        texts
            .iter()
            .map(|text| (SharedText::from(*text), None))
            .collect()
    }

    /// A joined text is the spans' texts one after another; several spans
    /// are joined in the context's room, which is kept empty for the next
    /// shaping while it is small, and dropped past that and by a reclaim.
    #[test]
    fn a_context_joins_span_texts_in_room_it_keeps_while_small() {
        let mut ctx = TextContext::new(&FontCollection::new());
        assert_eq!(&*ctx.joined_text(&owned(&["Some words"])), "Some words");
        assert_eq!(
            ctx.text_scratch.capacity(),
            0,
            "one span is shared without the room"
        );
        assert_eq!(&*ctx.joined_text(&owned(&["Some ", "words"])), "Some words");
        assert_eq!(ctx.text_scratch, "");
        assert!(ctx.text_scratch.capacity() > 0, "the room is kept");
        assert_eq!(ctx.joined_text(&[]), "");
        for spans in [owned(&[""]), owned(&["", ""])] {
            assert_eq!(ctx.joined_text(&spans), "");
        }

        let limit = super::SPARE_SPAN_TEXT;
        let half = "a".repeat(limit / 2);
        ctx.joined_text(&owned(&[&half, &half]));
        assert!(
            ctx.text_scratch.capacity() >= limit / 2,
            "room up to the limit is kept"
        );
        let long = "a".repeat(limit);
        assert_eq!(ctx.joined_text(&owned(&[&long, "b"])).len(), limit + 1);
        assert_eq!(
            ctx.text_scratch.capacity(),
            0,
            "a long text's room is not kept"
        );

        ctx.joined_text(&owned(&["Some ", "words"]));
        ctx.reclaim(MemoryPressureLevel::Moderate);
        assert_eq!(ctx.text_scratch.capacity(), 0, "a reclaim drops the room");
    }

    const ROBOTO: &[u8] = include_bytes!("../../assets/fonts/Roboto-Regular.ttf");

    /// A collection over Roboto loaded from a file of its own, so one arm's blob
    /// is not reachable from another's source cache.
    fn file_backed_roboto(arm: &str) -> (FontCollection, std::path::PathBuf) {
        use parley::fontique::{Collection, CollectionOptions};

        let path = std::env::temp_dir().join(format!(
            "flui-prune-roboto-{arm}-{}-{:?}.ttf",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::write(&path, ROBOTO).expect("the temp dir is writable");
        let mut collection = Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        });
        collection.load_fonts_from_paths([path.as_path()]);
        (FontCollection::over(collection), path)
    }

    /// The key of the face `ctx` shapes "Hamburg" in, registering it when a
    /// registry is given.
    fn roboto_face(
        ctx: &mut TextContext,
        registry: Option<&mut crate::glyphs::FontRegistry>,
    ) -> crate::glyphs::FaceKey {
        let style = TextStyle::new().with_font_family("Roboto");
        let spans: Vec<(SharedText, Option<TextStyle>)> = vec![("Hamburg".into(), Some(style))];
        let paragraph = ctx
            .shape(&ParagraphSpec {
                font_weight_adjustment: 0,
                spans: &spans,
                inline_boxes: &[],
                default_style: None,
                font_size: 16.0,
                max_width: None,
                min_width: 0.0,
                text_align: crate::typography::TextAlign::Start,
                line_height: None,
                language: None,
                direction: TextDirection::Ltr,
                max_lines: None,
                wrap: TextWrap::Wrap,
                overflow: TextOverflow::Visible,
                hyphens: crate::typography::Hyphens::Manual,
                word_break: crate::typography::WordBreak::Normal,
                indent: crate::typography::TextIndent::None,
                max_height: None,
            })
            .expect("valid fixture shapes")
            .to_shaped();
        let run = paragraph.runs().next().expect("Roboto shapes a run");
        if let Some(registry) = registry {
            registry.prepare_run(&run).expect("Roboto registers");
        }
        run.face().key()
    }

    /// A critical trim gives back the font files nothing holds and a moderate
    /// one keeps the ones just used; either way the next shape works.
    #[test]
    fn trimming_gives_back_unheld_font_files_by_level() {
        for (level, reloads) in [
            (MemoryPressureLevel::Moderate, false),
            (MemoryPressureLevel::Critical, true),
        ] {
            let (fonts, path) = file_backed_roboto(&format!("trim-{level:?}"));
            let mut ctx = TextContext::new(&fonts);
            let before = roboto_face(&mut ctx, None);
            ctx.reclaim(level);
            let after = roboto_face(&mut ctx, None);
            let _ = std::fs::remove_file(&path);
            assert_eq!(before != after, reloads, "{level:?}");
        }
    }

    /// Keys stay equal across a source-cache prune while a registry holds
    /// the face's blob (ADR-0416 §5): fontique keeps a file-backed blob only
    /// weakly, so without a holder a prune drops it, the next shape loads
    /// the file again under a new blob id, and every key naming the old id
    /// changes. The arm without a registry shows the prune does that here.
    #[test]
    fn a_held_blob_keeps_its_keys_across_a_prune() {
        use crate::glyphs::FontRegistry;

        // The prune a critical reclaim runs, with the layout context and the spare
        // layout it drops: under Parley 0.14 they keep the blob alive.
        let pruned = |ctx: &mut TextContext| ctx.reclaim(MemoryPressureLevel::Critical);

        let (fonts, path) = file_backed_roboto("held");
        let mut ctx = TextContext::new(&fonts);
        let mut registry = FontRegistry::new();
        let held = roboto_face(&mut ctx, Some(&mut registry));
        pruned(&mut ctx);
        let again = roboto_face(&mut ctx, None);
        let _ = std::fs::remove_file(&path);

        let (fonts, path) = file_backed_roboto("control");
        let mut control = TextContext::new(&fonts);
        let first = roboto_face(&mut control, None);
        pruned(&mut control);
        let reloaded = roboto_face(&mut control, None);
        let _ = std::fs::remove_file(&path);

        assert_eq!(
            held, again,
            "a blob the registry holds keeps its id, so its keys stay equal"
        );
        assert!(registry.contains_face(held));
        assert_ne!(
            first, reloaded,
            "precondition: without a holder the prune reloads the file under a new id"
        );
    }
}
