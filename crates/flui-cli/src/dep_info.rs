//! A build's dependency information (`.d`): the files it read, which decide whether a later edit
//! of one is a change the build answers for.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::watch::canonical_or_given;

/// The files a build read, canonical, from its dependency information `dep_info`, a relative name
/// taken in `base`, the directory the compiler ran in: cargo writes the names whole beside the file
/// it copies to the profile's directory (`<artifact>.d`), and rustc writes them as cargo named
/// them beside its own. Empty when there is none.
pub(crate) fn read_by_build(dep_info: &Path, base: &Path) -> BTreeSet<PathBuf> {
    std::fs::read_to_string(dep_info).map_or_else(
        |_| BTreeSet::new(),
        |dep_info| {
            paths(&dep_info)
                .map(|path| canonical_or_given(&base.join(path)))
                .collect()
        },
    )
}

/// The files a cargo dependency-information file (`<artifact>.d`) names:
/// each line is `target: file file …`, with a space in a name written `\ `.
/// Cargo escapes nothing else, so a Windows path keeps its backslashes.
pub(crate) fn paths(dep_info: &str) -> impl Iterator<Item = PathBuf> + '_ {
    dep_info.lines().flat_map(|line| {
        let files = line.split_once(": ").map_or("", |(_, files)| files);
        let mut names = Vec::new();
        let mut name = String::new();
        let mut chars = files.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\\' if chars.peek() == Some(&' ') => {
                    name.push(' ');
                    chars.next();
                }
                ' ' => {
                    if !name.is_empty() {
                        names.push(PathBuf::from(std::mem::take(&mut name)));
                    }
                }
                c => name.push(c),
            }
        }
        if !name.is_empty() {
            names.push(PathBuf::from(name));
        }
        names
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::paths;

    /// Cargo's dependency information names each file once per line, with a
    /// space in a name escaped and a Windows path's backslashes kept.
    #[test]
    fn dep_info_names_each_file_the_build_read() {
        let info = "/t/libapp.so: /src/lib.rs /src/my\\ assets/a.txt\n\n/src/lib.rs:\n\
                    C:\\t\\app.dll: C:\\src\\lib.rs\n\n# env-dep:CARGO=/bin/cargo\n";
        let read: Vec<PathBuf> = paths(info).collect();
        let named = ["/src/lib.rs", "/src/my assets/a.txt", "C:\\src\\lib.rs"];
        assert_eq!(read, named.map(PathBuf::from));
    }
}
