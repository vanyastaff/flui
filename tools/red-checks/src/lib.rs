//! A test that says which break of the code it notices, and a run that proves it.
//!
//! The comment of a test names the break as a small diff, its first line the file, from the root
//! of the test's package, or after a `/` from the root of the checkout:
//!
//! ````text
//! /// Red-check: charge only the pixels.
//! /// ```diff
//! /// src/image_cache/kept.rs
//! /// -        pixels + held
//! /// +        pixels
//! /// ```
//! #[test]
//! fn an_image_in_memory_is_charged_its_encoded_bytes() {
//! ````
//!
//! A line with neither sign stands in both texts. Indentation does not count, so a reformatted
//! line is still found; the text before the break stands exactly once in its file, or the comment
//! says what the code no longer does. This is all a pull request checks
//! (`tests/every_break.rs`): it reads the sources and builds nothing.
//!
//! The binary applies each break in a worktree of its own and runs the test, which must fail.

mod earlier;
mod part;
mod scan;
mod sources;
mod switch;
mod together;
mod tree;
mod verdict;

pub use earlier::Earlier;
pub use part::Part;
pub use scan::{Break, Site, in_words};
pub use sources::Sources;
pub use switch::SwitchedFile;
pub use tree::{PassingTests, Tree};
pub use verdict::{Tally, Verdict};
