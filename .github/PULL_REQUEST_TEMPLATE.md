## Summary

Describe the change and why it belongs in FLUI.

## Verification

- [ ] `cargo fmt --all`, clippy and nextest on the changed crates (AGENTS.md, "Checking a change")
- [ ] New or changed behavior has tests that would fail without this change
- [ ] Public API changes are documented
- [ ] A cross-crate contract change is recorded (ADR), or not applicable
- [ ] A consumer-visible change adds a `changelog.d/<branch-slug>.md` fragment, or not applicable

## Preflight

The report of `tools/preflight.sh` at the head the review reads (AGENTS.md, "Before each push"),
with the author's answer under each line: why each edited expectation was wrong, what each name
still named becomes, and whether each surviving or uncovered mutant is a missing test (added) or
an equivalent mutant. A fix after a review adds the report of `tools/preflight.sh --since <that
head>`. Once the review ends, the report's `### Review record` names the readers, the rounds and
the output tokens the reads cost.

## Review

Who read the change (AGENTS.md, "Before a merge"): one of the lines
[`docs/agents/review.md`](https://github.com/vanyastaff/flui/blob/main/docs/agents/review.md#what--review-says)
lists, such as `Read (change) at <sha>`, `Reviewed at <sha>` or `No independent read: <reason>`. Below it
each finding and what became of it: fixed, with its class, or refuted by a line or a test; the same for
the read of a fix.

## Architecture

- [ ] No new `edge-exceptions` or `reach-exceptions` entry without the ADR that removes it
- [ ] No new lock on per-node render state, no capability acquired outside lifecycle hooks
- [ ] New dependencies are declared through workspace dependencies when shared

## Notes

Call out deferred work, or follow-up issues.

