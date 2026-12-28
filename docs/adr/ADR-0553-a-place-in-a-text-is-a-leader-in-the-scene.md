# ADR-0553: A place in a text is a leader in the scene, which an overlay follows and an observer reads

- **Status:** Proposed (2026-12-28)
- **Date:** 2026-12-28
- **Related:** [ADR-0276](ADR-0276-a-follower-takes-its-leaders-full-transform-and-may-hide-with-its-clips.md)
  (how a follower takes its leader's transform and clips, which §4 uses as it is),
  [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md) §3 (the
  retained scene that resolves both),
  [ADR-0490](ADR-0490-a-paint-draws-the-subtrees-its-clips-show-and-measures-the-ones-they-hide.md)
  (a hidden subtree that holds a leader is still painted),
  [ADR-0030](ADR-0030-platform-text-input-ime-capability.md) and
  [ADR-0090](ADR-0090-ime-pull-text-store-contract.md) (what an input method reads, which §7 leaves),
  [ADR-0214](ADR-0214-selection-area-text-runs.md) (what assistive technology
  reads, which §7 leaves),
  [ADR-0452](ADR-0452-a-paragraph-lays-out-the-boxes-its-spans-embed-and-an-editing-value-holds-its-placeholders.md)
  (a widget in the flow of a text, for content that takes room there)

## Context and problem statement

An application that puts something beside a word (a comment marker, a spelling menu, a mention
list, a tour's bubble) needs the word's place in the window, and needs to hear when it moves. FLUI
has no public answer. The render objects know it (`RenderEditable::boxes_for_range`,
`RenderParagraph`'s caret and selection boxes), but a widget reaches them only by downcasting a
render object it does not own. `GeometryObserver` reports a whole child's box and `RenderParagraph`
can move its glyphs inside a box that keeps its size: another alignment, another break of the
lines, a font that arrives.

Inside the framework the problem is solved once already. The ends of a selection are published by
the text itself as leaders in the scene (`set_selection_handles` of both render objects). The touch
handles, the toolbar and the magnifier follow them at composite time, and a
`LeaderWatch` tells the handles of a new line height after the frame that changed it, with nothing
rebuilt to find out.

Which public contract gives an application the place of a range of a text, and is it that mechanism
or another one? The scope is `flui-layer`'s leader, `flui-rendering`'s leader watch, the two text
render objects of `flui-objects`, and the `Text`, `EditableText` and `TextField` widgets.

## Decision drivers

- A moved range is heard of without a layout or a build made to look for it.
- One mechanism for the framework's handles and an application's overlay.
- Rotation, scale and clips above the text are taken into account by whoever places the overlay,
  not by each application.
- No callback runs during layout or paint, and a report that asks for a frame converges.
- A text without an anchor pays nothing, and a frame that moves no anchor allocates nothing.
- A place read after the text went, or was replaced, is absent, never another text's place.

## Considered options

1. **A leader per anchored range.** The text publishes the range's box under a link, an overlay
   follows the link, and an observer reads it through a leader watch.
2. **A revision of the text's geometry.** The painter counts changes, a handle exposes the counter
   and the queries (`caret_rect`, `boxes_for_range`), and a consumer compares.
3. **A callback with the layout**, as Compose's `onTextLayout`.
4. **Queries on the render object alone**, as Flutter.

## Decision

Chosen option: 1, because the scene already resolves a leader's transform and clips, already tells
a watch only of the leaders a frame moved, and already carries the selection handles.

§1 **The anchor.** `flui_widgets::TextAnchor` names one place in one text. It is minted in
`create_state` and cloned into the text and into whatever follows it; it wraps a `LayerLink` and
does not expose it. It borrows nothing from a render object, so a text that is unmounted, replaced
or moved under another parent leaves an anchor with no geometry until a text publishes it again.
One anchor on two texts at once is the error two leaders on one link already are.

§2 **What it marks.** `Text`, `EditableText` and `TextField` take
`.anchor(&TextAnchor, AnchoredText)`, any number of times:

```rust
#[non_exhaustive]
pub enum AnchoredText {
    /// The glyphs of these bytes of the plain text.
    Range(Range<usize>),
    /// The caret at this position, as tall as its line.
    Caret(TextPosition),
}
```

An end inside a grapheme moves to its start, as a selection's end does, and one past the text is
clamped. An empty range publishes nothing: a caret is asked for by name. The anchor does not follow
an edit: the owner of the value knows which edit it made and passes the new range with the new text
in the same build, so the two never disagree for a frame.

§3 **One box and its fragments.** The leader's rectangle is the smallest one, in the text's own
space, over every box of the range. A range on several lines, or one that mixed directions split,
has several boxes, and the rectangle covers glyphs that are not in the range. So the leader also
carries the boxes: `LeaderLayer` gains `fragments: Option<Arc<[Rect<f64>]>>`, one per stretch of one
direction on one line, in visual order line by line, relative to the leader. `None` is a range of
one box. A follower aligns within the rectangle or within the first or the last fragment, chosen by
`FollowerLayer`'s new `LeaderPart { Whole, First, Last }`: the marker at the end of a wrapped
sentence stands after its last word, not at the right edge of its widest line.

§4 **Following.** `Anchored::new(&TextAnchor, child)` is the public widget over
`RenderFollowerLayer`, for content in an `Overlay`: `.part(…)`, `.leader_point(Alignment)`,
`.child_point(Alignment)`, `.offset(…)`, and `.escapes_clips()`. It takes ADR-0276's rules as they
are. The child turns and scales with the text. By default it is hidden, and takes no pointer, while
the clips on the text's chain hide the point it hangs from, and it is hidden while the anchor has
no geometry. It moves at composite time: a scroll, a new alignment and an animation above the text
rebuild nothing.

§5 **Reading.** `TextAnchorObserver::new(&TextAnchor, callback, child)` reports
`Option<TextAnchorGeometry>`:

```rust
#[non_exhaustive]
pub struct TextAnchorGeometry {
    /// The rectangle over the whole range, in the text's own space.
    pub bounds: Rect<f64>,
    /// The boxes of the range, in the same space; one where the range is one box.
    pub fragments: Arc<[Rect<f64>]>,
    /// The map from that space into the window.
    pub to_window: Matrix4,
    /// What the clips above the text leave of the window.
    pub clip: Rect<f64>,
}
```

It is a `LeaderWatch` with `GeometryObserver`'s delivery. The callback runs from the post-frame
lane with no borrow held, once when the anchor first stands and then after each frame that changed
the value by more than rounding. It may write signals, and what it changes is built in the next
frame. A callback whose write leaves the text where it is hears nothing more, and no frame is
asked for. One that moves its own text each time it hears of a move does not converge, and is
reported as any window that never settles. `None` says that the range is not drawn: the text left
the scene, or `max_lines` or an ellipsis cut the whole range. A range scrolled out of view keeps its
geometry, since a paint keeps a subtree that holds a leader, and its `clip` says that nothing of it
shows.

§6 **What it costs.** The anchors live in the boxed part of `RenderParagraph` that a plain text does
not allocate, and in `RenderEditable` they take the place of its two handle links. The boxes of a range are computed when the
text was laid out again or the range changed, and compared with the ones held: equal boxes keep
the `Arc`, so the leader is equal and the scene keeps its entry. A frame that repaints the text in
another colour, or does not touch it, computes nothing and allocates nothing for its anchors.

§7 **The handles move onto it; input methods and accessibility stay.** `set_selection_handles` of
both render objects is replaced by the list of anchors, in which a handle is a `Caret`, and is
deleted in the change that brings the list. An input method keeps asking the text store, which
reads the field when it is asked (ADR-0090), and its cursor-area loop stays: it also tells the store
of an edit and of a move of the field. Assistive technology keeps the text runs, which each layout
describes again with their new places. An anchor adds no node to either: the content an application
hangs beside a word says what it is with `Semantics`.

### Consequences

- Good, because an overlay beside a word follows a scroll, a rotation and a new line break with no
  code of the application's in the frame.
- Good, because the framework's handles and an application's marker are one mechanism, tested once.
- Good, because the value reported is the one drawn: it is read from the version the frame applied.
- Bad, because a leader pins its text. A long list that anchors a word in every row paints the rows
  outside the viewport too; an application anchors the rows it shows.
- Bad, because `LeaderLayer` stops being `Copy`, and each reader of it is edited.
- Bad, because an observer that builds something from the geometry shows it one frame late.
  `Anchored` is there for what must not lag.
- Neutral, because highlights and underlines stay painting: they are spans' decorations or a
  painter's, not overlays.

### Confirmation

| Decision | Held by |
|----------|---------|
| §1, a stale anchor has no geometry | a contract test: unmount, replace and reparent the text, then read the anchor |
| §2, clamping and graphemes | rows over an emoji sequence, an end past the text and an empty range |
| §3, several lines and mixed directions | a wrapped range and an Arabic word in a Latin line, each fragment compared with the drawn glyphs; `LeaderPart::Last` after the last word |
| §4, no build | `Frame::report` of a scroll and of a new alignment under an `Anchored`: no element built above the text's own |
| §4, turned, scaled and clipped texts | rows of `flui-layer`'s `follower_resolution` for each `LeaderPart` |
| §5, convergence | a scenario whose callback writes the place to a signal settles; one frame with no move calls nothing |
| §6, no allocation | a row of the warm-frame allocation tests: a colour change over an anchored range |
| §6, size | the `size_of::<RenderParagraph>()` assertion of `paragraph.rs`, unchanged |
| §7, one mechanism | `set_selection_handles` is gone from the tree; the widget tests of the handles of `SelectionArea` and `EditableText` pass unedited |

## Pros and cons of the options

### 1. A leader per anchored range

- Good, because transforms, clips, hiding and hit testing are ADR-0276's, already tested.
- Good, because a frame reads only the watched leaders it moved.
- Good, because it cannot be read at a wrong time: there is a value only in an applied scene.
- Bad, because a place is known only after a paint. Content that takes room in the text needs it
  during layout; that is an inline child (ADR-0452), not an anchor.

### 2. A revision of the text's geometry

- Good, because any query of the painter becomes available, hit testing and word boundaries too.
- Bad, because a revision says that something changed, not that this range did: each consumer reads
  again on every edit anywhere in the text.
- Bad, because the scroll, the rotation and the clips above the text are not in it, so an overlay
  still needs a second signal for each.
- Bad, because the handle must refuse a read during layout and after an unmount, which is a run-time
  rule on every caller.

### 3. A callback with the layout

- Good, because the whole layout is handed over once, and it is the familiar shape.
- Bad, because the callback runs in the middle of the frame, where a write to state asks for another
  pass or shows a frame with the old value.
- Bad, because the place it gives is the text's own, not the window's, and a scroll calls nothing.

### 4. Queries on the render object alone

- Good, because it needs no new contract.
- Bad, because it is today's state: a downcast to a render object, a poll to learn of a change, and
  a layout read whose phase nobody checks.

## More information

- Flutter 3.50.4 is the counterpart. `RenderEditable` publishes the two ends of its selection as
  leaders (`flutter/flutter@3.50.4 packages/flutter/lib/src/rendering/editable.dart:2630-2658`), and
  any other place is a query of the render object, which lays the text out again to answer
  (`rendering/paragraph.dart:1114-1117`, `:1145-1152`). Its weak spot is that nothing tells the
  caller to ask again; [flutter/flutter#140756](https://github.com/flutter/flutter/issues/140756)
  asks for that notification. This record keeps the leaders and makes them the public form.
- Compose hands a `TextLayoutResult` to `onTextLayout` whenever a new layout is computed
  ([`BasicText`](https://developer.android.com/reference/kotlin/androidx/compose/foundation/text/BasicText.composable)),
  and tells of a place in the window by another modifier, `onLayoutRectChanged`, after the layout
  pass and debounced by default
  ([reference](https://developer.android.com/reference/kotlin/androidx/compose/ui/layout/onLayoutRectChanged.modifier)).
- CSS anchor positioning takes the bounding rectangle of an anchor's fragments. Its working group
  heard the case for the first and the last fragment, the marker at the end of a wrapped inline, and
  left it for later
  ([csswg-drafts#8895](https://lists.w3.org/Archives/Public/public-css-archive/2024Jun/0201.html)).
  §3 has both.
- To revisit: an application that anchors hundreds of ranges in one text. Each is a scene entry and
  a watch, and a list of ranges under one leader would then be measured against it.
