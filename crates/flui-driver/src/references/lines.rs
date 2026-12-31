//! How a changed text differs from its reference, line by line.

use std::fmt::Write as _;

use flui_protocol::references::ReferenceText;

/// The longest text whose lines are compared.
const MAX_TEXT: usize = 4 << 20;

/// The most lines that are shown.
const MAX_LINES: usize = 200;

/// The most characters of a line that are shown.
const MAX_LINE: usize = 200;

/// How many of them are its first: what an element of a layout is.
const FIRST: usize = 60;

/// How many are its last: where the element is.
const LAST: usize = 60;

/// And how many are around the first that differs, which may be in neither.
const AROUND_WHAT_DIFFERS: usize = MAX_LINE - FIRST - LAST;

/// How many of those are before it.
const LEAD: usize = 40;

/// How many lines that stay are shown on each side of one that does not.
const AROUND: usize = 3;

/// The most pairs of lines that are compared with one another. Past it all of the old lines go and all of
/// the new ones come.
const MAX_PAIRS: usize = 1 << 20;

/// What becomes of a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Becomes {
    Stays,
    Goes,
    Comes,
}

/// The lines in which `after` differs from `before`, which is empty where there is no file yet: as many as
/// an answer has `most` bytes for.
///
/// # Errors
///
/// Why they are not shown: one is no text, or too long a one.
pub(super) fn difference(
    before: Option<&[u8]>,
    after: &[u8],
    most: usize,
) -> Result<ReferenceText, String> {
    let text = |which: &str, bytes| {
        let bytes: &[u8] = bytes;
        if bytes.len() > MAX_TEXT {
            return Err(format!(
                "{which} is not shown: it is a text of {} bytes, and the most is {MAX_TEXT}",
                bytes.len()
            ));
        }
        std::str::from_utf8(bytes)
            .map_err(|_| format!("{which} is not shown: it is neither a PNG picture nor text"))
    };
    let before = text("the reference", before.unwrap_or_default())?;
    let after = text("the new file", after)?;
    let old: Vec<&str> = before.split_inclusive('\n').collect();
    let new: Vec<&str> = after.split_inclusive('\n').collect();
    Ok(shown(&compared(&old, &new), most))
}

/// Every line of both, in order, a line that goes before the one that comes for it.
fn compared<'a>(old: &[&'a str], new: &[&'a str]) -> Vec<(Becomes, &'a str)> {
    let alike = |(old, new): &(&&str, &&str)| old == new;
    let first = old.iter().zip(new).take_while(alike).count();
    let (head, old) = old.split_at(first);
    let new = &new[first..];
    let last = (old.iter().rev())
        .zip(new.iter().rev())
        .take_while(alike)
        .count();
    let (old, tail) = old.split_at(old.len() - last);
    let new = &new[..new.len() - last];
    let mut lines: Vec<_> = head.iter().map(|line| (Becomes::Stays, *line)).collect();
    compare_the_rest(old, new, &mut lines);
    lines.extend(tail.iter().map(|line| (Becomes::Stays, *line)));
    lines
}

/// Adds to `lines` those of `old` and `new`, with the most that both have in one order as those that stay.
fn compare_the_rest<'a>(old: &[&'a str], new: &[&'a str], lines: &mut Vec<(Becomes, &'a str)>) {
    let across = new.len() + 1;
    if old.len().saturating_mul(across) > MAX_PAIRS {
        lines.extend(old.iter().map(|line| (Becomes::Goes, *line)));
        lines.extend(new.iter().map(|line| (Becomes::Comes, *line)));
        return;
    }
    // How many lines both have in one order, from this one of the old and this one of the new on.
    let mut common = vec![0_u32; (old.len() + 1) * across];
    for (at, line) in old.iter().enumerate().rev() {
        for (to, other) in new.iter().enumerate().rev() {
            let here = at * across + to;
            common[here] = if line == other {
                common[here + across + 1] + 1
            } else {
                common[here + across].max(common[here + 1])
            };
        }
    }
    let (mut at, mut to) = (0, 0);
    while at < old.len() || to < new.len() {
        let here = at * across + to;
        if at < old.len() && to < new.len() && old[at] == new[to] {
            lines.push((Becomes::Stays, old[at]));
            (at, to) = (at + 1, to + 1);
        } else if to == new.len() || (at < old.len() && common[here + across] >= common[here + 1]) {
            lines.push((Becomes::Goes, old[at]));
            at += 1;
        } else {
            lines.push((Becomes::Comes, new[to]));
            to += 1;
        }
    }
}

/// `lines` as a reader has them, in at most `most` bytes: those that change, the few around them, and how
/// many were left out.
fn shown(lines: &[(Becomes, &str)], most: usize) -> ReferenceText {
    let mut is_near = vec![false; lines.len()];
    for (at, (becomes, _)) in lines.iter().enumerate() {
        if *becomes != Becomes::Stays {
            let end = (at + AROUND + 1).min(lines.len());
            is_near[at.saturating_sub(AROUND)..end].fill(true);
        }
    }
    let mut told = Vec::new();
    let mut omitted = 0_u32;
    let mut left = most;
    let mut tell = |line: &dyn Fn() -> String| {
        if omitted == 0 && told.len() < MAX_LINES {
            let line = line();
            // In quotes, what they cannot hold written out, and a comma after it.
            let bytes = serde_json::Value::from(&*line).to_string().len() + 1;
            if let Some(rest) = left.checked_sub(bytes) {
                left = rest;
                told.push(line);
                return;
            }
        }
        omitted = omitted.saturating_add(1);
    };
    let mut at = 0;
    while at < lines.len() {
        if is_near[at] {
            tell(&|| written(lines[at], first_that_differs(lines, at)));
            at += 1;
            continue;
        }
        let alike = is_near[at..].iter().take_while(|near| !**near).count();
        tell(&|| match alike {
            1 => "@ 1 line alike".to_owned(),
            many => format!("@ {many} lines alike"),
        });
        at += alike;
    }
    ReferenceText::new(told, omitted)
}

/// The first character in which the line `at` its place differs from the one that comes for it, or that it
/// comes for: of the lines of the other kind that change beside it, the one that is alike the longest. 0 for
/// a line that is shown whole, or that nothing comes for.
fn first_that_differs(lines: &[(Becomes, &str)], at: usize) -> usize {
    let (becomes, line) = lines[at];
    if becomes == Becomes::Stays || line.chars().nth(MAX_LINE).is_none() {
        return 0;
    }
    let changes = |(becomes, _): &&(Becomes, &str)| *becomes != Becomes::Stays;
    let start = at - lines[..at].iter().rev().take_while(changes).count();
    let others = (lines[start..].iter().take_while(changes)).filter(|(other, _)| *other != becomes);
    // As many as are shown at most, for each line of a text that has only long ones is compared.
    let alike = others.take(MAX_LINES).map(|(_, other)| {
        let alike = |(one, other): &(char, char)| one == other;
        line.chars().zip(other.chars()).take_while(alike).count()
    });
    alike.max().unwrap_or(0)
}

/// `line`, and of one that is too long its first part, its last, and between them the part around the
/// character `differs`: how many are left out stands where they were.
fn written((becomes, line): (Becomes, &str), differs: usize) -> String {
    let mut written = String::from(match becomes {
        Becomes::Stays => ' ',
        Becomes::Goes => '-',
        Becomes::Comes => '+',
    });
    let (line, ends) = line
        .strip_suffix('\n')
        .map_or((line, false), |line| (line, true));
    let length = line.chars().count();
    if length <= MAX_LINE {
        written.push_str(line);
    } else {
        let last = length - LAST;
        let start = (differs.saturating_sub(LEAD)).clamp(FIRST, last - AROUND_WHAT_DIFFERS);
        let mut told = 0;
        for part in [0..FIRST, start..start + AROUND_WHAT_DIFFERS, last..length] {
            if part.start > told {
                let _ = write!(written, "… {} characters …", part.start - told);
            }
            written.extend(line.chars().skip(part.start).take(part.len()));
            told = part.end;
        }
    }
    if !ends {
        written.push_str(" (no line break at its end)");
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(before: Option<&str>, after: &str) -> Vec<String> {
        let text =
            difference(before.map(str::as_bytes), after.as_bytes(), usize::MAX).expect("text");
        assert_eq!(text.omitted, 0);
        text.lines
    }

    #[test]
    fn a_line_that_changed_is_shown_with_the_few_around_it() {
        let before = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n";
        let after = before.replace("5\n", "five\n").replace("10\n", "10");
        assert_eq!(
            lines(Some(before), &after),
            [
                "@ 1 line alike",
                " 2",
                " 3",
                " 4",
                "-5",
                "+five",
                " 6",
                " 7",
                " 8",
                " 9",
                "-10",
                "+10 (no line break at its end)",
            ]
        );
        assert_eq!(lines(None, "a\nb\n"), ["+a", "+b"]);
        assert_eq!(lines(Some("a\n"), "a\n"), ["@ 1 line alike"]);
        // The most that stays does: one line goes and one comes, not two of each.
        assert_eq!(
            lines(Some("a\nb\nc\n"), "b\nc\nd\n"),
            ["-a", " b", " c", "+d"]
        );
    }

    #[test]
    fn a_long_difference_is_cut_and_the_rest_counted() {
        let many = |of: &str, lines: usize| {
            let lines: Vec<_> = (0..lines).map(|at| format!("{of}{at}\n")).collect();
            lines.concat()
        };
        let text = difference(
            Some(many("a", 300).as_bytes()),
            many("b", 300).as_bytes(),
            usize::MAX,
        )
        .expect("text");
        assert_eq!((text.lines.len(), text.omitted), (200, 400));
        let long = lines(None, &format!("{}\n", "é".repeat(203)));
        assert_eq!(
            long,
            [format!(
                "+{}… 3 characters …{}",
                "é".repeat(140),
                "é".repeat(60)
            )]
        );
        // So many pairs are not compared.
        let text = difference(
            Some(many("a", 2000).as_bytes()),
            many("b", 2000).as_bytes(),
            usize::MAX,
        )
        .expect("text");
        assert_eq!((text.lines.len(), text.omitted), (200, 3800));
    }

    /// An element with a long identifier that moved: what it is stands first in its line, and where it is last.
    #[test]
    fn a_long_line_is_shown_by_its_first_part_and_its_last() {
        let element = |y: u32| {
            let identifier = "é".repeat(300);
            format!("{{\"depth\":1,\"identifier\":\"{identifier}\",\"at\":[24,{y}]}}\n")
        };
        let shown = lines(Some(&element(241)), &element(249));
        assert_eq!(shown.len(), 2);
        for (line, end) in shown.iter().zip(["241", "249"]) {
            assert!(line[1..].starts_with("{\"depth\":1,"), "{line}");
            assert!(line.ends_with(&format!("\",\"at\":[24,{end}]}}")), "{line}");
            assert!(line.contains("é… 141 characters …é"), "{line}");
        }
        assert_ne!(shown[0][1..], shown[1][1..]);
    }

    /// What differs may be in neither part: it is shown where it is, with what is before it.
    #[test]
    fn a_long_line_is_shown_around_what_differs_in_its_middle() {
        let line = |middle: &str| format!("a{}{middle}{}z\n", "b".repeat(499), "c".repeat(499));
        let before = line("old");
        let after = "one more\n".to_owned() + &line("new");
        let told = |goes: char, middle: &str| {
            let (first, lead, rest) = ("b".repeat(59), "b".repeat(40), "c".repeat(37));
            let last = "c".repeat(59);
            format!("{goes}a{first}… 400 characters …{lead}{middle}{rest}… 403 characters …{last}z")
        };
        let shown = lines(Some(&before), &after);
        assert_eq!(
            shown,
            [told('-', "old"), "+one more".to_owned(), told('+', "new")]
        );
    }

    /// As many lines as the bytes an answer has for them hold, each as JSON writes it.
    #[test]
    fn a_difference_fits_the_bytes_there_are() {
        let after = "\"\u{1b}\"\n".repeat(50);
        for most in [0, 12, 13, 14, 500] {
            let text = difference(None, after.as_bytes(), most).expect("text");
            let written = serde_json::to_string(&text.lines).expect("JSON");
            assert!(written.len() <= most.max(2) + 1, "{most}: {written}");
            assert_eq!(text.lines.len() + text.omitted as usize, 50);
            assert_eq!(text.lines.len(), most / 14, "{most}");
        }
    }

    #[test]
    fn what_is_no_text_is_not_shown() {
        let why = difference(None, &[0xff, 0xfe], usize::MAX).expect_err("no text");
        assert!(why.contains("neither a PNG picture nor text"), "{why}");
        let why = difference(None, &vec![b'a'; MAX_TEXT + 1], usize::MAX).expect_err("too long");
        assert!(why.contains("4194305 bytes"), "{why}");
    }
}
