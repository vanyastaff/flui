//! Whether a file an open was asked for is a program, by what it holds.

use std::fs::File;
use std::io;

/// Whether the contents of `file` begin as something the kernel runs whatever
/// its name says: an ELF binary, or a script that names its interpreter.
pub(crate) fn begins_as_a_program(file: &File) -> io::Result<bool> {
    use std::os::unix::fs::FileExt as _;

    let mut head = [0_u8; 4];
    let mut filled = 0;
    while filled < head.len() {
        match file.read_at(&mut head[filled..], filled as u64) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    let head = &head[..filled];
    Ok(head == b"\x7fELF" || head.starts_with(b"#!"))
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::begins_as_a_program;

    #[test]
    fn a_program_is_known_by_its_first_bytes() {
        for (contents, program) in [
            (&b"#!/bin/sh\n"[..], true),
            (b"#!", true),
            (b"\x7fELF\x02\x01", true),
            (b"\x7fEL", false),
            (b"%PDF-1.7", false),
            (b"# a heading", false),
            (b"", false),
        ] {
            let mut file = tempfile::tempfile().expect("a file of its own");
            file.write_all(contents).expect("its contents");
            assert_eq!(
                begins_as_a_program(&file).expect("a readable file"),
                program,
                "{contents:?}"
            );
        }
    }
}
