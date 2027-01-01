# ADR-0589: A layout is kept as the boxes of its elements, and what moved is said in changes that are alike

- **Status:** Implemented (2026-12-29)
- **Date:** 2026-12-29
- **Revised:** 2026-12-29: §5 is added: a model asks what its edit moved.
- **Related:** [ADR-0582](ADR-0582-an-elements-place-is-answered-as-a-distance-and-whose-doing-it-is.md)
  (one element's distances and their causes; it leaves snapshots of a layout undecided);
  [ADR-0400](ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md)
  §5, §6 (one instrument for each claim; a golden is held on a settled frame)
- **Sources:** cited inline by address, read on 2026-12-29

## Context and problem statement

A test author wants a screen kept so that the test fails when something moved, and the failure to say in a
few lines what moved and how far. A golden picture says that pixels differ, on one adapter. The
comparison of two trees the driver has (`flui-protocol`, `snapshot/compare.rs`) matches elements by
handle, which a restart or a rebuild replaces, and gives new boxes. A padding that grows by 4 px above 40
rows is then 40 new boxes.

Measured on 12 screens (lists, toolbar, form, grid, wrap, cards, dialog, split, scrolled), each with a
padding, a gap, a label and one row's height changed, 48 edits: lines that change.

| Form | Median | Nine in ten | Most |
|------|--------|-------------|------|
| A box in the window for each element | 8 | 15 | 18 |
| A place against the container | 8 | 14 | 18 |
| A place against the sibling before | 5 | 11 | 18 |
| The same, what most children share written once on the container | 2 | 6 | 14 |
| Places against the sibling before, equal changes as one line | 1 | 3 | 4 |

What is kept of a layout, and what does a difference say?

## Decision drivers

- One edit is one to a few lines, whatever it moved.
- Two screens whose elements differ in a box, a role, or the name or identifier kept of them are never
  equal, and a match gone wrong never hides a difference.
- The file is read in a git diff and holds on every host, with no GPU.
- The least code: no format of our own, no method in the app where what it answers already has the facts.

## Considered options

What the file holds: 1. the box of each element in the window (chosen; Playwright's MCP server writes the
same, <https://playwright.dev/mcp/snapshots>); 2. each place against the sibling before, with or without the
shared value on the container; 3. relations a person writes, as Galen's `below caption 10 to 20 px`
(<https://galenframework.com/docs/reference-galen-spec-language-guide/>); 4. the settings of the render
objects that place something.

What a difference says: 5. a line diff of the two files (insta, <https://docs.rs/insta/1.49.0>); 6. the largest
boxes that moved, as browsers attribute a layout shift
(<https://github.com/WICG/layout-instability/blob/main/README.md>); 7. places against the same sibling in
both frames, equal changes as one (chosen).

How elements are matched: 8. by handle; 9. by identifier, else role and name, over the window; 10. the same,
in order within the matched container (chosen; Playwright matches an aria template so,
<https://playwright.dev/docs/aria-snapshots>); 11. a tree edit script with moves (GumTree,
<https://www.labri.fr/perso/xblanc/data/papers/ASE14.pdf>).

Where the boxes come from: 12. the semantics tree every window already answers (chosen); 13. a method of its
own over what each render object draws, as ADR-0582 measures.

Where a model's earlier layout is kept: 14. in the app; 15. in the model's context, as the tree it read; 16. nowhere, and
the answer of `app.reload` says what moved; 17. in the MCP server (chosen).

## Decision

Chosen: 1, 7, 10, 12 and 17.

### §1. A pin is the semantics tree's elements, each with its box

`LayoutPin::of(&Tree) -> Option<LayoutPin>` keeps the depth, role, name (40 characters), identifier (200) and box, in whole
device pixels, of each element that has a box. A tree cut at its budget gives none, and so does one whose boxes are
on the screen alone, as an accessibility interface of the system answers it. It is a value of `flui-protocol`, so the
tree of any connection to the app gives one. Two pins are equal where every line is: no element is
matched for that, so a difference cannot be matched away, and forty rows each a little taller do not pass.

### §2. A difference is taken apart into places, and changes that are alike are one

`LayoutPin::shifts_to(&later) -> Option<LayoutShifts>`, a pure function whose `Display` is the answer:

- Elements are matched from the root: within matched containers, equal starts and ends, then the longest common
  subsequence of those that read alike (one identifier, else one role and one name, its own or the first in
  it), then, between two matched ones, those of one role in order, which are `renamed` where their names
  differ. The rest is `appeared` and `gone`. Past 2048 by 2048 unlike siblings only the last step is taken.
- A place is measured across and down: from the end of the sibling the element stood after in the earlier
  frame, or from the edge of what holds it. **The later frame is measured against the same element**, so one
  drawn over another is a change of −30 and no new neighbour. Where that sibling is gone or another
  came between, the place is left out: that one is listed.
- Equal changes of one place (`left`, `top`, `after`, `below`, `width`, `height`) are one `LayoutShift` with its
  elements. The size of an element is left out where something in it is listed, but for the window's own.
- A box is rounded to whole pixels, so a change of one pixel beside a larger one is only counted, and hides no size
  of what holds it. It may be the cause: forty rows each a pixel taller are counted beside their list's 40.
- An answer writes 8 entries of each kind and 3 elements of each, and counts the rest.

### §3. A test holds a settled frame to a file

`StillFrame<Headless>::expect_layout(path)`, with a `try_` form that fails with `TestError::Layout`. The file is a line of
JSON for each element, written and read by serde. `FLUI_BLESS` writes it, and leaves one that is equal as it is; a
missing file fails. The policy and the log of a run are those of a golden picture
(`flui_foundation::testing::references`), so `flui test --bless` writes layouts too and lists them. The receiver is `golden`'s, whose host shapes text with embedded fonts, so a file has no
key by platform. It needs no feature, no renderer and no `goldens.toml`: a layout depends on no adapter.

### §4. Not part of it

- The line of code behind a change. `layout.explain` takes an element's distances apart by centres, in which a
  padding that grows on all sides is nothing, so it would name another object. It is asked for one element.
- Colours, fonts and baselines, a tolerance, a part of a window, patterns in names: a test mounts the part it
  keeps, and colours have `audit.screen` and the golden picture.
- A picture with the distances drawn on it: vision models answer 58% of a benchmark of simple geometry
  (ADR-0582, context), and an image costs a model more than ten of these answers.

### §5. A model asks what its edit moved, and the server has kept what it was

`window.layout_shifts {window, from?}` is a row the driver serves, read-only, tier `layout`, the tool
`window_layout_shifts` of `flui mcp`. It waits up to 5 s for the window to settle, reads its tree, compares it by §2
and answers the lines, the name the layout of now is kept under (`l4`), and the name of the one it was compared
with. A window that had not settled is read as it is, and the answer says so.

- **The server keeps the layouts**, 16 at most beside those from before the last reload, since the app that was
  edited is gone when the question comes. A window is known by its number, which the window an app starts with has in
  every run; one opened later may have another in the next. `app.launch` forgets them all: it is another app, or the
  same after a while.
- **It reads the windows before every `app.reload` it is asked for**, the first 8, so nobody has to think of it
  before the edit. It does so over a connection of its own, which leaves the model's, its trace and its seat alone,
  and for one second at most: an app that hangs is one a model reloads. A reload that is cancelled in that second
  leaves the layouts kept before as they are.
- With no `from` that layout is compared with, and it stays until the next reload, so **an answer that is lost takes
  nothing with it**. Where it could not be read, as after an edit that crashed the app, the answer says so and names
  the last one kept, for `from`; it never puts that in its place unasked. With no reload at all it is the last
  answer's. An edit that a save applies has no reload the server hears of: `from` names what the question before it
  was kept as.
- Where the app was started anew between the two, an answer with changes says that it may show another screen.
- `flui drive` refuses the call, as a command keeps nothing; a test has §3.

### Consequences

- Good, because one edit is a line or a few, and an element that moved cannot pass.
- Good, because the app gains nothing and the protocol one row that the driver serves, and the whole comparison is tested without an app.
- Bad, because the file's own diff shows a box for each element that moved: the failure is what to read.
- Bad, because two edits that change one place by one amount read as one, and a container's own resize is
  left out where something in it changed too.
- Bad, because what follows what is read off boxes, from the left: in a right-to-left row a longer label is two
  lines, and a wrap that breaks elsewhere is several.
- Bad, because the sibling a place is measured from is looked for among all siblings: a flat container of 2000 costs
  millions of steps, on a failure alone.
- Bad, because an element without semantics, such as a divider, is not in it.

### Confirmation

| Rule | Test |
|------|------|
| §2 one edit is at most 4 lines on ten kinds of screen, half of them at most 2, one of them the edit's size | `flui-testing` `scenario_layout_pin::one_edit_is_few_lines_on_any_screen` |
| §2 whatever box differs, the answer names it | `flui-protocol` `layout_pin::no_difference_is_without_a_line` |
| §2 the cases of a match | `layout_pin::what_differs_is_said_by_what_it_is` |
| §2 at most 19 lines on 2100 changed rows | `layout_pin::an_answer_is_short_whatever_the_page` |
| §3 the file | `scenario_layout_pin::a_screen_is_held_to_its_file`, `scenario::layout_pin::tests::a_blessing_run_writes_what_differs_alone`, `a_failure_says_what_moved` |
| §5 what is told after a reload, again, and against a named layout | `flui-driver` `mcp::what_an_edit_moved_is_told_after_the_reload`, `an_app_that_hangs_holds_up_no_reload_and_is_said_not_to_be_read`, `a_reload_keeps_every_window_and_whether_it_rested`, `a_bounded_number_of_layouts_is_kept`, `a_cancelled_reload_leaves_the_layouts_from_before_the_last`, `a_launched_app_is_compared_with_nothing` |

## Pros and cons of the options

- 1: one edit changes many lines of the file. Its equality needs no rule, and a reader needs no other line.
- 2: shorter diffs, 5 lines against 8. A line that says "10 after" does not say after which, so a button drawn over
  another can read as before; naming the sibling costs a grammar. The shared value was worse in small
  and mixed groups, where one odd member rewrites its siblings: a toolbar with one taller button changed 6 lines.
- 3 says what was meant, and someone writes each. 4 changes with every refactor, moved or not.
- 5 has no groups. 6 is bounded, and names the largest thing that moved, not the edit.
- 8 matches nothing after a restart. 9 gives forty "Delete" buttons one key. 11 follows a moved subtree, at the square
  of the nodes, and a plausible wrong mapping is harder to read than `appeared` and `gone`.
- 12 has whole pixels and layout boxes, and is there. 13 has fractions and drawn boxes, for a second method that
  answers the same elements; a background that appears would then move them.
- 14 goes with the restart most edits need. 15 costs two trees of a screen, thousands of tokens, and leaves the
  comparing to the model. 16 says it when nobody asked, after a wait for the screen to settle, and not of an edit that
  a save applied or of a tap.

## More information

Revisit 13 where a change below a pixel has to be kept, and the picture where a reader is shown to find with it
what the lines do not say.
