//! Supporting geometry and formatting for the parent view.
use super::{Buffer, Context, PieChart, PieSlice, Rect, Style, Theme, View};
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_cost_mix(
    provider_chart: &mut PieChart,
    model_chart: &mut PieChart,
    model_tokens_chart: &mut PieChart,
    area: Rect,
    pointer_origin: (i32, i32),
    buf: &mut Buffer,
    cx: &mut Context,
    theme: &Theme,
) {
    if area.width < 24 || area.height < 2 {
        return;
    }
    // Three pies share the row: spend per provider, spend per model, and the
    // models by tokens, which is what a model that reports no price still has.
    let third = area.width / 3;
    let chart_width = third.saturating_sub(1);
    let second_x = area.x.saturating_add(third);
    let third_x = area.x.saturating_add(third.saturating_mul(2));
    let third_width = area.width.saturating_sub(third.saturating_mul(2));
    let header_style = Style::default().fg(theme.muted);
    for (x, width, title) in [
        (area.x, chart_width, "provider"),
        (second_x, chart_width, "model"),
        (third_x, third_width, "model · tokens"),
    ] {
        buf.set_stringn(x, area.y, title, usize::from(width), header_style);
    }
    let chart_area = |x, width| {
        Rect::new(
            x,
            area.y.saturating_add(1),
            width,
            area.height.saturating_sub(1),
        )
    };
    for (chart, x, width) in [
        (provider_chart, area.x, chart_width),
        (model_chart, second_x, chart_width),
        (model_tokens_chart, third_x, third_width),
    ] {
        chart.set_pointer_origin(pointer_origin.0, pointer_origin.1);
        chart.render(chart_area(x, width), buf, cx, theme);
    }
}

/// Models by the tokens they moved, so a model with no reported price still
/// shows up in the mix.
pub(super) fn model_token_slices(
    overview: Option<&norte_code_wire::TelemetryOverview>,
    theme: &Theme,
) -> Vec<PieSlice> {
    let values: Vec<(String, f64)> = overview
        .map(|overview| {
            overview
                .models
                .iter()
                .map(|bucket| {
                    let tokens = bucket.input_tokens.saturating_add(bucket.output_tokens);
                    #[allow(clippy::cast_precision_loss)]
                    let tokens = tokens as f64;
                    (bucket.key.clone(), tokens)
                })
                .filter(|(_, tokens)| *tokens > 0.0)
                .collect()
        })
        .unwrap_or_default();
    ranked_slices(values, theme)
}
/// Paint the dominant categories and retain the full remainder in the denominator.
pub(super) fn ranked_slices(mut values: Vec<(String, f64)>, theme: &Theme) -> Vec<PieSlice> {
    values.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let mut values = values.into_iter();
    let colors = [
        theme.accent,
        theme.success,
        theme.warning,
        theme.destructive,
        theme.foreground,
    ];
    let mut slices: Vec<_> = colors
        .into_iter()
        .zip(values.by_ref())
        .map(|(color, (name, value))| PieSlice::new(name, value, color))
        .collect();
    let other: f64 = values.map(|(_, value)| value).sum();
    if other > 0.0 {
        slices.push(PieSlice::new("Other", other, theme.muted));
    }
    slices
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn named_totals_and_other_preserve_the_full_distribution() {
        let slices = ranked_slices(
            (1..=7).map(|i| (i.to_string(), f64::from(i))).collect(),
            &Theme::default(),
        );
        assert_eq!(
            slices.iter().map(PieSlice::label).collect::<Vec<_>>(),
            ["7", "6", "5", "4", "3", "Other"]
        );
        assert_eq!(slices.last().unwrap().value().to_bits(), 3_f64.to_bits());
        assert_eq!(
            slices.iter().map(PieSlice::value).sum::<f64>().to_bits(),
            28_f64.to_bits()
        );
    }
}
