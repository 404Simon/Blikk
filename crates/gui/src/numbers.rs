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
