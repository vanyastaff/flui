//! ADR-0550 §2: the directory is beside the file that writes the path, and
//! a `macro_rules!` takes the catalog's name.

macro_rules! strings {
    ($name:ident) => {
        flui_widgets::catalog!(pub $name, "catalog_written_by_a_macro_rules", source = "en");
    };
}

strings!(Messages);

fn main() {
    let _ = Messages::BACK;
}
