# ADR-0649: A view is written as one function, and its state stands in the signature

- **Status:** Implemented (2027-01-02)
- **Date:** 2027-01-02
- **Related:** [ADR-0074](ADR-0074-realm-scoped-signals.md) §5.7 (no identity by the order of calls),
  [ADR-0078](ADR-0078-rules-live-in-types-and-lints.md) (a build and a creation each have their own context),
  [ADR-0412](ADR-0412-a-derived-view-that-is-partialeq-skips-the-rebuild-of-an-equal-view.md) and
  [ADR-0448](ADR-0448-a-derived-view-without-partialeq-compares-field-by-field.md) (the equal-view
  skip a derive brings), [ADR-0394](ADR-0394-application-code-reloads-as-an-image-the-element-tree-adopts.md) (the
  code a reload keeps)
- **Sources:** `DioxusLabs/dioxus@31b7755`, plico `4c8bd2f`, zgx `09144063`, rune `129878cb`, read for
  their authoring API

## Context and problem statement

An application's view with one piece of state took a struct, a state struct, `impl StatefulView` with
an associated type and `create_state`, and `impl ViewState` whose `build` takes both: 18 lines before
the first one that says what is on the screen. The examples, the book, the gallery and the templates
of `flui create` held 78 `ViewState` implementations; of the 75 written as plain structs none
implements a hook other than `build`, and three in five hold one or two fields. The traits are sized for
the rare state that hears its parent's updates, and every other state pays for it.

What does an author write for a view whose state is made once and read?

## Decision drivers

- The name of a piece of state is the state's identity; no order of calls and no place in the source
  decides it (ADR-0074 §5.7).
- A mistake is a compile error, not a lint, a panic or a value that resets.
- The element, the equal-view skip, keys and hot reload are those of any other view.
- rustfmt formats it and rust-analyzer completes in it: no syntax of its own.
- Nothing is paid at run time beyond what the traits cost.

## Considered options

1. An attribute on a function; its parameters are the fields, and a parameter marked `#[state(..)]` is
   state.
2. Hooks: calls in the body, told apart by their order (`use_signal` of Dioxus).
3. Calls in the body told apart by their place in the source (`ui.local` of plico).
4. A component that runs once and hands closures to its nodes (zgx).
5. One state struct of the application, and a function from it to the whole tree (rune).
6. A shorter trait: one `impl` with an associated state, or a macro with its own syntax.

## Decision

Chosen option: 1, because it is the only one where state inside a branch or a loop cannot be written.

### §1 The function

`#[component]` (`flui_view::component`, in the prelude) marks a function that returns a view. It
becomes a struct of the function's name whose fields are the parameters, with the derive and the
`StatelessView` or `StatefulView` and `ViewState` an author would write. The body is `build`.

```rust
#[component]
fn Counter(
    ctx: &dyn BuildContext,
    start: u32,
    #[state(ctx.signal(start))] count: Signal<u32>,
) -> impl IntoView {
    RawButton::new(Text::new(format!("Pressed {} times", count.get(ctx))))
        .on_pressed(move |ctx| count.update(ctx, |n| *n += 1))
}
```

`Counter { start: 3 }` is a view. The parent gives every parameter but the states, so a state cannot
be passed in by mistake, and a parameter left out is a missing field.

### §2 State

The expression of `#[state(..)]` runs in `create_state`: once, with `ctx` a `LifecycleContext`. It
reads the parameters and the states before it. It does not run again when the parent gives other
parameters; a state that has to follow them, or to clean up after itself, is written with the traits.

### §3 What the body holds

Each name has the type the signature gives it. A value is a clone made for the build, so a closure
moves it without a `let x = self.x.clone()`. A reference borrows from the view, which holds the
value: `&T` a `T`, `&str` a `String`, `&[T]` a `Vec<T>`. What the body wrote into a clone would be
lost, so a `Cell`, `RefCell` or `OnceCell` by value is refused, as are a `&mut` parameter, a lifetime and
`impl Trait` in a parameter, each with what to write in its place.

### §4 Which form is written

An application's view is a component. The traits stay for a state with lifecycle hooks and for the
widgets of a catalog, whose constructors, call sites and callbacks a list of fields does not express.

### Consequences

- Good, because the counter's state takes one line, and a view without state loses its `impl`.
- Good, because nothing new runs: the element, the key and the skip of an equal view are the traits' own.
- Neutral, because a hot reload places an edit by the signature: one of the body keeps the state, one of a
  state's expression restarts the application, where in `create_state` it would be a body's edit that no
  running element sees.
- Bad, because a state's initial value stands in the signature, where a long expression reads badly;
  it goes into a function of its own.
- Bad, because a function's name is in the case of a type. The attribute consumes the function, so
  the compiler's `non_snake_case` does not fire.
- Neutral, because a by-value parameter is cloned each build. A large value is taken by reference.

### Confirmation

The compiler refuses a signal or a capability outside the signature: the calls that make one are not on
`BuildContext` (a controller made in the body compiles, and is new in every build).
`crates/flui-widgets/tests/components.rs` holds that a state is made once and
outlives its parent's updates, the borrow, the key, the skip and the type parameters;
`component.rs` of `flui-macros` holds the refusals; `kept_code.rs` of `flui-cli` that an edit of a
function a state's expression calls is reported as kept.

## Pros and cons of the options

### 1. State in the signature

- Good, because identity is a name, and a branch or a loop has nowhere to stand.
- Good, because it is a plain function: formatting, completion and errors with the author's spans.
- Bad, because all state is seen at the top, also the one a single branch uses. A branch with state of
  its own is a component.

### 2. Hooks by order

- Good, because state stands beside its use, and many authors know it.
- Bad, because a hook in a condition, a loop or a closure takes its neighbour's slot. Dioxus carries a
  checker for it (`packages/check/src/issues.rs`) that an author has to run, and a run-time failure
  for the rest (`packages/vdom/src/scope_context.rs`).

### 3. Calls by place in the source

- Good, because a new branch does not disturb its siblings.
- Bad, because a loop gives one place many values: plico asks for a key there and, where it is left
  out, hands the second call a state that is thrown away after the pass
  (`crates/plico-tree/src/ui.rs`).

### 4. Built once

- Good, because state is a local variable.
- Bad, because whatever changes has to be a closure, and each closure its own clones of what it reads;
  a list and a condition need combinators. The gain it is chosen for, no rebuild, is about 2 % of a
  frame here (ADR-0640).

### 5. One state for the application

- Good, because there is no local state to keep.
- Bad, because every change builds the whole view, and a row that is open or a field's caret becomes
  the application's business.

### 6. A shorter trait, or a syntax of its own

- Good, because no function has a type's name.
- Bad, because a trait still needs the state's struct and two headers, and a syntax of its own loses
  rustfmt and completion.

## More information

Revisit when applications are seen to write `did_update_view` only to make a state again for another
parameter: a state that names the parameters it depends on would then belong in the signature.
