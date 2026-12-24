//! `flui upload`: hand a built archive to its store.

use std::path::{Path, PathBuf};
use std::time::Duration;

use console::style;
use serde_json::json;

use crate::app_store::archive::Archive;
use crate::app_store::connect::{Connect, Https, Verdict, Wire};
use crate::app_store::key::ApiKey;
use crate::build::output::default_output_dir;
use crate::config::FluiConfig;
use crate::error::{CliError, CliResult};
use crate::ui;

/// How long the command waits for App Store Connect to read a build. It takes
/// some minutes, and on a bad day an hour; the build stays there either way.
const READING_LIMIT: Duration = Duration::from_hours(1);

/// Upload the iOS archive at `archive`, or the one `flui build ios --ipa` left
/// in the default output directory, to App Store Connect, and unless `no_wait`
/// report what App Store Connect says of it.
///
/// # Errors
///
/// The project names no API key, the archive is not one the store takes, or
/// App Store Connect refuses it.
pub(crate) fn execute(archive: Option<PathBuf>, no_wait: bool) -> CliResult<()> {
    ui::intro(style(" flui upload ios ").on_blue().white())?;
    let project = std::env::current_dir()?;
    let settings = FluiConfig::load()?.app_store.ok_or_else(|| {
        CliError::Missing(
            "flui.toml names no App Store Connect API key: add [app_store] with `key`, `key_id` \
             and `issuer`"
                .to_owned(),
        )
    })?;
    // Everything this host can refuse, before the first request.
    let key = ApiKey::read(&settings, &project)?;
    let archive = match archive {
        Some(path) => path,
        None => built_archive(&default_output_dir(&project, "ios"))?,
    };
    let archive = Archive::read(&archive)?;
    deliver(&mut Connect::new(key, Https::new()), &archive, no_wait)
}

/// The one `.ipa` in `directory`.
fn built_archive(directory: &Path) -> CliResult<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(directory)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.extension().is_some_and(|extension| extension == "ipa"))
        .collect();
    found.sort();
    match found.as_slice() {
        [archive] => Ok(archive.clone()),
        [] => Err(CliError::Missing(format!(
            "no .ipa in {}: build one with `flui build ios --release --ipa`, or name the file",
            directory.display()
        ))),
        several => Err(CliError::Usage(format!(
            "{} holds {} archives; name the one to upload",
            directory.display(),
            several.len()
        ))),
    }
}

fn deliver<W: Wire>(connect: &mut Connect<W>, archive: &Archive, no_wait: bool) -> CliResult<()> {
    let build = format!(
        "{} {} ({})",
        archive.bundle_id, archive.version, archive.build
    );
    ui::emit(
        "upload.start",
        &json!({
            "path": ui::path(&archive.path),
            "bundle_id": archive.bundle_id,
            "version": archive.version,
            "build": archive.build,
            "size_bytes": archive.size,
        }),
    );
    let spinner = ui::spinner();
    spinner.start(format!("Uploading {build}..."));
    let upload = connect.upload(archive, &mut |sent| {
        ui::emit(
            "upload.progress",
            &json!({ "sent_bytes": sent, "size_bytes": archive.size }),
        );
        spinner.start(format!(
            "Uploading {build}: {}%",
            sent * 100 / archive.size.max(1)
        ));
    })?;
    spinner.stop(format!("{} {build} uploaded", style("✓").green()));

    let verdict = if no_wait {
        Verdict::StillReading
    } else {
        let spinner = ui::spinner();
        spinner.start("App Store Connect is reading the build...");
        let verdict = connect.verdict(&upload, READING_LIMIT)?;
        spinner.stop("App Store Connect answered");
        verdict
    };
    let (state, remarks, closing) = match verdict {
        Verdict::Taken { remarks } => (
            "complete",
            remarks,
            "The build is in App Store Connect, ready for TestFlight",
        ),
        Verdict::StillReading => (
            "processing",
            Vec::new(),
            "App Store Connect is still reading the build; it writes to the account when it is done",
        ),
    };
    for remark in &remarks {
        ui::warning(remark)?;
    }
    ui::emit(
        "upload.done",
        &json!({ "ok": true, "id": upload, "state": state, "warnings": remarks }),
    );
    ui::outro(closing)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{READING_LIMIT, built_archive, deliver};
    use crate::app_store::testing::{Reply, announced, connect, cut, found, notes, script};

    /// Without a name the archive is the one the last build left; none, or a
    /// choice between two, is the caller's to settle.
    #[test]
    fn the_archive_built_last_is_found_when_it_is_the_only_one() {
        let dir = tempfile::tempdir().expect("temp dir");
        assert!(built_archive(&dir.path().join("missing")).is_err());
        std::fs::create_dir(dir.path().join("Notes.app")).expect("a bundle");
        assert!(built_archive(dir.path()).is_err());
        let archive = dir.path().join("Notes.ipa");
        std::fs::write(&archive, b"").expect("an archive");
        assert_eq!(built_archive(dir.path()).expect("the one"), archive);
        std::fs::write(dir.path().join("Old.ipa"), b"").expect("another");
        assert!(built_archive(dir.path()).is_err());
    }

    /// The command ends with what App Store Connect says of the build: at once
    /// where nobody waits for it, after the whole patience where it says
    /// nothing, and as a failure where it does not take the build.
    #[test]
    fn a_delivery_ends_with_the_word_of_the_store() {
        let dir = tempfile::tempdir().expect("temp dir");
        let archive = notes(dir.path());
        let uploaded = || {
            let ok = || Reply::Told(200, json!({}));
            let ended = Reply::Told(200, json!({ "data": { "id": "file-9" } }));
            [
                found(),
                announced(),
                cut(archive.size, 100),
                ok(),
                ok(),
                ended,
            ]
        };
        let state = |state: &str| {
            Reply::Told(
                200,
                json!({ "data": { "id": "build-7", "attributes": { "state": {
                    "state": state,
                    "errors": [{ "code": "90022", "description": "Missing required icon file" }],
                }}}}),
            )
        };

        let mut store = script(uploaded());
        deliver(&mut connect(dir.path(), &mut store), &archive, true).expect("uploaded");
        assert_eq!(store.asked.len(), 6, "nobody asks for the verdict");

        let mut store = script(uploaded().into_iter().chain([state("COMPLETE")]));
        deliver(&mut connect(dir.path(), &mut store), &archive, false).expect("taken");
        assert_eq!(store.asked.len(), 7);

        let mut store = script(uploaded().into_iter().chain([state("FAILED")]));
        let refused = deliver(&mut connect(dir.path(), &mut store), &archive, false)
            .expect_err("refused")
            .to_string();
        assert!(refused.contains("Missing required icon file"), "{refused}");

        // More answers than the patience asks for.
        let mut store = script(
            uploaded()
                .into_iter()
                .chain((0..100).map(|_| state("PROCESSING"))),
        );
        deliver(&mut connect(dir.path(), &mut store), &archive, false).expect("still reading");
        let waited: u64 = store.waited.iter().sum();
        let limit = READING_LIMIT.as_secs();
        assert!((limit..limit + 60).contains(&waited), "{waited} s");
    }
}
