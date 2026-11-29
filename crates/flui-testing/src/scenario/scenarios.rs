//! [`scenarios!`](crate::scenarios): the list of a crate's scenarios for every target.

/// List scenarios once, with the root they mount and the window they fix (ADR-0400 §1): a
/// headless `#[test]` of each, and a generic `each` that visits them over any connection.
///
/// ```text
/// scenarios! {
///     root: <path to a function returning a view>,
///     window: <expression of a WindowSpec>,
///     [ $( #[attribute]* <scenario> ),+ ]
/// }
/// ```
///
/// A scenario is a function over the connection, `fn name<C: Connection>(t: &mut Tester<C>)`,
/// in the module that invokes the macro. For each one the macro writes
/// `headless::name`, a `#[test]` that mounts `root()` in `TestWindow::new(window)` with its
/// agent (`Tester::mount_in`, the in-process `Headless` connection), runs the scenario and ends
/// the tester with `finish`. So a scenario that fails is reported under its own name, and the
/// attributes written before it (`#[ignore = "…"]`, `#[should_panic(expected = "…")]`) are that
/// test's alone: `each` visits every scenario listed, so a target that runs it holds its own
/// exceptions. It also writes
/// `pub fn each<C: Connection>(visit: impl FnMut(&'static str, fn(&mut Tester<C>)))`, which
/// calls `visit` with each scenario's name and its instance for `C`, in the order listed: a
/// target with another connection runs the same list.
///
/// `root:` names a function, not a view: the macro calls it once in each test, so every test
/// mounts a tree of its own, and the list reads as what it is, the function that builds the
/// application. `window:` is evaluated once in each test too.
///
/// The macro is written at a module's top level, once per module, since it defines the module
/// `headless` and the function `each` there. The root and the scenarios are named in that module;
/// the testing kit is named only through `$crate`, so the macro expands with only
/// `flui::testing::scenarios` (or `flui_testing::scenarios`) in scope.
///
/// ```
/// use flui_testing::scenario::matcher::exists;
/// use flui_testing::scenario::{Connection, Tester, WindowSpec, find};
/// use flui_widgets::{Center, Text};
///
/// fn greeting() -> Center {
///     Center::new().child(Text::new("Hello"))
/// }
///
/// fn greets<C: Connection>(t: &mut Tester<C>) {
///     t.expect(&find::text("Hello"), exists());
/// }
///
/// flui_testing::scenarios! { root: greeting, window: WindowSpec::phone(), [greets] }
///
/// let mut names = Vec::new();
/// each::<flui_testing::scenario::Headless>(|name, _scenario| names.push(name));
/// assert_eq!(names, ["greets"]);
/// ```
#[macro_export]
macro_rules! scenarios {
    {
        root: $root:path,
        window: $window:expr,
        [ $( $(#[$attribute:meta])* $scenario:ident ),+ $(,)? ] $(,)?
    } => {
        /// The headless `#[test]` of each scenario `scenarios!` lists, named after it.
        #[cfg(test)]
        mod headless {
            use super::*;

            $(
                #[test]
                $(#[$attribute])*
                pub(super) fn $scenario() {
                    let mut tester = $crate::scenario::Tester::mount_in(
                        $root(),
                        $crate::scenario::TestWindow::new($window),
                    );
                    super::$scenario(&mut tester);
                    tester.finish();
                }
            )+
        }

        /// Visit each scenario `scenarios!` lists, by its name and its instance over `C`, in
        /// the order listed.
        #[allow(
            dead_code,
            reason = "a crate whose only target is headless lists its scenarios and calls no `each`"
        )]
        pub fn each<C: $crate::scenario::Connection>(
            mut visit: impl FnMut(&'static str, fn(&mut $crate::scenario::Tester<C>)),
        ) {
            $( visit(::core::stringify!($scenario), $scenario::<C>); )+
        }
    };
}
