//! Guards every workspace library whose manifest sets `[lib] test = false`:
//! Cargo silently skips unit tests inside `src/` for such a crate, so any
//! `#[cfg(test)]` or `#[test]` attribute under its `src/` is a test that never
//! runs.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::harness::repo_root;

#[derive(Deserialize)]
struct WorkspaceManifest {
    workspace: WorkspaceSection,
}

#[derive(Deserialize)]
struct WorkspaceSection {
    members: Vec<String>,
}

#[derive(Deserialize)]
struct CrateManifest {
    lib: Option<LibSection>,
}

#[derive(Deserialize)]
struct LibSection {
    test: Option<bool>,
}

fn lib_has_test_disabled(manifest_path: &Path) -> bool {
    let text = std::fs::read_to_string(manifest_path)
        .unwrap_or_else(|error| panic!("reading {}: {error}", manifest_path.display()));
    let manifest: CrateManifest = toml::from_str(&text)
        .unwrap_or_else(|error| panic!("parsing {}: {error}", manifest_path.display()));
    manifest.lib.and_then(|lib| lib.test) == Some(false)
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries {
        let entry = entry.unwrap_or_else(|error| panic!("reading {}: {error}", dir.display()));
        let path = entry.path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

fn find_disabled_unit_tests(crate_dir: &Path) -> Vec<String> {
    let manifest = crate_dir.join("Cargo.toml");
    if !lib_has_test_disabled(&manifest) {
        return Vec::new();
    }
    let src_dir = crate_dir.join("src");
    let mut files = Vec::new();
    collect_rs_files(&src_dir, &mut files);
    files.sort();

    let mut violations = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file)
            .unwrap_or_else(|error| panic!("reading {}: {error}", file.display()));
        for (index, line) in text.lines().enumerate() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("//") {
                continue;
            }
            if trimmed.contains("#[cfg(test)]") || trimmed.contains("#[test]") {
                violations.push(format!("{}:{}: {trimmed}", file.display(), index + 1));
            }
        }
    }
    violations
}

#[test]
fn lib_test_false_workspace_crates_have_no_unit_tests_in_src() {
    let root = repo_root();
    let root_manifest = root.join("Cargo.toml");
    let text = std::fs::read_to_string(&root_manifest)
        .unwrap_or_else(|error| panic!("reading {}: {error}", root_manifest.display()));
    let workspace: WorkspaceManifest = toml::from_str(&text)
        .unwrap_or_else(|error| panic!("parsing {}: {error}", root_manifest.display()));

    let mut violations = find_disabled_unit_tests(&root);
    for member in workspace.workspace.members {
        violations.extend(find_disabled_unit_tests(&root.join(member)));
    }
    assert!(
        violations.is_empty(),
        "crates with `[lib] test = false` silently skip tests in `src/`:\n{}",
        violations.join("\n")
    );
}

#[test]
fn lib_test_false_guard_catches_cfg_test_and_test_in_src() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"sample\"\nversion = \"0.1.0\"\n\n[lib]\ntest = false\n",
    )
    .expect("write manifest");
    std::fs::create_dir_all(dir.path().join("src")).expect("mkdir src");
    std::fs::write(
        dir.path().join("src/lib.rs"),
        "// #[cfg(test)] in a comment is ignored\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn skipped() {}\n}\n",
    )
    .expect("write src/lib.rs");

    let violations = find_disabled_unit_tests(dir.path());
    assert_eq!(
        violations.len(),
        2,
        "expected #[cfg(test)] and #[test]: {violations:?}"
    );
    assert!(violations[0].contains("#[cfg(test)]"), "{violations:?}");
    assert!(violations[1].contains("#[test]"), "{violations:?}");
}
