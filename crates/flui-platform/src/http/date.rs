//! The three ways HTTP writes a time (RFC 9110 §5.6.7).

/// The seconds since the Unix epoch of `text`; `None` where it is no time, or one before it.
///
/// ```text
/// Sun, 06 Nov 1994 08:49:37 GMT    what is written now
/// Sunday, 06-Nov-94 08:49:37 GMT   of RFC 850
/// Sun Nov  6 08:49:37 1994         of C's asctime
/// ```
pub(super) fn seconds_of(text: &str) -> Option<u64> {
    let parts: Vec<&str> = text
        .split([' ', ',', '-'])
        .filter(|part| !part.is_empty())
        .collect();
    let ([_, day, month, year, time, "GMT"] | [_, month, day, time, year]) = parts[..] else {
        return None;
    };
    let month = MONTHS.iter().position(|name| *name == month)?;
    let year = match (number(year)?, year.len()) {
        // Two digits: the century that has it no more than fifty years ahead, which for a time a
        // server writes now is this one up to 76.
        (year, 2) if year < 77 => 2000 + year,
        (year, 2) => 1900 + year,
        (year, 4) => year,
        _ => return None,
    };
    let day = number(day)?;
    let mut clock = time.split(':').map(number);
    let (hour, minute, second) = (clock.next()??, clock.next()??, clock.next()??);
    let is_leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let has_days = DAYS[month] + u64::from(is_leap && month == 1);
    // A minute may have a leap second.
    let is_a_time = clock.next().is_none()
        && (1..=has_days).contains(&day)
        && year >= 1970
        && hour < 24
        && minute < 60
        && second <= 60;
    if !is_a_time {
        return None;
    }
    let leaps_before = |year: u64| (year - 1) / 4 - (year - 1) / 100 + (year - 1) / 400;
    let days = (year - 1970) * 365
        + (leaps_before(year) - leaps_before(1970))
        + DAYS[..month].iter().sum::<u64>()
        + u64::from(is_leap && month > 1)
        + (day - 1);
    Some(((days * 24 + hour) * 60 + minute) * 60 + second)
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// The days of each month of a year that is no leap year.
const DAYS: [u64; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];

/// A number of one to four digits.
fn number(text: &str) -> Option<u64> {
    let is_one = (1..=4).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_digit());
    is_one.then(|| text.parse().ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::seconds_of;

    #[test]
    fn a_time_is_read_in_each_way_it_is_written() {
        for (text, seconds) in [
            ("Sun, 06 Nov 1994 08:49:37 GMT", Some(784_111_777)),
            ("Sunday, 06-Nov-94 08:49:37 GMT", Some(784_111_777)),
            ("Sun Nov  6 08:49:37 1994", Some(784_111_777)),
            ("Thu, 01 Jan 1970 00:00:00 GMT", Some(0)),
            ("Thu, 29 Feb 2024 12:00:00 GMT", Some(1_709_208_000)),
            ("Fri, 01 Mar 2024 00:00:00 GMT", Some(1_709_251_200)),
            ("Wed, 30 Dec 2026 08:00:00 GMT", Some(1_798_617_600)),
            ("Mon, 01 Mar 2100 00:00:00 GMT", Some(4_107_542_400)),
            ("Sat, 31 Dec 2016 23:59:60 GMT", Some(1_483_228_800)),
            ("Wed, 29 Feb 2023 12:00:00 GMT", None),
            ("Wed, 31 Dec 1969 23:59:59 GMT", None),
            ("Sun, 06 Nov 1994 24:00:00 GMT", None),
            ("Sun, 06 Nov 1994 08:49 GMT", None),
            ("Sun, 06 Nov 1994 08:49:37 CET", None),
            ("0", None),
            ("", None),
        ] {
            assert_eq!(seconds_of(text), seconds, "{text:?}");
        }
    }
}
