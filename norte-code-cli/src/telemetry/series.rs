//! A sparkline: one line of block glyphs for a series.

/// The glyphs, from empty to full.
const LEVELS: [char; 8] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇'];

/// Draws `values` as a sparkline.
///
/// The scale runs from zero to the largest value, so a bar's height is its
/// share of the peak and an all-zero series is blank. A negative value would
/// have no height on that scale, so it is clamped to zero. One value is a
/// full block, not an empty line: a single bucket is the whole series.
pub(crate) fn sparkline(values: &[f64]) -> String {
    let peak = values
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .fold(0.0_f64, f64::max);
    if peak <= 0.0 {
        return LEVELS[0].to_string().repeat(values.len());
    }
    let highest = LEVELS.len().saturating_sub(1);
    values
        .iter()
        .map(|value| {
            let share = (value / peak).clamp(0.0, 1.0);
            let level = (share * highest as f64).round() as usize;
            LEVELS.get(level.min(highest)).copied().unwrap_or(' ')
        })
        .collect()
}

#[cfg(test)]
#[path = "../../tests/unit/telemetry/series.rs"]
mod tests;
