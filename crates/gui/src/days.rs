use blikk_core::item::LocalTime;
use jiff::ToSpan;
use jiff::civil::{Date, DateTime, date};

const EPOCH: Date = date(1970, 1, 1);
const SECONDS_PER_DAY: i64 = 86_400;
const SECONDS_PER_HOUR: i64 = 3600;
const SECONDS_PER_MINUTE: i64 = 60;

pub(crate) fn day_of(time: LocalTime) -> Date {
    let days = time.0.div_euclid(SECONDS_PER_DAY);
    EPOCH.saturating_add(days.days())
}

pub(crate) fn date_time(time: LocalTime) -> DateTime {
    EPOCH
        .at(0, 0, 0, 0)
        .saturating_add(time.0.div_euclid(SECONDS_PER_DAY).days())
        .saturating_add(time.0.rem_euclid(SECONDS_PER_DAY).seconds())
}

pub(crate) fn today() -> Date {
    jiff::ZonedDateTime::now().date()
}

pub(crate) fn day_label(day: Date, today: Date) -> String {
    if day == today {
        "Today".to_owned()
    } else if day.tomorrow().is_ok_and(|next| next == today) {
        "Yesterday".to_owned()
    } else if day.year() == today.year() {
        day.strftime("%A, %-d %B").to_string()
    } else {
        day.strftime("%a, %-d %b %Y").to_string()
    }
}

pub(crate) fn month_label(month: Date) -> String {
    month.strftime("%B %Y").to_string()
}

pub(crate) fn moment_label(time: LocalTime) -> String {
    date_time(time).strftime("%A, %-d %B %Y, %H:%M").to_string()
}

pub(crate) fn duration_label(milliseconds: u32) -> String {
    clock_label(i64::from(milliseconds.div_ceil(1000)))
}

pub(crate) fn clock_label(seconds: i64) -> String {
    let hours = seconds / SECONDS_PER_HOUR;
    let minutes = seconds % SECONDS_PER_HOUR / SECONDS_PER_MINUTE;
    let seconds = seconds % SECONDS_PER_MINUTE;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}
