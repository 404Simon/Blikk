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

pub(crate) fn grouped(count: &impl ToString) -> String {
    let digits = count.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

pub(crate) fn counted(count: &impl ToString) -> String {
    let count = grouped(count);
    if count == "1" {
        "1 item".to_owned()
    } else {
        format!("{count} items")
    }
}

pub(crate) fn share(done: u64, total: u64) -> f32 {
    let [done, total] =
        [done, total].map(|count| float(usize::try_from(count).unwrap_or_default()));
    if total > 0.0 { done / total } else { 0.0 }
}
