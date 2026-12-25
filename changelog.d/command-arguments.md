### Added

- **`flui-widgets`**: an operation opens fields of its intent to an agent: `#[derive(Intent)]` with `#[argument]` on a
  field, bounded by `least`, `most` and `one_of`, which may read the intent (`most = self.in_stock`), or read from a text
  with `parse`. A `GestureCommand` of such an intent is offered with them, and `Semantics::custom_action_with` offers an
  action with arguments of its own. `#[derive(Argument)]` makes an enum a choice; `flui_widgets::arguments` has the types
  ([ADR-0526](/docs/adr/ADR-0526-an-agent-does-an-operation-with-some-fields-of-its-intent-set-otherwise.md)).
- **`flui-protocol`**: `Node::forms` says which arguments an element's commands take, each with its kind, bounds, doc
  comment and present value, and `ActParams::arguments` gives them. An outline line shows them behind the label:
  `[commands="Add Apples"(count: 1..=12 = 1)]`. Wrong ones are refused all at once with `invalid_argument`, before anything
  is done, and `ErrorObject::arguments` has what is wrong and what the command takes. Protocol 0.77.
- **`flui-driver`, `flui-testing`**: `Element::command` and `Tester::command` take a label or
  `CommandCall::new("Add Apples").with("count", 12)`; a trace's test gives the arguments again.

### Changed

- **`flui-semantics`**: BREAKING: `ActionCall::CustomAction` carries the arguments of the call beside the id
  (`ActionCall::custom_action(id)` gives none), `SemanticsActionInvocation::invoke` answers a `Result`, whose error is the
  arguments the action does not take, and `SemanticsActionError` is no longer `Copy`. `SemanticsOwner::revision` grows when
  only what a command takes changed, though the platform is told nothing.
