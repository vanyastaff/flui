//! What a call came to as a tool's result: an answer that holds elements as their lines, any other
//! as structured content and as its text, a screenshot as an image, a refusal as an error a model
//! can branch on (ADR-0486 §1, §2).

use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use flui_protocol::error::ErrorObject;
use flui_protocol::method::Hold;
use flui_protocol::session::RunMark;
use serde_json::{Value, json};

use super::budget::Budget;
use super::image;
use super::session::{Answer, News, Picture, SessionLoss};
use crate::rows::Row;

/// The key a result says in that its connection replaced one that broke.
const CONNECTION: &str = "dev.flui/connection";

/// The result of a call of `row` that came to `answer`, within `budget`.
pub(super) fn of(row: &Row, answer: Result<Answer, ErrorObject>, budget: Budget) -> Value {
    let mut content = Vec::new();
    let answered = answer.and_then(|answer| within(answer, budget));
    let is_error = answered.is_err();
    let structured = match answered {
        Ok((mut value, image, run)) => {
            if let Some(lines) = row.text(&value, run, budget.bytes()) {
                content.push(text(lines));
                None
            } else {
                row.qualify(&mut value, run);
                let whole = value.to_string();
                if row.is_lines() {
                    // An answer newer than this server is passed on as it came, as much as is
                    // allowed.
                    content.push(text(cut(whole, budget.bytes())));
                    None
                } else {
                    content.push(text(whole));
                    if let Some(image) = image {
                        content.push(json!({
                            "type": "image",
                            "mimeType": image::MEDIA,
                            "data": STANDARD.encode(image),
                        }));
                    }
                    Some(value)
                }
            }
        }
        Err(error) => {
            let error = error_value(&error);
            content.push(text(error.to_string()));
            Some(error)
        }
    };
    let mut result = json!({ "content": content, "isError": is_error });
    if let Some(structured) = structured {
        result["structuredContent"] = structured;
    }
    result
}

/// Opens `result` with the `news` of the connections; `lists_holds` when the server lists
/// `session_holds`.
pub(super) fn say(result: &mut Value, news: News, lists_holds: bool) {
    let News {
        session_loss,
        kept_in,
        trace_failed,
        let_go: _,
    } = news;
    let content = result["content"].as_array_mut();
    let content = content.expect("BUG: a result has content");
    if let Some(dir) = kept_in {
        let dir = dir.display();
        let said = format!("The calls over this connection are kept as a trace in {dir}");
        content.insert(0, text(said));
    }
    if let Some(why) = trace_failed {
        let said = format!("The trace kept until now ended before the calls did: {why}");
        content.insert(0, text(said));
    }
    if let Some(session_loss) = session_loss {
        content.insert(0, text(said_of(session_loss, lists_holds)));
        result["_meta"] = json!({ CONNECTION: "replaced" });
    }
}

/// What `answer` holds, with its picture, if it has one, as the PNG file the model reads.
#[expect(
    clippy::type_complexity,
    reason = "taken apart where it is called, and nowhere else"
)]
fn within(
    answer: Answer,
    budget: Budget,
) -> Result<(Value, Option<Vec<u8>>, Option<RunMark>), ErrorObject> {
    let mut value = answer.value;
    let png = match answer.image {
        None => None,
        Some(Picture::Png(png)) => Some(png),
        Some(Picture::Screenshot(rows)) => Some(image::fit(&mut value, rows, budget)?),
    };
    Ok((value, png, answer.run))
}

/// `text` as far as `most` bytes, and how much more there is.
fn cut(mut text: String, most: usize) -> String {
    if text.len() > most {
        let rest = text.split_off(text.floor_char_boundary(most));
        let _ = write!(text, "… {} more characters", rest.chars().count());
    }
    text
}

fn error_value(error: &ErrorObject) -> Value {
    serde_json::to_value(error)
        .unwrap_or_else(|_| json!({ "code": error.code.name(), "message": error.message }))
}

fn text(text: impl Into<String>) -> Value {
    json!({ "type": "text", "text": text.into() })
}

/// What a model is told once after its connection broke: true with no record of what it held,
/// since the app lets go of a lease that ends (ADR-0421 §2).
fn said_of(session_loss: SessionLoss, lists_holds: bool) -> String {
    let holds: Vec<&str> = Hold::ALL.iter().map(|hold| hold.name()).collect();
    let holds = holds.join(", ");
    let mut said = match session_loss {
        SessionLoss::Connection => format!(
            "The connection to the app broke and was replaced. The app released everything the \
             earlier one held ({holds}). It is the same app: handles read before are still good."
        ),
        SessionLoss::App => format!(
            "The app was replaced since the last call: nothing held in the one before ({holds}) is \
             left, and a handle read from that one is refused. Read the window again."
        ),
    };
    if lists_holds {
        said.push_str(" `session_holds` says what this one holds.");
    }
    said
}
