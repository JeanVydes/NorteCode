//! Legacy delegation declarations follow the effective profile and session relationships.
use crate::service::{
    Config, Service, ServiceError, ToolSelection, configuration::RuntimeConfiguration, subagents,
};
use norte::ToolRegistry;
use norte_code_wire::SessionKey;
use std::sync::Arc;

use subagents::SubagentTool;

impl Service {
    /// Registers the delegating tools (RFC 8.2.5–8.2.9) over the shared
    /// child registry: they are what the parent uses to look at, talk to,
    /// stop and wait for the children `spawn_agent` made.
    pub(super) fn register_delegator_tools(
        &self,
        tools: &mut ToolRegistry,
        selection: &ToolSelection,
        session: Option<&SessionKey>,
        config: &Config,
        snapshot: &RuntimeConfiguration,
    ) -> Result<(), ServiceError> {
        use subagents::{
            AskDelegator, DeleteAgent, InspectAgent, ListAgents, MessageAgent, StopAgent, WaitAgent,
        };

        // Discovery is advisory. Final delegation still revalidates scope, quotas,
        // generation and profile permissions when the executor handles a call.
        let bound = session.is_some_and(|key| {
            self.sessions
                .read(key, |r| r.durable.agent_binding.is_some())
                .unwrap_or(false)
        });
        let delegated = config
            .delegates
            .iter()
            .any(|name| name == &config.id || (!bound && snapshot.profile(name).is_some()));
        if session
            .and_then(|key| self.parent_of(key))
            .is_some_and(|parent| self.sessions.read(&parent, |_| ()).is_some())
        {
            self.register_tool(
                tools,
                selection,
                AskDelegator::new(Arc::clone(&self.delegation_ports.commands.ask))
                    .into_declaration(),
            )?;
        }
        if delegated {
            let spawn = SubagentTool::new(
                self.delegation_ports.runner.clone(),
                Arc::clone(&self.jobs),
                Arc::clone(&self.detaches),
                Arc::clone(&self.delegation_ports.spawn),
            );
            self.register_tool(tools, selection, spawn.into_delegation_declaration())?;
        }
        // After configuration removes delegates a parent must still be able to
        // inspect or settle existing children, including the restored registry.
        // Access only the parent's bucket; don't clone transcripts or job results.
        if !delegated
            && !session.is_some_and(|key| {
                self.children
                    .children
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get(key)
                    .is_some_and(|rows| !rows.is_empty())
            })
        {
            return Ok(());
        }

        self.register_tool(
            tools,
            selection,
            InspectAgent::new(Arc::clone(&self.delegation_ports.commands.inspect))
                .into_declaration(),
        )?;
        self.register_tool(
            tools,
            selection,
            MessageAgent::new(Arc::clone(&self.delegation_ports.commands.message))
                .into_declaration(),
        )?;
        self.register_tool(
            tools,
            selection,
            StopAgent::new(Arc::clone(&self.delegation_ports.commands.stop)).into_declaration(),
        )?;
        self.register_tool(
            tools,
            selection,
            DeleteAgent::new(Arc::clone(&self.delegation_ports.commands.delete)).into_declaration(),
        )?;
        self.register_tool(
            tools,
            selection,
            WaitAgent::new(Arc::clone(&self.delegation_ports.commands.wait)).into_declaration(),
        )?;
        self.register_tool(
            tools,
            selection,
            ListAgents::new(Arc::clone(&self.delegation_ports.commands.list)).into_declaration(),
        )?;
        Ok(())
    }
}
