//! Opens the preview of a selected plan.

use crate::ui;
use crate::ui_model::UiModel;

pub(in crate::app) fn drain_plan_requests(tree: &mut terminalui::Tree, model: &UiModel) {
    let Some(id) = tree
        .find_mut::<ui::Rail>("rail")
        .and_then(ui::Rail::take_plan_request)
    else {
        return;
    };
    if let Some(plan) = model
        .session()
        .plans
        .iter()
        .find(|plan| plan.id == id)
        .cloned()
        && let Some(overlay) = tree.find_mut::<ui::PlanOverlay>("plan_overlay")
    {
        overlay.open(plan);
    }
}

pub(super) fn clear_overlay_open(tree: &terminalui::Tree) -> bool {
    tree.find::<ui::ClearDataOverlay>("clear_data_overlay")
        .is_some_and(ui::ClearDataOverlay::is_open)
}
