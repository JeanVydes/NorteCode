use norte_code_wire::Usage;

use super::fold_request_usage;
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
