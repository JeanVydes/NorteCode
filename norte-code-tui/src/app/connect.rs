//! Normal client initialization, independent of the terminal event loop.
use super::chrome::contrast_quarters;
use crate::{
    client::{ClientEvent, UiCommand, start},
    config::ClientConfig,
    theme::{CustomTheme, ThemeCatalog},
    ui_model::{SessionAttachmentState, UiModel},
};

pub(crate) type Channels = (
    Option<ClientConfig>,
    Option<tokio::sync::mpsc::Sender<UiCommand>>,
    Option<tokio::sync::mpsc::Receiver<ClientEvent>>,
);

pub(super) fn attach_client(model: &mut UiModel) -> Channels {
    match ClientConfig::load() {
        Ok(loaded) => {
            model.preferences.catalog = ThemeCatalog {
                custom: loaded
                    .ui
                    .themes
                    .iter()
                    .cloned()
                    .map(CustomTheme::from_config)
                    .collect(),
            };
            model.preferences.theme = model.preferences.catalog.choose(loaded.ui.theme.as_deref());
            model.preferences.rail_position = loaded.ui.rail_position.unwrap_or_default();
            model.preferences.debug = loaded.ui.debug.into();
            model.preferences.show_tool_output = loaded.ui.show_tool_output;
            model.preferences.tool_verbosity = loaded.ui.tool_verbosity;
            if let Some(value) = loaded.ui.reasoning {
                model.preferences.reasoning = value;
            }
            if let Some(value) = loaded.ui.send_mode {
                model.preferences.send_mode = value;
            }
            if let Some(value) = loaded.ui.diff_mode {
                model.preferences.diff_mode = value;
            }
            model.preferences.chart_density = loaded.ui.chart_density.clamp(2, 6);
            model.preferences.chart_contrast = contrast_quarters(loaded.ui.chart_contrast);
            model.preferences.chart_dot_size = match loaded.ui.chart_dot_size {
                terminalui::components::presentation::DotSize::Small => 0,
                terminalui::components::presentation::DotSize::Large => 2,
                _ => 1,
            };
            model.service_url.clone_from(&loaded.service.url);
            let (commands, events) = start(loaded.clone());
            model.session_mut().attachment = SessionAttachmentState::Connecting;
            (Some(loaded), Some(commands), Some(events))
        }
        Err(error) => {
            model.session_mut().attachment = SessionAttachmentState::Failed {
                reason: format!("{error}"),
            };
            (None, None, None)
        }
    }
}
