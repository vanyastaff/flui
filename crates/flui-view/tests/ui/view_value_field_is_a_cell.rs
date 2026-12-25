//! `ViewValue` compares a type by its fields: a field that holds a cell, whose value a write
//! changes behind an equal comparison, is reported at that field.
use std::cell::RefCell;
use std::rc::Rc;

use flui_view::ViewValue;

#[derive(Clone, ViewValue)]
struct Row {
    number: u32,
    notes: Rc<RefCell<Vec<String>>>,
}

fn main() {}
