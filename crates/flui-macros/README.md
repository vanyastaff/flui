# flui-macros

The procedural macros of FLUI. An author never names this crate: each macro is
re-exported beside the trait or function it serves, at the path the table
gives. An application reaches the same items through the facade:
`flui::prelude` carries the view derives, `Observable` and `Routable`,
`RenderConfig` is `flui::rendering::layout::RenderConfig`,
`Inspect` is `flui::foundation::inspect::Inspect`, `MotionValue` is in `flui::animation`, `Lerp` is in
`flui::geometry`, and
the entry attribute is `flui::main`.

| Macro | Writes | Import it from |
|-------|--------|----------------|
| `#[derive(StatelessView)]`, `#[derive(StatefulView)]` | `impl View` for a type that implements the authoring trait, with its key and creation site from the fields marked `#[view(key)]` and `#[view(site)]` | `flui_view` |
| `#[derive(Observable)]` | one `FIELD_<NAME>` constant of type `&'static FieldOf<Self, T>` per field, `impl Observable`, and a trait `<Type>Fields` with one accessor per field for a `Model<Type>`; a field marked `#[observable(uncompared)]` counts as changed in every comparison | `flui_view` |
| `#[derive(Inspect)]` | `impl Inspect` for a struct or an enum | `flui_foundation::inspect` |
| `#[derive(MotionValue)]` | `impl MotionValue` from each field's vector and rest distances; a field written `f64` states `#[motion(length)]` or `#[motion(fraction)]` | `flui_animation` |
| `#[derive(Lerp)]` | a fieldwise `impl Lerp` | `flui_foundation::geometry` |
| `#[derive(Routable)]` | `impl Routable` from `#[route("…")]` patterns and `#[nest("…")]` prefixes over a child route type | `flui_widgets` |
| `#[derive(RenderConfig)]` | `impl RenderConfig` for a render object written as its configuration: an update that swaps in the fields that differ and answers what each states with `#[affects(..)]` | `flui_rendering::layout` |
| `#[flui::main]` | the entry every platform starts an application from | `flui` |

The attributes each macro takes, what it refuses and why are in its rustdoc
(`cargo doc -p flui-macros --open`). [`ARCHITECTURE.md`](ARCHITECTURE.md) records the
decisions behind them: how an expansion finds its runtime crate, how `Inspect`
maps a field, how `Routable` orders its patterns and prefixes.

A view, as an application writes one:

```rust,ignore
use flui::prelude::*;

#[derive(Clone, StatelessView)]
struct Greeting {
    name: String,
}

impl StatelessView for Greeting {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(self.name.clone())
    }
}
```

## Checking a change

```bash
cargo heli clippy -p flui-macros --all-targets -- -D warnings
cargo heli nextest run -p flui-macros
```

A refusal a derive makes before it needs a runtime path (an attribute out of place, repeated
or empty, a shape it does not support) is a unit test of its `expand` here. What an accepted
derive expands to is tested where the runtime is: `flui-view`, `flui-foundation`, `flui-rendering`,
`flui-animation` and `flui-widgets` for behaviour, and the trybuild suites of `flui-sdk`,
`flui-view`, `flui-widgets` and the facade (`tests/ui/entry` for `#[flui::main]`) for what an
author sees, a refusal included.
