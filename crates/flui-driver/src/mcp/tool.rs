//! A method of the table as MCP lists it: its name, its documentation, its schemas and its four
//! hints, each read from the row (ADR-0421 §10).

use flui_protocol::method::{Leaves, MethodEffect, MethodRow};
use serde_json::{Value, json};

use super::schema::{self, WrittenDefinitions};
use crate::rows::Row;
use crate::rows::schema::unlinked;

/// `rows` as the entries of `tools/list`.
pub(super) fn describe(rows: &[&Row]) -> Vec<Value> {
    let mut written_definitions = WrittenDefinitions::default();
    rows.iter()
        .map(|row| {
            let mut tool = json!({
                "name": row.method().tool_name(),
                "description": unlinked(row.about),
                "inputSchema": written_definitions.params(row),
                "annotations": hints(row.method()),
            });
            if let Some(answer) = schema::of_answer(row) {
                tool["outputSchema"] = answer;
            }
            tool
        })
        .collect()
}

/// The four hints, all written, since a client takes one left out at its worst. What an action does
/// is the app's to say: a tap may delete an account or send a letter, so a call that acts on the app
/// may destroy and may reach past it (ADR-0486 §3).
fn hints(row: &MethodRow) -> Value {
    let leaves_nothing = matches!(row.leaves, Leaves::Nothing);
    json!({
        "readOnlyHint": row.effect == MethodEffect::ReadOnly && leaves_nothing,
        "destructiveHint": row.effect.changes_app(),
        "idempotentHint": !row.effect.changes_app()
            && (leaves_nothing || matches!(row.leaves, Leaves::Plays(_))),
        "openWorldHint": row.effect.changes_app(),
    })
}
