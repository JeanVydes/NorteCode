//! Trusted session/profile rule editing and host-facing inspection.
use super::ToolStatus;
use crate::service::{Service, ServiceError, session_index::SessionRecord};
use norte_code_config::{ApprovalEdit, Config};
use norte_code_wire::SessionKey;

impl Service {
    /// Every tool the model can reach, with how a call to it is decided.
    ///
    /// The registry is the list, so a tool that failed to register is absent
    /// and one from an MCP server is present, which is what makes this the
    /// answer to "what can the model do right now". Each entry carries whether
    /// a call to it runs and where that rule comes from: `deny` before `allow`,
    /// which is the order the gate applies, and asking the service rather than
    /// reading the rules in the client is what keeps the two from disagreeing.
    ///
    /// A tool named only by a session rule is in the list when the session is
    /// the one it was set for, and a rule naming a tool the registry does not
    /// have is left out: a list of tools is not a list of names somebody typed.
    pub fn tool_rules(&self, session: Option<&SessionKey>) -> Vec<ToolStatus> {
        // A session that is not open has no session rules, and asking for them
        // is not an error: the list is what the *next* call meets, and a session
        // that was never opened has none.
        let session_id = session.and_then(|key| self.sessions.read(key, SessionRecord::id));
        let session_id = session_id.unwrap_or_default();
        // The list a client is shown is the one the session it is on was made
        // with, so `/tools` and the gate agree about what the model can reach.
        let config = match session.map(|key| self.profile_for_session(key)).transpose() {
            Ok(profile) => profile.unwrap_or_else(|| self.config()),
            Err(_) => return Vec::new(),
        };
        let Ok((tools, identities)) =
            self.registered_tools(&self.tool_selection_for(session), session, &config)
        else {
            return Vec::new();
        };
        let Ok(overlay) = self.session_approval_overlay(session) else {
            return Vec::new();
        };
        let mut statuses: Vec<ToolStatus> = tools
            .specs()
            .into_iter()
            .filter_map(|spec| {
                let identity = identities.get(&spec.name)?;
                let name = spec.name.to_string();
                Some(self.approval_rules.status(
                    session_id,
                    session.and_then(|key| self.turns.active(key)),
                    &name,
                    identity,
                    Some(&config.id),
                    overlay.as_ref(),
                ))
            })
            .collect();
        statuses.sort_by(|left, right| left.name.cmp(&right.name));
        statuses
    }
    /// Legacy built-in rule keys stay compatible with existing config files.
    /// External grants must bind the registered producer and native contract.
    fn approval_key(
        &self,
        session: Option<&SessionKey>,
        tool: &str,
    ) -> Result<String, ServiceError> {
        let profile = session
            .map(|key| self.profile_for_session(key))
            .transpose()?
            .unwrap_or_else(|| self.config());
        self.approval_key_for(&profile, session, tool)
    }

    pub(in crate::service) fn approval_key_for(
        &self,
        profile: &Config,
        session: Option<&SessionKey>,
        tool: &str,
    ) -> Result<String, ServiceError> {
        let (_, ids) = self.registered_tools(
            &super::super::tool_selection::configured(&profile.tools),
            session,
            profile,
        )?;
        Ok(ids
            .iter()
            .find(|(name, _)| name.as_str() == tool)
            .and_then(|(_, id)| id.external_key())
            .unwrap_or(tool)
            .to_owned())
    }

    /// Sets one rule for a session or the user config.
    ///
    /// A session rule is stored with the logical session, so it survives a
    /// restart. A global rule is written to the user config and replaces the
    /// opposite rule for the same tool. Setting an allow rule is also how a
    /// previous deny is revoked.
    ///
    /// # Errors
    ///
    /// Returns an error when the tool name is empty, the session is unknown, a
    /// session rule is requested without a session, or the config cannot be
    /// written.
    pub async fn set_approval_rule(
        &self,
        session: Option<&SessionKey>,
        tool: &str,
        allow: bool,
        global: bool,
    ) -> Result<(), ServiceError> {
        let tool = tool.trim();
        if tool.is_empty() {
            return Err(ServiceError::Approval(
                "the approval rule needs a tool name".to_owned(),
            ));
        }
        let key = self.approval_key(session, tool)?;
        let tool = key.as_str();
        if global {
            let profile = session
                .map(|key| self.profile_for_session(key))
                .transpose()?
                .unwrap_or_else(|| self.config());
            self.edit_profile_approval(&profile.id, tool, allow.into())
                .await?;
            return Ok(());
        }
        let session = session.ok_or_else(|| {
            ServiceError::Approval(
                "a session rule needs an open session; send a message first".to_owned(),
            )
        })?;
        self.persist_rule_edit(session, tool, allow.into()).await
    }
    /// Forgets a tool's rule.
    ///
    /// It is the third state a rule panel offers: a tool is allowed or denied,
    /// and "no rule" is what is left when neither is written down. The rule is
    /// removed from both sides: the live registry and the session or the
    /// config file: because a rule forgotten in memory and kept on disk comes
    /// back at the next restart.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError::Approval`] when the tool is unnamed or no
    /// session is open and the rule was a session's.
    pub async fn forget_approval_rule(
        &self,
        session: Option<&SessionKey>,
        tool: &str,
        global: bool,
    ) -> Result<(), ServiceError> {
        let tool = tool.trim();
        if tool.is_empty() {
            return Err(ServiceError::Approval(
                "the approval rule needs a tool name".to_owned(),
            ));
        }
        let key = self.approval_key(session, tool)?;
        let tool = key.as_str();
        if global {
            let profile = session
                .map(|key| self.profile_for_session(key))
                .transpose()?
                .unwrap_or_else(|| self.config());
            return self
                .edit_profile_approval(&profile.id, tool, norte_code_config::ApprovalEdit::Forget)
                .await;
        }
        let session = session.ok_or_else(|| {
            ServiceError::Approval(
                "a session rule needs an open session; send a message first".to_owned(),
            )
        })?;
        self.persist_rule_edit(session, tool, ApprovalEdit::Forget)
            .await
    }

    /// Persist a candidate under the same writer as checkpoints and compaction
    /// before publishing it to the gate. Failed or cancelled edits are never
    /// a reason to relax an already active rule.
    async fn persist_rule_edit(
        &self,
        key: &SessionKey,
        tool: &str,
        edit: ApprovalEdit,
    ) -> Result<(), ServiceError> {
        let _writer = self.sessions.writer(key).await?;
        let mut row = self
            .sessions
            .read(key, |r| {
                Self::stored_session(r, key, self.workspace_root.display().to_string())
            })
            .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
        row.allowed_tools.retain(|s| s != tool);
        row.denied_tools.retain(|s| s != tool);
        match edit {
            ApprovalEdit::Allow => row.allowed_tools.push(tool.to_owned()),
            ApprovalEdit::Deny => row.denied_tools.push(tool.to_owned()),
            ApprovalEdit::Forget => {}
        }
        self.directory.save_session(&row).await?;
        self.sessions.require_mut(key, |record| {
            self.approval_rules
                .load_session(record.id(), &row.denied_tools, &row.allowed_tools);
            record.durable.denied_tools = row.denied_tools;
            record.durable.allowed_tools = row.allowed_tools;
        })
    }
}
