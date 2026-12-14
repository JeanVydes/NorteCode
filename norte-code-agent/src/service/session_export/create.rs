//! Construct and persist a new owned session before first admission.
use super::{
    Accounting, DelegationLinks, DurableSession, EphemeralSession, ProtocolPhase, Service,
    ServiceError, SessionKey, SessionRecord, SessionTitleSource, Utc,
};
use crate::provider::ModelSpec as ProviderModelSpec;
use crate::service::{CreateSessionError, InputIdentity, SessionCreationStore};
use norte_code_core::directory::{SessionCreation, SessionCreationResult};
impl Service {
    pub(in crate::service) async fn create_session_with_settings(
        &self,
        title: Option<String>,
        system_prompt: &str,
        stored_spec: Option<ProviderModelSpec>,
        tool_selection: crate::service::ToolSelection,
        agent_profile: Option<String>,
        agent_binding: Option<norte_code_config::SessionAgentBinding>,
    ) -> Result<SessionKey, ServiceError> {
        self.create_session_with_grant(
            title,
            system_prompt,
            stored_spec,
            tool_selection,
            (agent_profile, agent_binding),
            None,
        )
        .await
    }
    pub(in crate::service) async fn create_session_with_grant(
        &self,
        title: Option<String>,
        system_prompt: &str,
        stored_spec: Option<ProviderModelSpec>,
        tool_selection: crate::service::ToolSelection,
        profile: (
            Option<String>,
            Option<norte_code_config::SessionAgentBinding>,
        ),
        fixed: Option<crate::provider::NativeGrant>,
    ) -> Result<SessionKey, ServiceError> {
        let (agent_profile, agent_binding) = profile;
        let binding_content = self.save_agent_binding(agent_binding.as_ref()).await?;
        // The system prompt is durable even when the profile has not selected a model.
        let session = if let Some(spec) = &stored_spec
            && fixed.is_none()
        {
            let engine = self.engine(spec, None)?;
            let session = engine.create().await?;
            engine
                .append_history(
                    session.id,
                    vec![norte::Message::system(system_prompt.to_owned())],
                )
                .await?;
            session
        } else {
            self.store.commit(initial_graph(system_prompt)).await?
        };
        let key = SessionKey::new(uuid::Uuid::new_v4().to_string());
        let record = self.initial_record(
            session.id,
            title,
            stored_spec,
            tool_selection,
            (agent_profile, agent_binding, binding_content),
            fixed,
        );
        self.sessions.register(key.clone(), record)?;
        self.persist(&key).await?;
        Ok(key)
    }

    fn initial_record(
        &self,
        id: norte::SessionId,
        title: Option<String>,
        stored_spec: Option<ProviderModelSpec>,
        tool_selection: crate::service::ToolSelection,
        profile: (
            Option<String>,
            Option<norte_code_config::SessionAgentBinding>,
            Option<norte::BlobId>,
        ),
        fixed: Option<crate::provider::NativeGrant>,
    ) -> SessionRecord {
        let (agent_profile, agent_binding, binding_content) = profile;
        let owner = agent_profile.unwrap_or_else(|| self.config().id.clone());
        SessionRecord::new(
            id,
            DurableSession {
                title,
                title_source: SessionTitleSource::User,
                spec: stored_spec,
                extension_state: norte_code_core::extension_state::ExtensionState::default(),
                input_receipts:
                    norte_code_core::session_stats::input_receipts::InputReceipts::default(),
                supervised_work: norte_code_core::supervised_work::WorkLedger::default(),
                child_messages: norte_code_core::supervised_work::MessageReceipts::default(),
                active_projection: None,
                prompt_revisions: Vec::new(),
                model_selection: norte_code_core::session_stats::ModelSelection::Profile,
                agent_profile: Some(owner),
                agent_binding,
                binding_content,
                pending_model: None,
                created_at: Utc::now(),
                reasoning: None,
                pending_reasoning: None,
                pinned_turn_ids: std::collections::HashSet::new(),
                // Optional child/legacy ceiling, not the active profile registry.
                tool_selection,
                denied_tools: Vec::new(),
                allowed_tools: Vec::new(),
                compacted_from: None,
                compaction_baseline: 0,
                turn_boundaries: Vec::new(),
                pending_terminal_turn: None,
                pending_public_id: None,
                rewound_history: Vec::new(),
                imported_from: None,
                imported_suspended: false,
                archived: false,
                delegation: DelegationLinks {
                    parent_client: None,
                    parent_tool_call_id: None,
                    child_lifetime: None,
                    child_terminal: None,
                    depth: 0,
                },
                accounting: Accounting::default(),
            },
            EphemeralSession {
                fixed_text: fixed.is_some(),
                fixed_grant: fixed,
                phase: ProtocolPhase::Idle,
                ..EphemeralSession::default()
            },
        )
    }

    /// Create one registered root, including its owner and exact retry receipt.
    /// The trusted host must use this service's own database, authorize the
    /// profile first and re-check ownership before granting any attachment.
    ///
    /// # Errors
    /// Rejects unknown profiles, conflicts and uncertain publication. If the
    /// durable transaction outlived its waiter, reload before attaching.
    pub async fn start_owned_session(
        &self,
        profile: String,
        identity: InputIdentity,
        store: &dyn SessionCreationStore,
    ) -> Result<SessionKey, CreateSessionError> {
        let state = self.configuration.active();
        let host = state.profile(&profile).ok_or(CreateSessionError::Denied)?;
        let (spec, system) = self
            .initial_settings(&state, host, host)
            .map_err(|_| CreateSessionError::Denied)?;
        let graph = initial_graph(system);
        let key = SessionKey::new(uuid::Uuid::new_v4().to_string());
        let record = self.initial_record(
            graph.session_id,
            None,
            spec,
            crate::service::ToolSelection::default(),
            (Some(profile.clone()), None, None),
            None,
        );
        let row = Self::stored_session(&record, &key, self.workspace_root.display().to_string());
        let creation = SessionCreation {
            issuer: identity.issuer,
            profile,
            invocation: identity.invocation,
            fingerprint: identity.fingerprint,
        };
        let _lease = self
            .configuration
            .reserve(&state)
            .map_err(|_| CreateSessionError::Denied)?;
        match store.create_owned_session(&creation, &row, graph).await? {
            SessionCreationResult::Created => {
                self.sessions
                    .register(key.clone(), record)
                    .map_err(|_| CreateSessionError::OutcomeUnknown)?;
                Ok(key)
            }
            SessionCreationResult::Existing(original) => {
                if self.stored_agent_profile(&original) != Some(Some(creation.profile))
                    || self.has_bound_agent_definition(&original)
                {
                    return Err(CreateSessionError::OutcomeUnknown);
                }
                Ok(original)
            }
        }
    }
}

fn initial_graph(system_prompt: &str) -> crate::runtime::Commit {
    let root =
        crate::runtime::Node::message(norte::Message::system(system_prompt.to_owned()), None);
    crate::runtime::Commit {
        session_id: crate::runtime::Session::new().id,
        expected_version: None,
        head: Some(root.id),
        nodes: vec![root],
        phase: crate::runtime::Phase::Idle,
        turn: 0,
        metadata: None,
    }
}
