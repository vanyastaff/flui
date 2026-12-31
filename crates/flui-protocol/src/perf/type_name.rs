//! The name of a type as a reader has room for it.

/// The type `name` without the modules of the types in it: `Row<Text>` of `app::Row<flui::Text>`,
/// and `Row` of one declared in a function (`app::list::{{closure}}::Row`).
///
/// It does not cut the name, so what cuts it does so afterwards: the modules alone can be longer than
/// the room there is.
#[must_use]
pub fn short_type_name(name: &str) -> String {
    let mut said = String::with_capacity(name.len());
    // Where the path that is written began, and where those began whose brackets are open.
    let mut path = 0;
    let mut around = Vec::new();
    let mut rest = name.chars().peekable();
    while let Some(c) = rest.next() {
        if c == ':' && rest.next_if_eq(&':').is_some() {
            said.truncate(path);
            continue;
        }
        let is_arrow = c == '>' && said.ends_with('-');
        said.push(c);
        match c {
            '<' | '(' | '[' => {
                around.push(path);
                path = said.len();
            }
            // `<T as Trait>::Row` is a path as well: its brackets are of its first part.
            '>' | ')' | ']' if !is_arrow => path = around.pop().unwrap_or(said.len()),
            // The braces and the sharp of `{{closure}}` and `{closure#0}`.
            '_' | '{' | '}' | '#' => {}
            _ if c.is_alphanumeric() => {}
            _ => path = said.len(),
        }
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_type_is_named_without_its_modules() {
        let table = [
            ("Row", "Row"),
            ("app::list::Row", "Row"),
            (
                "app::Pad<flui::text::Text, (a::B, c::D)>",
                "Pad<Text, (B, D)>",
            ),
            ("&dyn app::Paint", "&dyn Paint"),
            ("app::f::{{closure}}::Row", "Row"),
            ("app::f::{closure#0}::Row<a::B>", "Row<B>"),
            ("app::Builder<app::f::{{closure}}>", "Builder<{{closure}}>"),
            ("<app::Pad<a::B> as app::View>::build::Row", "Row"),
            ("app::Of<fn(a::B) -> c::D, e::F>", "Of<fn(B) -> D, F>"),
            ("[a::B; 3]", "[B; 3]"),
            ("a>::b)::C", "a>b)C"),
        ];
        for (name, short) in table {
            assert_eq!(short_type_name(name), short);
        }
    }
}
