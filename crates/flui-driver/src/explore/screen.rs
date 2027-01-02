//! What an exploration sees: a tree read as the [`Screen`] it is, and the acts that screen offers.
//!
//! Two trees are one screen when the same kinds of elements are on them, however many of each and
//! whatever they say in digits: a list of three rows and one of four, a counter at 1 and at 2. The
//! rows of a list are one kind, whatever they say, and a button of a row is told by its place in it, so
//! what was learned of one row holds for the next.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash as _, Hasher as _};

use flui_protocol::arguments::ArgumentForm;
use flui_protocol::input::Direction;
use flui_protocol::tree::{ElementId, Node, Rect, Tree};
use flui_protocol::wire::{ActionName, Role};

use super::sample::Sample;
use super::step::{Gesture, Operation, arguments_of};

/// Texts that fields are seen to go wrong on, beside a plain one: none, a long one, digits past
/// what an integer holds, a right-to-left one, a letter of two scalars, a figure of several joined
/// ones, and what a careless parser takes for its own.
const TEXTS: [&str; 10] = [
    "hello",
    "",
    " ",
    "0",
    "-1",
    "99999999999999999999",
    "a long text that no field of the usual width has the room to show, word after word after word",
    "\u{5E9}\u{5DC}\u{5D5}\u{5DD}",
    "e\u{301}",
    "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\n<b>&\"'\\{}%s",
];

/// Chords pressed to whatever holds the focus.
const CHORDS: [&str; 10] = [
    "Tab",
    "Shift+Tab",
    "Enter",
    " ",
    "Escape",
    "ArrowDown",
    "ArrowUp",
    "ArrowLeft",
    "ArrowRight",
    "Backspace",
];

/// Those of them that take the focus from the element that holds it and do nothing else to that.
const MOVES_ON: [&str; 2] = ["Tab", "Shift+Tab"];

const DIRECTIONS: [Direction; 4] = [
    Direction::Up,
    Direction::Down,
    Direction::Left,
    Direction::Right,
];

/// How often an exploration does each kind of act, against the others: a kind at 0 is never done, and
/// `Mix { drag: 0, ..Mix::default() }` leaves out one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mix {
    /// Taps on what can be pressed.
    pub tap: u32,
    /// Double taps on it: none where an exploration [leaves something alone](super::Explore::avoid).
    pub double_tap: u32,
    /// Presses held on it.
    pub long_press: u32,
    /// Strokes on lists, sliders and the window.
    pub swipe: u32,
    /// Drags of one row of a list to another.
    pub drag: u32,
    /// Texts typed into fields.
    pub type_text: u32,
    /// Keys pressed to whatever holds the focus.
    pub press: u32,
    /// Commands of an element, done as an assistive technology does them, and the presses of what takes
    /// arguments, done as an agent does them. Half of the time a command is done as it is filled; a press that is, is
    /// a tap.
    pub command: u32,
}

impl Mix {
    /// What a person does who has a keyboard alone.
    pub const KEYBOARD: Self = Self {
        tap: 0,
        double_tap: 0,
        long_press: 0,
        swipe: 0,
        drag: 0,
        type_text: 0,
        press: 1,
        command: 0,
    };
}

impl Default for Mix {
    /// Taps first, then texts; held presses, double taps, drags and commands now and then.
    fn default() -> Self {
        Self {
            tap: 20,
            double_tap: 2,
            long_press: 2,
            swipe: 4,
            drag: 1,
            type_text: 10,
            press: 4,
            command: 4,
        }
    }
}

/// A screen, by the kinds of elements on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct Screen(u64);

/// A kind of element: its role under its ancestors' roles, and what its author calls it.
type Kind = u64;

/// What a screen says: its elements, each with its texts and marks, wherever they stand and whichever
/// holds the focus. A basket of two and a basket of three are one [`Screen`] in two states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct State(u64);

/// What is done to an element, whichever it is: a tap, this text, this key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct ElementAction(u64);

/// A deed on a kind of element: what an exploration tries, and remembers having tried.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct Move {
    pub(super) on: Kind,
    pub(super) action: ElementAction,
}

impl Move {
    /// `operation` on this kind of element, whatever it is given.
    pub(super) fn whatever_given(self, operation: Operation<'_>) -> Self {
        Self {
            action: ElementAction::of(&operation),
            ..self
        }
    }
}

impl ElementAction {
    fn of(what: &impl std::fmt::Debug) -> Self {
        use std::fmt::Write as _;

        struct DebugHasher<'a>(&'a mut DefaultHasher);

        impl std::fmt::Write for DebugHasher<'_> {
            fn write_str(&mut self, s: &str) -> std::fmt::Result {
                self.0.write(s.as_bytes());
                Ok(())
            }
        }

        let mut hasher = DefaultHasher::new();
        let _ = write!(DebugHasher(&mut hasher), "{what:?}");
        // Match `str::hash`'s `0xff` terminator so hashes equal `format!("{what:?}").hash(...)`.
        hasher.write_u8(0xff);
        Self(hasher.finish())
    }
}

/// Which of the elements of a kind one is, in this run of the app and in another: its name, less the
/// numbers in it, and its place among those of that name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct Who(u64);

/// A move on one element; for a key, while that element holds the focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct Attempt {
    pub(super) of: Move,
    pub(super) on: Who,
}

/// An act a screen offers, on any of the elements of one kind.
#[derive(Debug, Clone)]
pub(super) struct Offer {
    pub(super) of: Move,
    pub(super) act: OfferedAction,
    /// The elements to choose from. For a key, the one that holds the focus, or else the window's own.
    pub(super) elements: Vec<(Who, ElementId)>,
    /// How often it is chosen, against the other offers.
    pub(super) weight: f64,
}

impl Offer {
    /// Whether it goes to whatever holds the focus.
    pub(super) const fn is_key(&self) -> bool {
        matches!(self.act, OfferedAction::Press(_))
    }

    /// The offer on each of its elements.
    pub(super) fn attempts(&self) -> impl Iterator<Item = Attempt> + '_ {
        let of = self.of;
        self.elements
            .iter()
            .map(move |(on, _)| Attempt { of, on: *on })
    }
}

/// What an [`Offer`] does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum OfferedAction {
    /// The gesture on one of its elements.
    Gesture(Gesture),
    /// A drag of one of its elements to another.
    DragToAnother,
    /// The command at this place among those one of its elements offers: `Archive Alice` of one row and
    /// `Archive Bob` of the next are one. Off a row what it is called is a part of it.
    Command {
        nth: usize,
        called: Option<String>,
        argument: Option<SampleArgument>,
    },
    /// This action of one of its elements, with arguments. Without any it is the tap.
    Action {
        action: ActionName,
        argument: SampleArgument,
    },
    /// A key chord to whatever holds the focus.
    Press(&'static str),
}

/// The argument an operation is tried on, each sample of each in turn: the others are drawn beside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SampleArgument {
    pub(super) name: String,
    pub(super) sample: Sample,
}

/// What a window shows, as an exploration reads it.
#[derive(Debug)]
pub(super) struct WindowView {
    pub(super) screen: Screen,
    pub(super) state: State,
    /// The state of what a person sees of it, and where that stands. A list builds the rows beyond its edge when there is time for it, so
    /// [`Self::state`] may be another one where nothing changed.
    pub(super) in_view: State,
    /// In the order of the tree.
    pub(super) offers: Vec<Offer>,
}

/// Which screen it is, and in which state.
pub(super) type Place = (Screen, State);

impl WindowView {
    pub(super) const fn place(&self) -> Place {
        (self.screen, self.state)
    }
}

/// The elements of a tree that are left alone: what [`Explore::avoid`](super::Explore::avoid) takes, and
/// all within it.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct LeftAlone {
    elements: BTreeSet<ElementId>,
    /// The commands left alone, grouped by the element that offers them.
    commands: BTreeMap<ElementId, BTreeSet<String>>,
    /// Whether one of them holds the focus.
    is_focused: bool,
}

impl LeftAlone {
    pub(super) fn of(tree: &Tree, avoid: &dyn Fn(&Node) -> bool) -> Self {
        let mut left = Self::default();
        // How deep the one stands that the node read may be within.
        let mut within = None;
        // The node read and those above it, the root first.
        let mut above: Vec<&Node> = Vec::new();
        for place in &tree.nodes {
            let node = place.node();
            above.truncate(place.depth());
            above.push(node);
            within = within.filter(|depth| place.depth() > *depth);
            if within.is_none() && avoid(node) {
                within = Some(place.depth());
                // A command of a row does what a control in it does, and nothing says which.
                for holder in &above {
                    if !holder.commands.is_empty() {
                        left.commands
                            .entry(holder.id)
                            .or_default()
                            .extend(holder.commands.iter().cloned());
                    }
                }
            }
            if within.is_some() {
                left.elements.insert(node.id);
                left.is_focused |= node.focused;
            }
            for label in &node.commands {
                if within.is_some() || is_avoided_as_shown(label, node.id, avoid) {
                    left.commands
                        .entry(node.id)
                        .or_default()
                        .insert(label.clone());
                }
            }
        }
        left
    }

    pub(super) fn takes(&self, element: ElementId) -> bool {
        self.elements.contains(&element)
    }

    /// Whether the command `element` offers under `label` is left alone.
    pub(super) fn takes_command(&self, element: ElementId, label: &str) -> bool {
        self.takes(element)
            || self
                .commands
                .get(&element)
                .is_some_and(|labels| labels.contains(label))
    }

    /// Whether `chord` may be pressed: any while the focus is elsewhere, and what moves it on.
    pub(super) fn lets_press(&self, chord: &str) -> bool {
        !self.is_focused || MOVES_ON.contains(&chord)
    }

    /// Those that stand within `element` in `tree`.
    pub(super) fn within(&self, tree: &Tree, element: ElementId) -> Vec<ElementId> {
        let mut below = tree
            .nodes
            .iter()
            .skip_while(|place| place.node().id != element);
        let Some(top) = below.next() else {
            return Vec::new();
        };
        below
            .take_while(|place| place.depth() > top.depth())
            .map(|place| place.node().id)
            .filter(|element| self.takes(*element))
            .collect()
    }
}

/// Whether `avoid` takes what would show the command `label`: the button, link or menu entry named by it.
/// A menu that is closed is in no tree, and its commands are offered all the same.
fn is_avoided_as_shown(label: &str, element: ElementId, avoid: &dyn Fn(&Node) -> bool) -> bool {
    let roles = [Role::Button, Role::Link, Role::MenuItem];
    roles.into_iter().any(|role| {
        let mut shown = Node::new(element, role, role.name());
        shown.name = Some(label.to_owned());
        avoid(&shown)
    })
}

/// The element something is offered on.
#[derive(Debug, Clone, Copy)]
struct On {
    kind: Kind,
    who: Who,
    element: ElementId,
}

/// A node above the one read.
struct Above {
    kind: Kind,
    role: Role,
    /// Whether it is a [row](is_row), or within one.
    in_row: bool,
    /// How many of its children of each role were read.
    children: Vec<(Role, usize)>,
}

impl Above {
    /// The place of a child of `role` among those of its role, the first one's 0.
    fn place_of(&mut self, role: Role) -> usize {
        let of_role = |(of, _): &(Role, usize)| *of == role;
        let at = self.children.iter().position(of_role).unwrap_or_else(|| {
            self.children.push((role, 0));
            self.children.len() - 1
        });
        let read = &mut self.children[at].1;
        *read += 1;
        *read - 1
    }
}

/// What `tree` shows, and what it offers in `mix`: nothing that would be refused for an element that is
/// `left_alone`.
pub(super) fn read(tree: &Tree, mix: &Mix, left_alone: Option<&LeftAlone>) -> WindowView {
    let mix = Mix {
        // Its second half falls on whatever the first brings up, and that may be what is left alone.
        double_tap: if left_alone.is_some() {
            0
        } else {
            mix.double_tap
        },
        ..*mix
    };
    let window = tree.nodes.first().and_then(|root| bounds(root.node()));
    let mut offers = Offers::default();
    let mut seen = BTreeSet::new();
    let mut state = DefaultHasher::new();
    let mut in_view = DefaultHasher::new();
    let mut named: BTreeMap<(Kind, String), u32> = BTreeMap::new();
    // What a key goes to.
    let mut focus = None;
    // The ancestors of the node read, the root first.
    let mut above: Vec<Above> = Vec::new();
    for place in &tree.nodes {
        let node = place.node();
        above.truncate(place.depth());
        let is_leaf = place.children().next().is_none();
        let kind = kind_of(node, is_leaf, above.last_mut());
        let parent = above.last();
        let parent_role = parent.map(|parent| parent.role);
        let in_row = is_row(node.role, parent) || parent.is_some_and(|parent| parent.in_row);
        above.push(Above {
            kind,
            role: node.role,
            in_row,
            children: Vec::new(),
        });
        seen.insert((kind, node.disabled, node.expanded));
        said(node).hash(&mut state);
        let name = without_digits(node.name.as_deref().unwrap_or_default());
        let mut who = DefaultHasher::new();
        (kind, &name).hash(&mut who);
        let alike = named.entry((kind, name)).or_default();
        alike.hash(&mut who);
        *alike += 1;
        let on = On {
            kind,
            who: Who(who.finish()),
            element: node.id,
        };
        if node.focused || focus.is_none() {
            focus = Some(on);
        }
        let is_left_alone = left_alone.is_some_and(|left| left.takes(node.id));
        let shown = bounds(node).is_some_and(|at| window.is_none_or(|window| meet(at, window)));
        if shown {
            (said(node), bounds(node)).hash(&mut in_view);
        }
        if node.disabled || !shown || is_left_alone {
            continue;
        }
        // Of two under one label neither can be asked for.
        let is_alone =
            |label: &String| node.commands.iter().filter(|other| *other == label).count() == 1;
        for (nth, label) in node.commands.iter().enumerate() {
            if is_alone(label) && left_alone.is_none_or(|left| !left.takes_command(node.id, label))
            {
                let called = (!in_row).then(|| without_digits(label));
                let weight = share(mix.command, node.commands.len());
                let tries = tries_of(node, (ActionName::Command, Some(label)));
                let (filled, tried) = shares(weight, tries.len());
                let offered = |argument| {
                    let called = called.clone();
                    OfferedAction::Command {
                        nth,
                        called,
                        argument,
                    }
                };
                offers.join(on, offered(None), filled);
                for argument in tries {
                    offers.join(on, offered(Some(argument)), tried);
                }
            }
        }
        if place.depth() == 0 {
            for direction in DIRECTIONS {
                let weight = share(mix.swipe, DIRECTIONS.len());
                offers.add(on, Gesture::Swipe(direction), weight);
            }
            continue;
        }
        offer(&mut offers, node, on, parent_role, is_leaf, &mix);
    }
    for chord in CHORDS {
        if left_alone.is_none_or(|left| left.lets_press(chord))
            && let Some(focus) = focus
        {
            offers.add_keys(chord, focus, share(mix.press, CHORDS.len()));
        }
    }
    let mut screen = DefaultHasher::new();
    for kind in &seen {
        kind.hash(&mut screen);
    }
    let mut offers = offers.list;
    offers.retain(|offer| {
        offer.weight > 0.0
            && (offer.act != OfferedAction::DragToAnother || offer.elements.len() > 1)
    });
    WindowView {
        screen: Screen(screen.finish()),
        state: State(state.finish()),
        in_view: State(in_view.finish()),
        offers,
    }
}

/// What `node`, of `kind` and below a `parent`, offers.
fn offer(offers: &mut Offers, node: &Node, on: On, parent: Option<Role>, is_leaf: bool, mix: &Mix) {
    let does = |action| node.actions.contains(&action);
    // Of two names for its one click the first is asked for.
    if let Some(press) = node.forms.iter().find(|form| form.command.is_none()) {
        let tries = tries_of(node, (press.action, None));
        let (_, weight) = shares(f64::from(mix.command), tries.len());
        for argument in tries {
            let action = press.action;
            offers.join(on, OfferedAction::Action { action, argument }, weight);
        }
    }
    let is_field = matches!(node.role, Role::TextInput | Role::PasswordInput);
    if is_field {
        offers.add(on, Gesture::Tap, share(mix.tap, 4));
        for text in TEXTS {
            let weight = share(mix.type_text, TEXTS.len());
            offers.add(on, Gesture::Type(text.to_owned()), weight);
        }
        return;
    }
    if is_pressed(node) {
        offers.add(on, Gesture::Tap, f64::from(mix.tap));
        offers.add(on, Gesture::DoubleTap, f64::from(mix.double_tap));
        // One that has a menu shows it on a held press.
        let hold = if does(ActionName::ShowContextMenu) {
            4.0
        } else {
            1.0
        };
        offers.add(on, Gesture::LongPress, f64::from(mix.long_press) * hold);
    } else if is_leaf && node.identifier.is_some() {
        // Named by its author and offering nothing: it may read the pointer itself.
        offers.add(on, Gesture::Tap, share(mix.tap, 10));
    }
    let scrolls = match node.role {
        Role::Slider | Role::ScrollBar | Role::Splitter => &DIRECTIONS[..],
        role if holds_rows(role) => &DIRECTIONS[..2],
        _ => &[],
    };
    for direction in scrolls {
        let weight = share(mix.swipe, scrolls.len());
        offers.add(on, Gesture::Swipe(*direction), weight);
    }
    if parent.is_some_and(holds_rows) {
        offers.add_drag(on, f64::from(mix.drag));
    }
}

/// Whether a press on `node` does something, by what it says of itself.
pub(super) fn is_pressed(node: &Node) -> bool {
    let presses = [
        ActionName::Invoke,
        ActionName::Toggle,
        ActionName::Select,
        ActionName::Expand,
        ActionName::Collapse,
        ActionName::ShowContextMenu,
    ];
    node.actions.iter().any(|action| presses.contains(action))
        || matches!(
            node.role,
            Role::Button
                | Role::CheckBox
                | Role::RadioButton
                | Role::Switch
                | Role::ComboBox
                | Role::Link
                | Role::MenuItem
                | Role::Slider
                | Role::SpinButton
                | Role::Tab
        )
}

/// Whether `role` holds rows, alike but for what they say.
const fn holds_rows(role: Role) -> bool {
    matches!(role, Role::List | Role::Tree | Role::Grid | Role::Table)
}

/// The kind of `node`, a child of `parent`: what its author calls it, or else its role and, for what
/// is pressed, its name. Rows are alike whatever they say, so a row has its role alone, and what is
/// within one is told by its place there: the second button of a row is the second button of the next.
fn kind_of(node: &Node, is_leaf: bool, parent: Option<&mut Above>) -> Kind {
    let is_row = is_row(node.role, parent.as_deref());
    let in_row = parent.as_ref().is_some_and(|parent| parent.in_row);
    let mut hasher = DefaultHasher::new();
    hasher.write_u64(parent.as_ref().map_or(0, |parent| parent.kind));
    node.role.name().hash(&mut hasher);
    let place = parent.map_or(0, |parent| parent.place_of(node.role));
    match &node.identifier {
        Some(identifier) => without_digits(identifier).hash(&mut hasher),
        None if is_row => {}
        // How many texts a row has differs from row to row. One that offers commands is told as a
        // button is, or the commands of two texts of a row would be one move.
        None if in_row && is_leaf && !is_pressed(node) && node.commands.is_empty() => {}
        None if in_row => hasher.write_usize(place),
        None if is_pressed(node) => node.name.as_deref().map(without_digits).hash(&mut hasher),
        None => {}
    }
    hasher.finish()
}

/// Whether what has `role` and stands under `parent` is one of several alike.
fn is_row(role: Role, parent: Option<&Above>) -> bool {
    matches!(role, Role::ListItem | Role::TreeItem | Role::Row)
        || parent.is_some_and(|parent| holds_rows(parent.role))
}

/// All `node` says that its user can tell, its place and the focus aside.
fn said(node: &Node) -> impl std::hash::Hash + '_ {
    (
        (node.role.name(), &node.identifier),
        (&node.name, &node.value, &node.description, &node.commands),
        (node.disabled, node.expanded, node.selected, node.level),
        node.checked,
    )
}

/// `text` with each run of digits as one mark: `row 12` and `row 7` read alike.
pub(super) fn without_digits(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut in_digits = false;
    for character in text.chars() {
        let is_digit = character.is_ascii_digit();
        if !(is_digit && in_digits) {
            plain.push(if is_digit { '#' } else { character });
        }
        in_digits = is_digit;
    }
    plain
}

fn bounds(node: &Node) -> Option<Rect> {
    node.surface_rect
        .or(node.rect)
        .filter(|at| at.width > 0 && at.height > 0)
}

/// Whether two boxes share a point.
fn meet(one: Rect, other: Rect) -> bool {
    let overlap = |a: i32, along: u32, b: i32, other_along: u32| {
        i64::from(a) < i64::from(b) + i64::from(other_along)
            && i64::from(b) < i64::from(a) + i64::from(along)
    };
    overlap(one.x, one.width, other.x, other.width)
        && overlap(one.y, one.height, other.y, other.height)
}

/// Each argument of an operation of `node` with each sample worth trying of it.
fn tries_of(node: &Node, operation: Operation<'_>) -> Vec<SampleArgument> {
    let of = |form: &ArgumentForm| {
        let name = form.name.to_string();
        let given = move |sample| SampleArgument {
            name: name.clone(),
            sample,
        };
        Sample::all_of(form).into_iter().map(given)
    };
    arguments_of(node, operation).iter().flat_map(of).collect()
}

/// What of `weight` an operation gets as it is filled, and each of its `tries`.
fn shares(weight: f64, tries: usize) -> (f64, f64) {
    let each = u32::try_from(tries).unwrap_or(u32::MAX);
    if each == 0 {
        (weight, 0.0)
    } else {
        (weight / 2.0, weight / 2.0 / f64::from(each))
    }
}

/// The part of `weight` each of `among` alike gets.
fn share(weight: u32, among: usize) -> f64 {
    f64::from(weight) / f64::from(u32::try_from(among).unwrap_or(u32::MAX))
}

/// The offers of a screen, those on elements of one kind as one.
#[derive(Default)]
struct Offers {
    list: Vec<Offer>,
    /// Where in the list each stands.
    at: BTreeMap<Move, usize>,
}

impl Offers {
    fn add(&mut self, on: On, gesture: Gesture, weight: f64) {
        self.join(on, OfferedAction::Gesture(gesture), weight);
    }

    /// A key is one move whatever holds the focus.
    fn add_keys(&mut self, chord: &'static str, focus: On, weight: f64) {
        self.join(On { kind: 0, ..focus }, OfferedAction::Press(chord), weight);
    }

    fn add_drag(&mut self, on: On, weight: f64) {
        self.join(on, OfferedAction::DragToAnother, weight);
    }

    fn join(&mut self, on: On, act: OfferedAction, weight: f64) {
        let of = Move {
            on: on.kind,
            action: ElementAction::of(&act),
        };
        let Self { list, at } = self;
        let place = *at.entry(of).or_insert_with(|| {
            list.push(Offer {
                of,
                act,
                elements: Vec::new(),
                weight,
            });
            list.len() - 1
        });
        list[place].elements.push((on.who, on.element));
    }
}

#[cfg(test)]
mod tests {
    use flui_protocol::tree::{ElementId, Node, Preorder, Rect, Tree};
    use flui_protocol::wire::Role;

    use super::{Mix, OfferedAction, WindowView, read};
    use crate::explore::step::Gesture;

    /// A node of `role` in plain view, named `name`.
    fn node(role: Role, name: &str) -> Node {
        // Each gets a handle of its own below.
        let id: ElementId = "e1".parse().expect("a handle");
        let mut node = Node::new(id, role, "");
        node.name = Some(name.to_owned());
        node.rect = Some(Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 20,
        });
        node
    }

    fn window_view(tree: Preorder<Node>) -> WindowView {
        let mut tree = Tree::new(tree, false);
        for (node, slot) in tree.nodes.iter_mut().zip(1..) {
            node.id = format!("e{slot}").parse().expect("a handle");
        }
        read(&tree, &Mix::default(), None)
    }

    /// The moves `window_view` offers by a tap, each with how many elements it may be done on.
    fn taps(window_view: &WindowView) -> Vec<(super::Move, usize)> {
        let taps = window_view
            .offers
            .iter()
            .filter(|offer| offer.act == OfferedAction::Gesture(Gesture::Tap));
        taps.map(|offer| (offer.of, offer.elements.len())).collect()
    }

    /// A list of `tasks`, each a row with a text of its own, a button to edit and one to delete it that
    /// say its name.
    fn list(tasks: &[&str]) -> WindowView {
        let rows = tasks.iter().map(|task| {
            let texts = task
                .split(' ')
                .map(|word| Preorder::leaf(node(Role::Label, word)));
            let buttons = ["Edit", "Delete"]
                .map(|does| Preorder::leaf(node(Role::Button, &format!("{does} {task}"))));
            let row = Preorder::under(node(Role::Group, ""), texts.chain(buttons));
            Preorder::under(node(Role::ListItem, task), [row])
        });
        let list = Preorder::under(node(Role::List, "Tasks"), rows);
        window_view(Preorder::under(node(Role::Window, ""), [list]))
    }

    /// A row a list built beyond the edge of the window is a change of its state and of nothing a person sees;
    /// one that came into view is both.
    #[test]
    fn a_row_built_out_of_view_is_not_in_view() {
        let rows = |at: &[i32]| {
            let rows = at.iter().map(|&y| {
                let mut row = node(Role::ListItem, &format!("row at {y}"));
                row.rect.as_mut().expect("its bounds").y = y;
                Preorder::leaf(row)
            });
            let list = Preorder::under(node(Role::List, "Tasks"), rows);
            window_view(Preorder::under(node(Role::Window, ""), [list]))
        };
        let (one, built, seen) = (rows(&[0]), rows(&[0, 300]), rows(&[0, 10]));
        assert_ne!(one.place(), built.place());
        assert_eq!(one.in_view, built.in_view);
        assert_ne!(one.in_view, seen.in_view);
    }

    /// A list is one screen whatever its rows say and however many there are, and the buttons of a row
    /// are two moves, each on all the rows.
    #[test]
    fn the_rows_of_a_list_are_alike_and_their_buttons_are_not() {
        let few = list(&["buy milk", "call"]);
        let many = list(&["sleep", "write the long letter", "swim"]);
        assert_eq!(few.screen, many.screen);
        assert_ne!(few.state, many.state);
        let (few, many) = (taps(&few), taps(&many));
        assert_eq!(few.iter().map(|(_, on)| *on).collect::<Vec<_>>(), [2, 2]);
        assert_eq!(many.iter().map(|(_, on)| *on).collect::<Vec<_>>(), [3, 3]);
        assert!(
            few.iter()
                .map(|(of, _)| of)
                .eq(many.iter().map(|(of, _)| of))
        );
    }

    /// A command of a row is one move on all of them, as a button is. Off a row it is told by its label.
    #[test]
    fn the_commands_of_the_rows_are_alike() {
        let with = |role: Role, commands: &[&str]| {
            let mut node = node(role, "");
            node.commands = commands.iter().map(|&label| label.to_owned()).collect();
            Preorder::leaf(node)
        };
        let offered = |window_view: WindowView| -> Vec<usize> {
            let offers = window_view.offers.into_iter();
            let commands =
                offers.filter(|offer| matches!(offer.act, OfferedAction::Command { .. }));
            commands.map(|offer| offer.elements.len()).collect()
        };
        let window = || node(Role::Window, "");
        let rows = [["Archive Ann", "Mute Ann"], ["Archive Bo", "Mute Bo"]];
        let rows = rows.map(|commands| with(Role::ListItem, &commands));
        let list = Preorder::under(node(Role::List, ""), rows);
        assert_eq!(
            offered(window_view(Preorder::under(window(), [list]))),
            [2, 2]
        );

        let leaves = |name: &str| {
            let leaves =
                ["Call", "Remove"].map(|what| with(Role::Label, &[&format!("{what} {name}")]));
            Preorder::under(node(Role::ListItem, ""), leaves)
        };
        let list = Preorder::under(node(Role::List, ""), ["Ann", "Bo"].map(leaves));
        assert_eq!(
            offered(window_view(Preorder::under(window(), [list]))),
            [2, 2],
            "what one text of a row offers is not what the next does"
        );

        let groups = ["Undo", "Redo", "Undo"].map(|label| with(Role::Group, &[label]));
        assert_eq!(
            offered(window_view(Preorder::under(window(), groups))),
            [2, 1]
        );

        let twice = with(Role::Group, &["Mute", "Pin", "Mute"]);
        assert_eq!(
            offered(window_view(Preorder::under(window(), [twice]))),
            [1],
            "neither of the two is offered"
        );
    }

    /// The cells of a table's row are its columns, and a branch of a tree is a row like the others.
    #[test]
    fn a_column_is_told_from_the_next_and_a_branch_is_not() {
        let cell = |name: &str| {
            let button = Preorder::leaf(node(Role::Button, name));
            Preorder::under(node(Role::Cell, ""), [button])
        };
        let table = |rows: &[[&str; 2]]| {
            let rows = rows
                .iter()
                .map(|cells| Preorder::under(node(Role::Row, ""), cells.map(cell)));
            window_view(Preorder::under(node(Role::Table, ""), rows))
        };
        let taps = taps(&table(&[["Ann", "Call Ann"], ["Bo", "Call Bo"]]));
        assert_eq!(taps.iter().map(|(_, on)| *on).collect::<Vec<_>>(), [2, 2]);

        let branch = |leaves: &[&str]| {
            let leaves = leaves
                .iter()
                .map(|leaf| Preorder::leaf(node(Role::TreeItem, leaf)));
            let branch = Preorder::under(node(Role::TreeItem, "src"), leaves);
            window_view(Preorder::under(node(Role::Tree, ""), [branch]))
        };
        assert_eq!(branch(&["a.rs"]).screen, branch(&["b.rs", "c.rs"]).screen);
    }

    /// Outside a list a name is what the author calls a button.
    #[test]
    fn a_button_is_told_by_its_name_less_the_numbers() {
        let of = |name: &str| {
            let button = Preorder::leaf(node(Role::Button, name));
            window_view(Preorder::under(node(Role::Window, ""), [button])).screen
        };
        assert_eq!(of("Inbox (3)"), of("Inbox (12)"));
        assert_ne!(of("Save"), of("Quit"));
    }
}
