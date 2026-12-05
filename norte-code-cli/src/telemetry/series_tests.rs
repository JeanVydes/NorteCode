//! The sparkline.

use super::sparkline;

#[test]
fn one_value_is_the_whole_series() {
    assert_eq!(sparkline(&[7.0]), "▇");
}

#[test]
fn the_peak_is_the_full_block_and_zero_is_blank() {
    assert_eq!(sparkline(&[0.0, 5.0, 10.0]), " ▄▇");
}

#[test]
fn an_all_zero_series_is_blank() {
    assert_eq!(sparkline(&[0.0, 0.0]), "  ");
}

#[test]
fn no_values_is_an_empty_line() {
    assert_eq!(sparkline(&[]), "");
}

#[test]
fn a_negative_value_has_no_height() {
    assert_eq!(sparkline(&[-3.0, 3.0]), " ▇");
}
