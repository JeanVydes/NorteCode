//! Construct and persist a new owned session before first admission.
use super::{
    Accounting, DelegationLinks, DurableSession, EphemeralSession, ProtocolPhase, Service,
    ServiceError, SessionKey, SessionRecord, SessionTitleSource, Utc,
};
use crate::provider::ModelSpec as ProviderModelSpec;
impl Service {
    #[allow(clippy::too_many_lines)]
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
    #[allow(clippy::too_many_lines)]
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
            let session = crate::runtime::Session::new();
            let root = crate::runtime::Node::message(
                norte::Message::system(system_prompt.to_owned()),
                None,
            );
            let head = root.id;
            self.store
                .commit(crate::runtime::Commit {
                    session_id: session.id,
                    expected_version: None,
                    nodes: vec![root],
                    head: Some(head),
                    phase: crate::runtime::Phase::Idle,
                    turn: 0,
                    metadata: None,
                })
                .await?
        };
        let key = SessionKey::new(uuid::Uuid::new_v4().to_string());
        let owner = agent_profile.unwrap_or_else(|| self.config().id.clone());
        let record = SessionRecord::new(
            session.id,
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
        );
        self.sessions.register(key.clone(), record)?;
        self.persist(&key).await?;
        Ok(key)
    }
}
