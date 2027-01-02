use crate::texts::{I18N, number, say_count};

const UNITS: [(u64, &str); 3] = [(1_000_000_000, "GB"), (1_000_000, "MB"), (1000, "KB")];

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "counts on screen are far below the point where a float loses whole numbers"
)]
pub(crate) const fn float(count: usize) -> f32 {
    count as f32
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a position only needs the precision of the screen"
)]
pub(crate) const fn narrow(value: f64) -> f32 {
    value as f32
}

pub(crate) fn bytes_label(bytes: u64) -> String {
    let unit = UNITS.into_iter().find(|(size, _)| bytes >= *size);
    unit.map_or_else(
        || say_count!("size.bytes", bytes),
        |(size, unit)| {
            let point = I18N.decimal_symbols().decimal;
            let tenth = bytes % size * 10 / size;
            format!("{}{point}{tenth} {unit}", number(bytes / size))
        },
    )
}

pub(crate) fn share(done: u64, total: u64) -> f32 {
    let [done, total] =
        [done, total].map(|count| float(usize::try_from(count).unwrap_or_default()));
    if total > 0.0 { done / total } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::texts::speak;

    #[test]
    fn sizes_follow_the_language() {
        for (language, sizes) in [
            ("en", ["1 byte", "999 bytes", "2.0 MB", "1,234.5 GB"]),
            ("de", ["1 Byte", "999 Bytes", "2,0 MB", "1.234,5 GB"]),
        ] {
            speak(Some(language));
            let labels = [1, 999, 2_000_000, 1_234_567_000_000].map(bytes_label);
            assert_eq!(labels, sizes);
        }
    }
}
