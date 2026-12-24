---
name: flui-tests
description: Write and run tests of a FLUI application as scenarios with flui::testing::scenario::Tester, which find elements the way a user sees them, act on them and check what the screen shows. Use when adding a test, fixing a failing test, or checking that a change to a view works.
---

# Testing a FLUI application

A test acts as a user does: it finds what the screen shows, acts on it and expects what
should show next. It reads the semantics tree, the tree a screen reader reads, so a test
needs no handle into the code.

## A scenario

A scenario is a function over any connection. `flui::testing::scenarios!` turns the list into
one headless `#[test]` per scenario (`headless::<name>`) and an `each` function that runs the
same list on a device or a browser.

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use flui::testing::scenario::{Connection, Tester, WindowSpec, find, matcher::exists};

    // The project's root view: `CounterView` in a counter project.
    fn app() -> CounterView {
        CounterView
    }

    fn counter_increments<C: Connection>(t: &mut Tester<C>) {
        t.expect(&find::text("0"), exists());
        t.tap(&find::button("Increment"));
        t.expect(&find::text("1"), exists());
    }

    flui::testing::scenarios! {
        root: app,
        window: WindowSpec::new(480, 320),
        [counter_increments]
    }
}
```

The `flui` dev-dependency needs the `testing` feature. Run the tests with `flui test`;
`flui test --coverage` names the lines no test ran.

## Finding

- `find::text("Save")`, `find::text_containing("draft")`, `find::button("Save")`,
  `find::id("cart")`, `find::role(..)`, `find::with_state(..)`.
- `.within(find::…)` and `.has(find::…)` narrow by an ancestor or a descendant.
- A `Find` names exactly one element; a second match fails the step. `.all()` names many,
  `.first()`, `.last()` and `.nth(n)` pick one.
- A widget that publishes no semantics is found through a group around it:
  `Semantics::new().container(true).role(SemanticsRole::Group).identifier("cart")`, then
  `find::id("cart")`.

## Acting and checking

- `tap`, `long_press`, `secondary_tap`, `drag`, `fling`, `scroll_into_view`,
  `scroll_until_visible`, `type_text`, `press_keys`, `set_value`, `semantics_action`, `command`.
- `expect(&find, matcher)` with `exists()`, `gone()`, `count(n)`, `name(..)`, `value(..)`,
  `checked()`, `enabled()`, `disabled()`, `focused()`, `visible()`, `all([..])`, `any([..])`.
- `rect(&find)` gives an element's bounds in logical pixels, for a layout check.
- Headless, the clock is manual: `pump()` runs one frame, `pump_for(duration)` reaches a
  timer or the end of an animation, `settle()` runs until nothing is due.

An expectation fails at once, listing what the window shows, when the application is idle and
the expected element is not there. Read that list before changing the test: it is usually the
view that is wrong.

## Rules

- Do not compute coordinates or wrap the root in `MediaQuery` or other root scopes yourself:
  the tester mounts the root as `run_app` does and aims each action at the element.
- `WindowSpec::phone()`, `WindowSpec::desktop()`, `.platform(..)`, `.scale(..)` and
  `.safe_area(..)` choose the window a scenario runs in.
- A feature FLUI lacks fails loudly; do not skip a scenario to make the run green.

More: the [testing chapter](https://github.com/vanyastaff/flui/blob/main/book/src/cookbook/testing.md)
of the FLUI book.
