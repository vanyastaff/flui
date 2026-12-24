//! The inspector as a program: `flui inspect` builds and starts it.
//!
//! `flui-inspector [--session FILE]` looks into the app of the session FILE, `-` for the one on
//! standard input, or else into the app `flui run --agent` started in the project around the
//! working directory. The file is read anew for each connection, so the next run of the app is
//! looked into as it comes.

use std::io;
use std::path::PathBuf;
use std::process::ExitCode;

use flui::app::{AppConfig, decode_window_icon};
use flui::prelude::Application;
use flui_driver::session::Credentials;
use flui_inspector::{Inspector, Subject};

/// Where the app to look into is named.
#[derive(Debug, Clone)]
enum Session {
    /// In this file, or in the one a client finds by itself.
    File(Option<PathBuf>),
    /// Here: what standard input held.
    Told(Credentials),
}

fn main() -> ExitCode {
    let session = match session(std::env::args_os().skip(1)) {
        Ok(session) => session,
        Err(why) => {
            eprintln!("flui-inspector: {why}");
            return ExitCode::from(2);
        }
    };
    let inspector = Inspector::new(move || {
        let app = match &session {
            Session::File(file) => Credentials::find(file.as_deref())?,
            Session::Told(app) => app.clone(),
        };
        let looked_into = Subject::connect(&app.endpoint, &app.token)?;
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(looked_into)
    });
    match run(inspector) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("flui-inspector: {why}");
            ExitCode::FAILURE
        }
    }
}

/// Shows `inspector` in a window until that is closed.
fn run(inspector: Inspector) -> Result<(), Box<dyn std::error::Error>> {
    let icon = decode_window_icon(include_bytes!("../../../assets/brand/flui.ico"))?;
    let config = AppConfig::new()
        .title("FLUI Inspector")
        .size(1280, 800)
        .icon(icon);
    Application::new().config(config).run(inspector)?;
    Ok(())
}

/// The session the arguments `args` name.
fn session(
    mut args: impl Iterator<Item = std::ffi::OsString>,
) -> Result<Session, Box<dyn std::error::Error>> {
    const USAGE: &str = "usage: flui-inspector [--session FILE]";
    let Some(flag) = args.next() else {
        return Ok(Session::File(None));
    };
    let (Some(file), None) = (args.next().filter(|_| flag == "--session"), args.next()) else {
        return Err(USAGE.into());
    };
    if file == "-" {
        return Ok(Session::Told(serde_json::from_reader(io::stdin().lock())?));
    }
    Ok(Session::File(Some(file.into())))
}
