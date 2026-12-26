//! Times, sizes and durations as short text.

use gtk::glib;

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const UNITS: [(&str, u64); 5] =
    [("TB", 1_000_000_000_000), ("GB", 1_000_000_000), ("MB", 1_000_000), ("kB", 1_000), ("B", 1)];

/// The moment and place all times are shown for. Passed in, so tests do not depend on the machine.
#[derive(Clone)]
pub struct Clock {
    pub now_ms: u64,
    zone: glib::TimeZone,
}

impl Clock {
    pub fn system() -> Self {
        let now_ms = u64::try_from(glib::real_time() / 1000).unwrap_or_default();
        Self { now_ms, zone: glib::TimeZone::local() }
    }

    #[cfg(any(test, feature = "demo"))]
    pub fn utc(now_ms: u64) -> Self {
        Self { now_ms, zone: glib::TimeZone::utc() }
    }

    fn at(&self, ms: u64) -> Option<glib::DateTime> {
        let utc = glib::DateTime::from_unix_utc(i64::try_from(ms / 1000).ok()?).ok()?;
        utc.to_timezone(&self.zone).ok()
    }

    /// `14:02`, and the day in front of it when that is not today.
    pub fn moment(&self, ms: u64) -> String {
        self.describe(ms, "")
    }

    /// The same inside a sentence: `today 14:02`.
    pub fn day_and_moment(&self, ms: u64) -> String {
        self.describe(ms, "today ")
    }

    fn describe(&self, ms: u64, today: &str) -> String {
        let (Some(then), Some(now)) = (self.at(ms), self.at(self.now_ms)) else { return String::new() };
        let time = format!("{:02}:{:02}", then.hour(), then.minute());
        let yesterday = now.add_days(-1).ok();
        let same_day = |other: &glib::DateTime| then.ymd() == other.ymd();
        if same_day(&now) {
            return format!("{today}{time}");
        }
        if yesterday.is_some_and(|day| same_day(&day)) {
            return format!("yesterday {time}");
        }
        let month = usize::try_from(then.month() - 1).ok().and_then(|m| MONTHS.get(m)).copied().unwrap_or_default();
        if then.year() == now.year() {
            format!("{} {month} {time}", then.day_of_month())
        } else {
            format!("{} {month} {}", then.day_of_month(), then.year())
        }
    }
}

fn unit_for(bytes: u64) -> (&'static str, u64) {
    UNITS.into_iter().find(|(_, factor)| bytes >= *factor).unwrap_or(("B", 1))
}

/// One decimal below ten, none above. Rounds down, so nothing looks finished before it is.
fn amount(bytes: u64, factor: u64) -> String {
    let tenths = u128::from(bytes) * 10 / u128::from(factor);
    if factor > 1 && tenths < 100 && !tenths.is_multiple_of(10) {
        format!("{}.{}", tenths / 10, tenths % 10)
    } else {
        (tenths / 10).to_string()
    }
}

/// `48 MB`
pub fn size(bytes: u64) -> String {
    let (unit, factor) = unit_for(bytes);
    format!("{} {unit}", amount(bytes, factor))
}

/// `12 of 48 MB`, both in the unit of the whole.
pub fn part_of(done: u64, total: u64) -> String {
    let (unit, factor) = unit_for(total);
    format!("{} of {} {unit}", amount(done.min(total), factor), amount(total, factor))
}

/// `4 s left`
pub fn time_left(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{} s left", seconds.max(1)),
        60..3600 => format!("{} min left", seconds.div_ceil(60)),
        _ => {
            let minutes = seconds.div_ceil(60);
            match minutes % 60 {
                0 => format!("{} h left", minutes / 60),
                rest => format!("{} h {rest} min left", minutes / 60),
            }
        }
    }
}

/// `2:41`
pub fn countdown(ms: u64) -> String {
    let seconds = ms.div_ceil(1000);
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// `123 456`
pub fn code(raw: &str) -> String {
    match raw.as_bytes() {
        digits if digits.len() == 6 && digits.iter().all(u8::is_ascii_digit) => format!("{} {}", &raw[..3], &raw[3..]),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 86_400_000;
    /// 2026-12-26 14:02:00 UTC
    const NOW: u64 = 1_798_293_720_000;

    #[test]
    fn moments() {
        let clock = Clock::utc(NOW);
        assert_eq!(clock.moment(NOW), "14:02");
        assert_eq!(clock.day_and_moment(NOW - 3_600_000), "today 13:02");
        assert_eq!(clock.moment(NOW - DAY), "yesterday 14:02");
        assert_eq!(clock.moment(NOW - 2 * DAY), "24 Dec 14:02");
        assert_eq!(clock.moment(NOW - 366 * DAY), "25 Dec 2025");
        assert_eq!(clock.moment(NOW + 2 * DAY), "28 Dec 14:02");
        assert_eq!(clock.moment(u64::MAX), "");
    }

    #[test]
    fn sizes() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(999), "999 B");
        assert_eq!(size(1_000), "1 kB");
        assert_eq!(size(1_250_000), "1.2 MB");
        assert_eq!(size(11_900_000), "11 MB");
        assert_eq!(size(u64::MAX), "18446744 TB");
        assert_eq!(part_of(12_300_000, 48_000_000), "12 of 48 MB");
        assert_eq!(part_of(0, 900_000), "0 of 900 kB");
        assert_eq!(part_of(47_999_999, 48_000_000), "47 of 48 MB");
        assert_eq!(part_of(99, 7), "7 of 7 B");
    }

    #[test]
    fn durations() {
        assert_eq!(time_left(0), "1 s left");
        assert_eq!(time_left(59), "59 s left");
        assert_eq!(time_left(61), "2 min left");
        assert_eq!(time_left(3600), "1 h left");
        assert_eq!(time_left(4_800), "1 h 20 min left");
        assert_eq!(countdown(161_000), "2:41");
        assert_eq!(countdown(160_001), "2:41");
        assert_eq!(countdown(0), "0:00");
    }

    #[test]
    fn only_six_digits_are_a_code() {
        assert_eq!(code("012345"), "012 345");
        assert_eq!(code("12345"), "");
        assert_eq!(code("12345é"), "");
    }
}
