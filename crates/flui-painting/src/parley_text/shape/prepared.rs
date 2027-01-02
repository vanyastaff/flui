//! Texts set in a style that an earlier text was set in (ADR-0637, ADR-0638).
//!
//! Of all that Parley finds out for a text in one style, only the letters and the places its lines may end
//! are the text's own. The face, its size, the line's box and the features the letters are shaped with are
//! the style's, and a page shows hundreds of texts in each of a few styles. So the first two texts of a style
//! are Parley's, and what the second says of the style is kept: the next ones are shaped by the same shaper
//! with the same settings, each as a whole, and take the rest as it was. A [`Label`] of them counts its lines.
//!
//! What the style does not tell goes to Parley: a text another face may have to draw, one of two scripts
//! or directions, one an ellipsis cuts, one a box ends inside a word or where that changes a letter. A
//! style is kept only where the text it is learnt from comes out of here bit for bit as Parley set it.

use std::borrow::Cow;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};

use flui_foundation::TextDirection;
use harfrust::{Buffer, BufferFlags, ClusterLevel, Direction, Feature, ShapePlan, ShaperFont, Tag};
use parley::FontContext;

use super::bold_advance::{features_under_spacing, grown_by, span_weight};
use super::breaking::{allocated, break_width, line_limit, placing_alignment};
use super::display::FaceTraits;
use super::label::{EdgeSpace, EdgeSpaces, Label, Letter};
use super::shifted::{asked_face, shift_of};
use super::{KeptLines, ParagraphLayout, ParagraphSpec, ReflowOutcome, ShapedSpan};
use crate::parley_text::line_ends::hangs;
use crate::parley_text::shape_cache::{Shaping, shapes_alike};
use crate::parley_text::stable_widths::StableWidths;
use crate::text_layout::fallback_chain::{Han, shaping_language};
use crate::typography::{
    Hyphens, SharedText, TextAlign, TextIndent, TextLanguage, TextStyle, WordBreak,
};

mod edge_spaces;

/// How many styles are kept: a page has a dozen or two.
const MOST_STYLES: usize = 32;

/// How many texts of a style are asked of it at most. A text may tell nothing that another tells, and a style
/// whose letters move the pen back tells nothing by any.
const MOST_ASKED: u8 = 4;

/// The longest text that is set here, in bytes: a few screens of a phone.
const LONGEST_TEXT: usize = 2048;

/// The styles labels were set in, for one generation of a font collection.
pub(crate) struct PreparedStyles {
    generation: u64,
    styles: Vec<PreparedStyle>,
    /// How many times a style has been asked for.
    asked: u64,
    /// What the letters are shaped in.
    buffer: Buffer,
    /// How many labels were set here.
    #[cfg(test)]
    set: u64,
}

/// A style, and what its labels share.
struct PreparedStyle {
    hash: u64,
    key: StyleKey,
    taught: Taught,
    /// When a label of it was last asked for, by [`PreparedStyles::asked`].
    asked: u64,
}

/// What the labels of a style have told of it.
enum Taught {
    /// As many were set in it, and none has told of it. A text whose size moves with each frame has a style of its own in each, which
    /// no other label is set in.
    NotYet(u8),
    /// All its texts are Parley's.
    Nothing,
    Settings(Box<Settings>),
}

impl PreparedStyle {
    fn settings(&self) -> Option<&Settings> {
        match &self.taught {
            Taught::Settings(settings) => Some(settings),
            Taught::NotYet(_) | Taught::Nothing => None,
        }
    }
}

/// What a text is shaped from beside its letters.
struct StyleKey {
    script: harfrust::Script,
    span: Option<TextStyle>,
    default_style: Option<TextStyle>,
    font_size: f32,
    font_weight_adjustment: i32,
    line_height: Option<f32>,
    language: Option<TextLanguage>,
}

/// What the labels of a style share.
struct Settings {
    letters: LetterShaper,
    /// The one the style was learnt from, without its letters.
    label: Label,
    lines: KeptLines,
    span: ShapedSpan,
    set_closer: bool,
}

/// Shapes the letters of a style as Parley has them shaped.
struct LetterShaper {
    font: harfrust::Font,
    plan: ShapePlan,
    features: Box<[Feature]>,
    language: Option<harfrust::Language>,
    script: harfrust::Script,
    size: f32,
    /// What follows each letter.
    spacing: f32,
}

impl PreparedStyles {
    pub(crate) fn new() -> Self {
        Self {
            generation: 0,
            styles: Vec::new(),
            asked: 0,
            buffer: Buffer::new(),
            #[cfg(test)]
            set: 0,
        }
    }

    /// Forgets the styles of any other generation of the fonts.
    pub(super) fn retire_older_than(&mut self, generation: u64) {
        if self.generation != generation {
            self.styles.clear();
            self.generation = generation;
        }
    }

    /// `paragraph` as a label in its box, as laying out its spans makes it; `None` where its style is
    /// not known or a label is not all it needs.
    pub(super) fn set(&mut self, paragraph: &ParagraphSpec<'_>) -> Option<ParagraphLayout> {
        let (text, script) = plain_text(paragraph)?;
        let at = self.find(paragraph, script)?;
        let settings = self.styles[at].settings()?;
        let mut letters = settings.letters.shape(text, &mut self.buffer)?;
        let spaces = if paragraph.wrap.wraps() {
            settings
                .letters
                .edge_spaces(text, &mut letters, &mut self.buffer)
        } else {
            None
        };
        let label = settings.label.with_letters(letters, spaces, text.len());
        let advance = label.line.advance;
        // The width lines are broken at, which no line of a text that does not wrap is.
        let width = break_width(paragraph.shaped_width());
        let box_width = break_width(paragraph.max_width);
        let wraps = paragraph.wrap.wraps();
        let alignment_width = allocated(paragraph.min_width, box_width, advance, wraps);
        if !advance.is_finite() || !alignment_width.is_finite() {
            return None;
        }
        let shaping = Shaping::of_label(
            label,
            text.clone(),
            paragraph.language,
            settings.span.of_length(text.len()),
            settings.set_closer,
        );
        let mut layout = ParagraphLayout {
            shaping: Arc::new(shaping),
            lent: None,
            lines: KeptLines {
                reach: advance,
                widest: advance,
                ..settings.lines
            },
            alignment_width,
            alignment: placing_alignment(false, paragraph),
            max_lines: line_limit(paragraph.max_lines),
            wrap: paragraph.wrap,
            cutting: None,
            dropped: false,
            stands_as_lent: false,
            kept_text: text.len(),
            placed: OnceLock::new(),
            // Until a narrower box has ended its lines.
            stable_widths: StableWidths::around(width.max(advance), advance, f32::INFINITY),
            counted_lines: None,
            read: AtomicBool::new(false),
        };
        if advance > width {
            let moved = layout.move_to_box(paragraph.min_width, paragraph.max_width, None);
            if moved != ReflowOutcome::Lines {
                return None;
            }
        }
        #[cfg(test)]
        {
            self.set += 1;
        }
        Some(layout)
    }

    /// Keeps the style of `paragraph`, which Parley shaped and set as `layout`, unless that is known: the
    /// second text of it is what tells.
    pub(super) fn learn(
        &mut self,
        fonts: &mut FontContext,
        host_han: Option<Han>,
        paragraph: &ParagraphSpec<'_>,
        layout: &ParagraphLayout,
    ) {
        let Some((text, script)) = plain_text(paragraph) else {
            return;
        };
        let Some(at) = self.find(paragraph, script) else {
            self.make_room();
            self.styles.push(PreparedStyle {
                hash: StyleKey::hash_spec(paragraph, script),
                key: StyleKey::of(paragraph, script),
                taught: Taught::NotYet(1),
                asked: self.asked,
            });
            return;
        };
        let style = &mut self.styles[at];
        let Taught::NotYet(texts) = &mut style.taught else {
            return;
        };
        *texts += 1;
        if *texts == MOST_ASKED {
            // Unless this one tells.
            style.taught = Taught::Nothing;
        }
        let Some(label) = on_one_line(paragraph, layout) else {
            return;
        };
        // A letter and a mark on it are one cluster, which the characters alone do not tell.
        if label.letter_count() != text.chars().count() {
            return;
        }
        let letters = LetterShaper::of(
            fonts,
            host_han,
            &self.styles[at].key,
            &label,
            self.opened(&label),
        );
        let settings = letters
            .filter(|letters| {
                let again = letters.shape(text, &mut self.buffer);
                again.is_some_and(|letters| label.has_the_letters(&letters))
            })
            .zip(layout.shaping.spans.first())
            .map(|(letters, span)| {
                Box::new(Settings {
                    letters,
                    label: label.with_letters(Box::default(), None, 0),
                    lines: layout.lines.of_one_box(1, label.line.advance),
                    span: span.clone(),
                    set_closer: layout.shaping.set_closer,
                })
            });
        self.styles[at].taught = settings.map_or(Taught::Nothing, Taught::Settings);
    }

    /// The file `label` is drawn from, where another style has it open.
    fn opened(&self, label: &Label) -> Option<&harfrust::Font> {
        self.styles
            .iter()
            .filter_map(PreparedStyle::settings)
            .find(|known| {
                let (known, font) = (&known.label.font, &label.font);
                known.data.id() == font.data.id() && known.index == font.index
            })
            .map(|known| &known.letters.font)
    }

    /// Where the style of `paragraph` is. It moves ahead of the one before it, so that those asked for
    /// often are found first.
    fn find(&mut self, paragraph: &ParagraphSpec<'_>, script: harfrust::Script) -> Option<usize> {
        self.asked += 1;
        let hash = StyleKey::hash_spec(paragraph, script);
        let at = self
            .styles
            .iter()
            .position(|style| style.hash == hash && style.key.is_of(paragraph, script))?;
        self.styles[at].asked = self.asked;
        let ahead = at.saturating_sub(1);
        self.styles.swap(at, ahead);
        Some(ahead)
    }

    /// Lets go of the style that was asked for the longest ago, where there is none to spare.
    fn make_room(&mut self) {
        if self.styles.len() < MOST_STYLES {
            return;
        }
        let styles = self.styles.iter().enumerate();
        if let Some((oldest, _)) = styles.min_by_key(|(_, style)| style.asked) {
            self.styles.swap_remove(oldest);
        }
    }
}

impl StyleKey {
    fn of(paragraph: &ParagraphSpec<'_>, script: harfrust::Script) -> Self {
        let ParagraphSpec {
            spans,
            default_style,
            font_size,
            font_weight_adjustment,
            line_height,
            language,
            // The same in every paragraph `plain_text` lets through, or nothing to a text of its
            // characters. Every field is named, so that one added does not compile until it is thought
            // of here.
            inline_boxes: _,
            direction: _,
            hyphens: _,
            word_break: _,
            indent: _,
            overflow: _,
            max_height: _,
            // What `PreparedStyles::set` reads of each.
            max_width: _,
            min_width: _,
            text_align: _,
            max_lines: _,
            wrap: _,
        } = *paragraph;
        Self {
            script,
            span: spans.first().and_then(|(_, style)| style.clone()),
            default_style: default_style.cloned(),
            font_size,
            font_weight_adjustment,
            line_height,
            language,
        }
    }

    fn hash_spec(paragraph: &ParagraphSpec<'_>, script: harfrust::Script) -> u64 {
        use std::hash::{Hash as _, Hasher as _};
        let mut hasher = rustc_hash::FxHasher::default();
        script.hash(&mut hasher);
        hasher.write_u32(paragraph.font_size.to_bits());
        hasher.write_i32(paragraph.font_weight_adjustment);
        hasher.write_u32(paragraph.line_height.map_or(u32::MAX, f32::to_bits));
        paragraph.language.hash(&mut hasher);
        let span = paragraph
            .spans
            .first()
            .and_then(|(_, style)| style.as_ref());
        TextStyle::hash_layout_affecting(span, &mut hasher);
        TextStyle::hash_layout_affecting(paragraph.default_style, &mut hasher);
        hasher.finish()
    }

    fn is_of(&self, paragraph: &ParagraphSpec<'_>, script: harfrust::Script) -> bool {
        let span = paragraph
            .spans
            .first()
            .and_then(|(_, style)| style.as_ref());
        self.script == script
            && self.font_size.to_bits() == paragraph.font_size.to_bits()
            && self.font_weight_adjustment == paragraph.font_weight_adjustment
            && self.line_height.map(f32::to_bits) == paragraph.line_height.map(f32::to_bits)
            && self.language == paragraph.language
            && shapes_alike(self.span.as_ref(), span)
            && shapes_alike(self.default_style.as_ref(), paragraph.default_style)
    }

    /// The span's own setting, or the one it has of the paragraph.
    fn set<T>(&self, read: impl Fn(&TextStyle) -> Option<T>) -> Option<T> {
        let of = |style: Option<&TextStyle>| style.and_then(&read);
        of(self.span.as_ref()).or_else(|| of(self.default_style.as_ref()))
    }
}

impl LetterShaper {
    /// The shaper of the texts styled as `key` says, `label` being one of them; `None` where a text of
    /// the style may have another face or stand otherwise than that one.
    fn of(
        fonts: &mut FontContext,
        host_han: Option<Han>,
        key: &StyleKey,
        label: &Label,
        opened: Option<&harfrust::Font>,
    ) -> Option<Self> {
        let (span, default) = (key.span.as_ref(), key.default_style.as_ref());
        let spaces_words = key.set(TextStyle::word_spacing).is_some_and(|by| by != 0.0);
        if spaces_words || shift_of(span, default).is_some() {
            return None;
        }
        // Parley draws a character in the first face of the style's families that has it: where that
        // is the one the label has, it draws every text that it has all the letters of.
        let asked = asked_face(fonts, span, default, key.font_weight_adjustment)?;
        let is_asked = asked.blob.id() == label.font.data.id()
            && asked.index == label.font.index
            && asked.unicode_range.is_none();
        if !is_asked {
            return None;
        }

        let weight = span_weight(span, default, key.font_weight_adjustment);
        let traits = FaceTraits::of(&label.font);
        let grown = grown_by(&label.synthesis, weight, &traits, label.size);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "Parley's letter spacing is f32, as the span's own is pushed"
        )]
        let authored = key.set(TextStyle::letter_spacing).unwrap_or(0.0) as f32;
        let features = features_under_spacing(span, default, authored, grown)
            .into_iter()
            .map(|feature| {
                let tag = Tag::new(&feature.tag.to_bytes());
                Feature::new(tag, u32::from(feature.value), ..)
            })
            .collect::<Box<[Feature]>>();
        let language = key
            .set(TextStyle::language)
            .or(key.language)
            .map(|language| shaping_language(language, host_han))
            .and_then(|language| language.as_str().parse::<harfrust::Language>().ok());

        // An instance shares what the shaper reads of its file with the others of it.
        let opened = if let Some(opened) = opened {
            opened.clone()
        } else {
            let (data, _) = label.font.data.clone().into_raw_parts();
            harfrust::Font::new(data, label.font.index)?
        };
        let coords = label.coords().iter();
        let font = opened
            .instance_builder()
            .normalized_coords(coords.map(|&bits| harfrust::font::NormalizedCoord::from_bits(bits)))
            .build();
        let plan = ShapePlan::new(
            &font,
            Direction::LeftToRight,
            Some(key.script),
            language.as_ref(),
            &features,
        );
        Some(Self {
            font,
            plan,
            features,
            language,
            script: key.script,
            size: label.size,
            spacing: authored + grown.unwrap_or(0.0),
        })
    }

    /// The letters of `text`, each with its glyph; `None` where the face lacks one or sets some of them
    /// otherwise than one after another.
    fn shape(&self, text: &str, buffer: &mut Buffer) -> Option<Box<[Letter]>> {
        buffer.clear();
        buffer.set_cluster_level(ClusterLevel::MonotoneCharacters);
        buffer.set_flags(BufferFlags::empty());
        buffer.reserve(text.len());
        for (at, c) in (0..).zip(text.chars()) {
            buffer.push(u32::from(c), at);
        }
        buffer.set_direction(Direction::LeftToRight);
        buffer.set_script(Some(self.script));
        buffer.set_language(self.language.clone());
        let options = harfrust::ShapeOptions::new()
            .plan(Some(&self.plan))
            .features(&self.features)
            .point_size(Some(self.size));
        harfrust::shape(&ShaperFont::new(&self.font), buffer, options).ok()?;

        let scale = self.scale();
        let glyphs = buffer.glyph_infos().iter().zip(buffer.glyph_positions());
        let mut glyphs = glyphs.peekable();
        let count = text.chars().count();
        let mut characters = text.chars();
        // Each glyph is of the next character, or of the next few.
        let mut letters = Vec::with_capacity(count);
        while let Some((glyph, place)) = glyphs.next() {
            let at_its_pen = place.x_offset == 0 && place.y_offset == 0;
            if glyph.cluster as usize != letters.len() || glyph.glyph_id == 0 || !at_its_pen {
                return None;
            }
            let advance = scaled(place.x_advance, scale) + self.spacing;
            let next = glyphs
                .peek()
                .map_or(count, |(next, _)| next.cluster as usize);
            let drawn = next.checked_sub(letters.len())?;
            // What follows each letter is no part of a glyph several share.
            if drawn > 1 && self.spacing != 0.0 {
                return None;
            }
            let first = characters.next()?.len_utf8();
            let first = Letter::first_of(drawn, advance, glyph.glyph_id, first)?;
            letters.push(first.joined(glyph.unsafe_to_break()));
            for other in characters.by_ref().take(drawn - 1) {
                letters.push(Letter::in_a_ligature(first.advance(), other.len_utf8())?);
            }
        }
        (letters.len() == count).then(|| letters.into_boxed_slice())
    }

    fn scale(&self) -> f32 {
        self.size / f32::from(self.font.units_per_em())
    }
}

/// An advance in the units of its font, as Parley scales it.
#[expect(
    clippy::cast_precision_loss,
    reason = "an advance is a few thousand units of its font"
)]
fn scaled(advance: i32, scale: f32) -> f32 {
    advance as f32 * scale
}

/// What Parley shaped for `paragraph` and set as `layout`, as a label; `None` where a label does not hold
/// it. Lines that a box ended are put on one again, each letter as it is beside its neighbours.
fn on_one_line<'l>(
    paragraph: &ParagraphSpec<'_>,
    layout: &'l ParagraphLayout,
) -> Option<Cow<'l, Label>> {
    if let Some(label) = layout.shaping.label() {
        return Some(Cow::Borrowed(label));
    }
    let lines = layout.shaping.layout()?;
    // Text drawn from two faces is two runs on some line.
    if lines.lines().any(|line| line.items().count() != 1) {
        return None;
    }
    let mut lines = lines.clone();
    lines.break_all_lines(None);
    Label::of(paragraph, &lines, &layout.shaping.text).map(Cow::Owned)
}

/// The text of `paragraph` and the script it is shaped as, where it may be a label and its letters alone
/// tell it from another in its style.
fn plain_text<'a>(paragraph: &ParagraphSpec<'a>) -> Option<(&'a SharedText, harfrust::Script)> {
    let [(text, _)] = paragraph.spans else {
        return None;
    };
    let is_plain = paragraph.inline_boxes.is_empty()
        && paragraph.direction == TextDirection::Ltr
        && paragraph.hyphens != Hyphens::Auto
        && paragraph.word_break == WordBreak::Normal
        && paragraph.indent == TextIndent::None
        && !paragraph.overflow.is_ellipsis()
        && paragraph.text_align != TextAlign::Justify
        && (1..=LONGEST_TEXT).contains(&text.len())
        && !text.ends_with(hangs);
    is_plain
        .then(|| script_of(text))
        .flatten()
        .map(|script| (text, script))
}

/// The script Parley shapes `text` as, where every character of it is one of a script's or of none,
/// stands left to right and is a cluster of its own. `None` for any other, also where that is so.
fn script_of(text: &str) -> Option<harfrust::Script> {
    if text.bytes().all(|byte| matches!(byte, b' '..=b'~')) {
        return Some(harfrust::Script::LATIN);
    }
    let mut script = None;
    for c in text.chars() {
        let own = match c {
            'A'..='Z' | 'a'..='z' | 'À'..='Ö' | 'Ø'..='ö' | 'ø'..='ſ' => {
                harfrust::Script::LATIN
            }
            'Ѐ'..='џ' | 'Ґ' | 'ґ' => harfrust::Script::CYRILLIC,
            'Ά' | 'Έ'..='Ί' | 'Ό' | 'Ύ'..='Ρ' | 'Σ'..='ώ' => harfrust::Script::GREEK,
            ' '..='~' | '£' | '§' | '«' | '°' | '±' | '·' | '»' | '×' | '÷' => continue,
            '–' | '—' | '‘'..='‚' | '“'..='„' | '•' | '…' | '€' | '₽' | '№' | '−' =>
            {
                continue;
            }
            _ => return None,
        };
        if *script.get_or_insert(own) != own {
            return None;
        }
    }
    // Parley has a text of no script for Latin.
    Some(script.unwrap_or(harfrust::Script::LATIN))
}

#[cfg(test)]
mod tests;
