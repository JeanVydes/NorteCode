//! One of the service's domains, as `impl Service` blocks.
//!
//! Child modules see the service's private fields, so a domain owns its
//! behaviour here while the state stays in one place.

use std::sync::{Arc, PoisonError};
use std::time::Duration;

use crate::skills::{SkillResourceTool, SkillScriptConfig, SkillScriptTool, SkillTool};
use crate::tools::{GrepTool, TodoTool};
use norte::{ToolArgs, ToolDeclaration, ToolRegistry};
use norte_tools::{EditTool, ReadLimits, ShellLimits, ShellRequest, ShellTool, WriteTool};

use norte_code_wire::{PluginId, SessionKey};

use crate::ServiceError;

use self::approvals::{ToolIdentities, ToolIdentity};
use self::environment::ToolEnvironment;

use self::subagents::SubagentTool;
use background::ShellCalls;
use confined_runner::ConfinedRunner;
use effects::journalled;
use manage::ManageJobs;
use plans::PlanTool;
use plugin_messages::PluginMessagePolicy;
use sandbox::SandboxRunner;
use tooling::{RecordingFunction, recording_tool};

#[allow(clippy::wildcard_imports)]
use super::*;

impl Service {
    /// Registers one rich tool with the activity recorder attached.
    ///
    /// A tool the configuration disables is not registered at all: it is not in
    /// the schema the model is handed, not in the request, and not in the
    /// registry a call is looked up in. Refusing the call after the model made
    /// it would cost a round trip and teach it nothing, and the declarations are
    /// what the prompt pays for on every request.
    ///
    /// The name is read from the declaration, which is the name the model calls,
    /// so one list covers the host's own tools and the MCP servers' alike.
    pub(super) fn register_tool<A>(
        &self,
        tools: &mut ToolRegistry,
        selection: &ToolSelection,
        declaration: ToolDeclaration<A>,
    ) -> Result<(), ServiceError>
    where
        A: ToolArgs + serde::de::DeserializeOwned + std::fmt::Debug + 'static,
    {
        if !selection.allows(declaration.name) {
            return Ok(());
        }
        // Two gates: whether a crash may already have run the call, then the
        // tool's own confine, which is on its file system or its runner.
        // SessionPolicy authorizes the registered identity at final dispatch.
        let declaration = journalled(declaration, Arc::clone(&self.effects));
        let recorded = recording_tool(declaration, Arc::clone(&self.activity));
        tools.register(Arc::new(recorded))?;
        Ok(())
    }
    /// Existing sessions keep their selection so their tool prefix does not
    /// change on configuration reload. New sessions use the current profile.
    pub(super) fn tool_selection_for(&self, session: Option<&SessionKey>) -> ToolSelection {
        session
            .and_then(|key| {
                self.sessions
                    .read(key, |record| record.durable.tool_selection.clone())
            })
            .unwrap_or_else(|| self.configured_tool_selection())
    }

    pub(super) fn configured_tool_selection(&self) -> ToolSelection {
        super::tool_selection::configured(&self.config().tools)
    }
}

/// Rebuilds a declaration with the environment note appended.
///
/// The declaration's description is a `&'static str`, and a registry is built
/// per session, so the composed text is built once per process and shared:
/// leaking one string per build would be a leak per turn.
fn with_environment_note<A>(
    declaration: ToolDeclaration<A>,
    environment: &ToolEnvironment,
) -> ToolDeclaration<A>
where
    A: ToolArgs + serde::de::DeserializeOwned + std::fmt::Debug + 'static,
{
    static SHELL: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    let description = SHELL.get_or_init(|| {
        Box::leak(format!("{}\n\n{}", declaration.description, environment.note()).into_boxed_str())
    });
    ToolDeclaration {
        description,
        ..declaration
    }
}

impl Service {
    /// The shell, and the manager for the jobs it can leave behind.
    ///
    /// One shell with one set of limits: the sandbox, the secrets, the output
    /// bounds and the time bound are the same whether a call is waited for or let
    /// go of, and `detach` on the request is what says which.
    pub(super) fn register_shell(
        &self,
        tools: &mut ToolRegistry,
        selection: &ToolSelection,
        config: &Config,
    ) -> Result<(), ServiceError> {
        let environment = ToolEnvironment::from_process();
        let env = environment.variables();
        // One set of limits for both shapes: the host's config decides whether
        // a requested zero is granted, and the detached job reports that same
        // decision in its limits.
        let configured = &config.tools.shell_limits;
        let limits = ShellLimits {
            max_model_bytes: config.tools.command_max_model_bytes,
            allow_indefinite: configured.allow_indefinite,
            default_timeout: Duration::from_millis(configured.default_timeout_ms),
            max_timeout: Duration::from_millis(configured.max_timeout_ms),
            ..ShellLimits::default()
        };
        let secrets = self.redactions();
        // One builder for both, so nothing but the flag can drift apart.
        let build = |limits: ShellLimits| -> ToolDeclaration<ShellRequest> {
            let shell = ShellTool::new()
                .with_limits(limits)
                .with_env(env.clone())
                .with_secrets(secrets.clone())
                .with_blobs(Arc::clone(&self.blobs));
            // The shell's `cwd` is the one path argument it carries, so it
            // meets the same confine as the file tools' paths. The sandbox is
            // the inner runner: the confine decides whether the process may
            // start there, and the sandbox decides what it can reach.
            let runner: Arc<dyn norte_tools::CommandRunner> =
                if config.tools.confinement.sandbox.enabled {
                    Arc::new(SandboxRunner::new(
                        &self.workspace_root,
                        &config.tools.confinement.sandbox,
                    ))
                } else {
                    Arc::new(norte_tools::LocalRunner)
                };
            shell
                .with_runner(Arc::new(ConfinedRunner::new(
                    runner,
                    self.workspace_root.clone(),
                    config.tools.confinement.workspace_only,
                )))
                .into_declaration()
        };
        // One shell. Whether a call holds the turn or is let go of is the
        // request's `detach` field, so there is nothing here to keep in step:
        // the sandbox, the secrets, the output bounds and the limits are one
        // set, and the flag is the only thing that differs.
        // The shell clears the environment, so what a command may rely on has
        // to be in the text the model reads, not in this process.
        let command = with_environment_note(build(limits), &environment);
        let command = ShellCalls::declaration_with_limits(
            command,
            limits,
            Arc::clone(&self.jobs),
            Arc::clone(&self.steering),
            Arc::clone(&self.detaches),
            Arc::clone(&self.delegation_ports.jobs),
        );
        self.register_tool(tools, selection, command)?;
        self.register_tool(
            tools,
            selection,
            ManageJobs::new(Arc::clone(&self.jobs)).into_declaration(),
        )?;
        Ok(())
    }
    /// Registers the delegating tools (RFC 8.2.5–8.2.9) over the shared
    /// child registry: they are what the parent uses to look at, talk to,
    /// stop and wait for the children `spawn_agent` made.
    pub(super) fn register_delegator_tools(
        &self,
        tools: &mut ToolRegistry,
        selection: &ToolSelection,
    ) -> Result<(), ServiceError> {
        use subagents::{
            AskDelegator, DeleteAgent, InspectAgent, ListAgents, MessageAgent, StopAgent, WaitAgent,
        };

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
        self.register_tool(
            tools,
            selection,
            AskDelegator::new(Arc::clone(&self.delegation_ports.commands.ask)).into_declaration(),
        )?;
        Ok(())
    }
    /// The tool registry every engine shares, rebuilt cheaply per turn because
    /// Norte's registry is immutable and not cloneable.
    ///
    /// Public so a host can report what the model can reach without asking the
    /// engine, which is what `/debug` shows.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError`] when a declaration is invalid or a name is
    /// already taken.
    #[allow(clippy::too_many_lines)]
    pub fn tools(&self, session: Option<&SessionKey>) -> Result<ToolRegistry, ServiceError> {
        let selection = self.tool_selection_for(session);
        let config = session
            .map(|key| self.profile_for_session(key))
            .transpose()?
            .unwrap_or_else(|| self.config());
        self.tools_with(&selection, session, &config)
    }

    /// The registry a tool selection produces.
    ///
    /// `tools` is this with the session's selection; a listing that wants to
    /// know what a *profile* would reach builds its selection and asks here,
    /// so the answer comes from the same registration rules.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError`] when a declaration is invalid or a name is
    /// already taken.
    #[allow(clippy::too_many_lines)]
    pub(super) fn tools_with(
        &self,
        selection: &ToolSelection,
        session: Option<&SessionKey>,
        config: &Config,
    ) -> Result<ToolRegistry, ServiceError> {
        self.registered_tools(selection, session, config)
            .map(|(tools, _)| tools)
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn registered_tools(
        &self,
        selection: &ToolSelection,
        session: Option<&SessionKey>,
        config: &Config,
    ) -> Result<(ToolRegistry, ToolIdentities), ServiceError> {
        self.registered_tools_in(selection, session, config, &self.configuration.active())
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn registered_tools_in(
        &self,
        selection: &ToolSelection,
        session: Option<&SessionKey>,
        config: &Config,
        snapshot: &super::configuration::RuntimeConfiguration,
    ) -> Result<(ToolRegistry, ToolIdentities), ServiceError> {
        let mut ceiling = selection.clone();
        ceiling.restrict(&config.tools.enabled, &config.tools.disabled);
        let selection = &ceiling;
        let mut tools = ToolRegistry::new();
        let read_limits = &config.tools.read_limits;
        let limits = ReadLimits {
            max_file_bytes: usize::try_from(read_limits.max_file_bytes).unwrap_or(usize::MAX),
            max_output_bytes: usize::try_from(read_limits.max_output_bytes).unwrap_or(usize::MAX),
            max_lines: read_limits.max_lines,
            max_matches: read_limits.max_matches,
            max_line_width: read_limits.max_line_width,
        };
        // The read is the host's own: text pages like Norte's tool, and an
        // image becomes a user message the model can see, or a failed call.
        let capabilities = session
            .map(|key| self.effective_spec_at(key, snapshot))
            .transpose()?
            .flatten()
            .map(|spec| spec.capabilities)
            .unwrap_or_default();
        // One file system for the three file tools: the same confines decide
        // where a path lands, whether the read is the host's text or image
        // path, a write or an edit.
        let files: Arc<dyn norte_tools::files::FileSystem> =
            Arc::new(confined_files::ConfinedFileSystem::local(
                self.workspace_root.clone(),
                config.tools.confinement.workspace_only,
            ));
        let read = image_read::ImageReadTool::new(
            &limits,
            Arc::clone(&files),
            Arc::clone(&self.blobs),
            Arc::clone(&self.plugin_messages),
            capabilities,
            read_limits.max_file_bytes,
            self.redactions(),
        );
        self.register_tool(&mut tools, selection, read.into_declaration())?;
        self.register_tool(
            &mut tools,
            selection,
            WriteTool::new()
                .with_file_system(Arc::clone(&files))
                .into_declaration(),
        )?;
        self.register_tool(
            &mut tools,
            selection,
            EditTool::new().with_file_system(files).into_declaration(),
        )?;
        self.register_tool(
            &mut tools,
            selection,
            PlanTool::new(Arc::clone(&self.plans)).into_declaration(),
        )?;
        self.register_shell(&mut tools, selection, config)?;
        self.register_tool(
            &mut tools,
            selection,
            GrepTool::new(&self.workspace_root)
                .with_workspace(crate::tools::Workspace::new(
                    self.workspace_root.clone(),
                    config.tools.confinement.workspace_only,
                ))
                .into_declaration(),
        )?;
        let scoped = self.scoped_model_tools();
        // Embedded runtimes and existing configurations retain their old tool until the
        // operator selects a replacement. A selected strategy never falls back on denial.
        let legacy = TodoTool::new(Arc::clone(&self.todo)).into_declaration();
        if !scoped.iter().any(|entry| entry.selects(TodoTool::NAME)) {
            self.register_tool(&mut tools, selection, legacy)?;
        }
        let subagent = SubagentTool::new(
            self.delegation_ports.runner.clone(),
            Arc::clone(&self.jobs),
            Arc::clone(&self.detaches),
            Arc::clone(&self.delegation_ports.spawn),
        );
        self.register_tool(
            &mut tools,
            selection,
            subagent.into_delegation_declaration(),
        )?;
        self.register_delegator_tools(&mut tools, selection)?;

        if config.skills.enabled {
            let limits = config.skills.limits;
            let skills = if config.skills == snapshot.default_profile().skills {
                snapshot.skills.clone()
            } else {
                Arc::new(super::skills::discover_skills(config, &self.workspace_root))
            };
            let gates = self
                .plugin_configuration
                .get()
                .map_or_else(Vec::new, |host| {
                    host.tool_gates(
                        norte_code_plugin_api::tool_gate::GateSurface::Skills,
                        &config.plugins,
                    )
                });
            let skills = if gates.is_empty() {
                skills
            } else {
                Arc::new(skills.select(|skill| {
                    gates
                        .iter()
                        .all(|gate| gate.retain_skill(&skill.allowed_tools))
                }))
            };
            self.register_tool(
                &mut tools,
                selection,
                SkillTool::new(Arc::clone(&skills)).into_declaration(),
            )?;
            self.register_tool(
                &mut tools,
                selection,
                SkillResourceTool::new(Arc::clone(&skills)).into_declaration(),
            )?;
            if config.skills.allow_scripts {
                self.register_tool(
                    &mut tools,
                    selection,
                    SkillScriptTool::new(
                        Arc::clone(&skills),
                        SkillScriptConfig::for_limits(self.workspace_root.clone(), limits),
                    )
                    .into_declaration(),
                )?;
            }
        }

        // The MCP tools were wrapped when the servers connected; registering
        // them here is what puts them in front of the model.
        let mut identities: ToolIdentities = tools
            .specs()
            .into_iter()
            .map(|spec| {
                let id = ToolIdentity::builtin(spec.name.as_str());
                (spec.name, id)
            })
            .collect();
        let mcp_tools = self
            .mcp_servers
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&config.id)
            .map(|group| {
                group
                    .servers
                    .iter()
                    .filter(|s| {
                        s.active
                            && config.mcp_servers.get(&s.name).is_some_and(|desired| {
                                desired.enabled
                                    && s.matches(
                                        desired,
                                        Duration::from_millis(config.mcp_limits.request_timeout_ms),
                                    )
                            })
                    })
                    .flat_map(|s| {
                        s.tools
                            .iter()
                            .map(|tool| (s.name.clone(), s.generation(), Arc::clone(tool)))
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        for (owner, generation, tool) in mcp_tools {
            // An MCP tool is named by its server: `server__tool`: and the
            // configuration disables it by that same name, so one list covers
            // the host's tools and the servers' alike.
            if !selection.allows(tool.name()) {
                continue;
            }
            identities.insert(
                norte::ToolName::new(tool.name())?,
                ToolIdentity::mcp(&owner, generation, tool.as_ref())?,
            );
            tools.register(tool)?;
        }

        // Plugin tools are declared by the plugin and registered here, on the
        // host side. They join the same registry as the built-ins, so the model
        // sees one tool list and a call follows the same approval and audit path.
        let origins = snapshot.plugin_origins();
        let policy = PluginMessagePolicy::new(config);
        for tool in snapshot.plugin_tools().iter().cloned() {
            if !selection.allows(tool.name()) {
                continue;
            }
            let plugin_id = PluginId::new(
                origins
                    .get(tool.name())
                    .cloned()
                    .unwrap_or_else(|| tool.name().to_owned()),
            );
            identities.insert(
                norte::ToolName::new(tool.name())?,
                ToolIdentity::plugin(plugin_id.as_str(), tool.as_ref())?,
            );
            tools.register(Arc::new(RecordingFunction::new(
                tool,
                Arc::clone(&self.activity),
                Arc::clone(&self.plugin_messages),
                plugin_id,
                policy.clone(),
                Arc::clone(&self.blobs),
            )))?;
        }
        self.register_session_extensions(
            &scoped,
            selection,
            session,
            config,
            snapshot.revision(),
            (&mut tools, &mut identities),
        )?;
        Ok((tools, identities))
    }

    pub(super) fn uses_legacy_task_tool(&self) -> bool {
        !self
            .scoped_model_tools()
            .iter()
            .any(|entry| entry.selects(TodoTool::NAME))
    }

    fn scoped_model_tools(&self) -> Vec<super::model_tools::ModelToolRegistration> {
        self.plugin_configuration
            .get()
            .map_or_else(Vec::new, |host| host.session_tools())
    }

    fn register_session_extensions(
        &self,
        registrations: &[super::model_tools::ModelToolRegistration],
        selection: &ToolSelection,
        session: Option<&SessionKey>,
        config: &Config,
        revision: u64,
        (tools, identities): (&mut ToolRegistry, &mut ToolIdentities),
    ) -> Result<(), ServiceError> {
        let lease = session.and_then(|key| self.turns.preparing_or_running_lease(key));
        let policy = PluginMessagePolicy::new(config);
        for registration in registrations {
            if !registration.visible(config) || !selection.allows(registration.name()) {
                continue;
            }
            let owner = registration.owner().clone();
            let tool = registration.bind(session, lease.clone(), revision);
            identities.insert(
                norte::ToolName::new(tool.name())?,
                ToolIdentity::plugin(owner.as_str(), tool.as_ref())?,
            );
            tools.register(Arc::new(RecordingFunction::new(
                tool,
                Arc::clone(&self.activity),
                Arc::clone(&self.plugin_messages),
                owner,
                policy.clone(),
                Arc::clone(&self.blobs),
            )))?;
        }
        Ok(())
    }
}
