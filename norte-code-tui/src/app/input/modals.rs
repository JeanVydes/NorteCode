use crate::ui;
pub(super) fn clear_overlay_open(tree: &terminalui::Tree) -> bool {
    tree.find::<ui::ClearDataOverlay>("clear_data_overlay")
        .is_some_and(ui::ClearDataOverlay::is_open)
}
