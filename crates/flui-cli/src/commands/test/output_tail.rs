//! The end of what a process printed, which is where the panic that failed it stands.

/// The most of one output that is kept.
const OUTPUT_BOUND: usize = 64 * 1024;

/// What a process printed.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Printed {
    pub(super) text: String,
    /// It printed more, before this.
    pub(super) is_cut: bool,
}

impl Printed {
    /// With `more`, what a run says of the process, on a line of its own after what it printed.
    pub(super) fn and(mut self, more: Option<String>) -> Self {
        if let Some(more) = more {
            if !self.text.is_empty() && !self.text.ends_with('\n') {
                self.text.push('\n');
            }
            self.text.push_str(&more);
        }
        self
    }
}

/// The end of a stream, at most [`OUTPUT_BOUND`] bytes of it.
#[derive(Debug, Default)]
pub(super) struct Tail {
    bytes: Vec<u8>,
    is_cut: bool,
}

impl Tail {
    pub(super) fn push(&mut self, chunk: &[u8]) {
        self.bytes.extend_from_slice(chunk);
        // Cut at twice the bound, so each byte moves once at most.
        if self.bytes.len() > 2 * OUTPUT_BOUND {
            self.cut();
        }
    }

    fn cut(&mut self) {
        if let Some(over) = self.bytes.len().checked_sub(OUTPUT_BOUND + 1) {
            self.bytes.drain(..=over);
            self.is_cut = true;
        }
    }

    pub(super) fn finish(mut self) -> Printed {
        /// The rest of a line cut in two goes where it is shorter; a longer one, such as a value an
        /// assertion printed, says more than the lines after it.
        const REST_OF_A_LINE: usize = 1024;

        self.cut();
        let text = String::from_utf8_lossy(&self.bytes);
        let text = match text.split_once('\n') {
            Some((cut, rest)) if self.is_cut && cut.len() < REST_OF_A_LINE => rest,
            _ => &text,
        };
        Printed {
            text: text.to_owned(),
            is_cut: self.is_cut,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{OUTPUT_BOUND, Printed, Tail};

    /// A test that prints without end leaves the end of what it printed, from the start of a line.
    #[test]
    fn a_long_output_keeps_its_end() {
        let mut tail = Tail::default();
        for line in 0..40_000 {
            tail.push(format!("line {line}\n").as_bytes());
        }
        let Printed { text, is_cut } = tail.finish();
        assert!(is_cut);
        assert!(text.len() <= OUTPUT_BOUND, "{}", text.len());
        assert!(text.len() > OUTPUT_BOUND - 32, "{}", text.len());
        assert!(text.starts_with("line "), "{}", &text[..32]);
        assert!(text.ends_with("line 39999\n"));
        let mut short = Tail::default();
        short.push(b"one\ntwo");
        let whole = Printed {
            text: "one\ntwo".to_owned(),
            is_cut: false,
        };
        assert_eq!(short.finish(), whole);
    }

    /// A line longer than what is kept leaves its end rather than nothing.
    #[test]
    fn a_line_longer_than_the_bound_keeps_its_end() {
        let mut tail = Tail::default();
        tail.push(b"panicked\n");
        tail.push(&vec![b'x'; 2 * OUTPUT_BOUND]);
        tail.push(b"\nnote\n");
        let Printed { text, is_cut } = tail.finish();
        assert!(is_cut);
        assert_eq!(text.len(), OUTPUT_BOUND);
        assert!(text.starts_with('x') && text.ends_with("x\nnote\n"));
    }
}
