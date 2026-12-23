# Weekly sweep

A scheduled Claude Code task in the owner's account runs this once a week on `main`, as a
thread of the project. It produces a list for the owner and the coordinator to choose from; it
changes no file of the repository, opens no pull request or issue and fixes nothing. An item
someone picks becomes work of its own, made the ordinary way (AGENTS.md): a small pull request,
or a spec or an ADR for an item marked *bold*.

Fetch `main` with its history first (`git fetch --unshallow origin main` on a shallow clone).
Run the two parts as two subagents (CLAUDE.md, "Delegating"): part 1 on `sonnet` at effort
`high`, which may hand single searches to `Explore`; part 2 on `sonnet` at effort `medium` with
web and `gh` access. Each part stops after about 150 tool calls. Write the report yourself from
what they return.

## Part 1: duplicates and contradictions

Start from the commits of the last seven days (`git log --since=7.days origin/main`) and the
crates they touched, then at most five older items the previous report did not list. Look for
these, each with its `file:line`:

- a use of a form from the "Not" column of a "Current forms" table in `docs/agents/`, and a concept with two
  live ways of doing it of which neither is deprecated;
- a document (an ADR, an `ARCHITECTURE.md`, `docs/`, a field doc) that states what the code does
  not do, or two documents that state one fact differently ("One source per fact");
- a rule of AGENTS.md, CLAUDE.md or `docs/agents/` that no longer matches the code or the tools it names, two
  rules that say one thing in two places, or a line AGENTS.md "Changing this file" says should leave;
- an entry of `docs/gaps.md` whose code has landed, or code that leaves an accepted ADR section
  unbuilt without an entry there.

An item without a `file:line` that shows it stays out.

## Part 2: what is new elsewhere

Read what changed in the last seven days, and at most five older items the previous report did
not list:

- **Libraries FLUI depends on.** For each direct dependency of the workspace `Cargo.toml` that
  shapes the architecture (wgpu and naga, accesskit, parley, skrifa, zeno, kurbo, image, tracing), and
  any other part 1 met, compare the locked version with the latest release and read the
  changelog between them: a new API that replaces code FLUI carries, a deprecation FLUI uses, a
  performance change, a fixed defect FLUI works around.
- **Other frameworks.** The latest Flutter stable release notes and its open issues on the
  areas FLUI is building; Compose, SwiftUI, Xilem and Masonry, GPUI, Slint, Iced, Dioxus and
  Blitz: their design documents and merged pull requests on layout, rendering, text, input,
  accessibility, animation and testing.
- **Articles, talks and papers.** At least these, each read for the last seven days:
  This Week in Rust (`this-week-in-rust.org`, including its "Call for Testing" and "Final
  Comment Period" sections), the Rust blog and Inside Rust, the Linebender blog and its Zulip
  digests, Raph Levien's blog, the wgpu and naga changelogs, the Zed blog (GPUI), the Slint,
  Iced and Dioxus blogs, the Flutter blog and its design documents, the Android Developers blog
  (Compose), Swift forums and WWDC sessions (SwiftUI), `r/rust`, Lobsters' `rust` and
  `graphics` tags, and arXiv `cs.GR` and `cs.PL` for GPU rendering, text layout, incremental
  computation and UI testing. A source the run could not reach is named in the report.

For each item FLUI could use: what it is, its link, the FLUI code or ADR it bears on
(`file:line` or ADR number), what FLUI would gain (speed, memory, scale, removed debt, a feature
an application author asks for), what it would cost, and how bold it is: *safe* (a drop-in),
*worth a design* (needs an ADR or a spec), *bold* (changes an architecture FLUI chose). Prefer
the strongest idea over the familiar one, and say plainly when a safe default FLUI follows has
been surpassed. Name each claim's source; an item whose source the run did not read stays out.

## The report

One Markdown document, Russian prose, code names as they are: part 1 ranked by how much each
item costs the next contributor, part 2 ranked by gain against cost, at most fifteen items each,
then the items of the previous report in the same folder that are still true on `main`. Write
it to `/mnt/project-files/weekly-sweep/<YYYY-MM-DD>.md`, the project's folder, which stays out
of the public repository; if that folder cannot be written, the report is the run's last
message. End the run with the path and the three items worth picking first.
