# Lists and keys

Flutter counterpart: `ListView.builder`, `ValueKey`.

A list of notes can grow past the window. `ListView::builder` builds only the rows that are in
view, asking its builder for the row at each index. Each row here has state of its own, whether
it is open, and a key so that state stays with its note when a note above it is deleted:

```rust
use flui::prelude::*;
use flui::view::ValueKey;

#[derive(Clone, Default)]
struct Notes {
    next_id: u64,
    items: Vec<Note>,
}

#[derive(Clone)]
struct Note {
    id: u64,
    title: String,
}

#[component]
fn NotesScreen(
    ctx: &dyn BuildContext,
    #[state(ctx.signal(Notes::default()))] notes: Signal<Notes>,
    #[state(TextEditingController::new())] title: TextEditingController,
) -> impl IntoView {
    let field = title.clone();
    let add = move |ctx: &mut EventContext<'_>| {
        let text = title.text();
        title.clear();
        notes.update(ctx, |list| {
            // Ids are never reused, so a key names one note for its life.
            let id = list.next_id;
            list.next_id += 1;
            list.items.push(Note {
                id,
                title: text.clone(),
            });
        })
    };
    let items = notes.get(ctx).items;
    Column::new((
        RawTextField::new(field).identifier("new-note"),
        RawButton::new(Text::new("Add note")).on_pressed(add),
        Expanded::new(ListView::builder(items.len(), 48.0, move |index| {
            let note = items.get(index)?;
            Some(
                NoteRow {
                    key: ValueKey::new(note.id),
                    note: note.clone(),
                    notes,
                }
                .boxed(),
            )
        })),
    ))
}

/// One note: press its title to open it, or delete it.
#[component]
fn NoteRow(
    ctx: &dyn BuildContext,
    #[view(key)] key: ValueKey<u64>,
    note: &Note,
    notes: Signal<Notes>,
    #[state(ctx.signal(false))] open: Signal<bool>,
) -> impl IntoView {
    let id = note.id;
    let label = if open.get(ctx) {
        format!("{} (open)", note.title)
    } else {
        note.title.clone()
    };
    let toggle = move |ctx: &mut EventContext<'_>| open.update(ctx, |open| *open = !*open);
    let delete = move |ctx: &mut EventContext<'_>| {
        notes.update(ctx, |list| list.items.retain(|note| note.id != id))
    };
    Row::new((
        Expanded::new(RawButton::new(Text::new(label)).on_pressed(toggle)),
        RawButton::new(Text::new(format!("Delete {}", note.title))).on_pressed(delete),
    ))
}

# use flui::testing::{Tester, find, matcher::{exists, gone}};
# let mut t = Tester::mount(NotesScreen);
# for title in ["Groceries", "Talk outline"] {
#     t.type_text(&find::id("new-note"), title);
#     t.tap(&find::button("Add note"));
# }
# t.tap(&find::button("Talk outline"));
# t.expect(&find::text("Talk outline (open)"), exists());
# t.tap(&find::button("Delete Groceries"));
# t.expect(&find::text("Groceries"), gone());
# t.expect(&find::text("Talk outline (open)"), exists());
```

- The builder returns `None` past the end of the data, and `?` on `items.get(index)` says so.
- A row's key is its note's id. When "Groceries" is deleted, "Talk outline" moves up one place;
  the key lets its element, and the `open` signal its state holds, move with it. Without the key
  the list would match rows by position, and the open row would close.
- The row writes to the list's signal, which it was given as a field: a `Signal` is a `Copy`
  handle, so passing it down is how a child changes its parent's data.

A short list, or a child that is there only sometimes, needs no `ListView`: a place among the
children holds a `Vec` or an `Option` as well as a view. The others keep their state when it changes:

```rust
use flui::prelude::*;

#[component]
fn Draft(
    ctx: &dyn BuildContext,
    tags: &[String],
    #[state(ctx.signal(true))] hint: Signal<bool>,
) -> impl IntoView {
    Column::new((
        hint.get(ctx).then(|| Text::new("Write a title first")),
        RawButton::new(Text::new("Got it")).on_pressed(move |ctx| hint.set(ctx, false)),
        tags.iter().map(Text::new).collect::<Vec<_>>(),
    ))
}

# use flui::testing::{Tester, find, matcher::{exists, gone}};
# let mut t = Tester::mount(Draft { tags: vec!["work".to_owned()] });
# t.tap(&find::button("Got it"));
# t.expect(&find::text("Write a title first"), gone());
# t.expect(&find::text("work"), exists());
```

[Keys](../concepts/keys.md) has the other key types. Next, [Navigation](navigation.md) gives each
note a page of its own.
