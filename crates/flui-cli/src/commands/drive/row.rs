//! The protocol's method table as `flui drive` reads it: beside each [`MethodRow`], what only a
//! front end that writes a call by hand needs, its documentation, the schema of its parameters,
//! what a call does to a hold and whether it answers with an image.

use std::any::TypeId;

use clap::Command;
use flui_protocol::method::{self, Change, Method, MethodRow};
use flui_protocol::window::Screenshot;
use serde_json::Value;

/// One method of the table.
pub(super) struct Row {
    /// Its wire name, `group.member`.
    pub(super) name: &'static str,
    /// Its documentation, as the table states it.
    pub(super) about: &'static str,
    /// The JSON schema of its parameters.
    pub(super) schema: fn() -> Value,
    /// What a call with these parameters does to the hold the row names, when the caller's lease
    /// holds nothing (ADR-0421 §3); why the parameters are not the method's, when they are not.
    pub(super) change: fn(&Value) -> Result<Change, String>,
    /// Whether it answers with an image, whose pixels follow the answer.
    pub(super) image: fn() -> bool,
    /// Gives the method's command its flags, once clap reaches it.
    pub(super) flags: fn(Command) -> Command,
}

impl std::fmt::Debug for Row {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Row").field(&self.name).finish()
    }
}

impl Row {
    /// The row named `name` on the wire.
    pub(super) fn find(name: &str) -> Option<&'static Self> {
        ROWS.iter().find(|row| row.name == name)
    }

    /// What the protocol says of the method.
    pub(super) fn method(&self) -> &'static MethodRow {
        method::find(self.name).expect("BUG: a row of the table is a method of the table")
    }

    /// The method's command: its member, with `-` for `_` (ADR-0403 §7).
    pub(super) fn command_name(&self) -> String {
        self.method().member().replace('_', "-")
    }
}

macro_rules! rows {
    ($(
        $(#[doc = $doc:literal])*
        $ty:ident = $name:literal, $served:ident $(($scope:ident))?, $effect:ident,
            $($leaves:ident)+, $tier:ident, $params:ty => $output:ty;
    )+) => {
        /// Every method, in the table's order.
        pub(super) static ROWS: &[Row] = &[$(
            Row {
                name: $name,
                about: concat!($($doc, "\n"),*),
                schema: || schemars::schema_for!($params).to_value(),
                change: |params| {
                    serde_json::from_value::<$params>(params.clone())
                        .map(|params| <method::$ty as Method>::change(&params, None))
                        .map_err(|error| error.to_string())
                },
                image: || TypeId::of::<$output>() == TypeId::of::<Screenshot>(),
                flags: |command| super::command::with_flags(command, $name),
            }
        ),+];
    };
}

flui_protocol::for_each_method!(rows);
