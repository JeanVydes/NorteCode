use norte_code_wire::Usage;

use super::{fold_model_changed, fold_request_usage};
use crate::ui_model::UiModel;

#[test]
fn request_usage_uses_input_tokens_not_output_tokens_for_context_size() {
    let usage = Usage {
        input_tokens: Some(1_000),
        output_tokens: Some(500),
        ..Usage::default()
    };
    let mut model = UiModel::detached();

    fold_request_usage(&usage, &mut model);

    assert_eq!(model.session().context.used, 1_000);
}

#[test]
fn a_model_change_drops_the_previous_models_window() {
    let mut model = UiModel::detached();
    model.session_mut().context.window = Some(272_000);
    model.session_mut().context.used = 158_200;

    fold_model_changed(&mut model);

    assert_eq!(model.session().context.window, None);
    // The last reported usage is still what the session carried.
    assert_eq!(model.session().context.used, 158_200);
}

#[test]
fn a_request_larger_than_the_held_window_drops_it() {
    let usage = Usage {
        input_tokens: Some(300_000),
        ..Usage::default()
    };
    let mut model = UiModel::detached();
    model.session_mut().context.window = Some(272_000);

    fold_request_usage(&usage, &mut model);

    assert_eq!(model.session().context.window, None);
}

#[test]
fn a_request_that_fits_keeps_the_held_window() {
    let usage = Usage {
        input_tokens: Some(10_000),
        ..Usage::default()
    };
    let mut model = UiModel::detached();
    model.session_mut().context.window = Some(272_000);

    fold_request_usage(&usage, &mut model);

    assert_eq!(model.session().context.window, Some(272_000));
}
