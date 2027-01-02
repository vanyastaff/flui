//! Every `[kani: <harness>]` citation in `flui-foundation/src` names a real `#[kani::proof]`
//! function in a `proofs.rs` module, so a renamed or deleted proof breaks the test suite at once.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

fn rs_files_under(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir).expect("source directory is readable");
    for entry in entries {
        let path = entry.expect("directory entry is readable").path();
        if path.is_dir() {
            rs_files_under(&path, out);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

fn collect_kani_proofs_and_citations(
    src_root: &Path,
) -> (BTreeSet<String>, Vec<(PathBuf, String)>) {
    let mut files = Vec::new();
    rs_files_under(src_root, &mut files);
    files.sort();

    let mut proofs = BTreeSet::new();
    let mut citations = Vec::new();

    for path in files {
        let text = fs::read_to_string(&path).expect("Rust source file is UTF-8");
        let lines: Vec<&str> = text.lines().collect();

        let mut saw_kani_proof = false;
        for line in &lines {
            let trimmed = line.trim();
            if trimmed == "#[kani::proof]" {
                saw_kani_proof = true;
                continue;
            }
            if saw_kani_proof {
                if trimmed.starts_with("#[") || trimmed.starts_with("//") || trimmed.is_empty() {
                    continue;
                }
                if let Some(rest) = trimmed.strip_prefix("fn ")
                    && let Some(name) = rest.split('(').next()
                {
                    proofs.insert(name.trim().to_owned());
                }
                saw_kani_proof = false;
            }
        }

        for line in &lines {
            let mut cursor = *line;
            while let Some(pos) = cursor.find("[kani:") {
                let is_attr = pos > 0 && cursor.as_bytes()[pos - 1] == b'#';
                let after = &cursor[pos + "[kani:".len()..];
                if is_attr || after.starts_with(':') {
                    cursor = after;
                    continue;
                }
                let end = after
                    .find(']')
                    .unwrap_or_else(|| panic!("unclosed `[kani:` tag in {}", path.display()));
                let name = after[..end].trim();
                if !name.is_empty() && !name.starts_with('<') {
                    citations.push((path.clone(), name.to_owned()));
                }
                cursor = &after[end + 1..];
            }
        }
    }

    (proofs, citations)
}

#[test]
fn every_kani_safety_citation_names_an_existing_kani_proof() {
    let src_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let (proofs, citations) = collect_kani_proofs_and_citations(&src_root);

    assert!(
        proofs.len() >= 8,
        "expected at least 8 #[kani::proof] harnesses in flui-foundation, found {proofs:?}"
    );
    assert!(
        !citations.is_empty(),
        "expected `[kani: ...]` citations in SAFETY/contract comments"
    );

    for (file, cited) in &citations {
        let path = file.display();
        assert!(
            proofs.contains(cited),
            "{path} cites `[kani: {cited}]`, which matches no `#[kani::proof]` in {proofs:?}"
        );
    }
}
