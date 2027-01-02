use blikk_core::item::LocalTime;
use jiff::ToSpan;
use jiff::civil::{Date, DateTime, date};
use rune_i18n::{DateSkeleton, NameWidth, TimeZone};

use crate::texts::{I18N, say};

const EPOCH: Date = date(1970, 1, 1);
const SECONDS_PER_DAY: i64 = 86_400;
const SECONDS_PER_HOUR: i64 = 3600;
const SECONDS_PER_MINUTE: i64 = 60;
const MILLISECONDS: i64 = 1000;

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
        say!("date.today").to_owned()
    } else if day.tomorrow().is_ok_and(|next| next == today) {
        say!("date.yesterday").to_owned()
    } else if day.year() == today.year() {
        let (weekday, month) = names(day, NameWidth::Wide);
        say!(
            "date.this_year",
            weekday = weekday,
            day = day.day(),
            month = month
        )
    } else {
        let (weekday, month) = names(day, NameWidth::Abbreviated);
        say!(
            "date.other_year",
            weekday = weekday,
            day = day.day(),
            month = month,
            year = day.year()
        )
    }
}

fn names(day: Date, width: NameWidth) -> (String, String) {
    let nth = |names: &[String], index: i8| {
        let index = usize::try_from(index).ok();
        index
            .and_then(|index| names.get(index))
            .cloned()
            .unwrap_or_default()
    };
    (
        nth(
            &I18N.weekday_names(width),
            day.weekday().to_sunday_zero_offset(),
        ),
        nth(&I18N.month_names(width), day.month() - 1),
    )
}

pub(crate) fn month_label(month: Date) -> String {
    let days = i64::from((month - EPOCH).get_days());
    let time = days * SECONDS_PER_DAY * MILLISECONDS;
    I18N.date(time, DateSkeleton::YMMMM, TimeZone::Utc)
}

pub(crate) fn moment_label(time: LocalTime) -> String {
    let time = time.0.saturating_mul(MILLISECONDS);
    let day = I18N.date(time, DateSkeleton::YMMMMEEEEd, TimeZone::Utc);
    let hour = I18N.time(time, DateSkeleton::Hm, TimeZone::Utc);
    format!("{day}, {hour}")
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::texts::speak;

    #[test]
    fn dates_follow_the_language() {
        let today = date(2026, 3, 4);
        let days = [
            date(2026, 3, 4),
            date(2026, 3, 3),
            date(2026, 3, 1),
            date(2025, 12, 2),
        ];
        for (language, labels) in [
            (
                "en",
                ["Today", "Yesterday", "Sunday, 1 March", "Tue, 2 Dec 2025"],
            ),
            (
                "de",
                ["Heute", "Gestern", "Sonntag, 1. März", "Di., 2. Dez. 2025"],
            ),
        ] {
            speak(Some(language));
            assert_eq!(days.map(|day| day_label(day, today)), labels);
        }

        assert_eq!(month_label(date(1969, 3, 1)), "März 1969");
        let moment = LocalTime(20_000 * SECONDS_PER_DAY + 7_500);
        assert_eq!(moment_label(moment), "Freitag, 4. Oktober 2024, 02:05");
    }
}
