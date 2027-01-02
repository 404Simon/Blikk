use std::fs::Metadata;
use std::io::{self, BufRead, Seek};
use std::time::SystemTime;

use blikk_core::item::LocalTime;
use exif::{Exif, In, Reader, Tag, Value};
use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::fmt::temporal::Pieces;
use jiff::tz::{Offset, TimeZone};

const FIRST_YEAR: i16 = 1971;

pub(crate) fn modified(metadata: &Metadata) -> io::Result<LocalTime> {
    Ok(local_time(metadata.modified()?))
}

pub fn local_time(time: SystemTime) -> LocalTime {
    Timestamp::try_from(time).map_or(LocalTime(0), here)
}

pub(crate) fn tags(reader: &mut (impl BufRead + Seek)) -> Option<Exif> {
    Reader::new()
        .continue_on_error(true)
        .read_from_container(reader)
        .or_else(|error| error.distill_partial_result(|_| {}))
        .ok()
}

pub(crate) fn photographed(reader: &mut (impl BufRead + Seek)) -> Option<LocalTime> {
    let exif = tags(reader)?;
    [Tag::DateTimeOriginal, Tag::DateTimeDigitized, Tag::DateTime]
        .into_iter()
        .filter_map(|tag| exif.get_field(tag, In::PRIMARY))
        .filter_map(|field| {
            let Value::Ascii(lines) = &field.value else {
                return None;
            };
            exif::DateTime::from_ascii(lines.first()?).ok()
        })
        .find_map(|taken| civil_time(&taken).and_then(plausible))
}

pub(crate) fn filmed(created: &gstreamer::DateTime) -> Option<LocalTime> {
    let text = created.to_iso8601_string().ok()?;
    let pieces = Pieces::parse(&text).ok()?;
    let taken = pieces.date().to_datetime(pieces.time()?);
    match pieces.to_numeric_offset() {
        Some(offset) if offset != Offset::UTC => plausible(taken),
        _ => {
            let utc = taken.to_zoned_datetime(TimeZone::UTC).ok()?;
            plausible(utc.with_time_zone(TimeZone::system()).datetime())
        }
    }
}

fn here(time: Timestamp) -> LocalTime {
    let offset = TimeZone::system().to_offset(time);
    LocalTime(time.as_second() + i64::from(offset.seconds()))
}

fn civil_time(taken: &exif::DateTime) -> Option<DateTime> {
    let small = |number: u8| i8::try_from(number).ok();
    DateTime::new(
        i16::try_from(taken.year).ok()?,
        small(taken.month)?,
        small(taken.day)?,
        small(taken.hour)?,
        small(taken.minute)?,
        small(taken.second)?,
        0,
    )
    .ok()
}

fn plausible(time: DateTime) -> Option<LocalTime> {
    let seconds = time
        .to_zoned_datetime(TimeZone::UTC)
        .ok()?
        .timestamp()
        .as_second();
    (time.year() >= FIRST_YEAR).then_some(LocalTime(seconds))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_video_from_another_time_zone_keeps_the_time_on_the_clock_there() {
        gstreamer::init().unwrap();
        let created = gstreamer::DateTime::from_iso8601_string("2024-05-17T13:00:00+0900").unwrap();

        assert_eq!(filmed(&created), Some(LocalTime(1_715_950_800)));
    }

    #[test]
    fn a_video_without_a_real_date_has_none() {
        gstreamer::init().unwrap();
        let created = gstreamer::DateTime::from_iso8601_string("1904-01-01T00:00:00Z").unwrap();

        assert_eq!(filmed(&created), None);
    }
}
