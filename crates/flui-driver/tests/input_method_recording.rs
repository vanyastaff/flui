//! What a real input method did to the text stores of the scenario app, recorded and replayed.
//!
//! A debug build of the app journals each lock its window's input method takes on the focused
//! field's store, and each key let through to it (`flui_native::journal`). The run's trace holds
//! that journal, so what an input method did on this desktop replays on any host: here right after
//! the run, and as a checked-in recording in `flui-native`'s
//! `input_method_recordings_replay_on_the_headless_host`.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::rc::Rc;

use flui_driver::Driver;
use flui_driver::protocol::native_recording::Stream;
use flui_driver::protocol::report::Report;
use flui_driver::trace::{TraceOptions, TraceSummary};
use flui_native::journal::codec::{NativeRecording, ReplayExtent, ReplayTarget, UnsupportedRow};
use flui_native::journal::store::{RecordedStore, StoreFocus};
use flui_platform::ImeEvent;
use flui_platform::input::keyboard::KeyEvent;
use flui_platform::text::store::TextStore;
use flui_testing::text_store_kit::InMemoryTextStore;

/// Where `flui-native` keeps its recordings.
const GOLDENS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../flui-native/tests/native_recording"
);

/// The stores a recording names, each replayed on one of its own in the order the window was told
/// to serve them; what else the window delivered asks nothing of them.
#[derive(Default)]
struct Stores(Vec<(RecordedStore, Rc<InMemoryTextStore>)>);

impl ReplayTarget for Stores {
    fn ime(&mut self, _: &ImeEvent) -> Result<(), UnsupportedRow> {
        Ok(())
    }

    fn key(&mut self, _: &KeyEvent) -> Result<(), UnsupportedRow> {
        Ok(())
    }

    fn store_focus(&mut self, focus: Option<&StoreFocus>) -> Result<(), UnsupportedRow> {
        if let Some(focus) = focus {
            let store = InMemoryTextStore::new("");
            store.set_single_line(focus.status.single_line);
            self.0.push((focus.store, store));
        }
        Ok(())
    }

    fn text_store(&mut self, store: RecordedStore) -> Option<Rc<dyn TextStore>> {
        self.0
            .iter()
            .find(|(recorded, _)| *recorded == store)
            .map(|(_, store)| Rc::clone(store) as Rc<dyn TextStore>)
    }
}

/// How many rows of each kind every stream holds, and where its gaps are, for a reader to see what took
/// the room of the rows a recording lost.
fn rows_of_each_stream(dir: &Path, summary: &TraceSummary) -> String {
    let mut said = String::new();
    for stream in &summary.native {
        let Some(file) = &stream.file else { continue };
        let text = std::fs::read_to_string(dir.join(file)).expect("the stream's file");
        let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
        for (number, line) in text.lines().enumerate().skip(1) {
            let row: serde_json::Value = serde_json::from_str(line).expect("a row");
            let kind = row["row"].as_str().unwrap_or("another line");
            *kinds.entry(kind.to_owned()).or_default() += 1;
            if kind == "gap" {
                writeln!(said, "{file}:{}: {line}", number + 1).expect("a string takes it");
            }
        }
        writeln!(said, "{file}: {kinds:?}").expect("a string takes it");
    }
    said
}

/// Runs `session` on `driver` with the app's journal kept, and replays what the input method did:
/// every answer of each store is the one the app's gave, and the last text of each store it wrote
/// in is one of `texts`, in the order the fields were first served.
///
/// With `FLUI_NATIVE_RECORDING_BLESS` set, the recording becomes `flui-native`'s
/// `<name>.jsonl`, saying it is of `method`: the input method, where it ran and how it was driven.
pub fn recorded(
    driver: &mut Driver,
    name: &str,
    method: &str,
    texts: &[&str],
    session: impl FnOnce(&mut Driver),
) {
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = root.path().join(format!("{name}.flui-trace"));
    driver
        .start_trace(TraceOptions::new(&dir).keep_text(true))
        .expect("the trace starts");
    session(driver);
    let summary = driver
        .finish_trace(&mut Report::new())
        .expect("the trace finishes");
    let mut windows = summary
        .native
        .iter()
        .filter(|stream| stream.journals == Some(Stream::Window));
    let window = windows.next().expect("the app journals its window");
    assert_eq!(windows.next(), None, "the app has one window");
    assert_eq!(
        window.lost_rows,
        0,
        "{summary:?}\n{}",
        rows_of_each_stream(&dir.join("native"), &summary)
    );
    let file = window.file.as_deref().expect("a journal with rows");
    let text = std::fs::read(dir.join("native").join(file)).expect("the journal's file");
    let mut recording = NativeRecording::read(&text[..]).expect("the journal reads");
    recording.header.provenance = Some(format!("captured from {method}"));
    if std::env::var_os("FLUI_NATIVE_RECORDING_BLESS").is_some() {
        let path = Path::new(GOLDENS).join(format!("{name}.jsonl"));
        let out = std::fs::File::create(&path).expect("the recording's file");
        recording
            .write(std::io::BufWriter::new(out))
            .expect("the recording is written");
    }
    let mut stores = Stores::default();
    assert_eq!(
        recording
            .replay_into(&mut stores)
            .expect("the input method's session replays"),
        ReplayExtent::Whole
    );
    let written: Vec<String> = stores
        .0
        .iter()
        .map(|(_, store)| store.text())
        .filter(|text| !text.is_empty())
        .collect();
    assert_eq!(written, texts);
}
