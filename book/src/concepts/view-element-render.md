# View, Element, RenderObject

Flutter counterpart: `Widget`, `Element`, `RenderObject`, `Layer`.

FLUI's pipeline is four trees, each built from the last, with a fifth, the semantics tree, built
alongside for accessibility:

```text
View (config)  →  Element (lifecycle)  →  RenderObject (layout/paint)  →  Layer (compositing)
```

## `View`

A view is an immutable, cheap-to-clone description of a piece of UI. An application writes it as a
function marked `#[component]`: the parameters are the view's fields, and the body builds the
views it is made of. A parameter marked `#[state(..)]` is state, made once when the view is first
mounted; the body runs again whenever something it read changes.

```rust
use flui::prelude::*;

#[component]
fn Greeting(name: &str) -> impl IntoView {
    Text::new(format!("Hello, {name}!"))
}

#[component]
fn Counter(ctx: &dyn BuildContext, #[state(ctx.signal(0))] count: Signal<u32>) -> impl IntoView {
    Column::new((
        Greeting {
            name: "FLUI".to_owned(),
        },
        Text::new(count.get(ctx).to_string()),
        RawButton::new(Text::new("Increment"))
            .on_pressed(move |ctx| count.update(ctx, |n| *n += 1)),
    ))
}
```

`#[component]` writes a struct and the trait an author would implement for it. A `StatelessView`
has a `build(&self, ctx)`. A `StatefulView` names its state and makes it in
`create_state(&self, ctx)`; the state is a `ViewState`, whose `build` the element runs. Write these
by hand for a state that hears more of its life, such as a new configuration from its parent:

```rust
use flui::prelude::*;

/// Counts how often its parent gave it another `label`.
#[derive(Clone, StatefulView)]
struct Renamed {
    label: String,
}

struct RenamedState {
    times: u32,
}

impl StatefulView for Renamed {
    type State = RenamedState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> RenamedState {
        RenamedState { times: 0 }
    }
}

impl ViewState<Renamed> for RenamedState {
    fn did_update_view(&mut self, old: &Renamed, new: &Renamed) {
        self.times += u32::from(old.label != new.label);
    }

    fn build(&self, view: &Renamed, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(format!("{}, renamed {} times", view.label, self.times))
    }
}
```

## `Element`

An element is the mutable, long-lived counterpart of a view: it holds the view it was built from,
its position in the tree, and its [lifecycle state](lifecycle.md). Rebuilding the tree reconciles
new views against existing elements by [key](keys.md) and type, and reuses an element, with the
state and render object it owns, wherever they match. Elements are the retained half, views the
ephemeral half. An application never names an element type; it reaches its element through the
`ctx` its hooks receive.

## `RenderObject`

A render object performs layout, paint and hit testing. Two protocols ship: the box protocol
(`RenderBox`, most widgets) and the sliver protocol (`RenderSliver`, scrollable and virtualized
content). See [Layout: constraints down, sizes up](layout.md) for the box protocol.

An element owns at most one render object. Views that only compose other views, like both views
above, have none; only the leaf render-backed widgets do. See "Add a render object" in
[Extending FLUI](https://github.com/vanyastaff/flui/blob/main/docs/extending.md) for the checklist
to implement a new one.

## `Layer`

Paint records into layers: a closed set of kinds (pictures, clips, transforms, opacity, textures,
platform views) that `flui-engine` composites and rasterizes. A layer is a value of one enum rather
than an open trait hierarchy; `crates/flui-layer/ARCHITECTURE.md` has the reasoning.
