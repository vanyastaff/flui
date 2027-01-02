//! Traces (ADR-0241): what a session did, kept so a person can replay it, an agent's run can be
//! reviewed and a failed scenario reproduced.
//!
//! A trace is a directory, by convention `<name>.flui-trace/`:
//!
//! - `trace.jsonl`: a [`Header`], then one [`Row`] per line: every driver command as the caller
//!   wrote it (locators included, never only the handle they resolved to), its result and the
//!   evidence it left, what the window [showed](WindowEvidence) as it was sent and after it, the
//!   app's events, `gap` rows where something could not be kept, and `end`;
//! - `input.jsonl`: the app's input recording (ADR-0215), verbatim, where the app serves one;
//! - `native/<n>.jsonl`: one native recording per stream the app's backend journals, in the
//!   protocol's native recording format ([`native`]), with `native/index.json` naming each;
//! - `evidence/<sha256>.png` and `evidence/<sha256>.json`: captures and the trees of a window's elements,
//!   content-addressed.
//!
//! [`Driver::start_trace`](crate::Driver::start_trace) begins one and
//! [`Driver::finish_trace`](crate::Driver::finish_trace) ends it; a session that ends without
//! finishing leaves it incomplete, as a crash does. [`Trace::open`] reads one back, [`replay()`]
//! sends its commands again and reports where the results diverge, and [`codegen()`] writes a Rust
//! test from it. Text is redacted unless the session keeps it ([`TEXT_FIELDS`]).

mod aimed;
mod codegen;
mod difference;
mod format;
mod handles;
mod lines;
mod look;
pub mod native;
mod reader;
mod redact;
mod replay;
mod step;
mod words;
mod writer;

pub use codegen::{CodegenOptions, codegen, is_test_name};
pub(crate) use codegen::{TestLine, test_of_lines};
pub use difference::{Difference, DifferenceLine, Sign};
pub use format::{
    CommandRow, EndRow, EventRow, FORMAT_VERSION, Fidelity, GapReason, GapRow, Header, Positions,
    Privacy, ResultRow, Row, TraceError, TraceTarget, TraceWindow, WindowEvidence,
};
pub(crate) use handles::{HANDLES, WireSchema, kind_of};
pub(crate) use look::acts;
pub use reader::{
    MAX_NATIVE_INDEX_BYTES, MAX_NATIVE_STREAMS, MAX_NATIVE_TOTAL_BYTES, MAX_TRACE_BYTES,
    MAX_TRACE_LINE, MAX_TRACE_ROWS, Trace,
};
pub use redact::{ARGUMENT_FIELDS, KEY_FIELDS, NAMED_KEYS, TEXT_FIELDS};
pub use replay::{Divergence, ReplayReport, SkippedCommand, replay};
pub use step::Step;
pub(crate) use writer::TraceWriter;
pub use writer::{DEFAULT_EVIDENCE_BUDGET, TraceMode, TraceOptions, TraceSummary};
