//! One edit to an agent's own settings, as the service applies it.
//!
//! The edit is a subset: it names the field it changes, so applying it reads
//! the current configuration, replaces that field, and writes the agent back.
//! Approvals and MCP reach `service.json`, which a restart reads; compaction is
//! also applied to the configuration in force, so the change is live.

use norte_code_config::{
    ConfinementEdit, McpEdit, edit_agent_mcp, set_agent_compaction, set_agent_confinement,
};
use norte_code_wire::{AgentEdit, RuleScope};

use super::{Service, ServiceError};

impl Service {
    /// Applies one agent edit and answers the agent as it now stands.
    ///
    /// # Errors
    ///
    /// Returns the config error when the agent or a server is unknown or the
    /// file cannot be written, and a delegation error for an approval edit on
    /// a session that does not exist.
    pub(super) async fn configure_agent(
        &self,
        request_id: u64,
        agent_id: &str,
        change: &AgentEdit,
    ) -> Result<super::EventStream, ServiceError> {
        let agent = if agent_id.is_empty() {
            self.config().id
        } else {
            agent_id.to_owned()
        };
        let path = norte_code_config::agent_config_path(self.config_path().as_deref()).ok_or_else(
            || {
                ServiceError::Approval(
                    "no config path; set --config before editing an agent".to_owned(),
                )
            },
        )?;
        let mcp_changed = self.apply_agent_edit(&agent, &path, change).await?;
        if mcp_changed {
            return Ok(self.mcp_list_event(request_id, &agent));
        }
        Ok(super::mapping::single(
            request_id,
            None,
            norte_code_wire::ServerEventKind::CatalogUpdated(norte_code_wire::CatalogUpdated {
                models: 0,
            }),
        ))
    }

    fn require_profile_session(
        &self,
        agent: &str,
        session: Option<&norte_code_wire::SessionKey>,
    ) -> Result<(), ServiceError> {
        let key = session
            .ok_or_else(|| ServiceError::Approval("no session for profile approval".to_owned()))?;
        if self.profile_for_session(key)?.id != agent {
            return Err(ServiceError::Approval(
                "session belongs to another profile".to_owned(),
            ));
        }
        Ok(())
    }

    /// Applies one edit and refreshes whatever it changed.
    async fn apply_agent_edit(
        &self,
        agent: &str,
        path: &std::path::Path,
        change: &AgentEdit,
    ) -> Result<bool, ServiceError> {
        let _edit = match change {
            AgentEdit::Approval { .. } | AgentEdit::ForgetApproval { .. } => None,
            AgentEdit::Mcp { .. }
            | AgentEdit::Confinement { .. }
            | AgentEdit::Compaction { .. } => Some(self.profile_edit.lock().await),
        };
        let mut mcp_changed = false;
        match change {
            AgentEdit::Approval {
                tool,
                allow,
                scope,
                session,
            } => {
                if *scope == RuleScope::Global {
                    self.edit_profile_approval(agent, tool, (*allow).into())
                        .await?;
                } else {
                    self.require_profile_session(agent, session.as_ref())?;
                    self.set_approval_rule(session.as_ref(), tool, *allow, false)
                        .await?;
                }
            }
            AgentEdit::ForgetApproval {
                tool,
                scope,
                session,
            } => {
                if *scope == RuleScope::Global {
                    self.edit_profile_approval(
                        agent,
                        tool,
                        norte_code_config::ApprovalEdit::Forget,
                    )
                    .await?;
                } else {
                    self.require_profile_session(agent, session.as_ref())?;
                    self.forget_approval_rule(session.as_ref(), tool, false)
                        .await?;
                }
            }
            AgentEdit::Mcp { action } => {
                let edit = match action {
                    norte_code_wire::McpAction::Add {
                        server,
                        target,
                        enabled,
                    } => McpEdit::Add {
                        server: server.clone(),
                        target: target.clone(),
                        enabled: *enabled,
                    },
                    norte_code_wire::McpAction::Remove { server } => McpEdit::Remove {
                        server: server.clone(),
                    },
                    norte_code_wire::McpAction::SetEnabled { server, enabled } => {
                        McpEdit::SetEnabled {
                            server: server.clone(),
                            enabled: *enabled,
                        }
                    }
                };
                edit_agent_mcp(path, agent, &edit)?;
                self.reload_config()?;
                self.reload_mcp().await;
                mcp_changed = true;
            }
            AgentEdit::Confinement { setting } => {
                let edit = match setting {
                    norte_code_wire::ConfinementSetting::WorkspaceOnly { workspace_only } => {
                        ConfinementEdit::WorkspaceOnly(*workspace_only)
                    }
                    norte_code_wire::ConfinementSetting::Sandbox { sandbox } => {
                        ConfinementEdit::Sandbox(*sandbox)
                    }
                    norte_code_wire::ConfinementSetting::SandboxNetwork { network } => {
                        ConfinementEdit::SandboxNetwork(*network)
                    }
                };
                set_agent_confinement(path, agent, edit)?;
                self.reload_config()?;
            }
            AgentEdit::Compaction { setting } => {
                set_agent_compaction(path, agent, *setting)?;
                self.reload_config()?;
            }
        }
        Ok(mcp_changed)
    }
}
