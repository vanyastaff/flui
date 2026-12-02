## Summary

Describe the change and why it belongs in FLUI.

## Verification

- [ ] `cargo fmt --all`, clippy and nextest on the changed crates (AGENTS.md, "Checking a change"; CI runs the rest)
- [ ] New or changed behavior has tests that would fail without this change
- [ ] Public API changes are documented
- [ ] A cross-crate contract change is recorded (ADR), or not applicable
- [ ] A consumer-visible change adds a `changelog.d/<branch-slug>.md` fragment, or not applicable

## Preflight

The report of `tools/preflight.sh` at the head the review reads (AGENTS.md, "Before each push"),
with the author's answer under each line: why each edited expectation was wrong, what each name
still named becomes, and whether each surviving or uncovered mutant is a missing test (added) or
an equivalent mutant. A fix after a review adds the report of `tools/preflight.sh --since <that
head>`.

## Review

The head the readers and the judge read and the mutation run beside them (AGENTS.md, "Before
each push" item 10 and "Before a merge"), each finding the judge
confirmed or left unaccounted for (every reader's finding when no judge started) and what became
of it: fixed, with its class, or refuted by a line or a test; the same for each later read of a
fix. A lens that could not be started, with its reason and what the author's own read through
it showed. The design read too, when AGENTS.md "Before a merge" asks for it; "Documentation only"
when the `docs` lane takes a pull request that rule leaves out;
`Independent read unavailable: <reason>` and the scenarios the author tried, when no reader
could be started.

## Architecture

- [ ] No new `edge-exceptions` or `reach-exceptions` entry without the ADR that removes it
- [ ] No new lock on per-node render state, no capability acquired outside lifecycle hooks (AGENTS.md)
- [ ] New dependencies are declared through workspace dependencies when shared

## Notes

Call out deferred work, or follow-up issues.

