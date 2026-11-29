//! `flui::testing::scenarios!` through the facade alone: no path of `flui-testing` is in scope,
//! and the macro's own paths reach the tester, the window and the connection.

use flui::prelude::*;
use flui::testing::scenario::matcher::exists;
use flui::testing::scenario::{Connection, Headless, Tester, WindowSpec, find};

/// The root both scenarios mount.
fn greeting() -> Center {
    Center::new().child(Column::new((Text::new("Hello"), Text::new("World"))))
}

fn greets<C: Connection>(t: &mut Tester<C>) {
    t.expect(&find::text("Hello"), exists());
}

fn names_the_world<C: Connection>(t: &mut Tester<C>) {
    t.expect(&find::text("World"), exists());
}

flui::testing::scenarios! { root: greeting, window: WindowSpec::phone(), [greets, names_the_world] }

/// `each` lists both scenarios, in the order the list names them.
#[test]
fn each_lists_the_scenarios_in_order() {
    let mut names = Vec::new();
    each::<Headless>(|name, _scenario| names.push(name));
    assert_eq!(names, ["greets", "names_the_world"]);
}
