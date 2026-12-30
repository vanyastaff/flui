# ADR-0023: `Shortcuts` / `Actions`, and bubbling key dispatch

- **Status:** Accepted (2026-07-10)
- **Superseded-by:** ADR-0156 (character-only Shift policy in decision 2);
  ADR-0201 (source composition and ordinary command interpretation in decision 2)
- **Date:** 2026-07-10
- **Superseded-by:** [ADR-0526](ADR-0526-an-agent-does-an-operation-with-some-fields-of-its-intent-set-otherwise.md) for the clause of §3 that an
  `Intent` is a marker only: it also says which of its fields a call may set, none unless its author opens some
- **Amended:** 2026-10-11 — shortcut resolution describes the implemented primary-focus chain and its own-chain fallback.
- **Related:** ADR-0026 (focus widgets and traversal; Tab is an intent built on this)
- **Superseded in part by:** ADR-0079 (intents resolve at the primary focus)
- **Amended by:** ADR-0086 (event context on `Action::invoke` and on `CallbackShortcuts`
  callbacks; `Actions::maybe_invoke` removed)

## Context

Key dispatch was flat — global handlers, then the focused node, ancestors never consulted — and
the `FocusNode::on_key_event` field that the `Focus` widget writes had no caller on the platform
path. Flutter's dispatch walks `[primaryFocus, ...ancestors]` leaf to root, combining each
node's `KeyEventResult`: `ignored` continues upward, `handled` stops and consumes,
`skipRemainingHandlers` stops without consuming (`focus_manager.dart`, `handleKeyMessage`,
`combineKeyEventResults`).

`Shortcuts` is mechanically a `Focus(canRequestFocus: false, onKeyEvent: …)` wrapper: a matched
activator resolves to an `Intent`, dispatched through `Actions`. The ancestry walk is the whole
delivery mechanism — a `Shortcuts` above a focused field only sees a key because the field
ignored it and the event bubbled.

## Decision

**1. Dispatch bubbles.** `FocusManager::dispatch_key_event` runs global handlers first, then
walks the primary focus and its ancestors calling each node's key handler and combining results
with `KeyEventResult::combine` (Flutter's `combineKeyEventResults`). It returns whether the event
was consumed. The focus node tree mirrors the widget tree (ADR-0026), so a non-scope `Focus`
above a field is its ancestor and sees what the field ignores.

**2. `SingleActivator` and `CallbackShortcuts`.** `SingleActivator::new(key)` with
`.control()`/`.shift()`/`.alt()`/`.meta()`/`.allow_repeats(bool)`; `matches` is Flutter's
`accepts`: key-down or an allowed repeat, trigger equality, and an **exact** match on all four
ordinary command dimensions. ADR-0201 projects these dimensions from raw source
observations: explicit AltGraph excludes Control/Alt aliases, retains Meta/Shift,
and source composition prevents ordinary matching. `CallbackShortcuts` binds activators straight to callbacks inside a
`Focus::new(child).can_request_focus(false).on_key_event(…)` wrapper, as Flutter builds it: the
first matching binding fires, and the key is handled iff one fired.

*Amended by ADR-0086:* a binding's callback is `Fn(&mut EventContext<'_>) -> R` with `R:
EventOutcome`, and receives the key event's `EventContext` from the `Focus` key handler it runs in.

**3. `Intent` / `Action` / `Actions`.** `trait Intent: Any` is a marker keyed by `TypeId`, as
Flutter keys by `Type`; the downcast happens inside a typed wrapper, never against a view.
`Action<T: Intent>` has `is_enabled`, `invoke(&T) -> ActionOutcome` and a defaulted
`to_key_event_result` (ADR-0026 §4); `CallbackAction<T>` wraps a closure. *Amended by ADR-0086:*
`invoke` is `invoke(&self, ctx: &mut EventContext<'_>, intent: &T)` — the action runs inside the key
event's dispatch and writes through its `EventContext` — and `CallbackAction::new` takes
`Fn(&mut EventContext<'_>, &T) -> R`. `Actions::maybe_invoke` is removed: its only caller could be
`build`, which has no event context; `is_enabled` and `to_key_event_result` stay queries. Each
`Actions` widget
publishes at provide time a link that shares its bindings and names the enclosing chain. A lookup
walks the links outward and stops at the first scope that declares the type, a nearer scope's
mapping for a type **replacing** the enclosing one: Flutter's ancestor walk over the scopes alone,
and layering copies no binding of an enclosing scope. As in Flutter, a disabled
nearer action stops resolution at its own scope; it does not fall through to an enclosing
mapping (`actions_test.dart`, "Disabled actions stop propagation to an ancestor").

**4. `Shortcuts`.** A `Focus(can_request_focus: false)` wrapper whose handler finds the first
matching activator, resolves its intent through the primary focus's action chain
(falling back to its own dependency-tracked captured chain), and returns the action's key result: `Handled` for a
consuming action, `SkipRemainingHandlers` for a `consumes_key = false` one, `Ignored` when
nothing matched.

## Flutter divergences

- **Primary-focus resolution is implemented.** `Shortcuts` resolves the action chain at the
  primary focus, falling back to its own captured chain when no focused chain is available.
  The former own-position-only lookup is historical; it no longer forces an outer
  `Actions(Shortcuts(child))` nesting rule. Text-editing actions can live near the focused field.
- **One global-handler tier** before the walk, instead of Flutter's early and late tiers.

## Text-editing intents

`CopySelectionTextIntent` (`Copy`/`Cut`) and `PasteTextIntent` live beside the activation and
traversal intents in `flui-widgets`' `interaction` module. `DefaultFocusTraversal`, which
`flui_widgets::app_root` installs above every application root, binds them to Ctrl+C, Ctrl+X
and Ctrl+V (Cmd on macOS and iOS; elsewhere Ctrl+Insert and Shift+Insert too). They resolve at the primary focus (ADR-0079):
`EditableText` records its copy/cut/paste actions on its own focus node, so the chord reaches
the field that holds the focus and nothing answers it when no text field does.
`SingleActivator` compares an ASCII letter trigger without case, so Caps Lock does not defeat a
letter chord.

## Not implemented

`LogicalKeySet` (needs a pressed-key tracker), `CharacterActivator` (no consumer), a public
`ShortcutManager`, `ShortcutRegistrar`, `Actions.handler`, `includeSemantics`.

## Consequences

- The `Focus` widget's key handler is live, and everything above it reuses the inherited
  provider pattern and `keyboard_types` modifier flags.
- The focused node is the walk's first stop, so a field's own key handling is unchanged unless
  an ancestor also handles keys — which is the new capability.

## Alternatives rejected

- **An invoke-time ancestor walk over `Actions` scopes.** `BuildContext` cannot iterate
  providers; layering at provide time gives the same answer with one lookup.
- **A per-type fallback list of candidate actions.** It let a disabled nearer action fall
  through, which is the opposite of Flutter's contract.
