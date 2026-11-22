//! The month shown under the clock. Pure date arithmetic; names of months
//! and days come from Windows in the user's language.

/// Today, and how the user's language writes a month.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Today {
    pub year: i32,
    /// 1 to 12.
    pub month: u32,
    /// 1 to 31.
    pub day: u32,
    /// The month's name, as the calendar's heading.
    pub month_name: String,
    /// One-letter weekday names, Sunday first.
    pub weekday_letters: [String; 7],
    /// The day weeks start on: 0 for Sunday, 1 for Monday, and so on.
    pub first_weekday: u32,
}

pub fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        2 if is_leap_year(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// 0 for Sunday through 6 for Saturday (Sakamoto's method).
pub fn weekday(year: i32, month: u32, day: u32) -> u32 {
    const OFFSETS: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let year = if month < 3 { year - 1 } else { year };
    let value =
        year + year / 4 - year / 100 + year / 400 + OFFSETS[(month as usize - 1) % 12] + day as i32;
    value.rem_euclid(7) as u32
}

impl Today {
    /// Column headings, starting on the user's first day of the week.
    pub fn headings(&self) -> Vec<&str> {
        (0..7)
            .map(|column| {
                self.weekday_letters[((self.first_weekday + column) % 7) as usize].as_str()
            })
            .collect()
    }

    /// Each day of the month and its (column, row) in the grid.
    pub fn grid(&self) -> Vec<(u32, u32, u32)> {
        let first = weekday(self.year, self.month, 1);
        let offset = (first + 7 - self.first_weekday % 7) % 7;
        (1..=days_in_month(self.year, self.month))
            .map(|day| {
                let cell = offset + day - 1;
                (day, cell % 7, cell / 7)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn today(year: i32, month: u32, first_weekday: u32) -> Today {
        Today {
            year,
            month,
            day: 1,
            month_name: String::new(),
            weekday_letters: ["S", "M", "T", "W", "T", "F", "S"].map(String::from),
            first_weekday,
        }
    }

    #[test]
    fn weekdays_of_known_dates() {
        assert_eq!(weekday(2026, 11, 22), 0); // a Sunday
        assert_eq!(weekday(2000, 1, 1), 6); // a Saturday
        assert_eq!(weekday(2024, 2, 29), 4); // a Thursday
    }

    #[test]
    fn month_lengths_follow_leap_years() {
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(1900, 2), 28);
        assert_eq!(days_in_month(2000, 2), 29);
        assert_eq!(days_in_month(2026, 11), 30);
    }

    #[test]
    fn the_grid_starts_on_the_right_column() {
        // November 2026 begins on a Sunday.
        let sunday_first = today(2026, 11, 0);
        assert_eq!(sunday_first.grid()[0], (1, 0, 0));
        assert_eq!(*sunday_first.grid().last().unwrap(), (30, 1, 4));
        let monday_first = today(2026, 11, 1);
        assert_eq!(monday_first.grid()[0], (1, 6, 0));
        assert_eq!(monday_first.headings()[0], "M");
        assert_eq!(monday_first.headings()[6], "S");
    }
}
