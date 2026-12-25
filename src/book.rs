//! The book's chapters as doctests.
//!
//! Each chapter of `book/src` is the documentation of one item below, so
//! `cargo test --doc` compiles every `rust` fence in the book against this
//! facade and runs the ones that are not `no_run`. A fence marked `ignore`
//! would escape that check, and a chapter left out of this list would escape
//! it whole: the unit test at the end refuses both.

macro_rules! chapters {
    ($($(#[$cfg:meta])* $name:ident => $path:literal,)*) => {
        $(
            #[cfg(doctest)]
            $(#[$cfg])*
            #[doc = include_str!(concat!("../book/src/", $path))]
            mod $name {}
        )*

        /// Every chapter above, by its path under `book/src`.
        #[cfg(test)]
        const CHAPTERS: &[&str] = &[$($path),*];
    };
}

chapters! {
    introduction => "README.md",
    installation => "getting-started/installation.md",
    contributing => "getting-started/contributing.md",
    first_app => "tutorial/first-app.md",
    // the tutorial checks what each screen shows through `flui::testing`
    #[cfg(feature = "testing")]
    screen_layout => "tutorial/layout.md",
    #[cfg(feature = "testing")]
    adding_state => "tutorial/state.md",
    #[cfg(feature = "testing")]
    handling_input => "tutorial/input.md",
    #[cfg(feature = "testing")]
    lists_and_keys => "tutorial/lists.md",
    #[cfg(feature = "testing")]
    navigation => "tutorial/navigation.md",
    // the theme chapter uses the Material catalog
    #[cfg(all(feature = "testing", feature = "material"))]
    theming => "tutorial/theme.md",
    #[cfg(feature = "testing")]
    tutorial_testing => "tutorial/testing.md",
    #[cfg(feature = "testing")]
    platforms => "tutorial/platforms.md",
    overview => "concepts/overview.md",
    view_element_render => "concepts/view-element-render.md",
    keys => "concepts/keys.md",
    lifecycle => "concepts/lifecycle.md",
    layout => "concepts/layout.md",
    state => "concepts/state.md",
    mapping => "mapping.md",
    catalog => "widgets/catalog.md",
    cookbook => "cookbook/overview.md",
    // the recipes check what they show through `flui::testing`
    #[cfg(feature = "testing")]
    forms => "cookbook/forms.md",
    async_work => "cookbook/async.md",
    #[cfg(all(feature = "testing", feature = "material"))]
    themes => "cookbook/themes.md",
    #[cfg(feature = "testing")]
    animation => "cookbook/animation.md",
    // `flui::testing` exists only with the `testing` feature; CI runs the
    // book's doctests with it (`ci.yml` `doc-test`, `docs.yml`).
    #[cfg(feature = "testing")]
    testing => "cookbook/testing.md",
    architecture => "architecture.md",
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;

    use super::CHAPTERS;

    fn book_source() -> &'static Path {
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/book/src"))
    }

    /// The chapters `SUMMARY.md` links, plus the introduction it names as
    /// `README.md`.
    fn summary_chapters() -> BTreeSet<String> {
        let summary = std::fs::read_to_string(book_source().join("SUMMARY.md"))
            .expect("BUG: book/src/SUMMARY.md is part of the repository");
        summary
            .split("](")
            .skip(1)
            .filter_map(|link| link.split_once(')').map(|(path, _)| path.to_owned()))
            .collect::<BTreeSet<String>>()
    }

    #[test]
    fn every_chapter_of_the_book_is_doctested() {
        let listed = CHAPTERS
            .iter()
            .map(|path| (*path).to_owned())
            .collect::<BTreeSet<String>>();
        assert_eq!(
            summary_chapters(),
            listed,
            "src/book.rs lists exactly the chapters book/src/SUMMARY.md links"
        );
    }

    /// The info string of the fence `line` opens, or an empty one where it closes a sample. A
    /// fence may sit in a block quote or a list item, and open with backticks or tildes.
    fn fence(line: &str) -> Option<&str> {
        let fenced = line.trim_start_matches(|c: char| c.is_whitespace() || c == '>');
        fenced
            .strip_prefix("```")
            .or_else(|| fenced.strip_prefix("~~~"))
    }

    /// A fence's attributes: rustdoc splits them on commas, spaces, braces and quotes.
    fn attributes(info: &str) -> impl Iterator<Item = &str> {
        info.split(|c: char| matches!(c, ',' | '{' | '}' | '"') || c.is_whitespace())
    }

    #[test]
    fn no_rust_sample_in_the_book_is_ignored() {
        let mut ignored = Vec::<String>::new();
        for chapter in CHAPTERS {
            let text = std::fs::read_to_string(book_source().join(chapter)).expect(
                "BUG: every listed chapter exists, as mdBook's create-missing = false checks",
            );
            for (index, line) in text.lines().enumerate() {
                // `ignore-<target>` skips the sample on that target
                if fence(line).is_some_and(|info| {
                    attributes(info)
                        .any(|attribute| attribute == "ignore" || attribute.starts_with("ignore-"))
                }) {
                    ignored.push(format!("{chapter}:{}", index + 1));
                }
            }
        }
        assert!(
            ignored.is_empty(),
            "a book sample compiles as a doctest; mark text that is not Rust `text`: {ignored:?}"
        );
    }

    /// The root README's Rust samples are copies: each names its file on its first line and
    /// stands in it word for word, so the README shows what the workspace compiles.
    #[test]
    fn every_rust_sample_of_the_readme_stands_in_the_file_it_names() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let read = |path: &str| {
            std::fs::read_to_string(root.join(path))
                .unwrap_or_else(|error| panic!("{path}: {error}"))
                .replace("\r\n", "\n")
        };
        let readme = read("README.md");
        let mut lines = readme.lines();
        let mut samples = 0;
        while let Some(line) = lines.next() {
            let Some(info) = fence(line) else { continue };
            let sample = lines
                .by_ref()
                .take_while(|line| fence(line).is_none())
                .collect::<Vec<&str>>();
            if !attributes(info).any(|attribute| matches!(attribute, "rust" | "rs")) {
                continue;
            }
            samples += 1;
            let path = sample
                .first()
                .and_then(|first| first.strip_prefix("// "))
                .unwrap_or_else(|| panic!("the first line names a file: {sample:?}"));
            let body = sample[1..].join("\n");
            assert!(!body.trim().is_empty(), "the sample of {path} shows code");
            assert!(
                read(path).contains(&body),
                "the sample is not in {path}:\n{body}"
            );
        }
        assert!(samples > 0, "the README shows Rust");
    }
}
