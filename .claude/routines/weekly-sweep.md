# Weekly sweep

A scheduled Claude Code task runs this once a week on `main`. It produces a list for the owner
and the coordinator to choose from; it changes no file of the repository, opens no pull request
and fixes nothing. Each item it lists that someone picks becomes a small pull request of its own,
made the ordinary way (AGENTS.md).

Run the two parts in subagents on `sonnet` at effort `high` (CLAUDE.md, "Delegating"), the
first with `Explore` for the searches, and write the report yourself from what they return.

## Part 1: duplicates and contradictions

Look for these on `origin/main`, each with its `file:line`:

- a use of a form from the "Not" column of AGENTS.md "Current forms" added or still alive, and a
  concept with two live ways of doing it of which neither is deprecated;
- a document (an ADR, an `ARCHITECTURE.md`, `docs/`, a field doc) that states what the code does
  not do, or two documents that state one fact differently ("One source per fact");
- a rule of AGENTS.md or CLAUDE.md that no longer matches the code or the tools it names, or two
  rules that say one thing in two places;
- an entry of `docs/gaps.md` whose code has landed, or code that leaves an accepted ADR section
  unbuilt without an entry there.

Start from the commits of the last seven days (`git log --since=7.days`), then the crates they
touched. An item without a `file:line` that shows it stays out.

## Part 2: what is new elsewhere

Read what changed in the last seven days, and older work the repository has not met yet:

- **Libraries FLUI depends on.** For each direct dependency of the workspace `Cargo.toml` that
  shapes the architecture (wgpu and naga, accesskit, parley, swash, kurbo, image, tracing, and
  any other the first part met), compare the locked version with the latest release and read
  the changelog between them: a new API that replaces code FLUI carries, a deprecation FLUI
  uses, a performance change, a fixed defect FLUI works around.
- **Other frameworks.** The latest Flutter stable release notes and its open issues on the
  areas FLUI is building; Compose, SwiftUI, Xilem and Masonry, GPUI, Slint, Iced, Dioxus and
  Blitz; their design documents and merged pull requests on layout, rendering, text, input,
  accessibility, animation and testing.
- **Articles and papers.** This Week in Rust, the Linebender blog, the authors of those
  frameworks, conference talks, papers on GPU rendering, text layout, incremental computation
  and UI testing.

For each item that FLUI could use: what it is, its link, the FLUI code or ADR it bears on
(`file:line` or ADR number), what FLUI would gain (speed, memory, scale, removed debt, a feature
an application author asks for), what it would cost, and how bold it is: *safe* (a drop-in),
*worth a design* (needs an ADR or a spec), *bold* (changes an architecture FLUI chose). Prefer
the strongest idea over the familiar one, and say plainly when a safe default FLUI follows has
been surpassed. Name each claim's source; an item whose source the run did not read stays out.

## The report

One Markdown document, Russian prose, code names as they are: Part 1 ranked by how much each
item costs the next contributor, Part 2 ranked by gain against cost, at most fifteen items each,
then the items carried over from last week's report that nobody picked. Write it to
`/mnt/project-files/weekly-sweep/<YYYY-MM-DD>.md` when that folder can be written; otherwise
open a GitHub issue titled `Weekly sweep <YYYY-MM-DD>` with the report as its body. End the run
with the path or the issue link and the three items worth picking first.
