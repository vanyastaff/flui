//! The flags of each method's command, which clap asks for once it reaches the command: a
//! function of no captures, so one is written for each row of the table.

use clap::Command;

/// What gives the command of a method its flags, by the method's wire name.
macro_rules! flags_of_rows {
    ($(
        $(#[doc = $doc:literal])*
        $ty:ident = $name:literal, $served:ident $(($scope:ident))?, $effect:ident,
            $($leaves:ident)+, $tier:ident, $params:ty => $output:ty;
    )+) => {
        static FLAGS: &[(&str, fn(Command) -> Command)] = &[$(
            ($name, |command| super::command::with_flags(command, $name))
        ),+];
    };
}

flui_protocol::for_each_method!(flags_of_rows);

/// What gives the command of the method `name` its flags.
pub(super) fn deferred_flags(name: &str) -> fn(Command) -> Command {
    FLAGS
        .iter()
        .find(|(row, _)| *row == name)
        .map(|(_, flags)| *flags)
        .expect("BUG: every row of the table has its flags")
}
