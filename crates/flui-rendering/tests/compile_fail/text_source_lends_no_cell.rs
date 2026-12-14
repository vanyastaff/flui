//! A text source lends no borrow of its cell.

fn main() {
    fn hold(source: flui_rendering::TextSource<'_>) {
        let _loan = source.cell().borrow_mut();
    }
}
