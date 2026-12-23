//! `flui record`: write a running app's input recording to a file.
//!
//! See [`crate::agent::record`]. The command connects as an observer, so it records beside a
//! `flui mcp` that drives the app. The recording goes to the named file, or to stdout for `-`;
//! what the command says goes to stderr either way. With `--native <dir>` the recording holds
//! the native layer too, and each backend stream goes to `<dir>/<n>.jsonl` beside
//! `<dir>/index.json` ([`flui_driver::trace::native`]).

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

use flui_protocol::native_recording::{MAX_LINE_BYTES, MAX_RECORDING_BYTES, MAX_ROWS};
use flui_protocol::session::ClientRole;
use flui_protocol::{record::RecordLayer, record::RecordParams, tree::WindowId};

use crate::agent::Credentials;
use crate::agent::client::{Connection, Failure};
use crate::agent::record::{Ending, RecordFailure, Recorded, record};
use crate::error::{CliError, CliResult};
use crate::ui;
use flui_driver::trace::native::{FullBound, NativeFiles, WrittenStream};

/// How long the command waits for the app to accept it: it may still be building.
const CONNECT_WAIT: Duration = Duration::from_secs(10);

/// What `flui record` was asked for.
#[derive(Debug)]
pub(crate) struct RecordArgs {
    /// Where the recording goes; `-` is stdout.
    pub(crate) output: PathBuf,
    /// The window whose runtime is recorded, as the protocol spells it (`w3`).
    pub(crate) window: Option<String>,
    /// Keep the text the rows carry.
    pub(crate) keep_text: bool,
    /// Where the native streams go, when the recording holds the native layer.
    pub(crate) native: Option<PathBuf>,
    /// The session file to connect with.
    pub(crate) session: Option<PathBuf>,
}

/// Records until Ctrl-C, or until the app ends the recording.
pub(crate) fn execute(args: RecordArgs) -> CliResult<()> {
    let window = args
        .window
        .as_deref()
        .map(|window| {
            window.parse::<WindowId>().map_err(|_| {
                CliError::Usage(format!(
                    "`{window}` is not a window handle; `flui mcp`'s flui_windows names them (`w3`)"
                ))
            })
        })
        .transpose()?;
    let mut params = RecordParams::input(window).keep_text(args.keep_text);
    if args.native.is_some() {
        params.layers.push(RecordLayer::Native);
    }
    let credentials = Credentials::find(args.session.as_deref()).map_err(CliError::Missing)?;
    let mut connection = Connection::connect(&credentials, ClientRole::Observer, CONNECT_WAIT)
        .map_err(|why| {
            CliError::Missing(format!(
                "{why}. Is the app running? Start it with `flui run --agent`."
            ))
        })?;

    let to_stdout = args.output == Path::new("-");
    // Nothing is written until the app has started the recording: one it refuses leaves an
    // earlier recording of the name as it was.
    let mut out: Box<dyn Write> = if to_stdout {
        Box::new(io::stdout().lock())
    } else {
        Box::new(OnFirstWrite {
            path: args.output.clone(),
            file: None,
        })
    };
    let shown = if to_stdout {
        "stdout".to_owned()
    } else {
        args.output.display().to_string()
    };

    let mut native = args.native.map(NativeFiles::new);

    let interrupted = super::run::install_interrupt_flag();
    interrupted.store(false, Ordering::SeqCst);
    ui::step(format!("Recording to {shown}; Ctrl-C stops"))?;
    let outcome = record(&mut connection, &params, &mut out, native.as_mut(), || {
        interrupted.load(Ordering::SeqCst)
    });
    drop(out);
    // What arrived of the native streams is written whichever way the recording ended, once
    // something of it was kept.
    if let Some(native) = native
        && !matches!(
            outcome,
            Err(RecordFailure::Start(_) | RecordFailure::Create(_))
        )
    {
        let dir = native.dir().display().to_string();
        match native.finish() {
            Ok(streams) => report_native(&dir, &streams)?,
            Err(error) if outcome.is_ok() => {
                return Err(CliError::context(
                    error,
                    "could not write the native streams",
                ));
            }
            // How the recording itself ended is the first failure, and the one to answer.
            Err(error) => ui::warning(format!("could not write the native streams: {error}"))?,
        }
    }
    match outcome {
        Ok(Recorded { summary, ending }) => {
            ui::emit(
                "record.end",
                &serde_json::json!({
                    "rows": summary.rows,
                    "lost_rows": summary.lost_rows,
                    "ended_by_app": ending == Ending::ByApp,
                }),
            );
            let why = match ending {
                Ending::Stopped => "",
                Ending::ByApp => " (the window closed or the app ended)",
            };
            ui::success(format!("Recorded {} rows to {shown}{why}", summary.rows))?;
            if summary.lost_rows > 0 {
                ui::warning(format!(
                    "{} rows were lost, read slower than the app made them, so a replay refuses the recording",
                    summary.lost_rows
                ))?;
            }
            Ok(())
        }
        Err(RecordFailure::Start(failure)) => Err(CliError::Missing(format!(
            "the app did not start a recording: {}",
            describe(&failure)
        ))),
        Err(RecordFailure::Broken { rows, why }) => Err(CliError::Missing(format!(
            "the recording broke off after {rows} rows ({}); {shown} holds them but no end, \
             so a replay refuses it",
            describe(&why)
        ))),
        Err(RecordFailure::Create(error) | RecordFailure::Write(error)) => Err(CliError::context(
            error,
            format!("could not write the recording to {shown}"),
        )),
        Err(RecordFailure::Native(error)) => {
            Err(CliError::context(error, "could not write a native stream"))
        }
    }
}

/// The file at `path`, made or emptied at the first write.
struct OnFirstWrite {
    path: PathBuf,
    file: Option<BufWriter<File>>,
}

impl Write for OnFirstWrite {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let file = match &mut self.file {
            Some(file) => file,
            None => self.file.insert(BufWriter::new(File::create(&self.path)?)),
        };
        file.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.as_mut().map_or(Ok(()), BufWriter::flush)
    }
}

/// Says what went to the native directory `dir`.
fn report_native(dir: &str, streams: &[WrittenStream]) -> CliResult<()> {
    ui::emit(
        "record.native",
        &serde_json::json!({ "dir": dir, "streams": streams }),
    );
    let files = streams
        .iter()
        .filter(|stream| stream.file.is_some())
        .count();
    ui::success(format!("Wrote {files} native streams to {dir}"))?;
    for stream in streams {
        if stream.header_too_long {
            ui::warning(format!(
                "native stream {}'s header is longer than the {MAX_LINE_BYTES} bytes a line may \
                 be, so its {} rows have no file",
                stream.stream, stream.lost_rows
            ))?;
        } else if stream.file.is_none() {
            ui::warning(format!(
                "native stream {} sent no header, so its {} rows have no file",
                stream.stream, stream.lost_rows
            ))?;
        } else if stream.lost_rows > 0 {
            ui::warning(format!(
                "native stream {} lost {} rows, so a replay refuses it at its gap",
                stream.stream, stream.lost_rows
            ))?;
        }
        if let Some(cut) = stream.cut {
            let bound = match cut.bound {
                FullBound::Rows => format!("{MAX_ROWS} rows"),
                FullBound::Bytes => format!("{MAX_RECORDING_BYTES} bytes"),
            };
            ui::warning(format!(
                "native stream {} reached the {bound} a native recording holds and ends at a \
                 cut; {} rows from there were not written, and a replay stops at the cut",
                stream.stream, cut.dropped
            ))?;
        }
    }
    Ok(())
}

/// `failure` as a sentence part.
fn describe(failure: &Failure) -> String {
    match failure {
        Failure::Wire(error) => error
            .get("message")
            .and_then(serde_json::Value::as_str)
            .map_or_else(|| error.to_string(), str::to_owned),
        Failure::Transport(why) | Failure::Unsent(why) => why.clone(),
    }
}
