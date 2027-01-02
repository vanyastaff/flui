# Views, widgets and catalogs

For `flui-view`, `flui-widgets`, `flui-interaction`, the official packages, the gallery and the examples. The
two headings are the lists [`AGENTS.md`](../../AGENTS.md) describes; [rust](rust.md) applies too. The
steps to add a widget, its constructor and its names are in [extending](../extending.md).

## Current forms

| Need | Use | Not |
|------|-----|-----|
| A view of an application, an example, the book or a gallery story | a function marked `#[component]`, its state the parameters marked `#[state(..)]` (ADR-0649) | a struct with `impl StatelessView` or `StatefulView` and `ViewState`, where the state has no hook but `build`; the traits stay for a state with hooks and for a catalog's widgets |
| A component's parameter that is not `Copy` and not moved into a callback | a reference, `&str`, `&[T]` or `&T`, which borrows from the view | the value, which is cloned for each build |
| A child that comes and goes, or a list, among other children | `show.then(|| view)`, an `Option`, a `Vec` or an array at its place of the tuple; an item that moves has a key (ADR-0650). A row with state of a `ListView` or a `GridView` always has a key | a `Vec<BoxedView>` filled by `push` and `extend` with every child boxed, `SizedBox::shrink()` for an absent child |
| A view that wraps each child its parent gives it | the wrapper `.boxed().in_place_of(&child)` (ADR-0650 §4) | a wrapper boxed as it is, which hides the place the child is matched by |
| A state's signals and capability handles | created in `#[state(..)]`, or in `StatefulView::create_state(&self, ctx)`, so the state is born bound | an `Option` field that `init_state` fills with `Some(ctx.…)` |
| One value of a long view that changes alone: a number, a colour, whether a row is selected, whether a form is valid | the read in the smallest view that shows it: a `SignalBuilder` or a view type of its own; `ctx.computed` for an answer worked out from several signals; `ctx.selected_key` for which of many rows is selected (ADR-0640) | the read in the `build` of the page; a signal of the selected key read by every row |
| A widget navigates, opens a dialog or pops its page | `Router::<R>::of(ctx)` and `PageHandle::of(ctx)` resolved in `build`, the handle moved into the callback; under a shell `Router::<C>::of(ctx)`, `C` the nested route type, moves its own run (ADR-0443 §2); a dialog or menu is a `PopupRoute` pushed with `PageHandle::push_popup` (ADR-0330) | `NavigatorHandle`: in `flui-widgets` only the navigator, the `Router` and its `Outlet`, `WidgetsApp`, and the menus' popup placement hold it |
| A page keeps the user from leaving it | `PopScope`, which refuses a Back, a swipe or `maybe_pop` of its page or popup, with or without a `Router`, and hears each pop; `NavigationBlocker::<R>`, which refuses every edit of the stack while its page is shown, under a dialog too (`push`, `replace`, `go`, a link, `pop`; not `recheck`), for work a user would lose; `Router::guard`, which decides who may enter an entry. Asked in that order, the first refusal ends the edit (`router_refusals.rs`) | a `NavigationBlocker` to ask before a Back alone, a `PopScope` for unsaved work a tab or a link can still leave, a check of the session in either |
| Show text, a span tree included | `Text::new` or `Text::rich`, which read the ambient style, text sizing and bold text, a `SelectionArea` and `on_link` | a bare `RichText`, its gallery page apart (ADR-0409 §2): it reads only `Directionality`, so it neither scales, selects nor opens links |
| A widget stands among the words of a text (an icon, a mention, a chip) | `InlineContentBuilder::widget` or `widget_aligned`, its `build` given to `Text::rich`; under a link or a spoken label, inside `nested` (ADR-0452 §8) | a `PlaceholderSpan::measured` made by hand, which has no widget and fails the layout; a `Row` or `Wrap` of texts and widgets, whose lines do not break together and which reads and copies as several texts |
| An application puts a chip in a text field, or reads the chips of one | `TextEditingController::insert_placeholder` with the content the chip stands for; `value().segments()` or `placeholders()` and `EditingPlaceholder::content` (ADR-0452 §9) | a scan of the text for U+FFFC, which is also a character a paste can bring; a table of the application's keyed by `PlaceholderId` |
| A custom painter draws text | `ctx.text()` of `CustomPainter::paint(&self, ctx: &mut CustomPaintContext)` and a `TextPainter` | text shaped outside `paint`, a `TextContextHandle` or a font collection held by the painter |
| The platform whose conventions a widget follows (chords, handles, menus, transitions) | `flui_view::environment::PlatformConvention::of`, installed above every root (ADR-0028) | a theme's platform field, a `Default` that reads the build host |
| A widget keeps an application's callback | a `#[track_caller]` builder that stores it through `flui_view::handler`: `event_callback`, `value_callback`, `ref_callback`, or `Handler` for another shape (ADR-0496 §1) | the closure boxed as it came: an agent is told that no handler ran |
| An element holds the view it was built from | the shared `Rc<V>` that `View::create_element(self: Rc<Self>)` receives (ADR-0245) | a clone of the view beside the parent's `BoxedView`, a `Weak` kept to compare identity |

## Rules a reader holds

- **A derived view skips the rebuild of an equal view**, by its `PartialEq` where it has one
  (ADR-0412) and else field by field through `ViewValue` (ADR-0448), so `build` reads nothing but its
  fields, its state and what the framework tracks. Stale content comes from a `PartialEq` that leaves
  a field out, one over a cell the view shares (`Rc<RefCell<_>>`, `Rc<Cell<_>>`), and a `ViewValue`
  written by hand over such a cell: mark the view `#[view(always_rebuild)]` or read the value through
  a signal.
- **Signals are read in `build`**, and created or written nowhere in it: the refusal is a run-time
  panic, so only a path a test runs shows it (ADR-0074).
- **A new kind of widget joins the shared checks:** a `Kind` of the [random trees](../testing.md#random-widget-trees)
  where it builds its children in a way they lack, and its family's sheet in
  `tests/material_sheets.rs` where it is a Material component.
- **Gallery** (ADR-0409 §3). A new name of a catalog root gets a page whose stories mount every name
  its `shows!` lists. In `examples/gallery/coverage.toml` a name under `support` is not a view, and
  `pending` gains no name; the gallery's test accepts both lists as they are.
- **`flui-view`'s `element/`** (ADR-0405). A helper whose body names nothing of the view but its
  `TypeId` takes `CoreState` and the `TypeId` (`Building`), not `&ElementCore<V, A>`; the steps around an
  author's hook are one body that takes the hook as `dyn`; a body that runs only after a hook panicked is
  `#[inline(never)]` and `#[cold]` behind `FirstPanic::is_held`. A generic one is compiled again for
  every view type.
