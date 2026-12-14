//! Presentation tickets live inside the existing authenticated controller lease, never a second session registry.
use super::{FrameId, HostError, NorteCodeRaepHost, Uuid};
use norte_code_plugin_api::ActionOutput;
use norte_code_plugin_host::{GenerationLease, PreparedAction};
use norte_code_wire::{
    PluginCommandCompleted,
    plugin_action::{ActionPresentation, PresentedAction},
};
use std::{
    collections::HashMap,
    io,
    time::{Duration, Instant},
};

const MAX_ACTIONS: usize = 16;
const MAX_LABEL_BYTES: usize = 160;
const MAX_ARGUMENTS: usize = 16;
const MAX_ARGUMENT_BYTES: usize = 1024;
const MAX_RESULT_BYTES: usize = 64 * 1024;
const LIFETIME: Duration = Duration::from_secs(120);

#[derive(Default)]
pub(super) struct ActionTickets {
    values: HashMap<FrameId, PreparedAction>,
    issued: Option<Instant>,
}
impl ActionTickets {
    fn replace(&mut self, values: HashMap<FrameId, PreparedAction>) {
        self.values = values;
        self.issued = Some(Instant::now());
    }
    fn take(&mut self, id: &FrameId) -> Option<PreparedAction> {
        if self.issued.is_none_or(|t| t.elapsed() >= LIFETIME) {
            self.values.clear();
            return None;
        }
        self.values
            .remove(id)
            .filter(|action| action.generation().active())
    }
}

struct BoundedSize(usize);
impl io::Write for BoundedSize {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(bytes.len())
            .ok_or_else(|| io::Error::other("presentation exceeds limit"))?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl NorteCodeRaepHost {
    pub(in crate::host) fn present_plugin_action(
        &self,
        session: &str,
        principal: &str,
        secret: Uuid,
        source: &GenerationLease,
        command: &str,
        output: ActionOutput,
    ) -> Result<PluginCommandCompleted, HostError> {
        let adapter = self.plugin_host.as_ref().ok_or(HostError::Forbidden)?;
        if output.message.len() > MAX_RESULT_BYTES || output.actions.len() > MAX_ACTIONS {
            return Err(HostError::InvalidFrame(
                "presentation exceeds its bounds".into(),
            ));
        }
        let mut controls = Vec::with_capacity(output.actions.len());
        let mut targets = HashMap::new();
        for offer in output.actions {
            if offer.label.trim().is_empty()
                || offer.label.len() > MAX_LABEL_BYTES
                || offer.label.chars().any(char::is_control)
                || offer.arguments.len() > MAX_ARGUMENTS
                || offer
                    .arguments
                    .iter()
                    .any(|arg| arg.len() > MAX_ARGUMENT_BYTES)
            {
                return Err(HostError::InvalidFrame(
                    "invalid action presentation".into(),
                ));
            }
            // No plugin callback is invoked under the controller/registry locks.
            let target = adapter
                .prepare_action(offer.command.as_str(), &offer.arguments)
                .ok()
                .flatten()
                .filter(|action| source.same_generation(&action.generation()))
                .ok_or(HostError::Forbidden)?;
            let id = FrameId::generate();
            controls.push(PresentedAction {
                label: offer.label,
                ticket: id.clone(),
            });
            targets.insert(id, target);
        }
        let presentation =
            (output.view.is_some() || !controls.is_empty()).then_some(ActionPresentation {
                view: output.view,
                actions: controls,
            });
        let result = PluginCommandCompleted {
            command: command.to_owned(),
            message: output.message,
            presentation,
        };
        serde_json::to_writer(BoundedSize(MAX_RESULT_BYTES), &result).map_err(|_| {
            HostError::InvalidFrame("presentation exceeds its encoded byte limit".into())
        })?;
        self.leases
            .with_channel(session, principal, secret, |channel| {
                let _gate = source.admit().map_err(|_| HostError::Forbidden)?;
                channel.actions.replace(targets);
                Ok(result)
            })
            .ok_or(HostError::Forbidden)?
    }

    pub(in crate::host) fn take_plugin_action(
        &self,
        session: &str,
        principal: &str,
        secret: Uuid,
        id: &FrameId,
    ) -> Result<PreparedAction, HostError> {
        self.leases
            .with_channel(session, principal, secret, |channel| {
                channel.actions.take(id)
            })
            .flatten()
            .ok_or(HostError::Forbidden)
    }
}
