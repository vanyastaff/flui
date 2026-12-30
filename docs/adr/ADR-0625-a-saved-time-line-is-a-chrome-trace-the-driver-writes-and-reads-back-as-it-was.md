# ADR-0625: A saved time line is a Chrome trace the driver writes and reads back as it was

- **Status:** Implemented (2026-12-30)
- **Date:** 2026-12-30
- **Supersedes:** [ADR-0603](ADR-0603-a-window-keeps-one-time-line-of-its-owners-work-while-a-perf-span-asks.md)
  for §5 (the file), with the driver and the consequence of one writer of trace files
- **Related:** [ADR-0242](ADR-0242-typed-inspect-and-tracing-conventions.md) §8 (the trace that
  `flui-devtools` writes of a process that reads itself, which stays)
- **Sources:** the trace event format Chrome and Perfetto read,
  <https://docs.google.com/document/d/1CvAClvFfyA5R-PhYUmn5OOQtYMH4h6I0nSsKchNAySU>; Perfetto v60's
  `trace_processor_shell`, run over files of this form

## Context and problem statement

ADR-0603 §5 has `flui inspect` save a time line through `flui_devtools::Timeline`, so that the project
keeps one writer of trace files. Before that was built, the joined time line came to stand in
`flui_driver::time_line`, which `flui inspect`, `flui mcp` and `flui check` read. Against that type the
writer of `flui-devtools` falls short:

| Fact | Consequence |
|---|---|
| `flui-devtools` is above the framework (it builds on `flui-sdk`), and `flui-driver` links no widget | only the inspector could save or open a file, not a check in CI or an agent |
| `Timeline` has no reader, one track for each `ThreadId` and whole microseconds | a new track type, a reader and a new unit in a published crate for one user |
| The app tells when a node's work began in whole microseconds, and half of the pieces of work in a scroll of the gallery take less than one | a viewer, which nests by times alone, draws two nodes that ran one after the other as one in the other |

What writes the file, and in which form, so that it opens elsewhere and loses nothing?

## Decision drivers

- A file reads back as the time line that was saved: the same segments, bars, steps and inputs, and the name
  of whatever a bar is about.
- `ui.perfetto.dev` opens it and nests it as the inspector does.
- Whoever has the time line can save it, with no framework linked.

## Considered options

1. A Chrome trace written and read by `flui_driver::time_line`, with what the format has no place for
   in the arguments of the event it is about
2. `flui_devtools::Timeline` widened by tracks, tenths of a microsecond and a reader (ADR-0603 §5)
3. A form of FLUI's own, and an export to a trace beside it
4. Perfetto's protobuf trace

## Decision

Chosen option: 1, because one file serves both readers, and every client of the driver has it.

### §1. Who writes and reads

`TimeLine::to_file` answers the bytes, and `TimeLine::open` reads a file. `flui inspect` asks for the
place with the system's save dialog, which writes them whole or not at all, and
`flui inspect --profile FILE` shows the file with no app. The app and the protocol know nothing of the
form.

### §2. The form

`otherData` holds the number of the form (`flui_time_line`) and what is of the whole time line. A file
of another number is refused with the words to open it with the FLUI that saved it. `traceEvents`
holds, in one process:

| Track | Events | Category | Arguments |
|---|---|---|---|
| Frames | one for each segment | `frame` | its number, epoch and frame, what was lost or not timed, the sets of the engine, the heap, the GPU's memory |
| Input | an instant for each input | `input` | device, kind, the frame that followed it |
| Work | one for each bar | the name of its `WorkKind` | segment, place in it, depth, subject, whether that has no name yet, where a view was created |
| Raster, GPU | one for each step | `raster`, `gpu` | segment, which set of its frame |

The names of the tracks and the two curves of memory are there for the viewers. They have no category,
and a reading passes them over.

### §3. A drawn time is not a measured one

A bar is drawn after the one before it, within the one that held it, and for a nanosecond at the least, since
a viewer puts one that took no time into the next. Where that differs from what was measured, the
arguments hold the measured number (`began_us`, `spent_us`), and a reading takes that one.

The engine's steps are told in whole microseconds too. One that began in the microsecond the one before it
ended in is drawn after it, and for a nanosecond at the least.

### §4. A file is untrusted

A file is refused by its length before it is read (512 MB, several times a full time line). Its events are
taken in one after another, so what the file makes a reader hold is what the time line of it holds. A time
that is negative, or an event whose arguments do not read, refuses the file, and the answer names the event.

### Consequences

- Good, because a saved file is a full `TimeLine`: its tables, its breakdown and later its findings
  work on it as on a live one.
- Good, because `flui check` and `flui mcp` can leave a file that a person opens.
- Bad, because two crates write trace events. What they share is the names of a dozen JSON keys.
- Bad, because the file is JSON, about 150 bytes an event in a recording of the gallery: some 40 MB for a full
  ring.
- Bad, because the file names the types of the app and the paths of its sources, which whoever shares
  one shares too.

### Confirmation

- `flui-driver`: `a_saved_time_line_reads_back_as_it_was_written`,
  `small_pieces_of_work_are_drawn_one_after_another_in_what_held_them`,
  `small_steps_of_the_engine_are_drawn_one_after_another`, `work_at_the_end_of_time_is_written`,
  `a_file_that_is_no_time_line_says_what_it_is`, `a_file_larger_than_any_time_line_is_not_read`.
- `flui-inspector`: `a_recording_is_saved_to_a_file_and_shown_from_it`,
  `a_file_that_was_not_written_is_told`, `a_saving_outlives_the_tab_and_the_recording_it_began_in`; `flui-cli`:
  `a_saved_time_line_is_shown_with_no_app_running`.
- Perfetto's own engine reads a scroll of the gallery (471 segments, 22 254 bars) with no import error and nests
  every bar as the app told it. The same bars drawn from their measured times overlap 1397 times, and 6762 of
  them stand at another depth. Run by hand.

## Pros and cons of the options

### 1. A Chrome trace of the driver's

- Good, because nothing is written twice and nothing is lost.
- Bad, because a second place writes the format.

### 2. `flui_devtools::Timeline` widened

- Good, because one crate writes the format.
- Bad, because a client of the driver would link the framework to save a file.
- Bad, because an event there owns its name and a tree of JSON values, some hundreds of bytes for each of
  262 144 events, beside the time line it copies.

### 3. A form of FLUI's own with an export

- Good, because its form follows the type.
- Bad, because a person who has one of the two files has the wrong one for the other reader.

### 4. A protobuf trace

- Good, because it takes about a fifth of the size.
- Bad, because `chrome://tracing` does not open it, and it needs an encoder and a decoder. Taken up again
  if files prove too large to share.
