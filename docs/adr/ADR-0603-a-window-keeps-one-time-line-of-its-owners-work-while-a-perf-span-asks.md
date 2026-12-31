# ADR-0603: A window keeps one time line of its owners' work while a perf span asks: fixed events for each node, read as journals that never change

- **Status:** Accepted (2026-12-30)
- **Date:** 2026-12-30
- **Superseded-by:** [ADR-0625](ADR-0625-a-saved-time-line-is-a-chrome-trace-the-driver-writes-and-reads-back-as-it-was.md)
  for §5 (the file), with the driver and the consequence of one writer of trace files
- **Revised:** 2026-12-30 (§7 added: a driver sums a span up for a model; §4: a read tells the period of the display)
- **Related:** [ADR-0238](ADR-0238-flui-driver-protocol.md) §10 (`perf.start` and `perf.stop`, which
  this extends); [ADR-0421](ADR-0421-a-windows-runtime-owns-every-hold-a-development-client-leaves.md)
  §1 (a span is a hold of its lease);
  [ADR-0403](ADR-0403-a-protocol-method-is-named-for-its-subject-or-its-instrument.md) §4 (how a
  journal is read, how a unit is named);
  [ADR-0242](ADR-0242-typed-inspect-and-tracing-conventions.md) §7 and §8 (spans, and the trace
  export); [ADR-0459](ADR-0459-flui-engine-measures-a-frame-through-one-timestamp-ring-one-phase-record-and-overlays-drawn-after-composition.md)
  §5 (the engine's time line of a frame);
  [ADR-0402](ADR-0402-a-binary-links-the-development-agent-only-where-a-hook-is-installed.md)
  (a build no agent serves pays nothing);
  [ADR-0398](ADR-0398-the-release-build-mode-leaves-trace-and-debug-events-out.md) (what a release
  build compiles out)
- **Sources:** `flutter/flutter@3.50.4 packages/flutter/lib/src/widgets/debug.dart`
  (`debugProfileBuildsEnabled`); the trace event format Chrome and Perfetto read,
  <https://docs.google.com/document/d/1CvAClvFfyA5R-PhYUmn5OOQtYMH4h6I0nSsKchNAySU>

## Context and problem statement

`flui inspect` shows each frame as one bar: build, layout, paint, raster and GPU time. It does not
show what inside a frame took the time, in the order it ran, as the Performance tab of a browser
does. What exists:

| Fact | Evidence |
|---|---|
| A perf span already times every build of a view, as totals for each view with no order | `BuildProfile`, `crates/flui-view/src/owner/build_owner/build_profile.rs`; `perf.stop`'s `views` |
| Layout has one `TRACE` span for each relayout root; the layout and the paint of a single node are not timed | `crates/flui-rendering/src/pipeline/owner/layout.rs` (`layout_root`) |
| A release build compiles out every `tracing` callsite below `INFO` | ADR-0398 |
| The engine hands over the steps of a frame's raster and its GPU passes with their instants, the passes one to three frames late, and only to a caller that holds the frame's sink | ADR-0459 §5; `crates/flui-runtime/src/ui_runtime/frame.rs` (`record_gpu_times`) |
| `flui-devtools` writes and reads back a trace of `X` events that `ui.perfetto.dev` opens | `Timeline::export_chrome_trace`, `crates/flui-devtools/src/timeline.rs` |

Measured before this record, in a release build in a cloud container: a span that a registry with
one timing layer sees costs 208 ns, and a 16-byte event written into a ring costs 54 ns, nearly all
of it two clock reads. A screen of 2000 nodes that builds, lays out and paints each once makes 6000
events a frame: 1.2 ms through spans, 0.3 ms through a ring.

Where is the work of single nodes recorded, who owns the record, and how does a client read it?

## Decision drivers

- A release build is measured, since that is the build whose time matters.
- The write of an event costs little beside its two clock reads: at 2000 nodes a measured frame
  loses about 2% of a 60 Hz budget.
- One check where nothing measures, and no agent code in a build no agent serves (ADR-0402).
- No process-global state and no lock on the frame path.
- Memory bounded for a window, whatever the length of the measurement and the number of clients.
- An answer asked for twice reads the same, and nothing a client read changes afterwards
  (ADR-0421: a front end sends a read again).
- Nothing measured twice by two mechanisms that can disagree.
- No second writer of a trace file.

## Considered options

1. One time line for a window, kept while a perf span asks for it and read as journals
2. A new hold and a new method group for a recording, beside `perf`
3. `tracing` spans for each node, read by the `flui-devtools` capture
4. Totals for each render object as `BuildProfile` has for views, with no order
5. A sampling profiler outside the process

## Decision

Chosen option: 1.

### §1. A span asks, the window keeps

`perf.start` takes `timeline: true`. A window keeps one time line, of 262 144 events (4 MiB), while
at least one of its spans asked for one. The first such span makes the track and holds it as
`Rc<WorkTrack>`; the window keeps a `Weak` of it, which a later span that asks upgrades, and the
track is freed with the last `Rc`, at that span's `perf.stop` or with its lease. No table beside
the lease table says whether a time line is kept: the strong count does. So the time line adds no
hold to ADR-0421's list, one span's asking refuses no other's, an event is written once however
many clients read, and a window holds 4 MiB of events at most.

### §2. The track of work

`flui_foundation::work_track::WorkTrack` is a ring of `WorkEvent`, 16 bytes each:

| Field | Size | Holds |
|---|---|---|
| `began` | 6 bytes | microseconds since the track was made; 8.9 years |
| `spent` | 4 bytes, in units of 100 ns | 7 minutes, saturating |
| `kind` | 1 byte | `Build`, `Layout`, `Paint`, `Semantics`, `Scene`, `Phase` |
| `depth` | 1 byte | how many events of the track were open when it began, saturating at 255 |
| `subject` | 4 bytes | an index into the track's table of subjects |

A subject is fixed in the program's text: the `type_name` of a view with its `CreationSite` where
the build keeps sites, the kind a render object says it is (`Inspect::kind`, the name the
inspector shows it by, which two types may share), or the name of a pass or of the whole run. The
table only grows, by the program's size and not by the length of the measurement, and an index names
the same subject for the life of the track.

`BuildOwner::track_work` and `PipelineOwner::track_work` take a `Weak` of the track, as
`BuildOwner::profile_builds` does for a `BuildProfile`. The owners write while an `Rc` lives and
pay one check when none does. The track is written by its window's owner thread alone, through a
`RefCell` whose borrow spans the write of one event and no code of the application.

These places write, and no other:

- **Build:** where `BuildProfiles::start` and `built` bracket a build. The clock is read there when
  a profile or a track is held, and one pair of reads feeds both, so a view's total and its events
  cannot disagree. A build whose panic is contained writes its event where the panic is caught.
- **Layout:** around each `perform_layout_raw` the pipeline calls. A parent's event is open while
  its children write theirs, so its `spent` includes them and `depth` says the nesting.
- **Paint:** around the paint of a node that records for the frame. A paint that only measures
  (`RecordedFor::Measure`) writes none.
- **Semantics:** the pipeline, one event for an assembly of what an accessibility reader is told.
- **Scene:** the runtime, one event from where the patch the owners staged is applied to where the
  version it made is published.
- **Phase:** the runtime, one event for a whole segment, from where its owners begin to where they
  end. The frame clock keeps how long each phase took and not when it began, and a build that a
  layout asks for runs between two layouts, so a segment has no three stretches to tell apart: a
  reader takes them from the events. The event is timed on the track's own clock, since a
  presentation's clock can be a test's.

The layout, the paint and the semantics of a frame each run as a pass over the tree, and a pass is
one event of its kind around those of its nodes: what it spent between them, on its queues and its
walk, is time of that kind and not time nobody names. A pass that finds nothing marked writes no
event, so a segment that only turned still reads as one.

The events of the pipeline are written by a guard's `Drop`, so an unwind writes them too; the
segment's event is written where the frame path has caught what unwound. The making of a scene that
unwound writes none, and its time is that of the segment alone.

### §3. Three journals, each of facts that never change

**Work.** A segment is one run of a window's owners in a frame: its build, layout and paint
(`UiRuntime`'s own term). When a segment ends, the track closes its events as entries of at most
8192 events each, in the order they were written; each entry names its segment by an ordinal the
track counts, and the last of a segment says so and holds the Rust heap held then
(`flui_foundation::heap::held()`, absent where the build does not count it). A segment of any size
is read whole, in parts. A segment that waits for text to be prepared and runs again is one
segment, from its first beginning. Its entries are closed whether or not a frame came of it: a segment that
drew nothing new, or whose frame was passed over, is the wasted work a time line is read for. When
the ring takes back an event, the entry that owns it goes whole and the journal counts it as
dropped.

**Frames.** What happens to a segment's frame is known later and in another order, so it is not a
field of the segment. It is a journal of facts in the order the runtime learned them, and it goes back
as far as the track does: the facts of a segment that has gone from the track leave, a few with each
that is added, so that no frame pays for all of them. A frame whose tracks redraw at every tick adds
sets with no segment between them. Those redraws are bounded by themselves, to 262 144 of them and to
as many steps and passes in all, past which the oldest redraw goes. The frame's submit and its first
drawing stay; only where no redraw is left are the oldest first drawings emptied, and stay as facts that
tell no time. A fact keeps its number, and `dropped` counts the numbers a read passes over. The facts are:

- `submitted`: the ordinal of the last segment that ended and the `FrameEpoch` its frame was
  given, written once the sink answered the submit;
- `settled`: the epoch, and the frame number `window.frame` tells the frame by;
- `steps` and `passes`: a set of the engine's time line (ADR-0459 §5) with its epoch, its instants
  on the track's axis, and whether its passes are complete. A fact of a frame handed over before
  the time line's first is left out: a sink keeps what nobody took, an earlier time line's last
  frames among it.

While the time line is kept, the runtime asks each `FrameSink` it submits to for the engine's time
line and drains it where it already reads a sink's GPU times, after a submit. The app joins
nothing: a reader joins a segment to its epoch, an epoch to its frame number and its sets, and
tells two sets of one epoch apart, the frame and its redraw at a tick, by their instants.

**Subjects.** The table of §2, read from an index on.

### §4. Reading

`perf.read { window, journal, since, max_entries }` reads one of `work`, `frames` and `subjects`
by `since` and `max_entries` as ADR-0403 §4 has a journal read, and answers with `dropped` and
`origin_us`. Where that section names the list `entries`, this answer names it by its journal,
since the three hold entries of three shapes and one type answers them all.
Each entry has its `seq`, the last
`seq` is the next `since`, and a read asked again answers the same while the entries are held.
`origin_us` is the making of the track on the presentation's clock, the clock of `window.frame`'s
times, and `period_us` the period of the display the window is on, where it is known. `max_entries` is
64 when absent and at most 256.

An entry of `work` holds its events as five lists of one length, `began_us`, `spent_us` (numbers
with one decimal place), `kind`, `depth` and `subject`: the n-th of each is one event. A reader
takes a `kind` it does not know as work it cannot name, so a new writer is no break of the protocol.
An answer is cut by its size: it holds whole entries up to half of the protocol's longest line. At
their longest spelling 8192 events take 440 KiB, under that half, so every read moves on.

It is answered on the owner thread like every call of a lease, between frames, from the ring
itself: there is no second store and no lock. `perf.read` through a lease whose span asked for no
time line is refused `invalid_argument`. `perf.stop` ends the span's reading. A client that wants
the events up to a moment reads on while an answer says `has_more`: the entries it left out were held
when it was made.

### §5. The file

`flui inspect` saves what it read as the trace of `X` events `flui-devtools` already writes and
reads back (ADR-0242 §8), through `flui_devtools::Timeline`: the owner thread's events on one
track, raster steps and GPU passes on tracks of their own, the heap as a counter. `ui.perfetto.dev`
and `chrome://tracing` open the same file. The app and the protocol know nothing of the format,
and no second encoder is written.

### §6. Beside `tracing`

ADR-0242 §7 stands. A track is a typed measurement of the owners, as `BuildProfile` is, not a
stream of spans: nothing subscribes to it, and nothing outside the places of §2 writes it. The
`flui-devtools` capture stays the reader of frame spans for a process that reads itself and reads
no track. Handlers, signal writes and marks are the trail's (ADR-0496) and are no events of a
track.

### §7. What a span comes to

`perf.explain { window, frame, since_frame, budget_ms }` answers where the time of a span's frames went,
in few enough bytes for a model to read. The driver composes it: it reads the journals of §3 on into the
`flui_driver::time_line::TimeLine` a client has and tells what `Breakdown::of` says of its frames. How
long each frame took is the event of its whole run and the sums of its steps, so only the few frames
that are told are broken down one by one. No second reckoning is written, in the app or here.

- **Whose it is.** The caller's connection holds the span, so the driver of that connection keeps the
  time line, for the last four windows asked about, and a second call reads only what came since. It
  goes when `perf.stop` ends the span, and when a `perf.start` that is not refused begins another. A
  read of a span that asked for no time line is refused `invalid_argument` with the call to make first.
  Outside `flui drive session` the command refuses it, since a command's span would end with it.
- **What a frame may take** is `budget_ms`, else the period of the display the window is on, which each
  answer of `perf.read` tells as `period_us`, else 60 frames a second, said to be assumed. The owners'
  work, the raster and the GPU run beside one another, so each is held to the budget by itself, with its
  median, 95th percentile and worst, and the slowest frame is the one whose longest stage is longest.
- **What it names.** The ten kinds of work on one subject that took the most time of their own over all
  the frames, with how often, what they held and the longest piece with its frame; the five steps of the
  engine that took the most time; and the five slowest frames with three kinds of work each, or one frame,
  named by `frame`, with twenty. A frame whose longest stage is the raster or the GPU has the three heaviest
  steps of that stage too, since the work of the owners does not say why it is slow. Work that presented
  nothing is counted apart. Why a view was built stays with `perf.stop`'s `views`, which the span measures
  anyway; the answer says so.
- **What it does not know** it counts in no number and says so. A segment with no epoch presented nothing,
  unless a fact that would have named it was dropped by the app or is not read yet. One call reads on in a
  long time line for a few seconds; what is left then is said too, and the next call goes on from there.
- **What it is not good for** is said in the answer: a build with debug assertions, runs of work or
  entries that were gone before they were read, segments told in part or still under way, no times of
  the engine or passes that were not timed, too few frames for a percentile.
- **As lines** it is at most 6000 bytes: a name longer than 160 is told without its modules, which come
  first, and cut only if it is still longer. The notes on what the numbers
  are not good for stay where work is left out.

### Consequences

- Good, because a release build is measured at a quarter of the cost of spans.
- Good, because the lease rules and the end of a measurement are the span's, already built.
- Good, because nothing is joined in the app, so nothing a client read is ever corrected.
- Good, because the trace file has one writer in the project.
- Bad, because the raster steps and GPU passes of the last frames before an idle window are not
  read until the window draws again: they wait in the engine for a submit. The inspector shows
  them as not yet known.
- Bad, because redraws at ticks with no owner frame between them can outrun the engine's inbox of
  sixteen sets, which drops its oldest without a count (`docs/gaps.md`).
- Bad, because the first `perf.explain` of a full ring reads all of it as JSON; the next one reads what is new.
- Bad, because where another lease kept the time line before the span began, `perf.explain` tells that
  lease's frames too: the window has one, and `since_frame` narrows the answer.
- Bad, because the file is JSON, about 100 bytes an event: 26 MB for a full ring.
- Bad, because in a browser the clock is coarse, and the `spent_us` of one node often reads 0
  there; the order and the count still hold.
- Bad, because work off the owner thread outside a segment (an image decode, a file read) is not
  on the time line.
- Neutral, because function-level stacks need a sampler (option 5), which can be laid over the
  same axis later.

### Confirmation

- `size_of::<WorkEvent>() == 16`, a `const` assertion in `flui-foundation`.
- `flui-foundation`: `a_full_ring_drops_the_oldest_segment_whole`,
  `a_long_segment_is_closed_as_several_entries`, `a_subject_keeps_its_index`.
- `flui-view` and `flui-rendering`, through the owners: `a_build_writes_one_event_and_one_total`,
  `a_build_that_panics_writes_its_event`, `a_build_that_returns_no_views_writes_its_event`,
  `a_parents_layout_event_spans_its_childrens`,
  `a_layout_that_panics_writes_its_event`, `a_pass_is_one_event_around_its_nodes`,
  `a_paint_that_only_measures_writes_no_event`,
  `owners_with_no_track_held_write_nothing`.
- `flui-runtime`, over the agent's wire: `a_frames_facts_are_entries_in_the_order_they_were_learned`,
  `a_read_asked_twice_answers_the_same`, `a_lease_that_asked_for_no_time_line_is_refused_a_read`,
  `a_second_span_joins_the_time_line_there_is_and_it_goes_with_the_last`,
  `a_long_span_keeps_the_facts_of_its_first_frame`,
  `a_build_a_layout_asked_for_stands_between_the_layouts_of_its_segment`; beside the code:
  `a_segment_the_track_holds_has_the_facts_of_its_frame`,
  `the_sets_of_a_frame_redrawn_for_long_are_bounded`,
  `a_segment_that_presents_nothing_has_its_entry`,
  `a_frames_raster_steps_and_gpu_passes_are_facts_of_its_epoch`,
  `a_segment_longer_than_an_answer_is_read_in_parts`, `the_oldest_drawings_are_emptied_past_the_bound`,
  `the_facts_of_gone_segments_leave_a_few_at_a_time`,
  `a_frame_handed_over_before_the_time_line_is_not_counted_on_it`,
  `a_segment_that_waited_is_one_from_its_first_beginning`,
  `a_read_from_past_every_number_answers_nothing`,
  `timings_of_frames_from_before_the_time_line_are_left_out`.
- The cost of a write is measured by `crates/flui-foundation/benches/work_track.rs`, run by hand;
  no check in CI holds a wall-clock bar, and no perf scenario holds the cost on a whole screen yet
  ([gaps](../gaps.md#accepted-adr-sections-not-built-yet)).
- §5 is replaced, and what holds the file stands in ADR-0625.
- `flui-driver`, §7: `the_sums_are_those_of_the_breakdowns`,
  `the_steps_of_the_engine_are_named_where_it_took_the_longest`,
  `a_list_whose_row_is_slow_to_build_names_the_row_first` over an app that runs,
  `a_second_call_answers_for_all_and_reads_what_is_new`, `a_new_span_begins_a_new_time_line`,
  `what_the_numbers_are_not_good_for_is_said`,
  `ten_busy_seconds_are_explained_in_few_bytes`,
  `a_run_whose_facts_are_lost_is_not_counted_as_idle`, `what_is_left_unread_is_said`,
  `a_span_begun_right_after_another_is_told_of_alone`,
  `a_frame_whose_passes_were_not_all_timed_is_counted`,
  `a_type_deep_in_modules_keeps_its_own_name`; `flui-runtime`:
  `a_read_of_the_time_line_tells_the_display_of_the_moment`.

## Pros and cons of the options

### 1. One time line for a window, kept while a perf span asks

- Good, because one pair of clock reads serves the totals and the order.
- Good, because it adds one method and one parameter to a group that exists.
- Bad, because each written place is a line the owners carry.

### 2. A new hold and a new method group

- Good, because a recording could outlive a span.
- Bad, because it repeats the span's lease rules in a second table, and a build is then timed by
  two mechanisms over different extents.

### 3. `tracing` spans for each node

- Good, because it is the mechanism ADR-0242 names, and the capture already reads spans.
- Bad, because a release build has no span below `INFO`, and 6000 spans a frame at `INFO` reach
  every other subscriber.
- Bad, because of 208 ns an event.

### 4. Totals with no order

- Good, because its size is the program's, with no ring, no page and no late arrival.
- Bad, because it cannot answer what a time line is for: what ran in this frame, in what order,
  and what a long frame was waiting behind.

### 5. A sampling profiler outside the process

- Good, because it needs no instrumentation and shows functions.
- Bad, because a sample names a function, not the view and the line of the application that asked
  for the work.
- Bad, because it needs symbols and a permission on each platform, and has no web form.

## More information

Flutter writes an event for each widget build only behind `debugProfileBuildsEnabled`, through the
Dart timeline, in debug and profile builds. Considered inside option 1 and left out: joining raster
sets to segments in the app (a set can arrive before its frame settles, after a client read the
frame, or twice for one epoch, so a joined entry would change after it was read); a time line for
each span (an event written once for each client, 4 MiB each); a protobuf trace (a fifth of the
size, a second encoder). Revisit the file's format if a saved time line is too large to share, and
§3's journal of frames if the engine learns to hand its sets over without a submit.
