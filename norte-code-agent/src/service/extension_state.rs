//! The trusted host pins the session and plugin namespace; plugin callbacks never receive this service.
use super::Service;
use norte_code_core::extension_state::RejectedState;
use norte_code_plugin_api::ExtensionError;
use norte_code_wire::{
    PluginId, SessionKey,
    plugin_state::{StateSnapshot, StateValue},
};

impl Service {
    /// Reads a private namespace selected by the host's current grant.
    ///
    /// # Errors
    /// Returns unavailable if the logical session is no longer present.
    pub fn extension_state(
        &self,
        key: &SessionKey,
        owner: &PluginId,
    ) -> Result<StateSnapshot, ExtensionError> {
        self.sessions
            .read(key, |r| r.durable.extension_state.read(owner))
            .ok_or(ExtensionError::Unavailable)
    }

    /// Revalidates the caller's authority after taking the session writer, immediately before saving.
    /// No plugin callback runs here. The short-lived host permit orders that save against retirement.
    ///
    /// # Errors
    /// Returns typed rejection for revoked access, conflicts, quota and storage failures.
    pub async fn compare_extension_state<G: Send + 'static>(
        self: &std::sync::Arc<Self>,
        key: &SessionKey,
        owner: &PluginId,
        expected: u64,
        value: StateValue,
        authorize: impl FnOnce() -> Result<G, ExtensionError> + Send,
    ) -> Result<StateSnapshot, ExtensionError> {
        let writer = self
            .sessions
            .writer(key)
            .await
            .map_err(|_| ExtensionError::Unavailable)?;
        let permit = authorize()?;
        let mut row = self
            .sessions
            .read(key, |r| {
                Self::stored_session(r, key, self.workspace_root.display().to_string())
            })
            .ok_or(ExtensionError::Unavailable)?;
        let state = &mut row
            .stats
            .as_mut()
            .ok_or(ExtensionError::Unavailable)?
            .extension_state;
        let next = state.replace(owner, expected, value).map_err(|e| match e {
            RejectedState::Conflict(current) => ExtensionError::Conflict { current },
            RejectedState::Limit => ExtensionError::TooLarge,
        })?;
        // A transport disconnect may drop the action future during I/O. Keep the
        // already-admitted commit and its exclusive writer together until publication.
        let service = self.clone();
        let key = key.clone();
        tokio::spawn(async move {
            let _guards = (writer, permit);
            service
                .directory
                .save_session(&row)
                .await
                .map_err(|_| ExtensionError::Unavailable)?;
            let saved = row
                .stats
                .take()
                .ok_or(ExtensionError::Unavailable)?
                .extension_state;
            service
                .sessions
                .edit(&key, |record| record.durable.extension_state = saved)
                .ok_or(ExtensionError::Unavailable)?;
            Ok(next)
        })
        .await
        .map_err(|_| ExtensionError::Unavailable)?
    }
}
