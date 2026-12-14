//! RAEP projection of host-owned plugin administration and command replies.

use super::{
    Envelope, HostError, NorteCodeRaepHost, ServiceFailure, Value, summarize_plugin_updates,
};
use norte_code_plugin_host::{install_all_plugins, install_plugin, plugin_info, update_plugins};
use norte_code_wire::{
    ClientRequest, ClientRequestKind, ServerEvent, ServerEventKind, plugin_widgets::PluginSelection,
};

impl NorteCodeRaepHost {
    pub(crate) async fn plugin_command(
        &self,
        session_id: &str,
        id: &raep_types::FrameId,
        request: ClientRequest,
        controller: Option<(&str, uuid::Uuid)>,
    ) -> Result<Vec<Envelope<Value>>, HostError> {
        let mut restart = false;
        let event = match request.kind {
            ClientRequestKind::ListPlugins => {
                ServerEventKind::PluginList(norte_code_wire::PluginList {
                    plugins: self
                        .plugin_host
                        .as_ref()
                        .map_or_else(plugin_info, |host| host.plugin_info()),
                })
            }
            ClientRequestKind::ActivatePluginAction { ticket, .. } => {
                let (principal, proof) = controller.ok_or(HostError::Forbidden)?;
                let action = self.take_plugin_action(session_id, principal, proof, &ticket)?;
                let command = action.name().as_str().to_owned();
                return self
                    .run_scoped_action(session_id, id, controller, action, command)
                    .await;
            }
            ClientRequestKind::RunCommand {
                command, arguments, ..
            } => {
                if let Some(adapter) = &self.plugin_host
                    && let Some(action) = adapter
                        .prepare_action(&command, &arguments)
                        .map_err(|e| HostError::Service(ServiceFailure::caused_by(e)))?
                {
                    return self
                        .run_scoped_action(session_id, id, controller, action, command)
                        .await;
                }
                if controller.is_some() {
                    return Err(HostError::Forbidden);
                }
                self.run_plugin_command(session_id, command, arguments)
                    .await?
            }
            operation @ (ClientRequestKind::InstallPlugin { .. }
            | ClientRequestKind::UpdatePlugins { .. }
            | ClientRequestKind::RemovePlugin { .. }
            | ClientRequestKind::SetPluginEnabled { .. }) => {
                let host = self.clone();
                let session = session_id.to_owned();
                // A client disconnect cannot detach a filesystem change from its reconciliation.
                let (event, needs_restart) =
                    tokio::spawn(async move { host.administer_plugin(&session, operation).await })
                        .await
                        .map_err(|e| HostError::Service(ServiceFailure::caused_by(e)))??;
                restart = needs_restart;
                event
            }
            other => {
                return Err(HostError::InvalidFrame(format!(
                    "UNSUPPORTED_REQUEST: {other:?}"
                )));
            }
        };
        let mut frames = vec![
            self.emit_event(
                session_id,
                ServerEvent {
                    request_id: request.request_id,
                    session: None,
                    kind: event,
                },
            )
            .await?,
        ];
        if restart && let Some(host) = &self.plugin_host {
            frames.push(
                self.emit_event(
                    session_id,
                    ServerEvent {
                        request_id: request.request_id,
                        session: None,
                        kind: ServerEventKind::PluginList(norte_code_wire::PluginList {
                            plugins: host.plugin_info(),
                        }),
                    },
                )
                .await?,
            );
        }
        Ok(frames)
    }

    async fn administer_plugin(
        &self,
        session_id: &str,
        operation: ClientRequestKind,
    ) -> Result<(ServerEventKind, bool), HostError> {
        let adapter = self.plugin_host.clone();
        let _guard = match &adapter {
            Some(a) => Some(a.administration().await),
            None => None,
        };
        let disk = match operation {
            ClientRequestKind::InstallPlugin { url, package, all } => {
                self.install_plugin(session_id, url, package, all).await
            }
            ClientRequestKind::UpdatePlugins { name } => self.update_plugins(name).await,
            ClientRequestKind::RemovePlugin { name } => remove_plugin(name).await,
            ClientRequestKind::SetPluginEnabled { name, enabled } => {
                set_plugin_enabled(name, enabled).await
            }
            _ => {
                return Err(HostError::InvalidFrame(
                    "not a plugin administration request".into(),
                ));
            }
        };
        let Some(adapter) = adapter else {
            return disk.map(|event| (event, false));
        };
        let service = self.runtime.service.clone();
        let live = tokio::task::spawn_blocking(move || {
            adapter.reconcile_installed(|p| {
                service
                    .publish_plugin_resources(
                        p.tools.functions.clone(),
                        p.tools.origins.clone(),
                        norte_code_wire::catalog::Providers {
                            providers: p.catalogue.providers.clone(),
                        },
                        norte_code_wire::catalog::Models {
                            models: p.catalogue.models.clone(),
                        },
                    )
                    .map_err(|e| e.to_string())
            })
        })
        .await
        .map_err(|e| HostError::Service(ServiceFailure::caused_by(e)))?;
        match (disk, live) {
            (Ok(event), Ok(report)) => Ok((event, !report.restart_required.is_empty())),
            (Err(err), Ok(_)) => Err(err),
            (disk, Err(err)) => Err(HostError::Service(ServiceFailure::message(format!(
                "{}; active plugin publication failed: {err}",
                disk.map_or_else(|e| e.to_string(), |_| "plugin files updated".to_owned())
            )))),
        }
    }

    async fn install_plugin(
        &self,
        session_id: &str,
        url: String,
        package: Option<String>,
        all: bool,
    ) -> Result<ServerEventKind, HostError> {
        let (steps, mut progress) = tokio::sync::mpsc::unbounded_channel();
        let report = move |step: usize, total: usize, stage: &str| {
            let _ = steps.send((step, total, stage.to_owned()));
        };
        let work = tokio::task::spawn_blocking(move || {
            if all {
                install_all_plugins(&url, &report).map(|names| names.join(", "))
            } else {
                install_plugin(&url, package.as_deref(), &report)
            }
        });
        while let Some((step, total, stage)) = progress.recv().await {
            let _ = self
                .emit_event(
                    session_id,
                    crate::host::plugin_progress_event(
                        norte_code_wire::PluginProgressOperation::Install,
                        step,
                        total,
                        &stage,
                    ),
                )
                .await;
        }
        let result = work
            .await
            .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?
            .map_err(|message| HostError::Service(ServiceFailure::message(message)))?;
        Ok(ServerEventKind::PluginChanged(
            norte_code_wire::PluginChanged {
                operation: norte_code_wire::PluginChangeOperation::Installed,
                name: result,
            },
        ))
    }

    async fn update_plugins(&self, name: Option<String>) -> Result<ServerEventKind, HostError> {
        let result = tokio::task::spawn_blocking(move || update_plugins(name.as_deref()))
            .await
            .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?
            .map_err(|message| HostError::Service(ServiceFailure::message(message)))?;
        let updated = summarize_plugin_updates(result)
            .map_err(|message| HostError::Service(ServiceFailure::message(message)))?;
        Ok(ServerEventKind::PluginChanged(
            norte_code_wire::PluginChanged {
                operation: norte_code_wire::PluginChangeOperation::Updated,
                name: updated,
            },
        ))
    }

    async fn run_plugin_command(
        &self,
        session_id: &str,
        command: String,
        arguments: Vec<String>,
    ) -> Result<ServerEventKind, HostError> {
        let plugin_host = self
            .plugin_host
            .as_ref()
            .ok_or_else(|| {
                HostError::Service(ServiceFailure::message("plugin commands are unavailable"))
            })?
            .clone();
        let session = norte_code_wire::SessionKey::new(session_id);
        let service = self.service_for_session(session_id).ok();
        let invocation = service.as_ref().and_then(|service| {
            let spec = service.session_spec(&session)?;
            let view = norte_code_plugin_host::SessionView {
                title: service.session_title(&session),
                context_usage: service.session_context(&session),
            };
            Some(norte_code_plugin_host::invocation(
                PluginSelection {
                    session: Some(session),
                    provider: Some(spec.provider),
                    model: Some(spec.model),
                },
                view,
            ))
        });
        let command_for_run = command.clone();
        let output = tokio::task::spawn_blocking(move || {
            plugin_host.execute_command(&command_for_run, &arguments, invocation.as_ref())
        })
        .await
        .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?
        .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?;
        Ok(ServerEventKind::PluginCommandCompleted(
            norte_code_wire::PluginCommandCompleted {
                command,
                message: output.message,
                presentation: None,
            },
        ))
    }
}

async fn remove_plugin(name: String) -> Result<ServerEventKind, HostError> {
    tokio::task::spawn_blocking({
        let name = name.clone();
        move || norte_code_plugin_host::remove_plugin(&name)
    })
    .await
    .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?
    .map_err(|message| HostError::Service(ServiceFailure::message(message)))?;
    Ok(ServerEventKind::PluginChanged(
        norte_code_wire::PluginChanged {
            operation: norte_code_wire::PluginChangeOperation::Removed,
            name,
        },
    ))
}

async fn set_plugin_enabled(name: String, enabled: bool) -> Result<ServerEventKind, HostError> {
    tokio::task::spawn_blocking({
        let name = name.clone();
        move || norte_code_plugin_host::set_plugin_enabled(&name, enabled)
    })
    .await
    .map_err(|error| HostError::Service(ServiceFailure::caused_by(error)))?
    .map_err(|message| HostError::Service(ServiceFailure::message(message)))?;
    let operation = if enabled {
        norte_code_wire::PluginChangeOperation::Enabled
    } else {
        norte_code_wire::PluginChangeOperation::Disabled
    };
    Ok(ServerEventKind::PluginChanged(
        norte_code_wire::PluginChanged { operation, name },
    ))
}
