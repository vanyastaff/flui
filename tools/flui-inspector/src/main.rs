//! The inspector as a program: `flui inspect` builds and starts it.
//!
//! `flui-inspector [--session FILE]` looks into the app of the session FILE, `-` for the one on
//! standard input, or else into the app `flui run --agent` started in the project around the
//! working directory. The file is read anew for each connection, so the next run of the app is
//! looked into as it comes.
//!
//! `flui-inspector --trace DIR` plays the trace in the directory DIR.
//!
//! `flui-inspector --profile FILE` shows the time line that was saved to FILE.

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::process::ExitCode;

use flui::app::{AppConfig, decode_window_icon};
use flui::prelude::{Application, View};
use flui::services::system::SystemPlugin;
use flui_driver::session::Credentials;
use flui_inspector::{Inspector, Player, Recording, SavedTimeLine, Subject};

const USAGE: &str = "usage: flui-inspector [--session FILE | --trace DIR | --profile FILE]";

/// What to look into.
#[derive(Debug, Clone)]
enum ShownSubject {
    /// The app this file names, or the one a client finds by itself.
    File(Option<PathBuf>),
    /// The app that standard input named.
    Told(Credentials),
    /// The trace in this directory.
    Trace(PathBuf),
    /// The time line in this file.
    Profile(PathBuf),
}

type Error = Box<dyn std::error::Error + Send + Sync>;

fn main() -> ExitCode {
    let shown_subject = match shown_subject(std::env::args_os().skip(1)) {
        Ok(shown_subject) => shown_subject,
        Err(why) => {
            eprintln!("flui-inspector: {why}");
            return ExitCode::from(2);
        }
    };
    match show(shown_subject) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("flui-inspector: {why}");
            ExitCode::FAILURE
        }
    }
}

/// Shows `shown_subject` in a window until that is closed.
fn show(shown_subject: ShownSubject) -> Result<(), Error> {
    let find: Box<dyn Fn() -> Result<Credentials, Error> + Send + Sync> = match shown_subject {
        ShownSubject::Trace(dir) => {
            let recording = Recording::open(&dir)?;
            let title = format!("{} - FLUI Inspector", recording.name());
            return run(&title, Player::new(recording));
        }
        ShownSubject::Profile(file) => {
            let name = file.file_name().unwrap_or(file.as_os_str());
            let title = format!("{} - FLUI Inspector", name.display());
            return run(&title, SavedTimeLine::open(&file)?);
        }
        ShownSubject::File(file) => Box::new(move || Ok(Credentials::find(file.as_deref())?)),
        ShownSubject::Told(app) => Box::new(move || Ok(app.clone())),
    };
    let inspector = Inspector::new(move || {
        let app = find()?;
        Ok::<_, Error>(Subject::connect(&app.endpoint, &app.token)?)
    });
    run("FLUI Inspector", inspector)
}

/// Shows `view` in a window called `title` until that is closed.
fn run(title: &str, view: impl View + Clone + 'static) -> Result<(), Error> {
    let icon = decode_window_icon(include_bytes!("../../../assets/brand/flui.ico"))?;
    let config = AppConfig::new().title(title).size(1280, 800).icon(icon);
    Application::new()
        .config(config)
        .plugin(SystemPlugin::new())
        .run(view)?;
    Ok(())
}

/// What the arguments `args` name.
fn shown_subject(mut args: impl Iterator<Item = OsString>) -> Result<ShownSubject, Error> {
    let Some(flag) = args.next() else {
        return Ok(ShownSubject::File(None));
    };
    let (Some(named), None) = (args.next(), args.next()) else {
        return Err(USAGE.into());
    };
    match flag.to_str() {
        Some("--session") if named == "-" => Ok(ShownSubject::Told(serde_json::from_reader(
            io::stdin().lock(),
        )?)),
        Some("--session") => Ok(ShownSubject::File(Some(named.into()))),
        Some("--trace") => Ok(ShownSubject::Trace(named.into())),
        Some("--profile") => Ok(ShownSubject::Profile(named.into())),
        _ => Err(USAGE.into()),
    }
}
