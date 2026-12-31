//! The parser against the working group's suite (ADR-0550 Confirmation):
//! every `src` of the vendored files parses, or is refused as the case or
//! FLUI's list of cases outside the profile states.

use std::path::{Path, PathBuf};

use super::{profile, syntax};

/// The files of the suite the profile reads.
const FILES: [&str; 7] = [
    "syntax.json",
    "syntax-errors.json",
    "data-model-errors.json",
    "pattern-selection.json",
    "functions/integer.json",
    "functions/string.json",
    "bidi.json",
];

/// The error types this parser decides: the syntax error and the data model
/// errors. A case that states another (a formatting error) is held to the
/// list like a case that states none.
const DECIDED: [&str; 7] = [
    "syntax-error",
    "variant-key-mismatch",
    "missing-fallback-variant",
    "missing-selector-annotation",
    "duplicate-declaration",
    "duplicate-option-name",
    "duplicate-variant",
];

fn suite() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/message-format-wg")
}

/// Each case: its file, its source, and the error type it states.
pub(super) fn cases() -> Vec<(&'static str, String, Option<String>)> {
    let mut cases = Vec::new();
    for file in FILES {
        let text =
            std::fs::read_to_string(suite().join(file)).expect("a vendored file of the suite");
        let json: serde_json::Value = serde_json::from_str(&text).expect("the suite is JSON");
        let default = json["defaultTestProperties"]["expErrors"][0]["type"]
            .as_str()
            .map(str::to_owned);
        for test in json["tests"].as_array().expect("a list of tests") {
            let source = test["src"]
                .as_str()
                .expect("a case has a source")
                .to_owned();
            let error = test["expErrors"][0]["type"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| default.clone());
            cases.push((file, source, error));
        }
    }
    cases
}

/// What the macro says of a source: `Ok` within the profile, or the
/// refusal's text, with the data model's error type where it is one.
pub(super) fn verdict(source: &str) -> Result<(), (Option<&'static str>, String)> {
    let parsed = syntax::parse(source).map_err(|refusal| {
        let kind = match &refusal {
            syntax::Refusal::Syntax { .. } => "syntax-error",
            syntax::Refusal::DataModel { kind, .. } => kind,
        };
        (Some(kind), refusal.to_string())
    })?;
    profile::compile(&parsed)
        .map(|_| ())
        .map_err(|reason| (None, reason))
}

/// The list of cases outside the profile: the file, the source as JSON, and
/// a word the refusal names.
fn listed() -> Vec<(String, String, String)> {
    let text = std::fs::read_to_string(suite().join("outside-the-profile.txt"))
        .expect("the vendored list");
    text.lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let mut parts = line.splitn(3, '\t');
            let file = parts.next().unwrap_or_default().to_owned();
            let source: String =
                serde_json::from_str(parts.next().unwrap_or_default()).expect("a JSON string");
            let construct = parts.next().unwrap_or_default().to_owned();
            (file, source, construct)
        })
        .collect()
}

#[test]
fn the_working_groups_sources_parse_or_are_refused_as_stated() {
    let listed = listed();
    let mut failures = Vec::new();
    for (file, source, error) in cases() {
        let verdict = verdict(&source);
        let entry = listed.iter().find(|(listed_file, listed_source, _)| {
            listed_file == file && *listed_source == source
        });
        // A case whose stated error needs keys compared after normalization
        // is outside the profile, whose keys are ASCII: it is on the list.
        if let Some(error) = error.as_deref().filter(|error| DECIDED.contains(error))
            && entry.is_none()
        {
            match &verdict {
                Err((Some(kind), _)) if *kind == error => {}
                other => failures.push(format!("{file} {source:?}: states {error}, got {other:?}")),
            }
            continue;
        }
        match (entry, &verdict) {
            (None, Ok(())) => {}
            (Some((_, _, construct)), Err((None, reason)))
                if reason.contains(construct.as_str()) => {}
            (entry, verdict) => failures.push(format!(
                "{file} {source:?}: listed {:?}, got {verdict:?}",
                entry.map(|(_, _, construct)| construct)
            )),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
