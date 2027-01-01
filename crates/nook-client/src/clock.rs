//! The daemon can be on another machine: a time is what its clock says, shown in the time zone of
//! the person.

use std::time::{Duration, SystemTime};

use jiff::civil::Weekday;
pub use jiff::tz::TimeZone;
use jiff::{Timestamp, Zoned};
use nook_words::say;

/// For how long the name of a day that comes says which one it is.
const DAYS_WITH_NAMES: Duration = Duration::from_hours(6 * 24);

/// When and where a person reads something.
#[derive(Debug, Clone, Copy)]
pub struct Now<'a> {
    pub at: SystemTime,
    pub zone: &'a TimeZone,
}

impl Now<'_> {
    /// The time of day, and before it the day unless that is today. This is `None` for a year that
    /// no calendar has.
    #[must_use]
    pub fn clock(self, time: SystemTime) -> Option<String> {
        let zoned = |time| Some(Timestamp::try_from(time).ok()?.to_zoned(self.zone.clone()));
        let (there, here) = (zoned(time)?, zoned(self.at)?);
        let clock = there.strftime("%H:%M").to_string();
        let day = if there.date() == here.date() {
            return Some(clock);
        } else if (self.at..self.at + DAYS_WITH_NAMES).contains(&time) {
            weekday(there.date().weekday()).to_owned()
        } else {
            date(&there)
        };
        Some(say!("{day} {time}", day, time = clock))
    }

    /// Whether [`clock`](Self::clock) has no day for it.
    #[must_use]
    pub fn is_today(self, time: SystemTime) -> bool {
        let days = self.day_and_time(time).zip(self.day_and_time(self.at));
        days.is_some_and(|((day, _), (today, _))| day == today)
    }

    /// Such as `Dec 28` and `09:31`. The day has its year unless that is this one. `None` for a
    /// year that no calendar has.
    #[must_use]
    pub fn day_and_time(self, time: SystemTime) -> Option<(String, String)> {
        let zoned = |time| Some(Timestamp::try_from(time).ok()?.to_zoned(self.zone.clone()));
        let (there, here) = (zoned(time)?, zoned(self.at)?);
        let day = date(&there);
        let day = if there.year() == here.year() {
            day
        } else {
            say!("{day}, {year}", day, year = there.year())
        };
        Some((day, there.strftime("%H:%M").to_string()))
    }

    /// At most six columns: `09:31` today, `Dec 28` on another day of this year, and otherwise
    /// `2026`. `None` for a year that no calendar has.
    #[must_use]
    pub fn roughly(self, time: SystemTime) -> Option<String> {
        let year = |time| {
            let time = Timestamp::try_from(time).ok()?;
            Some(time.to_zoned(self.zone.clone()).year())
        };
        let (day, clock) = self.day_and_time(time)?;
        let there = year(time)?;
        Some(if there != year(self.at)? {
            there.to_string()
        } else if self.is_today(time) {
            clock
        } else {
            day
        })
    }
}

fn date(there: &Zoned) -> String {
    let month = match there.month() {
        1 => say!("Jan"),
        2 => say!("Feb"),
        3 => say!("Mar"),
        4 => say!("Apr"),
        5 => say!("May"),
        6 => say!("Jun"),
        7 => say!("Jul"),
        8 => say!("Aug"),
        9 => say!("Sep"),
        10 => say!("Oct"),
        11 => say!("Nov"),
        _ => say!("Dec"),
    };
    say!("{month} {day}", month, day = there.day())
}

fn weekday(day: Weekday) -> &'static str {
    match day {
        Weekday::Monday => say!("Mon"),
        Weekday::Tuesday => say!("Tue"),
        Weekday::Wednesday => say!("Wed"),
        Weekday::Thursday => say!("Thu"),
        Weekday::Friday => say!("Fri"),
        Weekday::Saturday => say!("Sat"),
        Weekday::Sunday => say!("Sun"),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use jiff::Timestamp;
    use jiff::tz::{TimeZone, offset};

    use super::Now;

    const HOUR: Duration = Duration::from_hours(1);
    const DAY: Duration = Duration::from_hours(24);

    static UTC: TimeZone = TimeZone::UTC;

    /// It is Friday, 2027-01-15, 08:00 in UTC.
    pub(crate) fn friday() -> Now<'static> {
        Now {
            at: UNIX_EPOCH + Duration::from_hours(500_000),
            zone: &UTC,
        }
    }

    #[test]
    fn a_time_has_its_day_unless_that_is_today() {
        let friday = friday();
        let utc = |after| friday.clock(friday.at + after).unwrap();
        assert_eq!(utc(HOUR * 3), "11:00");
        assert_eq!(utc(HOUR * 16), "Sat 00:00");
        assert_eq!(utc(DAY * 5), "Wed 08:00");
        assert_eq!(utc(DAY * 6), "Jan 21 08:00");
        assert_eq!(utc(DAY * 7), "Jan 22 08:00");
        // One that is over is never named like one that comes.
        let before = |ago| friday.clock(friday.at - ago).unwrap();
        assert_eq!(before(HOUR * 8), "00:00");
        assert_eq!(before(HOUR * 9), "Jan 14 23:00");
        let zone = TimeZone::fixed(offset(9));
        let tokyo = Now {
            zone: &zone,
            ..friday
        };
        assert_eq!(tokyo.clock(tokyo.at + HOUR * 7).unwrap(), "Sat 00:00");
        assert_eq!(tokyo.clock(tokyo.at + DAY * 4_000_000), None);
    }

    #[test]
    fn a_day_has_its_year_unless_that_is_this_one() {
        let friday = friday();
        let shown = |ago| friday.day_and_time(friday.at - ago).unwrap();
        let both = |day: &str, time: &str| (day.to_owned(), time.to_owned());
        assert_eq!(shown(HOUR * 3), both("Jan 15", "05:00"));
        assert_eq!(shown(DAY * 14), both("Jan 1", "08:00"));
        assert_eq!(shown(DAY * 15), both("Dec 31, 2026", "08:00"));
        assert_eq!(friday.day_and_time(friday.at + DAY * 4_000_000), None);
    }

    #[test]
    fn a_day_has_the_month_of_the_calendar() {
        let of = |day: &str| {
            let time: Timestamp = format!("{day}T12:00:00Z").parse().unwrap();
            friday().day_and_time(time.into()).unwrap().0
        };
        let months = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        for (month, name) in (1..).zip(months) {
            assert_eq!(of(&format!("2027-{month:02}-03")), format!("{name} 3"));
        }
    }

    #[test]
    fn a_narrow_place_has_the_time_or_the_day_or_the_year() {
        let friday = friday();
        let shown = |ago| friday.roughly(friday.at - ago).unwrap();
        assert_eq!(shown(HOUR * 8), "00:00");
        assert_eq!(shown(HOUR * 9), "Jan 14");
        assert_eq!(shown(DAY * 14), "Jan 1");
        assert_eq!(shown(DAY * 15), "2026");
        assert_eq!(friday.roughly(friday.at + DAY * 4_000_000), None);
    }
}
