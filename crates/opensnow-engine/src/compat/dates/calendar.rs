//! Calendar rules shared by arithmetic, extraction and slicing.
//! Snowflake's default WEEK_START = WEEK_OF_YEAR_POLICY = 0 means Monday
//! boundaries and a four-day first week. DAYOFWEEK still counts from Sunday.
use chrono::{Datelike, Months, NaiveDate, NaiveDateTime, TimeDelta, Timelike};
use datafusion::{
    common::{exec_datafusion_err, exec_err},
    error::Result,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::compat) enum Unit {
    Year,
    Quarter,
    Month,
    Week,
    Day,
    Hour,
    Minute,
    Second,
}

impl Unit {
    pub(in crate::compat) fn parse(part: &str) -> Option<Self> {
        Some(match part.to_ascii_lowercase().as_str() {
            "year" | "y" | "yy" | "yyy" | "yyyy" | "yr" | "years" | "yrs" => Self::Year,
            "quarter" | "q" | "qtr" | "qtrs" | "quarters" => Self::Quarter,
            "month" | "mm" | "mon" | "mons" | "months" => Self::Month,
            "week" | "w" | "wk" | "weekofyear" | "woy" | "wy" => Self::Week,
            "day" | "d" | "dd" | "days" | "dayofmonth" => Self::Day,
            "hour" | "h" | "hh" | "hr" | "hours" | "hrs" => Self::Hour,
            "minute" | "m" | "mi" | "min" | "minutes" | "mins" => Self::Minute,
            "second" | "s" | "sec" | "seconds" | "secs" => Self::Second,
            _ => return None,
        })
    }

    pub(super) fn subday(self) -> bool {
        matches!(self, Self::Hour | Self::Minute | Self::Second)
    }

    // Count boundaries at each endpoint independently. In particular, taking
    // the duration first would lose the partial unit on either side of midnight.
    pub(super) fn index(self, t: NaiveDateTime) -> i64 {
        let years = i64::from(t.year()) - 1970;
        let days = t
            .date()
            .signed_duration_since(NaiveDate::default())
            .num_days();
        match self {
            Self::Year => years,
            Self::Quarter => years * 4 + i64::from(t.month0() / 3),
            Self::Month => years * 12 + i64::from(t.month0()),
            // The epoch was a Thursday, three days after Monday.
            Self::Week => (days + 3).div_euclid(7),
            Self::Day => days,
            Self::Hour => days * 24 + i64::from(t.hour()),
            Self::Minute => days * 1440 + i64::from(t.num_seconds_from_midnight() / 60),
            Self::Second => t.and_utc().timestamp(),
        }
    }

    pub(super) fn add(self, t: NaiveDateTime, n: i64) -> Option<NaiveDateTime> {
        let delta = match self {
            Self::Year => return Self::Month.add(t, n.checked_mul(12)?),
            Self::Quarter => return Self::Month.add(t, n.checked_mul(3)?),
            Self::Month => {
                let count = Months::new(u32::try_from(n.unsigned_abs()).ok()?);
                return if n < 0 {
                    t.checked_sub_months(count)
                } else {
                    t.checked_add_months(count)
                };
            }
            Self::Week => TimeDelta::try_weeks(n)?,
            Self::Day => TimeDelta::try_days(n)?,
            Self::Hour => TimeDelta::try_hours(n)?,
            Self::Minute => TimeDelta::try_minutes(n)?,
            Self::Second => TimeDelta::try_seconds(n)?,
        };
        t.checked_add_signed(delta)
    }

    pub(super) fn slice(self, t: NaiveDateTime, width: i64, end: bool) -> Result<NaiveDateTime> {
        if width <= 0 {
            return exec_err!("TIME_SLICE requires a positive width");
        }
        let origin = if self == Self::Week {
            NaiveDateTime::default() - TimeDelta::days(3)
        } else {
            NaiveDateTime::default()
        };
        let bucket = self.index(t).div_euclid(width) + i64::from(end);
        bucket
            .checked_mul(width)
            .and_then(|n| self.add(origin, n))
            .ok_or_else(|| exec_datafusion_err!("TIME_SLICE boundary out of range"))
    }

    pub(super) fn last_day(self, t: NaiveDateTime) -> Result<NaiveDate> {
        if self.subday() || self == Self::Day {
            return exec_err!("LAST_DAY requires year, quarter, month or week");
        }
        self.slice(t, 1, true)?
            .date()
            .pred_opt()
            .ok_or_else(|| exec_datafusion_err!("LAST_DAY out of range"))
    }
}

pub(super) fn is_month_end(t: NaiveDateTime) -> bool {
    t.date().succ_opt().is_none_or(|next| next.day() == 1)
}

pub(super) fn months_between(a: NaiveDateTime, b: NaiveDateTime) -> f64 {
    let months = (Unit::Month.index(a) - Unit::Month.index(b)) as f64;
    if a.day() == b.day() || (is_month_end(a) && is_month_end(b)) {
        return months;
    }
    let time = a.time() - b.time();
    let days = f64::from(a.day()) - f64::from(b.day()) + time.as_seconds_f64() / 86400.0;
    months + days / 31.0
}

pub(super) fn weekday(date: NaiveDate, name: &str, next: bool) -> Result<NaiveDate> {
    let target = ["mo", "tu", "we", "th", "fr", "sa", "su"]
        .iter()
        .position(|day| {
            name.trim_start()
                .get(..2)
                .is_some_and(|s| s.eq_ignore_ascii_case(day))
        })
        .ok_or_else(|| exec_datafusion_err!("Unknown weekday: {name}"))?;
    let delta = target as i64 - i64::from(date.weekday().num_days_from_monday());
    let days = if next {
        (delta - 1).rem_euclid(7) + 1
    } else {
        delta.rem_euclid(7) - 7
    };
    date.checked_add_signed(TimeDelta::days(days))
        .ok_or_else(|| exec_datafusion_err!("Weekday out of range"))
}
