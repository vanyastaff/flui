//! A [`MenuPicture`] as `com.canonical.dbusmenu` writes one: each entry a number,
//! its properties and its children.

use flui_platform::menu::{MenuEntryId, MenuMark, MenuPicture, PictureEntry, PictureKind};
use zbus::Variant;

use super::super::Vardict;

/// The properties of one entry. Each kind of entry names the same ones each time,
/// so none has ever to be taken back.
pub(super) type Properties = Vardict<&'static str, Variant<'static>>;

/// An entry, what it says and its children: `(ia{sv}av)`.
pub(super) type Layout = (i32, Properties, Vec<Variant<'static>>);

/// The menu itself, which has no entry of its own.
pub(super) const ROOT: i32 = 0;

pub(super) fn number(id: MenuEntryId) -> i32 {
    i32::try_from(id.get().get()).expect("BUG: a menu id fits an i32")
}

/// The entry `id`, or the menu itself for [`ROOT`].
enum Node<'a> {
    Root(&'a [PictureEntry]),
    Entry(&'a PictureEntry),
}

impl Node<'_> {
    fn id(&self) -> i32 {
        match self {
            Node::Root(_) => ROOT,
            Node::Entry(entry) => number(entry.id),
        }
    }

    fn children(&self) -> &[PictureEntry] {
        match self {
            Node::Root(entries) => entries,
            Node::Entry(PictureEntry {
                kind: PictureKind::Submenu { entries, .. },
                ..
            }) => entries,
            Node::Entry(_) => &[],
        }
    }

    /// The properties of the entry that `names` asks for; none asks for each.
    fn properties(&self, names: &[String]) -> Properties {
        let every: Properties = match self {
            Node::Root(_) => Vardict::from([("children-display", Variant::from("submenu"))]),
            Node::Entry(entry) => properties(&entry.kind),
        };
        every
            .into_iter()
            .filter(|(name, _)| names.is_empty() || names.iter().any(|asked| asked == name))
            .collect()
    }

    /// The entry and `depth` levels below it; each level for a negative one.
    fn layout(&self, depth: i32, names: &[String]) -> Layout {
        let children = if depth == 0 {
            Vec::new()
        } else {
            // Any program can ask, with the least number too.
            let below_depth = if depth < 0 { depth } else { depth - 1 };
            let below = |entry| Variant::from(Node::Entry(entry).layout(below_depth, names));
            self.children().iter().map(below).collect()
        };
        (self.id(), self.properties(names), children)
    }
}

fn find(menu: &MenuPicture, id: i32) -> Option<Node<'_>> {
    fn within(entries: &[PictureEntry], id: i32) -> Option<&PictureEntry> {
        entries.iter().find_map(|entry| {
            if number(entry.id) == id {
                return Some(entry);
            }
            match &entry.kind {
                PictureKind::Submenu { entries, .. } => within(entries, id),
                PictureKind::Command { .. } | PictureKind::Separator => None,
            }
        })
    }
    if id == ROOT {
        return Some(Node::Root(menu.entries()));
    }
    within(menu.entries(), id).map(Node::Entry)
}

fn properties(kind: &PictureKind) -> Properties {
    match kind {
        PictureKind::Separator => Vardict::from([("type", Variant::from("separator"))]),
        PictureKind::Submenu { label, .. } => Vardict::from([
            ("label", Variant::from(escaped(label))),
            ("children-display", Variant::from("submenu")),
        ]),
        PictureKind::Command {
            label,
            is_enabled,
            mark,
            ..
        } => {
            let (kind, is_set) = match mark {
                None => ("", false),
                Some(MenuMark::Check(is_set)) => ("checkmark", *is_set),
                Some(MenuMark::Radio(is_picked)) => ("radio", *is_picked),
            };
            Vardict::from([
                ("label", Variant::from(escaped(label))),
                ("enabled", Variant::from(*is_enabled)),
                ("toggle-type", Variant::from(kind)),
                ("toggle-state", Variant::from(i32::from(is_set))),
            ])
        }
    }
}

/// A `_` marks the letter after it as the access key; two are one.
fn escaped(label: &str) -> String {
    label.replace('_', "__")
}

/// `GetLayout`: `parent` and `depth` levels of its entries, with the properties
/// `names`. `None` for a parent that is not in the menu.
pub(super) fn layout(
    menu: &MenuPicture,
    parent: i32,
    depth: i32,
    names: &[String],
) -> Option<Layout> {
    find(menu, parent).map(|node| node.layout(depth, names))
}

/// `GetGroupProperties`: what the entries `ids` say, those in the menu alone; each
/// entry for none.
pub(super) fn group(menu: &MenuPicture, ids: &[i32], names: &[String]) -> Vec<(i32, Properties)> {
    fn each(entries: &[PictureEntry], ids: &mut Vec<i32>) {
        for entry in entries {
            ids.push(number(entry.id));
            if let PictureKind::Submenu { entries, .. } = &entry.kind {
                each(entries, ids);
            }
        }
    }
    let mut every = Vec::new();
    let ids = if ids.is_empty() {
        every.push(ROOT);
        each(menu.entries(), &mut every);
        &every
    } else {
        // More than a menu holds ask for one again.
        &ids[..ids
            .len()
            .min(flui_platform::menu::Menu::<()>::MAX_ENTRIES + 1)]
    };
    ids.iter()
        .filter_map(|&id| Some((id, find(menu, id)?.properties(names))))
        .collect()
}

/// How a menu differs from the one before it, as the bus is told.
#[derive(Debug, PartialEq)]
pub(super) enum Change {
    /// It says the same.
    None,
    /// The entries are the same, and these say something else.
    Properties(Vec<(i32, Properties)>),
    /// Entries came, went or moved.
    Layout,
}

impl Change {
    pub(super) fn between(before: &MenuPicture, after: &MenuPicture) -> Self {
        /// Whether both have the same entries in the same places; `changed` takes
        /// those that say something else.
        fn same(
            before: &[PictureEntry],
            after: &[PictureEntry],
            changed: &mut Vec<(i32, Properties)>,
        ) -> bool {
            before.len() == after.len()
                && before.iter().zip(after).all(|(before, after)| {
                    if before.id != after.id {
                        return false;
                    }
                    match (&before.kind, &after.kind) {
                        // The label is the submenu's identity: another is another
                        // entry.
                        (
                            PictureKind::Submenu {
                                entries: before, ..
                            },
                            PictureKind::Submenu { entries: after, .. },
                        ) => same(before, after, changed),
                        (before, now) => {
                            let now = properties(now);
                            if properties(before) != now {
                                changed.push((number(after.id), now));
                            }
                            true
                        }
                    }
                })
        }
        let mut changed = Vec::new();
        if !same(before.entries(), after.entries(), &mut changed) {
            Self::Layout
        } else if changed.is_empty() {
            Self::None
        } else {
            Self::Properties(changed)
        }
    }
}

#[cfg(test)]
mod tests {
    use flui_platform::menu::{Menu, MenuCommand, MenuEntry, MenuTable};

    use super::*;

    fn command(label: &str, number: u32) -> MenuCommand<u32> {
        MenuCommand::new(label, number)
    }

    fn menu(entries: impl IntoIterator<Item = MenuEntry<u32>>) -> Menu<u32> {
        Menu::try_new(entries).expect("well formed")
    }

    fn sample(is_paused: bool, files: &[u32]) -> Menu<u32> {
        let files = files.iter().map(|&n| command(&format!("f_{n}"), n).into());
        menu([
            command("Paused", 100).checked(is_paused).into(),
            MenuEntry::Separator,
            MenuEntry::submenu("Files", files),
        ])
    }

    #[test]
    fn a_layout_goes_as_deep_as_it_is_asked() {
        let mut table = MenuTable::new();
        let picture = table.draw(&sample(true, &[1, 2])).expect("ids left");
        let (id, says, children) = layout(&picture, ROOT, -1, &[]).expect("the menu");
        assert_eq!((id, children.len()), (ROOT, 3));
        let deepest = layout(&picture, ROOT, i32::MIN, &[]).expect("the menu");
        assert_eq!(deepest.2, children, "each level for any negative depth");
        assert_eq!(says["children-display"], Variant::from("submenu"));
        let files = number(picture.entries()[2].id);
        let (_, says, children) = layout(&picture, files, 1, &[]).expect("the submenu");
        assert_eq!(says["label"], Variant::from("Files"));
        assert_eq!(children.len(), 2);
        assert_eq!(layout(&picture, files, 0, &[]).expect("it").2.len(), 0);
        assert!(layout(&picture, i32::MAX, -1, &[]).is_none());
    }

    #[test]
    fn an_entry_says_what_it_is_asked_for() {
        let mut table = MenuTable::new();
        let picture = table.draw(&sample(true, &[1])).expect("ids left");
        let every = group(&picture, &[], &[]);
        assert_eq!(every.len(), 5, "the menu, its three entries and the file");
        let paused = number(picture.entries()[0].id);
        let asked = group(&picture, &[paused, 7_000_000], &["toggle-state".to_owned()]);
        assert_eq!(
            asked,
            [(paused, Vardict::from([("toggle-state", Variant::from(1))]))]
        );
        let (_, file) = &every[4];
        assert_eq!(
            file["label"],
            Variant::from("f__1"),
            "an underscore is itself"
        );
    }

    #[test]
    fn a_change_of_words_is_no_change_of_the_layout() {
        let mut table = MenuTable::new();
        let mut draw = |menu: &Menu<u32>| table.draw(menu).expect("ids left");
        let before = draw(&sample(false, &[1, 2]));
        assert_eq!(
            Change::between(&before, &draw(&sample(false, &[1, 2]))),
            Change::None
        );
        let paused = draw(&sample(true, &[1, 2]));
        let Change::Properties(changed) = Change::between(&before, &paused) else {
            panic!("the entries are the same");
        };
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].0, number(before.entries()[0].id));
        assert_eq!(changed[0].1["toggle-state"], Variant::from(1));
        assert_eq!(
            Change::between(&paused, &draw(&sample(true, &[2, 1]))),
            Change::Layout
        );
    }
}
