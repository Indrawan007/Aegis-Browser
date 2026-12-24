//! Dates of the `Expires` attribute, as RFC 6265 (section 5.1.1) reads them.

use aegis_core::UnixMillis;

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

/// Read a date in any of the usual formats. All of them are in GMT, whatever
/// they say. Dates before 1970 count as its first moment.
pub(crate) fn parse_date(text: &str) -> Option<UnixMillis> {
    let (mut time, mut day, mut month, mut year) = (None, None, None, None);
    let is_part = |character: char| character.is_ascii_alphanumeric() || character == ':';
    let is_end = |character: char| character.is_ascii() && !is_part(character);
    for token in text.split(is_end).filter(|token| !token.is_empty()) {
        if time.is_none()
            && let Some(found) = parse_time(token)
        {
            time = Some(found);
        } else if day.is_none()
            && let Some(found) = leading_number(token, 1..=2)
        {
            day = Some(found);
        } else if month.is_none()
            && let Some(found) = parse_month(token)
        {
            month = Some(found);
        } else if year.is_none()
            && let Some(found) = leading_number(token, 2..=4)
        {
            year = Some(match found {
                70..=99 => found + 1900,
                0..=69 => found + 2000,
                _ => found,
            });
        }
    }
    let ((hour, minute, second), day, month, year) = (time?, day?, month?, year?);
    let is_valid = hour < 24 && minute < 60 && second < 60 && year >= 1601;
    if !is_valid || day == 0 || day > days_of(month, year) {
        return None;
    }
    let days = days_since_1970(year, month, day);
    let seconds = days * 86_400 + i64::from(hour * 3_600 + minute * 60 + second);
    Some(UnixMillis(u64::try_from(seconds).unwrap_or(0) * 1_000))
}

/// The number at the start, if it has as many digits as allowed.
fn leading_number(text: &str, digits: std::ops::RangeInclusive<usize>) -> Option<u32> {
    let end = text.find(|character: char| !character.is_ascii_digit());
    let number = &text[..end.unwrap_or(text.len())];
    if !digits.contains(&number.len()) {
        return None;
    }
    number.parse().ok()
}

fn parse_time(text: &str) -> Option<(u32, u32, u32)> {
    let mut parts = text.splitn(3, ':');
    let mut next = |is_last: bool| {
        let part = parts.next()?;
        let is_number = part.bytes().all(|byte| byte.is_ascii_digit());
        (is_last || is_number).then(|| leading_number(part, 1..=2))?
    };
    Some((next(false)?, next(false)?, next(true)?))
}

fn parse_month(text: &str) -> Option<u32> {
    let start = text.get(..3)?.to_ascii_lowercase();
    let index = MONTHS.iter().position(|month| *month == start)?;
    u32::try_from(index + 1).ok()
}

const fn days_of(month: u32, year: u32) -> u32 {
    match month {
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days from the first of January 1970 to a date of the Gregorian calendar.
fn days_since_1970(year: u32, month: u32, day: u32) -> i64 {
    // Years start in March here, so that the day that some have is their last.
    let (year, month) = if month > 2 {
        (i64::from(year), i64::from(month) - 3)
    } else {
        (i64::from(year) - 1, i64::from(month) + 9)
    };
    let day_of_year = (153 * month + 2) / 5 + i64::from(day) - 1;
    365 * year + year / 4 - year / 100 + year / 400 + day_of_year - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_formats_that_servers_use() {
        for (text, seconds) in [
            ("Sun, 06 Nov 1994 08:49:37 GMT", 784_111_777),
            ("Sunday, 06-Nov-94 08:49:37 GMT", 784_111_777),
            ("Sun Nov  6 08:49:37 1994", 784_111_777),
            ("Thu, 01-Jan-1970 00:00:00 GMT", 0),
            ("Tue, 29 Feb 2028 23:59:59 GMT", 1_835_481_599),
            ("Wed, 01 Mar 2028 0:0:0", 1_835_481_600),
            ("Fri, 31 Dec 9999 23:59:59 GMT", 253_402_300_799),
            ("Mon, 01-Jan-1900 00:00:00 GMT", 0),
        ] {
            assert_eq!(
                parse_date(text),
                Some(UnixMillis(seconds * 1_000)),
                "{text}"
            );
        }
    }

    #[test]
    fn refuses_what_is_not_a_date() {
        for text in [
            "",
            "0",
            "never",
            "Sun, 06 Nov 1994",
            "Sun, 31 Apr 2030 08:49:37 GMT",
            "Tue, 29 Feb 2027 08:49:37 GMT",
            "Sun, 00 Nov 1994 08:49:37 GMT",
            "Sun, 06 Nov 1994 24:00:00 GMT",
            "Sun, 06 Nov 1500 08:49:37 GMT",
            "Sun, 06 Növ 1994 08:49:37 GMT",
        ] {
            assert_eq!(parse_date(text), None, "{text}");
        }
    }
}
