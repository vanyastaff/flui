# ADR-0240: Semantics carry a stable identifier for tests and automation

- **Status:** Accepted (2026-10-20)
- **Date:** 2026-10-17
- **Amended:** 2026-10-21 — §4: an identifier is unique among its siblings, as AccessKit's
  `author_id` requires; a clash is reported, not repaired.
- **Superseded-by:** [ADR-0407](ADR-0407-a-control-joins-the-semantics-annotation-above-it.md)
  for an absorbed identifier (§1): it names the node that absorbs it, first wins.
- **Related:** [ADR-0238](ADR-0238-flui-driver-protocol.md),
  [ADR-0203](ADR-0203-semantics-vocabulary.md),
  [ADR-0080](ADR-0080-agent-protocol-desktop-contract.md) (`automation_id`)
- **Spec:** [flui-driver](../plans/specs/flui-driver/requirements.md)

## Context

FLUI semantics have no identifier. A test or agent can select only by role, name and value. These
change with localization and copy edits, and two "Delete" buttons in a list differ only by position.
ADR-0080 carries `automation_id`, but only UI Automation fills it, and FLUI never sets it. Every
mature automation stack has the escape hatch: Flutter's `Semantics.identifier` (and `ValueKey` for
its driver), Compose's `testTag`, Android `resource-id`, iOS `accessibilityIdentifier`, Playwright's
`getByTestId`.

## Decision

1. `SemanticsConfiguration` gains an optional `identifier: Option<Arc<str>>`. It is set by the
   widget author (`Semantics::identifier(..)` and an `identifier` builder on interactive widgets
   that already build semantics). It is never announced to assistive-technology users, never merged
   into a parent's label, and does not by itself make a node a semantics boundary. An identifier
   absorbed with its configuration into another node names that node when the node has no
   identifier of its own, first wins, as Flutter's `absorb` does (ADR-0407).
2. Translation exports it as AccessKit `author_id`, which the AccessKit adapters map to UIA
   `AutomationId`, macOS `AXIdentifier` and AT-SPI's accessible id. When Android, iOS and web
   adapters exist they map it to `viewIdResourceName`, `accessibilityIdentifier` and a
   `data-flui-id` DOM attribute; that obligation is recorded in their gaps entries.
3. The wire `Node` gains `identifier` (schema `0.5`), and `Locator.identifier` matches it exactly.
   When the OS reports an `automation_id` equal to the identifier, the normalized projection
   (ADR-0095 §4) treats the two as one field. An identifier on a node the agent and the
   AccessKit adapters lift into its parent (one with no role, label or text, or with the
   `Generic` or `Presentation` role) is in no agent or OS automation tree, so no locator selects
   it there; the web mirror still writes it as `data-flui-id` on the element it makes. A wire
   read lists an `unpublished_identifier` diagnostic naming the node it is lifted into, a bounded
   number per identifier and per read (schema `0.20`), and the testing kit's failure for it gives
   the form that is found, a role on the node (as `Group`) or the identifier on the control.
4. An identifier is unique among its siblings by contract, as AccessKit requires of `author_id`:
   an OS automation client matching it on two siblings finds only one. It need not be unique
   anywhere else, so a row template can name its "delete" button in every row while the button is
   a node of its own. A control that joins its row's node names the row (ADR-0407 §2), so a
   template whose control joins names each row instead, or keeps the control apart. A clash is the
   author's defect and is reported, never repaired: translation publishes the identifiers as
   written, debug builds report the clash to the log naming the parent, and a wire read lists a
   `duplicate_identifier` diagnostic naming the parent and the siblings (schema `0.6`), so a test
   or agent can assert on it. A strict locator on an identifier more than one node carries fails
   `ambiguous` like any other criterion.

## Consequences

- [`interaction_gallery`](https://github.com/vanyastaff/flui/tree/e8a42673ad23a2e88614940a266cd01224dcb25f/examples/interaction_gallery), the shared fixture, gives every interactive widget an identifier, and
  the device scenarios select by it.
- Changing a widget's visible text no longer breaks its tests.

## Alternatives considered

- **Widget `Key` paths as selectors.** Rejected: only the in-app lane could resolve them, OS lanes
  never see keys, and keys are about reconciliation, not addressing.
- **Reuse `label` with a convention.** Rejected: it would be announced to users.

## Verification

`cargo nextest run -p flui-semantics identifier`:

- an identifier reaches the AccessKit node as `author_id`;
- it is absent from the label, and a parent that absorbs it carries it unless the parent has its
  own;
- it does not create a boundary;
- one on a node that publishes nothing else is reported beside a read
  (`an_identifier_on_a_node_that_publishes_nothing_else_is_reported`).

On Windows the a11y scenario reads it back as `AutomationId` through UIA.
