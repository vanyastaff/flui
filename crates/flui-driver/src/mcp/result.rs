//! What a call came to as a tool's result: an answer that holds elements as their lines, any other
//! as structured content and as its text, a screenshot as an image, a refusal as an error a model
//! can branch on (ADR-0486 §1, §2).

use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use flui_protocol::error::ErrorObject;
use flui_protocol::method::Hold;
use serde_json::{Value, json};

use super::budget::Budget;
use super::image;
use super::session::{Answer, Lost, News, Traced};
use crate::rows::Row;

/// The key a result says in that its connection replaced one that broke.
const CONNECTION: &str = "dev.flui/connection";

/// The result of a call of `row` that came to `answer`, within `budget`.
pub(super) fn of(row: &Row, answer: Result<Answer, Box<ErrorObject>>, budget: Budget) -> Value {
    let mut content = Vec::new();
    let answered = answer.and_then(|answer| within(answer, budget));
    let is_error = answered.is_err();
    let structured = match answered {
        Ok(Answer {
            mut value,
            image,
            run,
        }) => {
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
    let News { lost, trace } = news;
    let content = result["content"].as_array_mut();
    let content = content.expect("BUG: a result has content");
    let said = match trace {
        Some(Traced::In(dir)) => {
            let dir = dir.display();
            Some(format!(
                "The calls over this connection are kept as a trace in {dir}"
            ))
        }
        Some(Traced::Ended(why)) => Some(format!("What you do is no longer kept: {why}")),
        None => None,
    };
    if let Some(said) = said {
        content.insert(0, text(said));
    }
    if let Some(lost) = lost {
        content.insert(0, text(said_of(lost, lists_holds)));
        result["_meta"] = json!({ CONNECTION: "replaced" });
    }
}

/// `answer` with its image, if it has one, as the model reads it.
fn within(mut answer: Answer, budget: Budget) -> Result<Answer, Box<ErrorObject>> {
    if let Some(pixels) = answer.image.take() {
        answer.image = Some(image::fit(&mut answer.value, pixels, budget)?);
    }
    Ok(answer)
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
fn said_of(lost: Lost, lists_holds: bool) -> String {
    let holds: Vec<&str> = Hold::ALL.iter().map(|hold| hold.name()).collect();
    let holds = holds.join(", ");
    let mut said = match lost {
        Lost::Connection => format!(
            "The connection to the app broke and was replaced. The app released everything the \
             earlier one held ({holds}). It is the same app: handles read before are still good."
        ),
        Lost::App => format!(
            "The app was replaced since the last call: nothing held in the one before ({holds}) is \
             left, and a handle read from that one is refused. Read the window again."
        ),
    };
    if lists_holds {
        said.push_str(" `session_holds` says what this one holds.");
    }
    said
}
