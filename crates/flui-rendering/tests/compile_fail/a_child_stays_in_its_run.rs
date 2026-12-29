//! A child is lent to one run of the body: it does not get out of it.

use flui_rendering::layout::Kid;

fn keep(child: Kid<'_>, kept: &mut Option<Kid<'static>>) {
    *kept = Some(child);
}

fn main() {}
