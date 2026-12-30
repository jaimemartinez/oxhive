// Own
//! Days and dates of our calendar, taken back and forward without an end.

pub const DAY: i64 = 86_400;

/// Days since 1 January 1970. A month or a day that there is not goes on into the next ones.
pub fn to_days(year: i64, month: i64, day: i64) -> i64 {
    // Counted from March, February is the last month and nothing comes after the day that it may have more.
    let months = year * 12 + (month - 1) - 2;
    let (year, month) = (months.div_euclid(12), months.rem_euclid(12));
    let leaps = year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400);
    // From 1 March of the year 0 to 1 January 1970.
    year * 365 + leaps + (153 * month + 2) / 5 + day - 1 - 719_468
}

/// Year, month and day.
pub fn of_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    // Of 400 years, that are always 146097 days.
    let (round, day) = (days.div_euclid(146_097), days.rem_euclid(146_097));
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let year = year + round * 400;
    let day = day - (153 * month + 2) / 5 + 1;
    if month < 10 { (year, month + 3, day) } else { (year + 1, month - 9, day) }
}

#[test]
fn every_day_there_and_back() {
    let mut last = of_days(-800_000);
    for n in -799_999..800_000 {
        let (year, month, day) = of_days(n);
        assert_eq!(to_days(year, month, day), n);
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        assert!((1..=[31, 28 + i64::from(leap), 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][month as usize - 1]).contains(&day));
        assert!((year, month, day) > last);
        last = (year, month, day);
    }
    assert_eq!((of_days(0), of_days(19_782), of_days(20_816)), ((1970, 1, 1), (2024, 2, 29), (2026, 12, 29)));
    assert_eq!(to_days(2026, 14, 0), to_days(2027, 1, 31));
}
