//! Stable JSON kind tags for the TUI's own views.
//!
//! `View` requires the object-safe [`terminalui::ViewJson`] half, so every
//! view declares its serialized tag here. The tags are the ones the views
//! reported before the split of the trait, kept in one place so they cannot
//! drift between the outline, the node JSON and the decoder registry.
//!
//! The host views are not registered for decoding: Norte Code builds its tree
//! in Rust and only reads it back as JSON for inspection, so there is no
//! payload to restore.

use terminalui::ViewJson;

macro_rules! host_kind {
    ($view:ty => $kind:literal) => {
        impl ViewJson for $view {
            fn kind(&self) -> &'static str {
                $kind
            }

            fn to_json_value(&self) -> serde_json::Result<serde_json::Value> {
                serde_json::to_value(self)
            }
        }
    };
}

host_kind!(super::app_frame::AppFrame => "app_frame");
host_kind!(super::artifacts_overlay::ArtifactsOverlay => "artifacts_overlay");
host_kind!(super::chat_layout::ChatLayout => "chat");
host_kind!(super::clear_data_overlay::ClearDataOverlay => "clear_data_overlay");
host_kind!(super::command_dock::CommandDock => "command_dock");
host_kind!(super::command_palette::CommandPalette => "command_palette");
host_kind!(super::command_suggestions::CommandSuggestions => "command_suggestions");
host_kind!(super::composer::Composer => "composer");
host_kind!(super::copy::ShortcutHint => "shortcut_hint");
host_kind!(super::debug_overlay::DebugOverlay => "debug_overlay");
host_kind!(super::detail_panel::DetailPanel => "detail_panel");
host_kind!(super::header::Header => "header");
host_kind!(super::host_overlay::HostOverlay => "host_overlay");
host_kind!(super::key_prompt::KeyPrompt => "key_prompt");
host_kind!(super::modal_pane::ModalPane => "modal_pane");
host_kind!(super::models_page::ModelsPage => "models_page");
host_kind!(super::overlay_frame::OverlayFrame => "overlay_frame");
host_kind!(super::plan_overlay::PlanOverlay => "plan_overlay");
host_kind!(super::plugin_list_overlay::PluginListOverlay => "plugin_list_overlay");
host_kind!(super::mcp_overlay::McpOverlay => "mcp_overlay");
host_kind!(super::rail::Rail => "rail");
host_kind!(super::session_tabs::SessionTabs => "session_tabs");
host_kind!(super::sessions_page::SessionsPage => "sessions_page");
host_kind!(super::settings_page::ReadOnlyTable => "read_only_table");
host_kind!(super::settings_page::SettingsPage => "settings_page");
host_kind!(super::telemetry_page::TelemetryPage => "telemetry_page");
host_kind!(super::toast_host::ToastHost => "toast_host");
host_kind!(super::todo_overlay::TodoOverlay => "todo_overlay");
host_kind!(super::transcript::Transcript => "transcript");
