# ADR-0553: A place in a text is a leader in the scene, which an overlay follows and an observer reads

- **Status:** Accepted (2026-12-28)
- **Date:** 2026-12-28
- **Revised:** 2027-01-01: Confirmation names `crates/flui-layer/tests/follower.rs` directly.
- **Related:** [ADR-0276](ADR-0276-a-follower-takes-its-leaders-full-transform-and-may-hide-with-its-clips.md)
  (how a follower takes its leader's transform and clips, which §4 extends by the part of the leader),
  [ADR-0304](ADR-0304-the-scene-is-retained-and-damage-is-the-footprint-of-its-patch.md) §3 (the
  retained scene that resolves both),
  [ADR-0490](ADR-0490-a-paint-draws-the-subtrees-its-clips-show-and-measures-the-ones-they-hide.md)
  (a hidden subtree that holds a leader is still painted),
  [ADR-0030](ADR-0030-platform-text-input-ime-capability.md) and
  [ADR-0090](ADR-0090-ime-pull-text-store-contract.md) (what an input method reads, which §7 leaves),
  [ADR-0214](ADR-0214-selection-area-text-runs.md) (what assistive technology
  reads, which §7 leaves),
  [ADR-0452](ADR-0452-a-paragraph-lays-out-the-boxes-its-spans-embed-and-an-editing-value-holds-its-placeholders.md)
  (a widget in the flow of a text, for content that takes room there),
  [ADR-0439](ADR-0439-a-motion-track-is-a-pure-function-of-time-in-the-scene-that-the-raster-side-samples-on-a-cadence-and-the-hit-test-reads-at-the-events-time.md) (motion the raster side samples, which a leader is read without),
  [ADR-0536](ADR-0536-a-popup-is-a-subtree-of-its-window-drawn-on-a-surface-past-its-edge.md) (popups, which menus on a word are)

## Context and problem statement

An application that puts something beside a word (a comment marker, a spelling menu, a mention
list, a tour's bubble) needs the word's place in the window, and needs to hear when it moves. FLUI
has no public answer. The render objects know it (`RenderEditable::boxes_for_range`,
`RenderParagraph`'s caret and selection boxes), but a widget reaches them only by downcasting a
render object it does not own. `GeometryObserver` reports a whole child's box and `RenderParagraph`
can move its glyphs inside a box that keeps its size: another alignment, another break of the
lines, a font that arrives.

Inside the framework the problem is solved once already. The ends of a selection are published by
the text itself as leaders in the scene, one link for each end of both render objects. The touch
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
`create_state` and cloned into the text and into whatever follows it. It holds claims, not one
link: each text it is given to mints a `LayerLink` of its own and adds it when it mounts or when a
rebuild gives it the anchor, and withdraws it when it unmounts or a rebuild takes the anchor away.
The newest claim is the one followed. So two texts that hold one anchor, as the two sides of a
cross-fade do, never publish under one link, and when the later text leaves, the earlier one that
still stands is followed again. An anchor given twice to one text marks the later place. An anchor
with no claim has no geometry.

A claim changes while the tree is built or laid out, so it runs no listener there. It marks the
render objects of the anchor's followers for paint, and they read the link when they paint, in the
same frame. Its observers are told from the post-frame lane, when the frame's claims have settled.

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
clamped. An empty range publishes nothing: a caret is asked for by name. A line break at an end of
the range draws nothing and is left out. An ellipsis is one character, which stands whole for the
glyphs it hides of a range that shows others, and a range it hides whole has no place.

The bytes are those of the text the controller holds (`TextEditingController::text`), what an input
method composes included: the same offsets its caret and selection are given in, so an anchor at the
controller's caret needs no conversion. An obscured field maps them through its mask, where it maps
its caret. The anchor does not follow an edit. The owner of the value passes the new range with the
new text; until it does, the old range stands, clamped. An owner that anchors a word after the caret
listens to the controller, which tells it of a composition, and not to `on_changed`, which does not.

§3 **One box, its two ends and its fragments.** The leader's rectangle is the smallest one over
every box of the range. A range on several lines, or one that mixed directions split, has several
boxes, and the rectangle covers glyphs that are not in the range. So the leader carries more:

```rust
/// In the leader's own space.
pub struct LeaderParts {
    /// The caret before the first grapheme of the range in reading order.
    pub start: TextBox, // a caret's rectangle and the `TextDirection` of its run
    /// The caret after its last one.
    pub end: TextBox,
    /// One box per stretch of one direction on one line, in visual order line by line.
    pub fragments: Box<[TextBox]>,
}
```

`LeaderLayer` holds `Option<Arc<LeaderParts>>`, `None` for every leader that is not in a text. A
`Caret` starts and ends in one place and has no fragment, so a marker beside it knows its direction
too. A follower aligns within one part, chosen by `FollowerLayer`'s new
`#[non_exhaustive] enum LeaderPart { Whole, Start, End }`; on a leader without parts each of them is
the whole rectangle. The ends are carets and not fragments because the first box from the left is
not where a right-to-left range starts. They carry a direction because the side that is free of the
text follows from it: past the end of a Latin range is to its right, past the end of an Arabic one to
its left.

§4 **Following.** `TextFollower::new(&TextAnchor, child)` is the public widget over
`RenderFollowerLayer`, for a marker in an `Overlay`: `.part(LeaderPart)`,
`.leader_point(…)`, `.child_point(…)`, `.offset(…)`, and `.escapes_clips()`. Its points are
`AlignmentDirectional`, and at `Start` and `End` they and the offset are resolved by the direction
of that end, so one setting puts a marker after the last word in either script; at `Whole` the ambient
`Directionality` resolves them. The
child turns and scales with the text. By default it is hidden, and takes no pointer, while the clips
on the text's chain hide the point it hangs from, and it is hidden while the anchor has no geometry.
A scroll, a new alignment and a transform above the text move it at composite time and rebuild
nothing.

This extends ADR-0276 §1 and §2, whose formulas take the leader's size: one function gives the
anchor point of a follower for its part, and the resolution, the `Hide` test and the hand-built
tree's oracle all call it. ADR-0276 §1 states the part.

A menu or a list that must stay on the screen is not a `TextFollower`, which has no fallback side
and turns with the text. It is a popup (ADR-0536) opened from an event, whose placement takes the
rectangle §5 last reported. A popup that moves while it is open, as its word moves, is not part of
this record.

§5 **Reading.** `TextAnchorObserver::new(&TextAnchor, callback, child)` reports
`Option<TextAnchorGeometry>`:

```rust
#[non_exhaustive]
pub struct TextAnchorGeometry {
    /// The rectangle over the whole range, in the leader's own space.
    pub bounds: Rect<f64>,
    /// Its ends and its boxes, in the same space; a caret has no box.
    pub parts: Arc<LeaderParts>,
    /// The map from that space into the window; `None` where a transform or a clip above
    /// the text gives it no place there, as a perspective behind the eye does.
    pub to_window: Option<Matrix4>,
    /// What the clips above the text leave of the window.
    pub clip: Rect<f64>,
}
```

It reads a `LeaderWatch`. The callback runs from the post-frame lane with no borrow held:

- once after the observer mounts, with the value that stands, though no frame moves it;
- after each frame that changed the value by more than rounding, the parts included: a range that
  breaks elsewhere inside the same rectangle is a change;
- with `None` when a place it reported is no longer drawn: the text left the scene, as a row does past
  its list's cache or a sliver out of its viewport, or `max_lines` or an ellipsis cut the whole range;
- again after a rebuild that names another anchor which has a place, the same place included;
- after a change of the claim followed, where the place differs: the observer moves its watch in the
  post-frame lane, once the version that holds the new leader is applied, so a text replaced or moved
  to another parent in one frame is one report and no `None` between, and none where the new text
  stands where the old one did;
- again with the same place where the text left the scene and came back, under the same claim, before
  its report ran, as after a panic that put the report off.

It may write signals, and what it changes is built in the next frame. A callback whose write leaves
the text where it is hears nothing more, and no frame is asked for. One that moves its own text each
time it hears of a move does not converge, and is reported as any window that never settles; in a
debug build the report names the line that minted the anchor, which `TextAnchor` keeps there, and not
the window alone. A text behind a clip, as one scrolled out of a `SingleChildScrollView` is, keeps its
geometry, since a paint keeps a subtree that holds a leader, and `clip` says that nothing of it shows.

A callback that panics is contained as that of a `GeometryObserver` is: the frame's post-frame lane
stops there and resumes the panic, and the reports queued after it run in the next frame, which the
lane asks for. The observer already holds the new value, so nothing is told twice.

`LeaderGeometry` stays the `Copy` value its readers take. The watch holds the parts beside it, in
`LeaderWatch::parts()`, and compares both.

§6 **What it costs.** The anchors live in the boxed part of `RenderParagraph`, which a plain text
does not allocate, and beside the selection in `RenderEditable`. The parts
are computed when the text was laid out again or the range changed, in the text's own space, before
the field's scroll: the scroll is in the leader's offset, applied at each paint. Equal parts keep the
`Arc`, so the leader is equal and the scene keeps its entry. A frame that repaints the text in
another colour, scrolls a field of many lines or does not touch the text measures no place: the
text allocates nothing for its anchors, and each costs the scene what any other leader does. A
caret that moves asks its field for a layout, after which each anchor is measured once.

§7 **The handles are on it; input methods and accessibility stay.** Both render objects publish
their anchors through one `set_leaders(&[TextLeader])`, a `TextLeader` being an `AnchoredText` and
its link, and a selection's handle is a `Caret` among them. An input method keeps asking the text
store, which reads the field when it is asked (ADR-0090), and its cursor-area loop stays: it also tells the store
of an edit and of a move of the field. Assistive technology keeps the text runs, which each layout
describes again with their new places. An anchor adds no node to either: the content an application
hangs beside a word says what it is with `Semantics`.

### Consequences

- Good, because an overlay beside a word follows a scroll, a rotation and a new line break with no
  code of the application's in the frame.
- Good, because the framework's handles and an application's marker are one mechanism, tested once.
- Good, because the value reported is read from the version the frame applied, not from a render
  object at some phase.
- Bad, because an animation the raster side samples (a `MotionTrack`) is read at rest, as ADR-0276's
  followers already read it: under a text that turns by such a track the follower stands at the end
  of the motion while the text travels, and the observer reports that end once.
- Bad, because a leader pins its text. A list that anchors a word in every row paints the rows of
  its cache outside the viewport too; an application anchors the rows it shows.
- Bad, because `LeaderLayer` stops being `Copy`, and each reader of it is edited.
- Bad, because an observer that builds something from the geometry shows it one frame late.
  `TextFollower` is there for what must not lag.
- Neutral, because highlights and underlines stay painting: they are spans' decorations or a
  painter's, not overlays.

### Confirmation

Each row is a test the change that builds the section brings.

| Decision | What holds it |
|----------|---------------|
| §1, one text read | a cross-fade of two texts with one anchor: the follower stands by the later one, and by the earlier again once the later leaves; no debug assertion fires; an anchor twice on one text; an anchor given to and taken from a mounted text |
| §1, no lost frame | a text replaced, and one reparented, in one frame: the follower is drawn in that frame, and the observer hears no `None` |
| §2, clamping, graphemes and ellipses | `paragraph_places_a_range_on_its_graphemes`, `paragraph_publishes_what_its_box_shows_of_a_range` |
| §2, a field's text | the controller's own caret anchored while an input method composes, and a range in an obscured field, stand where the field draws them |
| §3, ends and fragments | a wrapped range; an Arabic range with a number; a Latin range with a Hebrew tail; a `Caret` in Arabic text; for each the drawn glyphs against the parts, and a marker at `End` that covers none of them |
| §4, no build | `Frame::report` of a scroll: no element is built; a new alignment, a scale and a scroll each move the follower in their own frame |
| §4, turned, scaled and clipped texts | `crates/flui-layer/tests/follower.rs` for each `LeaderPart`, on a leader with parts and on one without, the oracle and the `Hide` test included |
| §5, delivery | an observer mounted after its text hears once; `None` on a cut range; another anchor; the same rectangle with other fragments; a `Caret` |
| §5, convergence | a scenario whose callback writes the place to a signal settles; a frame that moves nothing calls nothing; one whose callback moves its own text is reported with the line of its anchor |
| §5, a callback that panics | with two observers of one anchor and one of another, the panic leaves the frame once, the others hear in the next frame, and the next move is told to all three |
| §6, the field's scroll | a scroll inside a field of many lines moves the follower and computes no box |
| §6, no allocation | `text_measures_its_places_once_per_layout`: a repaint with a range over a thousand lines asks the heap for what one with a caret does |
| §6, size | the `size_of::<RenderParagraph>()` assertion of `paragraph.rs`, unchanged |
| §7, one mechanism | the handles have no path of their own in either render object; the widget tests of the handles of `SelectionArea` and `EditableText` keep every assertion on what a handle does |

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
  any other place is a query of the render object, which checks its cached layout and answers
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
  §3 has both ends.
- To revisit: an application that anchors hundreds of ranges in one text. Each is a scene entry and
  a watch, and a list of ranges under one leader would then be measured against it.
