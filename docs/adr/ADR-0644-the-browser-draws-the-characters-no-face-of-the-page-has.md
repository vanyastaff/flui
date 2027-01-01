# ADR-0644: The browser draws the characters no face of the page has, into a face FLUI writes

- **Status:** Accepted (2027-01-01)
- **Date:** 2027-01-01
- **Related:** [ADR-0271](ADR-0271-the-host-feed-asks-the-platform-which-faces-fall-back.md) (the order walked past
  a style's families; the web gives no answer to its question),
  [ADR-0505](ADR-0505-a-glyph-is-looked-for-in-every-family-its-style-lists.md) (registered faces end that order),
  [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md)
  (a run names its face by its bytes), [ADR-0270](ADR-0270-the-emoji-generic-starts-with-the-platforms-colour-face.md)
  (the emoji generic)
- **Sources:** `flutter/flutter@76aae2c85f0db7946145c2f87d53d25303c6ba48`,
  `linebender/parley` 0.14.0 as published

## Context and problem statement

Without asking its user, a page has no list of the fonts of its host and no bytes of them. FLUI on the web shapes with
the bundled Roboto
and with what the application registers, so a chat, a name or a search result in Chinese, Japanese, Korean, Arabic,
Hindi or Thai is a row of boxes, and so is every emoji. The application cannot ship its way out of it: the text is
the user's, and faces for all of it weigh tens of megabytes. The browser beside the canvas has every one of these
faces and draws with them through `CanvasRenderingContext2D`, which takes a string and gives pixels and widths.

Who draws a character that no face of the page has, and how does the text stack learn its width?

## Decision drivers

- A character the browser can draw is drawn, on the first frame that holds it, with nothing to download.
- Line breaks, the caret, selection, bidi order and ellipsis are FLUI's on every host: one code path, one test suite.
- A page in Latin letters pays nothing: no time at start, no call into JavaScript.
- Layout stays synchronous and deterministic in the headless tests.
- The raster side takes a run as it is today: a face's bytes and glyph indexes, across a thread or a process.

## Considered options

1. FLUI writes a small font in memory, whose glyphs hold the characters to draw in place of outlines. The shaper
   reads it as any other; the rasterizer asks the browser for the pixels of each glyph.
2. Faces are downloaded as the characters appear, as Flutter does with Noto slices.
3. Whole paragraphs are laid out and drawn by the browser into a canvas, as Flutter's experimental `WebParagraph`.
4. Text is DOM elements over the canvas.
5. The application ships the faces.

## Decision

Chosen option: 1, because it alone needs no network and leaves layout where it is. A face is the one thing the
shaper, the line breaker, the fallback order, the display list and the glyph atlas already agree on, so a face is
what the browser's glyphs are brought in as.

### §1 A drawn face

A **drawn face** is a font file with the tables the shaper reads (`cmap`, `hmtx`, `GSUB`, `head`, `hhea`, `maxp`,
`name`, `OS/2`) and a table `FLdr` in place of outlines: for each glyph, the characters it stands for. It is built
by `flui-painting` from the clusters of a text and the widths the host measured. Nothing else says that a glyph is
the browser's: a rasterizer that holds the bytes knows what to draw, and one that has nobody to ask draws nothing.
A file of an application that has this table is refused, as its number could be that of a face FLUI wrote. The numbers
are those of one process.

The glyph of a cluster of several characters (an emoji with a skin tone, a syllable of Devanagari) is a ligature of
them in `GSUB`, so the caret and the selection treat it as they do a ligature of any face.

### §2 The host is asked through one trait

```rust
/// Measures and draws characters with the faces of the host, for a page that cannot have their files.
pub trait HostGlyphs: Send + Sync {
    /// How wide `glyph` is, in ems, and whether it has colours; `None` where the host cannot tell.
    fn measure(&self, glyph: &HostGlyph<'_>) -> Option<HostGlyphMetrics>;
    /// `glyph` at `size` device pixels an em, its pen `offset` of a pixel right of a whole one.
    fn draw(&self, glyph: &HostGlyph<'_>, size: f32, offset: f32, skew_degrees: i8) -> Option<GlyphImage>;
}
```

A `HostGlyph` is a cluster, a style (text, bold text, emoji), whether the letters beside it join it, and, once it was
measured, whether it has colours. The composition root of the web gives the same host to the font collection
(`FontCollection::set_host_glyphs`) and to the engine (`GpuContext::set_host_glyphs`), which keeps it over the loss of
its device. A host that answers
ADR-0271's question has none. Where a browser blurs what a canvas gives back, against tracking, or gives no canvas,
it answers nothing, and the characters are boxes as they were.

The browser's canvas is a `thread_local!` of `flui_native::fonts`, a grant beside those of ADR-0097: an
`OffscreenCanvas` cannot cross a thread, both sides hold the host as `Send + Sync`, and what it keeps, a size and a
font chosen, no answer depends on.

### §3 Faces are written as texts need them

Before a text is shaped its clusters are compared with the characters the collection's faces map. A text of Latin,
Greek or Cyrillic letters ends here without a call. The clusters nothing maps are measured and written into a drawn
face, and the text is shaped once, with its face there. A registration of this kind does not raise the collection's
generation: no text laid out before held such a cluster, so none is laid out again.

Han and Hangul are written as whole blocks the first time one of them is met, since each of their characters is as
wide as the next: one measurement stands for the block.

**One face a script, which grows.** The characters of a cluster have to be in one face, and a shaper takes the first
face of its order that maps them all. Two faces of one script would part what either holds together, by the order in
which the texts came. So a collection has one drawn face for each script at each weight, and one for emoji. New
clusters are added to it and its file is written anew; the earlier file leaves the collection once the new one is in
its order. The file of a face is never the key of its glyphs: a glyph keeps its number as the face grows, each
file carries the number of its face (its lineage), and `FontRegistry` takes every later file for the first. An atlas
draws nothing again, and a text laid out before is still right. ADR-0416 §2 offers no removal, so that a glyph key
never outlives its face; this keeps its reason, and the collection still offers none to its callers.

Letters about a sign that takes a vowel away (a virama) are one cluster here where the sign joins them, since a face
of the browser may draw them as one; Unicode's clusters say so of some scripts alone. A sign that is only seen, as the
asat of Burmese, joins nothing; a vowel sign after its letter is one cluster with it, in Burmese too.
What a cluster falls apart into where a line ends in it is written beside it.

**What it costs.** A browser takes about 133 µs to measure a cluster it has not met and 41 µs to draw one. The file of
a script is written anew for each text that brings something new to it: 84 µs at a hundred clusters of Devanagari,
0.2 ms on the way to a thousand and 0.7 ms on the way to five thousand, in a development build on a desktop; a text
with nothing new writes none. A text made to hold 20 000 clusters holds the first frame for some three seconds, once, and
leaves later ones of the collection to boxes.

Drawn faces end the fallback order of a text, after the host's, FLUI's tables' and the application's own.
An emoji comes to
them after the faces that have it in colour, and before those that have it in one.

A collection holds at most 20 000 such clusters, Han and Hangul apart; a text past that is drawn in boxes. Characters
below U+0530, the letters of Latin, Greek and Cyrillic, are never asked for. The text comes without its language
(ADR-0574), so the browser picks
the forms of Han as it does for the page.

### §4 Arabic letters join

A letter of Arabic has up to four glyphs, for its place in a word, and `GSUB` of the drawn face picks one (`fina`,
`init`, `medi`, and `rlig` for lam with alef) as it does in any face. The host is told the sides on which the letter
joins and draws it beside a stroke that joins (U+0640), cut off a pixel past the pen, so that no gap shows between
letters; in a text that is half seen through, the two pixels they share are darker. A letter so measured adds up to the
width of the word.

### §5 Pixels

A glyph of a text is a coverage mask at its device size, and a distance field made from a larger mask where the text
is turned or scaled. A picture is a colour image at its device size, as one of an embedded strike is. Which of the two a
glyph is, the browser says as it is measured: it is drawn in a colour no picture has and read back. An arrow or a
heart is asked for in its form for text, and comes in colours where the browser has no other.

### Consequences

- Good, because a page shows the characters and emoji of every script its browser has,
  and the package grows by the code alone.
- Good, because a test on any host lays out the same text by giving the trait fixed widths.
- Bad, because what one cluster does to the next, kerning and the joining of scripts other than Arabic, is lost; a
  text in a serif or a monospaced family has the characters its face lacks from the one sans-serif of the browser.
- Bad, because a picture of the same page differs from one browser to another, as its DOM does.
- Neutral, because an application that needs one look everywhere registers its faces, and they come first.

### Confirmation

`crates/flui-painting/tests/drawn_faces.rs` lays out scripts, conjuncts and emoji over fixed widths and
reads the lines, the caret and the glyph each cluster became. `crates/flui-native/tests/web_browser/` asks Chrome
for widths and pixels: eleven texts drawn a glyph at a time differ from the same texts drawn whole by the page in less
than 2 % of their ink, and in less than 4 % for a vowelled Arabic word of thin strokes, whose letters Chrome puts on
whole pixels.

## Pros and cons of the options

### 1. A drawn face

- Good, because the frame is right the first time, offline and behind any firewall.
- Good, because each glyph is drawn once per size and then is a glyph of the atlas.
- Bad, because a font writer, small as it is, is ours to keep.

### 2. Download on demand

- Good, because every browser shows one look, and the shaper has the real face.
- Bad, because the first frame has boxes, or waits. Flutter's table of what each slice covers is itself about
  2 MB of source (`engine/src/flutter/lib/web_ui/lib/src/engine/font_fallback_data.dart`).
- Bad, because text a user reads is told to a third party, by the slices asked for; a closed network has none.

### 3. Paragraphs drawn by the browser

- Good, because joining, kerning and marks are all the browser's.
- Bad, because lines, carets and selection come from a second engine and differ from every other host; a
  paragraph that changes one letter is drawn and uploaded whole.

### 4. DOM text

- Good, because the browser's own selection, search and translation see it.
- Bad, because an element lies over the canvas or under it: clips, glass, transforms and order between text and
  pictures are lost.

### 5. Shipped faces

- Good, because one look everywhere.
- Bad, because it is megabytes for each script, and the application cannot know which ones its users write.

### Two other ways to the browser's faces

- `queryLocalFonts()` gives the bytes, after a question to the user, in Chrome on a desktop alone.
- `TextMetrics.getTextClusters()` and `fillTextCluster()` would draw a cluster with its neighbours in place, kerned and
  joined in any script. Chrome 159 has them behind a flag alone; once a
  browser ships them, `BrowserGlyphs` may use them behind the same
  trait.

## More information

Measured in headless Chrome 159 on Linux, 32 px: the widths of clusters measured alone add up to the browser's width
of the whole text for Chinese, kana, Hangul, Thai, Devanagari and emoji to 0.01 px, and for Hebrew to 0.3 px of 98,
which is its kerning. A cluster costs about 41 µs to draw and read back, and 133 µs to measure the first time.
