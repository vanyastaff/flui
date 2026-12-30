# The independent read

How the read that [`AGENTS.md`](../../AGENTS.md) "Before a merge" asks for is run, recorded and
answered. In Claude Code one reader is a subagent started with the brief below (its model is in
[`CLAUDE.md`](../../CLAUDE.md)), and the workflow `review-before-merge` runs the lenses with their judge
([its arguments](../../.claude/workflows/review-before-merge.js) are listed at the top of the file);
another runtime starts the same readers as its own subagents.

## One reader

A fresh context that has seen neither the plan, nor the pull request body, nor the author's account
gets the diff against the merge base and the lenses below, and reads the head from git (`git show`,
`git grep`), never a working tree the author may still be editing. Its job is one: assume the change
has a defect and look for the input, the order of events or the state that shows it, in the code
around the diff as much as in the changed lines. It does not fix, build or sum up what is good.
Whether a scenario can happen is settled, where the code leaves it open, by a run and not by an argument:
the finding names the command of [instruments](instruments.md) that would show it, and the author runs
it for the answer.

- *records*: documents, changelog, replaced forms, edited expectations, judged on the code;
- *tests*: does each fail without its fix, does it reach the path its name claims, and do random cases
  say by `Goals` that they got there;
- *obligations*: accepted work, wakes, orders of events, what an answer is attributed to;
- *unwinding*: user code, and a panic at each point and at two;
- *boundaries*: untrusted input, identity, arithmetic;
- *seams*: a rule one host holds, copies of state, the order of two steps, targets not built;
- *rules*: "Rules a reader holds" and "Current forms" of the areas the diff touches, "Code for the
  next reader", "Review guidelines", "Definition of Done".

## Lenses and a judge

One reader per lens, in parallel, then a judge: another fresh context that merges findings with one
cause, opens each cited line, follows its scenario, rejects only what a line or a test rules out, and
ranks the rest by [`REVIEW.md`](../../REVIEW.md). Seven lenses find in one round what a chain of single
reads finds in several, at several times the tokens.

- `tier` caps the model of the readers and the judge: `sonnet` for tests, documents and mechanical
  changes, `opus` for ordinary code, `fable` for public API, an ADR, unsafe code, concurrency or
  architecture.
- `mutants` and `preflight` hand over what `tools/preflight.sh` made for the same head. A mutant that
  survived or that no test reached goes to the judge as a finding.
- `mode: "design"` reads a decision with lenses of its own: *alternatives*, *ownership*, *orders*,
  *seams*, *records*, *confirmation*. A pull request that also changes code gets the change read
  beside it.
- `since` and `lenses` read a fix: the head the earlier read covered, and the `lenses_with_findings`
  it returned. `unread` names the lenses that could not run then; they read the whole change.

## An audit

An audit reads code no single change touched: a crate, a feature, a way through an application. It
begins with what is found already (the scheduled runs' open issues, [gaps](../gaps.md)) and with what a
machine finds in minutes (`flui check` over an application that uses the code, the random models with
new seeds, the mutants of the files in question), and spends its reading on what those do not reach.
[Instruments](instruments.md) has the commands. Each finding has the form below and is seen failing in a
run before it is fixed; what is not fixed at once becomes an issue or an entry of `docs/gaps.md`.

## A finding and its answer

A finding is a failure scenario in the form [`REVIEW.md`](../../REVIEW.md) asks for: the state, the
operation, the wrong result, the `file:line`. A reader that finds none names the scenarios it tried.

The author answers each finding the judge confirms or leaves unaccounted for, and every finding where
no judge ran: fixed, with its class (item 12), or refuted by the line or the test that shows the
scenario cannot happen. That it is unlikely is not a refutation. A design finding that leaves the
decision standing but names a way the code can go wrong becomes a trap of its task in `tasks.md`.

## What `## Review` says

One of these lines, then the findings and their answers:

- `Read (change) at <sha>` or `Read (design) at <sha>`, as the workflow prints it, or
  `Reviewed at <sha>` for a read made another way;
- `To follow.` while a read runs, on a line of its own;
- `No independent read: <reason>` where "Before a merge" asks for none;
- `Independent read unavailable: <reason>` where one was due and no reader could be started. The
  author then reads the diff item by item through "Before each push", writes the scenarios tried and
  what each showed, and asks CodeRabbit (`@coderabbitai review`) where its limit allows.

A lens that could not be started is named with its reason, and the author reads the diff through it.
A missing reader never holds a green pull request.

Once the review ends, the author fills in the preflight report's `### Review record` under
`## Preflight`: the readers, the rounds and the output tokens, which the workflow prints after its
findings by lens ([docs/testing.md](../testing.md#a-changes-own-lines)).
