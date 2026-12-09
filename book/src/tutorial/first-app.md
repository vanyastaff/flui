# Your first window

Flutter counterpart: `runApp`, `StatelessWidget`.

This tutorial builds a small notes application one chapter at a time. Each sample is a complete
program; the ones that open a window are compiled but not run by the book's tests.

## A view and a window

An application is a tree of views. A view that only describes what it shows is a
`StatelessView`: a struct holding its inputs and a `build` that returns its children.

```rust,no_run
use flui::prelude::*;

#[derive(Clone, StatelessView)]
struct NotesApp;

impl StatelessView for NotesApp {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Center::new().child(Text::new("No notes yet"))
    }
}

fn main() -> Result<(), LaunchError> {
    run_app(NotesApp)
}
```

`run_app` opens a main window with the view at its root and runs until the window closes. It
returns a `LaunchError` when the application cannot start: the platform or its GPU is not
available, or two plugins provide the same capability.

The derive writes the `View` implementation that mounts the struct; the `impl StatelessView` is
the part you write.

## Configuring the run

`run_app(root)` is `Application::new().run(root)`. To set the window's title and size, build the
`Application` yourself and give it an `AppConfig`:

```rust,no_run
use flui::app::AppConfig;
use flui::prelude::*;

# #[derive(Clone, StatelessView)]
# struct NotesApp;
# impl StatelessView for NotesApp {
#     fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
#         Text::new("No notes yet")
#     }
# }
fn main() -> Result<(), LaunchError> {
    Application::new()
        .config(AppConfig::new().title("Notes").size(480, 640))
        .run(NotesApp)
}
```

The builder also registers plugins and capability providers; each method has the bare name of
what it sets.

## One entry for every platform

On the desktop, the web and iOS, the program starts from `main`. On Android the system loads the
application as a library and calls an entry it exports. `#[flui::main]` writes that entry, so one
function starts the application everywhere. A project from `flui create` puts it in `src/lib.rs`
and calls it from `src/main.rs`:

```rust,no_run
use flui::prelude::*;

# #[derive(Clone, StatelessView)]
# struct NotesApp;
# impl StatelessView for NotesApp {
#     fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
#         Text::new("No notes yet")
#     }
# }
/// Start the application in a window with [`NotesApp`] as its root.
#[flui::main]
pub fn run() -> Result<(), LaunchError> {
    run_app(NotesApp)
}

fn main() -> Result<(), LaunchError> {
    run()
}
```

## What a reload keeps

`flui run` applies an edit of function bodies by reassembling: every `State` is kept and `build`
runs with the new code. An edit that changes a layout, such as a field of a `State`, restarts the
application in its window: the application drops every `State` and the `#[flui::main]` function
runs again. Two kinds of code meet that restart.

An entry that sets process-global state sets it again. Every dependency lives in a development
library that stays loaded for the whole run, so a global the first run set in a dependency is still
set: a second `tracing_subscriber::fmt().init()` panics, the restart fails, and `flui run` starts
a new process for that edit and for each later one that restarts. FLUI installs a log subscriber
itself, filtered by `RUST_LOG`, when the process has none. A resource the application needs once,
such as a bound port, belongs to a `State`, which the retired application drops before the entry
runs again:

```rust,no_run
use std::net::TcpListener;

use flui::prelude::*;

#[derive(Clone, StatefulView)]
struct NotesApp;

struct NotesState {
    /// Dropped with the application, so the entry a restart runs binds the port again.
    sync: Option<TcpListener>,
}

impl StatefulView for NotesApp {
    type State = NotesState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> NotesState {
        NotesState { sync: TcpListener::bind("127.0.0.1:7878").ok() }
    }
}

impl ViewState<NotesApp> for NotesState {
    fn build(&self, _view: &NotesApp, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(if self.sync.is_some() { "Sync on" } else { "Sync off" })
    }
}

#[flui::main]
pub fn run() -> Result<(), LaunchError> {
    run_app(NotesApp)
}
```

The body of an `async fn`, an `async` block or an `async` closure is part of a layout, since its
future holds what lives across each `.await`: an edit of it restarts and keeps no `State`. An
ordinary function the future calls reassembles as any other body does:

```rust
/// An edit here reassembles.
fn summary(notes: &[String]) -> String {
    format!("{} notes", notes.len())
}

/// An edit here restarts: `notes` lives across the `.await`.
async fn load(source: impl Future<Output = Vec<String>>) -> String {
    let notes = source.await;
    summary(&notes)
}
```

A future that is already running keeps the code it started with until a restart. For one started
in `create_state`, `init_state` or the entry, `flui run` names the changed bodies it calls and
offers the restart. What else a reload cannot carry is in
[hot reload](https://github.com/vanyastaff/flui/blob/main/docs/hot-reload.md#what-a-reload-cannot-keep).

Next, [Laying out a screen](layout.md) gives the window something to arrange.
