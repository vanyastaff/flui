//! A layout as the display list carries it: the [`ShapedParagraph`] a
//! [`ParagraphLayout`] paints, its runs naming their faces by blob, its glyphs
//! placed in logical pixels, and the box its glyphs can ink (ADR-0416 §4).

use parley::{Alignment, FontData, Glyph, Layout};
use smallvec::SmallVec;

use super::cutting::PAST_THE_BOX;
use super::kept_line::{KeptLine, KeptRun};
use super::{NoBrush, ParagraphLayout, SpanEnds};
use crate::display_list::{FontBlob, FontFace, InkBox, InkReach, OwnFill, RunData};
use crate::display_list::{
    INLINE_COORDS, INLINE_FACES, INLINE_GLYPHS, INLINE_RUNS, INLINE_SPANS, ShapedGlyph,
    ShapedParagraph, SpanDescription,
};
use crate::glyphs::{FaceKey, Synthesis};
use crate::parley_text::glyph_fills::GlyphFills;
use crate::parley_text::line_ends::ROUNDED;
use crate::parley_text::shape_cache::Shaping;
use crate::parley_text::stable_widths::steps_back_by;
use flui_foundation::geometry::{Rect, Size};

impl ParagraphLayout {
    /// The box of the kept lines as a painting of them states it: as high as the
    /// metrics say, and as wide as [`painted_width`](Self::painted_width).
    pub(crate) fn painted_size(&self) -> Size<f64> {
        Size::new(
            f64::from(self.painted_width()),
            f64::from(self.lines.height),
        )
    }

    /// A box every glyph of the kept lines inks within, relative to the
    /// paragraph's origin: what [`ShapedParagraph::ink_bounds`] says of its
    /// painting, read off the lines without collecting it, and a box that holds
    /// that one for lines no layout holds yet or an ellipsis cuts. `None` when a face gives
    /// no bounds to take it from.
    pub(crate) fn ink(&self) -> Option<Rect<f64>> {
        let ink_of_kept = || {
            let lines = self.kept_lines(self.shaping.layout());
            ink_of(lines, |run, _| Pens::of_run(run))
        };
        let known = match &self.counted_lines {
            Some(counted) if self.is_label() => Some(&counted.ink),
            _ => self.shaping_places_lines().then_some(&self.shaping.ink),
        };
        let ink = if let Some(known) = known {
            *known.get_or_init(ink_of_kept)
        } else if self.knows_ink() {
            ink_of_kept()
        } else {
            self.ink_around_the_lines()
        };
        ink.map(InkBox::rect)
    }

    /// Whether [`Self::ink`] is what the painting says of itself, and not a wider box: a layout or a label
    /// holds the kept lines, and none is cut or ends with a hyphen the layout has not.
    pub(crate) fn knows_ink(&self) -> bool {
        let holds_lines = self.counted_lines.is_none() || self.is_label();
        holds_lines && self.cutting.is_none() && !self.ends_with_a_hyphen()
    }

    /// The kept lines as `layout`, one that holds them, has them, or the lines of a label where
    /// its box puts it.
    fn kept_lines<'l>(
        &'l self,
        layout: Option<&'l Layout<NoBrush>>,
    ) -> impl Iterator<Item = KeptLine<'l>> {
        let set = layout.into_iter().flat_map(Layout::lines).take(self.kept());
        set.map(KeptLine::Set)
            .chain(self.label_rows().map(KeptLine::Label))
    }

    /// Whether the kept lines stand where the shaping says, and not where a box moves a label or a
    /// width counted or cut them: what is found of them once is so for each layout that shares it.
    fn shaping_places_lines(&self) -> bool {
        let is_moved = self.alignment.is_some() || self.counted_lines.is_some();
        self.knows_ink() && !(self.is_label() && is_moved)
    }

    /// How far past an end of what is seen of a kept line its white space hangs at most.
    pub(super) fn hang(&self) -> f32 {
        if let Some(counted) = &self.counted_lines {
            return counted.hang;
        }
        let cuts = self
            .cutting
            .as_ref()
            .map_or(&[][..], |cutting| &cutting.lines);
        // White space at the end of a label is none.
        let lines = self.shaping.layout().into_iter().flat_map(Layout::lines);
        let set = lines.take(self.kept() - cuts.len());
        set.map(|line| line.metrics().hanging_advance)
            .chain(cuts.iter().map(|cut| cut.hang))
            .fold(0.0, f32::max)
    }

    /// How far left and how far right the kept lines stand, with `hang` of the white space
    /// each ends with.
    fn sides(&self, hang: f32) -> (f32, f32) {
        let (width, reach) = (self.alignment_width, self.lines.reach);
        // The lines wider than the box start at its edge the text reads from.
        let over = (width - reach).min(0.0);
        match self.alignment {
            None => (0.0, reach + hang),
            Some(Alignment::Right) => (width - reach - hang, width.max(reach) + hang),
            Some(Alignment::Center) if over == 0.0 => {
                let beside = (width - reach) / 2.0 - hang;
                (beside, width - beside)
            }
            Some(Alignment::Justify) => (over - hang, width.max(reach) + hang),
            Some(_) => (over - hang, reach + hang),
        }
    }

    /// Whether the kept lines stand in a box of `size` at the top left of the paragraph's own,
    /// the white space they end with among them where it is `painted`.
    pub(crate) fn stands_in(&self, size: Size<f64>, painted: bool) -> bool {
        let (left, right) = self.sides(if painted { self.hang() } else { 0.0 });
        f64::from(left) >= -PAST_THE_BOX
            && f64::from(right) <= size.width + PAST_THE_BOX
            && self.metrics().height <= size.height + PAST_THE_BOX
    }

    /// How far left and how far right the kept lines can put a pen, the white space they end with
    /// among them.
    pub(super) fn pens_across(&self) -> (f32, f32) {
        let hang = self.hang();
        let (left, right) = self.sides(hang);
        // Letters set closer than they are wide lead a pen out of its line and back.
        let back = match &self.cutting {
            Some(cutting) => cutting.back,
            // A line a layout holds is here for the hyphen it ends with; no counted one has such letters.
            None if self.counted_lines.is_none() && self.shaping.steps_back() => {
                let lines = self.shaping.layout().into_iter().flat_map(Layout::lines);
                steps_back_by(lines.take(self.kept()))
            }
            None => 0.0,
        };
        // A pen stands where the clusters before it were added to the start of its
        // line, which rounds otherwise than the line's own sum.
        let aside = back + (self.alignment_width.max(self.lines.reach) + hang + back) * ROUNDED;
        (left - aside, right + aside)
    }

    /// The box around everywhere the kept lines can put a pen, grown by what any
    /// glyph of the text, or of its ellipsis, inks around its own.
    fn ink_around_the_lines(&self) -> Option<InkBox> {
        let around = self.shaping.glyph_overhang()?;
        let hiding = self.cutting.as_ref().filter(|cutting| cutting.hides());
        if around == InkBox::NOTHING && hiding.is_none() {
            return Some(around);
        }
        let mut around = around.rect();
        if let Some(cutting) = hiding {
            around = around.union(&cutting.ellipsis.glyph_overhang()?.rect());
        }
        let (left, right) = self.pens_across();
        let (first, last) = self.lines.baselines();
        Some(InkBox::around(Rect::from_ltrb(
            f64::from(left) + around.min.x,
            f64::from(first) + around.min.y,
            f64::from(right) + around.max.x,
            f64::from(last) + around.max.y,
        )))
    }

    /// The paragraph with its spans' glyphs painted as `fills` says; with `casts`, only
    /// the glyphs whose cluster starts in a paragraph span it names, and the ellipsis where it
    /// names the span after the last. The ellipsis takes the paragraph's fill.
    pub(super) fn shaped_with(
        &self,
        fills: &GlyphFills,
        casts: Option<&dyn Fn(usize) -> bool>,
    ) -> ShapedParagraph {
        let ends =
            (casts.is_some() || !fills.is_uniform()).then(|| SpanEnds::of(&self.shaping.spans));
        // Where a glyph is drawn whose cluster starts at a byte, and what in.
        let place = |byte: usize, across: f32| {
            let Some(ends) = &ends else {
                return Some(GlyphPlacement {
                    across,
                    fill: None,
                    hyphen: None,
                });
            };
            let span = ends.at(byte);
            casts
                .is_none_or(|casts| span.is_some_and(casts))
                .then(|| GlyphPlacement {
                    across,
                    fill: span.and_then(|span| fills.own(span)),
                    hyphen: None,
                })
        };
        let mut painting = Painting::default();
        let hiding = self.cutting.as_deref().filter(|cutting| cutting.hides());
        if hiding.is_none() {
            // A paragraph that casts every glyph fills each list once and boxes it without
            // reallocating.
            painting.reserve(self.kept_lines(self.parley_lines()), fills.changes());
        }
        // What becomes of each glyph of a line, in the order its runs come in.
        let mut placements: PlacedGlyphs = SmallVec::new();
        for shown in self.shown_lines() {
            let (start, baseline) = shown.line.origin();
            let down = shown.baseline - baseline;
            painting.line = shown.baseline;
            let across = shown.start - start;
            let each = ends.is_some() || shown.hidden_text.is_some() || shown.hyphen.is_some();
            placements.clear();
            let ellipsis_at = if each {
                shown.place_glyphs(across, place, &mut placements)
            } else {
                None
            };
            if let Some(cutting) = hiding.filter(|_| ellipsis_at.is_some()) {
                painting.reserve_cut(placements.iter().flatten().count(), &cutting.ellipsis);
            }
            let mut taken = 0;
            for glyph_run in shown.line.glyph_runs() {
                if each {
                    taken += painting.add_some(&glyph_run, down, &placements[taken..]);
                } else {
                    painting.add(&glyph_run, down, across);
                }
            }
            if let (Some(cutting), Some(at)) = (hiding, ellipsis_at)
                && casts.is_none_or(|casts| casts(self.ellipsis_span()))
                && let Some(line) = cutting.ellipsis.lines().next()
            {
                let (start, baseline) = line.origin();
                let (down, across) = (shown.baseline - baseline, at - start);
                for glyph_run in line.glyph_runs() {
                    painting.add(&glyph_run, down, across);
                }
            }
        }
        let spans = self
            .shaping
            .spans
            .iter()
            .enumerate()
            .map(|(index, span)| span.description(fills.own(index)))
            .collect::<SmallVec<[SpanDescription; INLINE_SPANS]>>();
        let ink = painting.ink.finish();
        if casts.is_none() && self.shaping_places_lines() {
            // Every glyph kept: the box `ink` would walk them again for.
            let known = self.shaping.ink.get_or_init(|| ink);
            debug_assert_eq!(*known, ink, "BUG: a painting inks where its layout says");
        }
        ShapedParagraph {
            text: self.shaping.text.clone(),
            size: self.painted_size(),
            lines: self.kept(),
            ink,
            lead: 0.0,
            reach: painting.rows.reach().filter(|_| ink.is_some()),
            largest_font_size: painting.rows.largest_font_size,
            faces: painting.faces,
            runs: painting.runs,
            glyphs: painting.glyphs,
            coords: painting.coords,
            fills: fills.placed(self),
            spans,
            turns: None,
        }
    }
}

/// Where a glyph is drawn, and what in.
#[derive(Clone, Copy, Debug)]
pub(super) struct GlyphPlacement {
    /// How far it is moved from where its line has it.
    pub(super) across: f32,
    /// Its span's fill; `None` for the paragraph's.
    pub(super) fill: Option<OwnFill>,
    /// The hyphen drawn with it.
    pub(super) hyphen: Option<ShownHyphen>,
}

/// The hyphen of a line, by the glyph its last cluster ends with.
#[derive(Clone, Copy, Debug)]
pub(super) enum ShownHyphen {
    /// This glyph is drawn in the place of that one.
    InPlace(u16),
    /// This one is drawn beside it, at `x` in the paragraph's box, on the baseline of the run.
    Past { glyph: u16, x: f32 },
}

impl GlyphPlacement {
    /// What is drawn for `glyph` of a run on `baseline`, each with how far it is moved across.
    pub(super) fn shown(self, glyph: Glyph, baseline: f32) -> impl Iterator<Item = (Glyph, f32)> {
        let (id, past) = match self.hyphen {
            None => (glyph.id, None),
            Some(ShownHyphen::InPlace(hyphen)) => (u32::from(hyphen), None),
            Some(ShownHyphen::Past { glyph: hyphen, x }) => {
                let past = Glyph {
                    id: u32::from(hyphen),
                    x,
                    y: baseline,
                    ..glyph
                };
                (glyph.id, Some((past, 0.0)))
            }
        };
        std::iter::once((Glyph { id, ..glyph }, self.across)).chain(past)
    }
}

/// What becomes of each glyph of a line, in the order its runs come in; `None` for a hidden one. Off
/// the heap for as many as a label has.
pub(super) type PlacedGlyphs = SmallVec<[Option<GlyphPlacement>; 64]>;

impl Shaping {
    /// How far any glyph of the shaping inks from its pen across, or from the end of its cluster where
    /// the pen is past that, and from the baseline of its line down, found the first time it is asked;
    /// `None` when a face gives no bounds.
    pub(super) fn glyph_overhang(&self) -> Option<InkBox> {
        *self.overhang.get_or_init(|| {
            let around = ink_of(self.lines(), |run, baseline| {
                let down = run.baseline() - baseline;
                Pens::of(run.glyphs_at_their_pens().map(|glyph| Glyph {
                    y: glyph.y + down,
                    ..glyph
                }))
            })?;
            let past = self
                .lines()
                .flat_map(|line| line.clusters())
                .map(|cluster| cluster.pen_past_its_end())
                .fold(0.0, f32::max);
            if past == 0.0 || around == InkBox::NOTHING {
                return Some(around);
            }
            let mut around = around.rect();
            around.max.x += f64::from(past);
            Some(InkBox::around(around))
        })
    }
}

/// The glyph runs of a paragraph as they are collected for its painting.
#[derive(Default)]
struct Painting {
    faces: SmallVec<[FontFace; INLINE_FACES]>,
    known_faces: Faces,
    runs: SmallVec<[RunData; INLINE_RUNS]>,
    glyphs: SmallVec<[ShapedGlyph; INLINE_GLYPHS]>,
    coords: SmallVec<[i16; INLINE_COORDS]>,
    ink: InkBounds,
    rows: RunRows,
    /// The baseline of the line being collected.
    line: f32,
}

impl Painting {
    /// Makes room for every glyph of `lines`, whose spans change fill `changes` times.
    fn reserve<'l>(&mut self, lines: impl Iterator<Item = KeptLine<'l>>, changes: usize) {
        let (runs, glyphs) = lines
            .flat_map(|line| line.glyph_runs())
            .fold((0_usize, 0_usize), |(runs, glyphs), glyph_run| {
                (runs + 1, glyphs + glyph_run.glyph_count())
            });
        self.runs.reserve_exact(runs + changes);
        self.glyphs.reserve_exact(glyphs);
    }

    /// Makes room for the `kept` glyphs of a cut line and those of the `ellipsis` in it.
    fn reserve_cut(&mut self, kept: usize, ellipsis: &Shaping) {
        let runs = ellipsis.lines().flat_map(|line| line.glyph_runs());
        let of_ellipsis = runs.map(|run| run.glyph_count()).sum::<usize>();
        self.glyphs.reserve(kept + of_ellipsis);
    }

    /// Adds `glyph_run` in the paragraph's fill, moved `across` and `down`.
    fn add(&mut self, glyph_run: &KeptRun<'_>, down: f32, across: f32) {
        let glyphs = glyph_run.positioned_glyphs().map(|glyph| (glyph, across));
        self.collect(glyph_run, down, None, glyphs);
    }

    /// [`add`](Self::add) of the glyphs `placement` says are drawn, each where and with the fill it
    /// says: a run for each stretch of one. Answers how many of `placement` are the run's.
    fn add_some(
        &mut self,
        glyph_run: &KeptRun<'_>,
        down: f32,
        placements: &[Option<GlyphPlacement>],
    ) -> usize {
        let count = glyph_run.glyph_count();
        let mut glyphs = glyph_run
            .positioned_glyphs()
            .zip(placements)
            .filter_map(|(glyph, placement)| Some((glyph, (*placement)?)))
            .peekable();
        while let Some(&(_, GlyphPlacement { fill, .. })) = glyphs.peek() {
            let stretch =
                std::iter::from_fn(|| glyphs.next_if(|(_, placement)| placement.fill == fill))
                    .flat_map(|(glyph, placement)| placement.shown(glyph, glyph_run.baseline()));
            self.collect(glyph_run, down, fill, stretch);
        }
        count
    }

    fn collect(
        &mut self,
        glyph_run: &KeptRun<'_>,
        down: f32,
        fill: Option<OwnFill>,
        glyphs: impl Iterator<Item = (Glyph, f32)>,
    ) {
        let font = glyph_run.font();
        let (position, traits) = self.known_faces.traits(font);
        if position == self.faces.len() {
            self.faces.push(face_of(font));
        }
        let synthesis = synthesis_of(&glyph_run.synthesis(), glyph_run.weight(), &traits);
        let font_size = glyph_run.font_size();
        let coords_start = self.coords.len();
        self.coords.extend(glyph_run.coords());
        let glyph_start = self.glyphs.len();
        let mut pens = Pens::NONE;
        for (glyph, across) in glyphs {
            let Ok(id) = u16::try_from(glyph.id) else {
                warn_glyph_id(glyph.id);
                continue;
            };
            let x = glyph.x + across;
            let dy = glyph.y - glyph_run.baseline();
            pens.add(x, glyph.y + down);
            self.glyphs.push(ShapedGlyph { id, x, dy });
        }
        let baseline = glyph_run.baseline() + down;
        let inked = self.ink.add(traits.em_bounds, pens, font_size, synthesis);
        self.rows.add(baseline, font_size, inked);
        self.runs.push(RunData {
            face: u32::try_from(position).unwrap_or(u32::MAX),
            font_size,
            coords: range32(coords_start, self.coords.len()),
            synthesis,
            fill,
            baseline,
            raised: self.line - baseline,
            glyphs: range32(glyph_start, self.glyphs.len()),
        });
    }
}

/// What a paragraph's painting knows of the rows its runs ink, found as they are collected.
#[derive(Default)]
struct RunRows {
    reach: InkReach,
    /// The lowest baseline met.
    lowest: Option<f32>,
    /// The most a run was let stand above the one before it.
    rounding: f32,
    /// A run stands on a line above one before it, or inks nobody knows where.
    unknown: bool,
    largest_font_size: f32,
}

impl RunRows {
    /// How far above the run before it a run of the same baseline may stand, in logical pixels: the
    /// runs of an ellipsis are moved onto the line they end, and the sum rounds.
    fn rounding(baseline: f32) -> f32 {
        const STEPS: f32 = 4.0;
        (baseline.abs() * f32::EPSILON * STEPS).max(1.0 / 64.0)
    }

    /// Adds a run on `baseline` set at `font_size` that inks between `rows`; `None` for one with
    /// no glyph.
    fn add(&mut self, baseline: f32, font_size: f32, rows: Option<(f64, f64)>) {
        let lowest = self.lowest.map_or(baseline, |lowest| lowest.max(baseline));
        let above = lowest - baseline;
        // A subscript, and what stands on the line after it (ADR-0580).
        let of_one_line = self
            .largest_font_size
            .max(font_size)
            .max(Self::rounding(lowest));
        self.unknown |= !baseline.is_finite() || above > of_one_line;
        self.rounding = self.rounding.max(Self::rounding(lowest)).max(above);
        self.lowest = Some(lowest);
        if font_size.is_finite() {
            self.largest_font_size = self.largest_font_size.max(font_size);
        }
        if let Some((top, bottom)) = rows {
            self.unknown |= !top.is_finite() || !bottom.is_finite();
            self.reach.add(baseline, top, bottom);
        }
    }

    /// How far any run inks from its baseline, where the runs can be searched by it. A search over
    /// baselines out of order by a rounding ends that far from where it would, so it is added.
    fn reach(&self) -> Option<InkReach> {
        (!self.unknown).then_some(self.reach.widened(self.rounding))
    }
}

/// The faces a paragraph's runs name, each with what a run's paint reads of its
/// tables, read once per paragraph. A paragraph names a face or two: they are
/// found by a scan.
#[derive(Default)]
struct Faces(SmallVec<[(FaceKey, FaceTraits); INLINE_FACES]>);

impl Faces {
    /// Where `font` stands among the faces met so far, after them when it is a new
    /// one, and its traits.
    fn traits(&mut self, font: &FontData) -> (usize, FaceTraits) {
        let key = FaceKey {
            blob_id: font.data.id(),
            index: font.index,
        };
        let position = self
            .0
            .iter()
            .position(|(known, _)| *known == key)
            .unwrap_or_else(|| {
                self.0.push((key, FaceTraits::of(font)));
                self.0.len() - 1
            });
        (position, self.0[position].1)
    }
}

/// `start..end` as `u32`s; a paragraph holds fewer than 2^32 glyphs.
fn range32(start: usize, end: usize) -> std::ops::Range<u32> {
    let narrow = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    narrow(start)..narrow(end)
}

/// Parley's face as a blob FLUI owns: the same bytes under the same id. The
/// shared handle keeps fontique's source-cache entry alive, so the id does
/// not change while a paragraph or a registry holds it.
fn face_of(font: &FontData) -> FontFace {
    let (bytes, id) = font.data.clone().into_raw_parts();
    FontFace::new(FontBlob::new(id, bytes), font.index)
}

/// A run's raster synthesis: fontique's skew rounded to whole degrees, and
/// the bold of painting ARCHITECTURE mapping decision 10, from the run's
/// requested weight and the face's own ([`Synthesis::embolden_weight_for`]).
/// A face with a `wght` axis reaches the weight through its variation
/// coordinates, and a face whose weight class is not a CSS weight
/// (`1..=1000`) has no weight to compare: neither is emboldened.
pub(super) fn synthesis_of(
    synthesis: &parley::fontique::Synthesis,
    requested_weight: f32,
    face: &FaceTraits,
) -> Synthesis {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a skew angle in degrees, clamped to the i8 range first"
    )]
    let skew_degrees = synthesis
        .skew()
        .map_or(0, |degrees| degrees.round().clamp(-127.0, 127.0) as i8);
    let embolden_weight = match face.weight {
        Some(weight) if !face.has_weight_axis => {
            Synthesis::embolden_weight_for(requested_weight, weight)
        }
        _ => 0,
    };
    Synthesis::new(embolden_weight, skew_degrees)
}

/// A glyph id past `u16` has no raster key; the glyph is skipped. A sound face holds
/// at most 65,535 glyphs, and a damaged `cmap` can name a larger id. The event runs
/// the subscriber, code of the application's, which may paint the same text.
fn warn_glyph_id(id: u32) {
    tracing::warn!(id, "a glyph id past u16 is not painted");
}

/// What a run's paint reads of its face's tables.
#[derive(Clone, Copy)]
pub(super) struct FaceTraits {
    /// The `head` bounds in em units: `[x_min, y_min, x_max, y_max]`, y up.
    /// `None` when the face has no `head` table or no units per em.
    em_bounds: Option<[f32; 4]>,
    /// The `OS/2` weight class (skrifa falls back to `head`'s `macStyle`);
    /// `None` when the face cannot be read or the class is outside
    /// `1..=1000`.
    weight: Option<f32>,
    /// Whether `fvar` has a `wght` axis.
    has_weight_axis: bool,
}

impl FaceTraits {
    pub(super) fn of(font: &FontData) -> Self {
        Self::read(font.data.data(), font.index)
    }

    fn read(font: &[u8], index: u32) -> Self {
        use skrifa::MetadataProvider;
        use skrifa::raw::TableProvider;

        let Ok(face) = skrifa::FontRef::from_index(font, index) else {
            return Self {
                em_bounds: None,
                weight: None,
                has_weight_axis: false,
            };
        };
        let em_bounds = face.head().ok().and_then(|head| {
            let units = f32::from(head.units_per_em());
            (units > 0.0).then(|| {
                [
                    f32::from(head.x_min()) / units,
                    f32::from(head.y_min()) / units,
                    f32::from(head.x_max()) / units,
                    f32::from(head.y_max()) / units,
                ]
            })
        });
        let weight = face.attributes().weight.value();
        let weight_axis = skrifa::Tag::new(b"wght");
        Self {
            em_bounds,
            weight: (1.0..=1000.0).contains(&weight).then_some(weight),
            has_weight_axis: face.axes().iter().any(|axis| axis.tag() == weight_axis),
        }
    }
}

/// The tangent of the steepest skew a glyph's bitmap may carry, per degree:
/// `tan(θ)` for the run's skew.
fn skew_slant(skew_degrees: i8) -> f32 {
    f32::from(skew_degrees.unsigned_abs()).to_radians().tan()
}

/// What a glyph's bitmap may add around its outline's bounds: the snap of
/// its origin to a pixel, hinting, and the coverage of partly covered edge
/// pixels, in logical pixels.
const GLYPH_INK_MARGIN: f32 = 2.0;

/// How far the contour emboldener moves an outline point, in fake-bold
/// widths: half a width of offset, plus a miter at most `sqrt(2 / 0.0604)`
/// (about 5.75) half-widths long at the sharpest corner it still miters
/// (`dot > -0.9396` in `rasterizer.rs`), rounded up.
const EMBOLDEN_REACH: f64 = 3.4;

/// Where the pens of a glyph run's glyphs lie: the leftmost and the rightmost,
/// the highest and the lowest, relative to the paragraph's origin.
#[derive(Clone, Copy)]
struct Pens {
    min_x: f32,
    max_x: f32,
    min_y: f32,
    max_y: f32,
}

impl Pens {
    /// The pens of a run without a glyph.
    const NONE: Self = Self {
        min_x: f32::INFINITY,
        max_x: f32::NEG_INFINITY,
        min_y: f32::INFINITY,
        max_y: f32::NEG_INFINITY,
    };

    /// The pens of `glyphs`, where each stands. A glyph past `u16` is not painted.
    fn of(glyphs: impl Iterator<Item = Glyph>) -> Self {
        let mut pens = Self::NONE;
        for glyph in glyphs.filter(|glyph| u16::try_from(glyph.id).is_ok()) {
            pens.add(glyph.x, glyph.y);
        }
        pens
    }

    /// The pens of `run` where its glyphs stand. The letters of a label follow one another, so the outermost
    /// pens are those of the first and the last.
    fn of_run(run: &KeptRun<'_>) -> Self {
        let KeptRun::Label(row) = run else {
            return Self::of(run.positioned_glyphs());
        };
        row.last_pen().map_or(Self::NONE, |last| Self {
            min_x: row.start(),
            max_x: last,
            min_y: run.baseline(),
            max_y: run.baseline(),
        })
    }

    /// Adds a glyph whose pen is at `x` on a baseline at `y`.
    fn add(&mut self, x: f32, y: f32) {
        self.min_x = self.min_x.min(x);
        self.max_x = self.max_x.max(x);
        self.min_y = self.min_y.min(y);
        self.max_y = self.max_y.max(y);
    }
}

/// The box the glyphs of `lines` ink within, the pens of each run where `pens` puts them, given the
/// baseline of its line; `None` when a face gives no bounds to take it from.
fn ink_of<'l>(
    lines: impl Iterator<Item = KeptLine<'l>>,
    pens: impl Fn(&KeptRun<'l>, f32) -> Pens,
) -> Option<InkBox> {
    let mut faces = Faces::default();
    let mut ink = InkBounds::default();
    for line in lines {
        let (_, baseline) = line.origin();
        for glyph_run in line.glyph_runs() {
            let traits = faces.traits(glyph_run.font()).1;
            let synthesis = synthesis_of(&glyph_run.synthesis(), glyph_run.weight(), &traits);
            let (pens, size) = (pens(&glyph_run, baseline), glyph_run.font_size());
            ink.add(traits.em_bounds, pens, size, synthesis);
        }
    }
    ink.finish()
}

/// The box any glyph of `face` inks within around its pen, set at `size` in `synthesis`; `None`
/// where the face gives no bounds.
pub(crate) fn ink_around_a_pen(
    face: &FontFace,
    size: f32,
    synthesis: Synthesis,
) -> Option<Rect<f64>> {
    let traits = FaceTraits::read((**face.blob().bytes()).as_ref(), face.key().index);
    let mut pen = Pens::NONE;
    pen.add(0.0, 0.0);
    let mut ink = InkBounds::default();
    ink.add(traits.em_bounds, pen, size, synthesis);
    ink.rect
}

/// The union of every glyph's ink box, relative to the paragraph's origin.
#[derive(Default)]
struct InkBounds {
    rect: Option<Rect<f64>>,
    /// A glyph's face had no bounds to take its ink from.
    unbounded: bool,
}

impl InkBounds {
    /// Adds the glyphs of a run at `size` px, of a face with `em` bounds, their
    /// pens within `pens`. The glyphs of a run reach alike around their pens, so
    /// the union of their boxes is the box around the outermost pens.
    ///
    /// A glyph's outline lies within its face's `head` bounds (the union of
    /// every glyph in the face), scaled to its size and placed at its pen
    /// position. A synthetic bold moves an outline point by up to
    /// [`EMBOLDEN_REACH`] fake-bold widths, each at most `size / 24` at any
    /// device scale, times the run's `embolden_scale`; an oblique grows it by
    /// the skew over the taller of ascent and descent plus that bold reach;
    /// and every glyph grows by [`GLYPH_INK_MARGIN`] plus a twentieth of an
    /// em for a variable face's instance reaching past its default one's
    /// bounds.
    ///
    /// Answers the top and bottom of the run's box, `None` when it has no glyph or its face no
    /// bounds.
    fn add(
        &mut self,
        em: Option<[f32; 4]>,
        pens: Pens,
        size: f32,
        synthesis: Synthesis,
    ) -> Option<(f64, f64)> {
        if pens.min_x > pens.max_x {
            return None;
        }
        let Some([x_min, y_min, x_max, y_max]) = em else {
            self.unbounded = true;
            return None;
        };
        // Logical ink geometry is f64. Widen before arithmetic: finite
        // backend coordinates can overflow when adding an aligned pen and
        // the face's overhang in f32.
        let [x_min, y_min, x_max, y_max] = [x_min, y_min, x_max, y_max].map(f64::from);
        let logical_size = f64::from(size);
        // `Synthesis::embolden_width`'s ratio peaks at 1/24, so a width is at most
        // `size / 24` whatever the device scale the rasterizer draws at.
        let bold = EMBOLDEN_REACH * logical_size / 24.0 * f64::from(synthesis.embolden_scale());
        // The rasterizer skews after it emboldens, so the bold reach is
        // skewed too.
        let slant = f64::from(skew_slant(synthesis.skew_degrees))
            * (y_max.abs().max(y_min.abs()) * logical_size + bold);
        let halo = f64::from(synthesis.halo_width(size));
        let margin = f64::from(GLYPH_INK_MARGIN) + 0.05 * logical_size + bold + halo;
        let rect = Rect::from_ltrb(
            f64::from(pens.min_x) + x_min * logical_size - slant - margin,
            f64::from(pens.min_y) - y_max * logical_size - margin,
            f64::from(pens.max_x) + x_max * logical_size + slant + margin,
            f64::from(pens.max_y) - y_min * logical_size + margin,
        );
        self.rect = Some(self.rect.map_or(rect, |ink| ink.union(&rect)));
        Some((rect.min.y, rect.max.y))
    }

    /// The box, `None` when a face gave no bounds; a paragraph with no glyph
    /// inks nothing.
    fn finish(self) -> Option<InkBox> {
        if self.unbounded {
            return None;
        }
        Some(self.rect.map_or(InkBox::NOTHING, InkBox::around))
    }
}

#[cfg(test)]
mod tests {
    use super::RunRows;

    /// Runs whose baselines fall down the paragraph can be searched by them, one no more than a font
    /// size above the run before it among them; runs that do not, or one that inks nobody knows where,
    /// cannot.
    #[test]
    fn runs_are_searched_only_where_their_baselines_fall() {
        let reach = |runs: &[(f32, Option<(f64, f64)>)]| {
            let mut rows = RunRows::default();
            for &(baseline, inked) in runs {
                rows.add(baseline, 10.0, inked);
            }
            rows.reach()
        };
        let inked = |baseline: f32| Some((f64::from(baseline) - 8.0, f64::from(baseline) + 2.0));
        let fallen = [10.0, 20.0, 20.0, 30.0].map(|down: f32| (down, inked(down)));
        assert!(reach(&fallen).is_some());
        for down in [30_000.0_f32, 1e6] {
            let rounded = [down, down.next_down()].map(|down| (down, inked(down)));
            let widened = reach(&rounded).expect("a rounding is no order");
            assert!(widened.above > 8.0 + (down - down.next_down()));
        }
        let after_a_subscript = [10.0, 12.0, 10.0].map(|down: f32| (down, inked(down)));
        let widened = reach(&after_a_subscript).expect("on one line");
        assert!(widened.above >= 10.0 && widened.below >= 4.0, "{widened:?}");
        let raised = [10.0, 40.0, 20.0].map(|down| (down, inked(down)));
        assert_eq!(reach(&raised), None);
        assert_eq!(reach(&[(f32::NAN, None)]), None);
        assert_eq!(reach(&[(10.0, Some((f64::NEG_INFINITY, 0.0)))]), None);
    }
}
