# ADR-0407: A semantics annotation names the control it holds

- **Status:** Accepted (2026-11-30)
- **Date:** 2026-11-30
- **Supersedes:** [ADR-0322](ADR-0322-a-control-mounts-one-element-for-its-behaviours.md), in part:
  §6's rule that a control's node is the one a container annotation produces;
  [ADR-0240](ADR-0240-semantics-identifier.md), in part: the rule that an absorbed configuration's
  identifier is dropped (`flui-semantics` `ARCHITECTURE.md`, "The identifier names the node its
  configuration forms or joins")
- **Related:** [ADR-0206](ADR-0206-typed-semantics-attributes.md) (when two configurations share a
  node), [ADR-0332](ADR-0332-a-control-takes-the-content-roles-beneath-it.md) (the content roles a
  control takes), [ADR-0322](ADR-0322-a-control-mounts-one-element-for-its-behaviours.md) §8 (a
  control describes itself only while its window collects semantics)
- **Sources:** `flutter/flutter@3.50.1`, `packages/flutter/lib/src/`:
  `widgets/toggleable.dart:398` (`Semantics(enabled:)` inside every toggle),
  `material/switch.dart:1075` (`Semantics(toggled:)`), `material/checkbox.dart:615`
  (`Semantics(label: semanticLabel, checked:, mixed:)`), `widgets/raw_radio.dart:224`
  (`Semantics(inMutuallyExclusiveGroup:, checked:, selected:, hint:)`),
  `cupertino/button.dart:572` (`Semantics(button: true)`), `material/ink_well.dart:1400`
  (`Semantics(onTap:, onLongPress:)`), `material/list_tile.dart:995` (`Semantics(button:, selected:,
  enabled:)`), and the containers `material/button_style_button.dart:591`,
  `material/button.dart:433` (`RawMaterialButton`), `material/chip.dart:1503` (`RawChip`),
  `material/chip.dart:2470` (the delete button's `_RenderEnsureMinSemanticsSize`);
  `semantics/semantics.dart:6954` (`absorb` takes the child's identifier when its own is empty).
  The two-stop defect of a label around a Flutter button, as applications record it:
  [koniz-dev/flutter-starter#351](https://github.com/koniz-dev/flutter-starter/issues/351),
  [flutter/genui#1035](https://github.com/flutter/genui/pull/1035)

## Context and problem statement

In Flutter 3.50.1 an application names a switch by wrapping it:
`Semantics(label: 'Wi-Fi', child: Switch(...))`. Neither annotation is a container, so the
outer one forms the node (its parent asks for explicit children) and the switch's toggled state,
tap and focus join it: one node, a switch named "Wi-Fi".

The same wrapper around a button does not work. `ButtonStyleButton`, `RawMaterialButton` and
`RawChip` are containers, so `Semantics(label: 'Send', child: ElevatedButton(...))` publishes a
node "Send" with no action above the button: a screen reader stops twice, and the stop that
carries the name cannot be activated. Applications work around it with `ExcludeSemantics` and a
hand-written button node (the sources above). Flutter's naming builders are uneven as well:
`Checkbox` has a `semanticLabel`, `Switch` and `Radio` have none, and each is the same
`Semantics(label:)` written inside the control.

FLUI's controls describe themselves through `InteractiveNode`'s `Description` (ADR-0322 §1),
which built every description as `Semantics::container(true)`, so even the switch case formed a
second node and the control stayed nameless. The end-of-test audit refuses a nameless control, so
each control would need a label builder of its own, and every new control would repeat it.

A second rule stood in the way: `SemanticsConfiguration::absorb` dropped the identifier of what it
absorbed, so a switch that joined the label's node would lose `Switch::identifier`.

Which node does a control's description form, how does an application name any control, and what
does a node keep of what joins it?

## Decision drivers

- One way to name a control: `Semantics::label` around it names the control's own node, whatever
  the control is, and no control has a builder that only sets its name.
- One rule, held where the node is built, not a builder or a flag per widget.
- Where Flutter's tree serves a screen reader, keep it; where it publishes a node a reader stops
  on for nothing, or reads one control's state as another's, depart and say why.
- A button keeps its own node beside other content, a chip and its delete button stay apart, a
  disabled list tile does not make its list read as disabled.
- A control's cost does not rise: no element, render node or allocation, and `Description` stays
  two words (its size assertion in `interaction/node.rs`); the idle frame allocates nothing.
- A locator that selected a control by its identifier still selects it.

## Considered options

1. A description forms the node its Flutter counterpart forms, an annotation whose only content
   is a control's node joins that node, and `absorb` carries an identifier, first wins, while two
   different identifiers are two nodes.
2. Option 1 without the second clause: a label around a button is a node above it, as in Flutter.
3. Keep every description a container and give each control a label builder (`semantic_label`,
   or a `label` on `Description`).
4. Make every description an annotation, buttons and chips included.

## Decision

Chosen option: 1, because it gives every control one way to be named, held at the two seams
every control already goes through (its `Description` and the semantics assembly), and keeps
Flutter's tree wherever that tree serves a screen reader.

### §1 A description forms the node its Flutter counterpart forms

```rust
// flui_widgets::__private::node
impl Description {
    /// An annotation of `role`: it forms a node where its parent asks for explicit
    /// children, and otherwise joins the annotation above it.
    pub fn new(role: SemanticsRole) -> Self;
    /// A node of `role` of its own wherever it is, as `Semantics::container(true)`.
    pub fn container(role: SemanticsRole) -> Self;
    /// A node of `role` of its own that folds every node beneath it, as `MergeSemantics`.
    pub fn merging(role: SemanticsRole) -> Self;
}
```

The form is chosen once, by the constructor, and held in one private enum (annotation, container,
merge), so no later call turns a merge into a plain container. The catalogs choose by their
Flutter counterpart:

| Control | Form | Flutter 3.50.1 |
|---|---|---|
| `Switch`, `Checkbox`, `Radio` | annotation | `material/switch.dart:1075`, `material/checkbox.dart:615`, `widgets/raw_radio.dart:224`, inside `widgets/toggleable.dart:398` |
| `CupertinoButton`, a cupertino tab item | annotation | `cupertino/button.dart:572`, `cupertino/bottom_tab_bar.dart:221` |
| A tappable carousel item | annotation | `InkWell`'s `Semantics(onTap:)`, `material/ink_well.dart:1400` |
| An enabled `ListTile` with a role | annotation | `material/list_tile.dart:995` |
| A disabled `ListTile` with a role | container | departs: a tile carries content, and Flutter folds its `enabled: false` into the node above, which would read the enclosing list as disabled |
| `RawButton`, the `ButtonStyleButton` family, `FloatingActionButton` | container | `material/button_style_button.dart:591`, `material/button.dart:433` |
| `Chip`, `FilterChip`, a chip's delete button | container | `material/chip.dart:1503`, `material/chip.dart:2470` |
| A `TabBar` tab, a `NavigationBar` destination | merge | `MergeSemantics`, `material/tabs.dart:2108`, `material/navigation_bar.dart:303` |

A container keeps its node apart from the content beside it: a button in a row of text stays a
button. It does not keep it apart from an annotation that holds nothing else.

### §2 An annotation around a control names the control's node

`Semantics::label` around a control is the one way an application names it. An annotation
control joins the annotation above it, as in Flutter. A container control's node takes an
annotation whose only content it is (`sole_control_it_names` in `flui-rendering`'s semantics
assembly, `SemanticsConfiguration::absorb_enclosing`), where Flutter forms the annotation's node
above it. So `Semantics::new().label("Wi-Fi").child(Switch::new(on))` publishes one switch named
"Wi-Fi", and `Semantics::new().label("Send").child(ElevatedButton::new(Text::new("Go")))` one
button named "Send Go".

Either way the node is the control's, and the names read in tree order: the annotation's label and
hint first, then the control's own, joined with a space as every absorbed label is. The annotation
takes part only when it is none of a boundary, a merge, a part of a merge or a node with explicit
children, its only child fragment is a node whose role its content names (a button, a link, a
checkable, a tab, an option), and the two can share a node (`can_absorb`, §3). An annotation over
the control and other content forms or joins the node above both, as before.

A control has no builder that only sets its name (the ones still on `main` are listed in
[gaps](../gaps.md#accepted-adr-sections-not-built-yet)). A builder that changes what a control
shows (a slider's value indicator, a tab's label) or replaces the name its content gives
(`Disclosure::label`) is not a naming builder.

A disabled toggle joins a label too: the label's node reads as that disabled switch, which is what
the label names. It does not join a node that offers a user action of its own (a tappable row, an
`InkWell`): folded, that node would read as disabled and refuse its own action, so the two stay
apart (§3). The tile's departure is its own, because a tile is a row of content whose
`enabled: false` would otherwise be read as the state of the list holding it; a toggle's node is
the toggle. The carousel item and the cupertino tab item sit where their parent asks for explicit
children (another item's tap, the tab list's `explicit_child_nodes`), so their two forms publish
the same tree; they follow Flutter for the next parent that does not.

Where two configurations cannot share a node (two roles, two handlers for one action, ADR-0206
decision 4, or two identifiers or a disabled control beside an action, §3), they split as
before: a switch inside a tappable `ListTile` is a node of its own.

### §3 A node carries one identifier and one enablement for its actions

`SemanticsConfiguration::absorb` keeps the receiver's identifier and takes the absorbed
configuration's when the receiver has none, as Flutter's `absorb` does
(`semantics/semantics.dart:6954`): a switch that joins its label's node keeps
`Switch::identifier` on that node. A node publishes one identifier, so two different ones are two
nodes: `can_absorb` and `can_join` refuse a configuration whose identifier differs from the node's
or a sibling's, and it forms a node of its own that keeps its id. Flutter keeps the first and
drops the other; here a locator that selected a control by its identifier still selects it. A
`MergeSemantics` takes everything it merges, so a merge keeps its own identifier, or the first one
merged. The rest of ADR-0240 stands: an identifier is never text, never annotates a configuration
and never makes a boundary, so a configuration that carries only an identifier is absorbed by
nobody and names no node.

A control that joins its row's node names the row. A row template that repeats a control's
identifier in every row therefore repeats it among the rows, which are siblings, and ADR-0240 §4
reports the clash. The template names each row (the control, named otherwise, then keeps a node
of its own), or puts the control under a container of its own.

A disabled control does not join a node that offers a user action of its own, as a descendant or
a sibling (`keeps_apart`, read by `can_absorb` and `can_join`): folded, the node would read as
disabled and `SemanticsOwner` would refuse every action on it but focus, blur and reveal, the
row's tap included. Flutter merges the two; its merged node is disabled with the row's tap on it.
A node that is itself disabled still absorbs the actions below it: that is its author declaring
the subtree disabled.

### Where this departs from Flutter

| Here | Flutter | Why it differs |
|---|---|---|
| A label around a button, a chip or a FAB names the control's node | a node with the label and no action above the control's | a screen reader stops on the label, which cannot be activated, then on the control |
| `Semantics::label` is the one way to name a control | `Checkbox.semanticLabel`, none on `Switch` or `Radio` | one path for every control, present and future |
| A disabled `ListTile` is a container | `Semantics(enabled: false)` joins the node above | an enclosing list or row would read as disabled |
| Two identifiers are two nodes | `absorb` keeps the first, the other is dropped | a control's id is a test's handle on it, and dropping it silently loses the control |
| An identifier alone annotates nothing | setting `identifier` sets `hasBeenAnnotated` | ADR-0240 §1: an id added for a test does not change the tree a screen reader reads |
| A disabled control does not join a node with a user action | they merge, and the node reads as disabled | the merged node would refuse the action it offers |

### Consequences

- Good, because every control is named one way, and a control added later is named by the same
  `Semantics::label` with no builder of its own.
- Good, because the rule is the description's and the assembly's, so a control moved onto
  `InteractiveNode` later states its form once and inherits the rest.
- Good, because nothing is added to a control's element, render node or view: the form replaces
  a `bool` in `Description`, and the fold reuses the node the control already forms.
- Bad, because an annotation joins whatever annotation above it can take it: a toggle
  inside a `Semantics` that is no container and holds other content folds into that node, as it
  does in Flutter. An author who wants the toggle apart writes a container around it.
- Bad, because a label around a button that has text of its own adds to its name rather than
  replacing it ("Send Go"); an author who wants only the label writes `ExcludeSemantics` around
  the button's content.
- Bad, because a row template whose control joins its row moves the control's identifier to the
  row, where siblings share it (§3).

### Confirmation

- `flui-rendering`'s `an_annotation_around_a_control_alone_names_the_controls_node`: a label
  around a button node names that node, its label first, and a label over a button and text stays
  above them; it fails with the fold removed and with the label read after the button's.
- `packages/flui-material/tests/named_by_semantics.rs`:
  `a_label_around_a_control_names_the_controls_own_node` finds one node by the label around a
  `Switch` (enabled and disabled), a `Checkbox`, a `Radio`, an enabled `ListTile`, an
  `ElevatedButton`, the FAB and a `FilterChip`, of the control's role and enablement, named by the
  label first, with the identifier, and its tap reaches the control; it fails with a toggle a
  container and with the fold removed.
  `a_toggle_keeps_its_identifier_whatever_names_the_node_above_it`: the switch's identifier on
  the label's node, and its own node under a node named otherwise; it fails with `absorb`
  dropping the identifier and with the refusal removed.
  `a_disabled_toggle_does_not_join_a_row_that_taps`: a disabled `Switch` in an `InkWell` row
  keeps its own disabled node and the row its tap; it fails with the refusal removed.
- `flui-cupertino`'s `button::a_label_around_a_button_names_the_buttons_own_node` and
  `flui-widgets`' `raw_button::a_label_around_a_raw_button_names_the_buttons_node`.
- `flui-semantics`'s `the_identifier_is_exported_unannounced_no_boundary_and_joins_first_wins`
  (first wins, two identifiers refused by `can_absorb` and `can_join`, and a disabled control
  refused by a node with an action while a disabled node still absorbs one) and `flui-rendering`'s
  `an_identifier_names_the_node_its_configuration_forms_or_joins` (through assembly, a bare
  identifier absorbed by nobody).
- `raw_button_a11y_tree_matches_wrappers` and `ink_well_a11y_tree_matches_wrappers` (ADR-0322)
  still hold.
- `const _: () = assert!(size_of::<Description>() <= 16)` in `interaction/node.rs`, and the
  `perf` targets of `flui-widgets`, `flui-material` and `flui-cupertino` under
  `FLUI_PERF_BASELINE=check`.

## Pros and cons of the options

### 1. Flutter's forms, an annotation around a control alone joins it, one identifier per node

- Good, because a label names every control the same way, and no control needs a builder for it.
- Good, because the forms are one line per control, read against its Flutter counterpart.
- Bad, because the assembly has a rule Flutter does not, and the trees of a labelled button and
  of the toggles under a non-container annotation change shape.

### 2. Flutter's forms only

- Good, because the tree is Flutter's everywhere.
- Bad, because a label around a button keeps Flutter's two stops, and naming a button takes a
  second form (`ExcludeSemantics` and a hand-written node): two ways to name a control.

### 3. Containers and a label builder per control

- Good, because no tree changes shape.
- Bad, because every control grows a builder, and `Semantics::label` around a control still
  leaves it nameless: the duplication this record removes.

### 4. Every description an annotation

- Good, because there is no per-control choice.
- Bad, because a button would fold into the row of text that holds it and a chip into its row,
  where a screen reader needs them apart.
