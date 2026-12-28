---
name: preflight
description: Run tools/preflight.sh over a FLUI change before its review or before the read of a review fix, put its report under ## Preflight in the pull request, and hand it to review-before-merge.
---

# Preflight

The command and what each section of its report means are in
[`docs/testing.md`, "A change's own lines"](../../../docs/testing.md#a-changes-own-lines); the
rule is AGENTS.md "Before each push". This skill is the order of the steps.

1. **Commit.** The script reads `HEAD`, not the working tree: commit the change (a WIP commit
   is fine) and push it, so the head it reports is the head the review reads.
2. **Pick the crates whose tests also judge the mutants.** The crates that own the changed lines
   always run their own tests. Add a crate with `--test-package` when its tests reach the changed
   lines from above (a widget change pinned by `flui-widgets` scenarios, a runtime change pinned
   by `flui-testing`): each named crate's tests are compiled and run for every mutant, so name
   only the ones that reach the change.
3. **Run it once, in the foreground.** `tools/preflight.sh [--test-package <crate>]...` for the
   change; `tools/preflight.sh --since <the head the review read>` for a fix. Cargo queues through
   heli, so a second run beside it only waits. A change with no Rust under a `src/` has no
   mutation run; `--no-mutants` skips one for a run that only checks names and expectations.
4. **Answer every line, then run it again if the answers changed the code.**
   - A name still named: correct the document or the comment in the same change, or say why the
     mention is right (a changelog fragment of the removal, a superseded ADR).
   - An expectation: write under it why the old one was wrong. "The check was red" is not a reason;
     when there is none, the code is what is wrong.
   - A surviving or uncovered mutant: add the test through the public API that kills it, or show
     from the code that it is an equivalent mutant or a line built only for another target.
   A test added for a mutant changes the head: commit and run the preflight again, so the report
   and the worktree belong to the head the review reads.
5. **Paste the report** under `## Preflight` in the pull request body, the answers under its lines.
6. **Hand it to the review.** `review-before-merge` takes the worktree the report names as
   `mutants` and the report file the script names as `preflight`. For the read of a fix
   it also takes `since` and the `lenses` the earlier read returned in `lenses_with_findings`.
7. **Fill in the review record** under `### Review record` once the review ends: the readers,
   the rounds and the output tokens the workflow printed, or "not counted".
8. **Clean up after the merge:** `git worktree remove ../mutants-<head>` and the report files.
