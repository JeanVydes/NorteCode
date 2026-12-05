//! One of the service's domains, as `impl Service` blocks.
//!
//! The parent's imports are in scope through `super`, so the domain
//! names types the same way the service does.

use super::turn_media::unsupported_attachment;
#[allow(unused_imports)]
#[allow(clippy::wildcard_imports)]
use super::*;

impl Service {
    /// Replaces every session name in a request with the session it names.
    ///
    /// The only place a short name becomes a full one. It is a match over the
    /// request rather than a method on it so the protocol crate stays free of
    /// the service's session table, and every arm that carries a
    /// [`SessionKey`] is listed: one that is missed would keep answering
    /// "unknown" for a name the footer shows.
    #[allow(clippy::too_many_lines)] // one arm per request variant, which is the enum.
    pub(crate) fn canonical(
        &self,
        kind: norte_code_wire::ClientRequestKind,
    ) -> Result<norte_code_wire::ClientRequestKind, ServiceError> {
        use norte_code_wire::ClientRequestKind as Kind;
        let resolve = |key: SessionKey| self.resolve_key(&key);
        Ok(match kind {
            Kind::ForkSession {
                session,
                title,
                from_turn_id,
                inclusive,
                carry_usage,
                agent_id,
                include,
            } => Kind::ForkSession {
                session: resolve(session)?,
                title,
                from_turn_id,
                inclusive,
                carry_usage,
                agent_id,
                include,
            },
            Kind::RenameSession { session, title } => Kind::RenameSession {
                session: resolve(session)?,
                title,
            },
            Kind::DeleteSession { session } => Kind::DeleteSession {
                session: resolve(session)?,
            },
            Kind::SendMessage {
                session,
                text,
                attachments,
                budget,
                reasoning,
                output,
                response_format,
                metadata,
                replay,
            } => Kind::SendMessage {
                session: session.map(resolve).transpose()?,
                text,
                attachments,
                budget,
                reasoning,
                output,
                response_format,
                metadata,
                replay,
            },
            Kind::CancelTurn { session } => Kind::CancelTurn {
                session: resolve(session)?,
            },
            Kind::StopJobs { session, id } => Kind::StopJobs {
                session: resolve(session)?,
                id,
            },
            Kind::DetachTurn { session } => Kind::DetachTurn {
                session: resolve(session)?,
            },
            Kind::ListJobs { session } => Kind::ListJobs {
                session: resolve(session)?,
            },
            Kind::Resume { session, replay } => Kind::Resume {
                session: resolve(session)?,
                replay,
            },
            Kind::SetModel {
                session,
                provider,
                model,
            } => Kind::SetModel {
                session: resolve(session)?,
                provider,
                model,
            },
            Kind::SetReasoning {
                session,
                scope,
                reasoning,
            } => Kind::SetReasoning {
                session: resolve(session)?,
                scope,
                reasoning,
            },
            Kind::SetBudget { session, budget } => Kind::SetBudget {
                session: resolve(session)?,
                budget,
            },
            Kind::Compact { session } => Kind::Compact {
                session: resolve(session)?,
            },
            Kind::SessionCompact {
                session,
                strategy,
                keep_last_turns,
                instructions,
                trigger,
            } => Kind::SessionCompact {
                session: resolve(session)?,
                strategy,
                keep_last_turns,
                instructions,
                trigger,
            },
            Kind::ContextPin {
                session,
                turn_ids,
                pinned,
            } => Kind::ContextPin {
                session: resolve(session)?,
                turn_ids,
                pinned,
            },
            Kind::SessionRewind {
                session,
                to_turn_id,
                inclusive,
                cancel_pending,
                workspace,
            } => Kind::SessionRewind {
                session: resolve(session)?,
                to_turn_id,
                inclusive,
                cancel_pending,
                workspace,
            },
            Kind::HistoryGet {
                session,
                before_turn_id,
                limit,
                include_rewound,
            } => Kind::HistoryGet {
                session: resolve(session)?,
                before_turn_id,
                limit,
                include_rewound,
            },
            Kind::CostReport { session } => Kind::CostReport {
                session: session.map(resolve).transpose()?,
            },
            // Every other request names no session, so there is nothing to
            // resolve and it is returned as it arrived.
            other => other,
        })
    }
    /// Answers one client request.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError`] when the request cannot be started; a failure
    /// that happens while a turn runs is delivered as a
    /// [`ServerEventKind::Error`] event instead.
    #[allow(clippy::too_many_lines)]
    pub async fn submit(
        self: &Arc<Self>,
        mut request: norte_code_wire::ClientRequest,
    ) -> Result<EventStream, ServiceError> {
        use norte_code_wire::ClientRequestKind as Kind;
        // A session may be named by a prefix of its id: the footer shows eight
        // characters and a person types back what they can see. Resolve it once
        // here, at the one door every request comes through, so no handler has
        // to know a name may be short: it is handed the canonical key or the
        // error that says why it is not one.
        request.kind = self.canonical(request.kind)?;
        let request_id = request.request_id;
        match request.kind {
            Kind::CreateSession { title } => {
                let key = self.create_session(title.clone()).await?;
                Ok(single(
                    request_id,
                    Some(key),
                    ServerEventKind::SessionCreated(norte_code_wire::SessionCreated { title }),
                ))
            }
            Kind::ListSessions => Ok(single(
                request_id,
                None,
                ServerEventKind::SessionList(norte_code_wire::SessionList {
                    sessions: self.list_sessions(),
                }),
            )),
            Kind::ForkSession {
                session,
                title,
                from_turn_id,
                inclusive,
                carry_usage,
                agent_id: _,
                include: _,
            } => {
                let (key, from_turn_id) = self
                    .fork_session(
                        &session,
                        title.clone(),
                        from_turn_id.as_deref(),
                        inclusive.unwrap_or(true),
                        carry_usage.unwrap_or(true),
                    )
                    .await?;
                Ok(single(
                    request_id,
                    Some(key),
                    ServerEventKind::SessionForked(norte_code_wire::SessionForkedEvent {
                        from: session,
                        from_turn_id,
                        title,
                    }),
                ))
            }
            Kind::RenameSession { session, title } => {
                self.rename(&session, &title).await?;
                Ok(single(
                    request_id,
                    Some(session),
                    ServerEventKind::SessionRenamed(norte_code_wire::SessionRenamed { title }),
                ))
            }
            Kind::DeleteSession { session } => {
                self.delete(&session).await?;
                Ok(single(
                    request_id,
                    Some(session),
                    ServerEventKind::SessionDeleted,
                ))
            }
            Kind::SendMessage {
                session,
                text,
                attachments,
                budget,
                reasoning,
                output: _,
                response_format,
                metadata: _,
                replay,
            } => {
                // `response_format` (RFC 12.6) is validated here, not only in
                // the host: the service is the layer that has the schema,
                // the correction message, and the `OUTPUT_SCHEMA_INVALID`
                // terminal. The host validates the shape and the
                // `structured_output` capability before the turn starts.
                if let Some(format) = &response_format
                    && format.kind == norte_code_wire::ResponseFormatType::JsonSchema
                {
                    let Some(schema) = &format.schema else {
                        return Err(ServiceError::Unsupported(
                            "response_format json_schema requires schema",
                        ));
                    };
                    let bytes = serde_json::to_vec(schema).unwrap_or_default().len();
                    if bytes > 16 * 1024 {
                        return Err(ServiceError::Unsupported(
                            "response_format schema exceeds 16 KiB",
                        ));
                    }
                }
                self.start_turn(
                    request_id,
                    session,
                    Some(text),
                    attachments,
                    Some(budget),
                    reasoning,
                    replay,
                )
                .await
            }
            Kind::Resume { session, replay } => {
                self.plans
                    .ensure_session_folder(&session)
                    .await
                    .map_err(ServiceError::Plan)?;
                // A resume exists to show where the conversation was.
                self.start_turn(
                    request_id,
                    Some(session),
                    None,
                    Vec::new(),
                    None,
                    None,
                    replay,
                )
                .await
            }
            Kind::CancelTurn { session } => {
                self.cancel_turn_and_watch(&session);
                Ok(Box::pin(futures_util::stream::empty()))
            }
            Kind::StopJobs { session, id } => {
                // A job's token is its own: stopping one is not cancelling the
                // turn, and this is the path that says so.
                let stopped = {
                    let sessions = self.lock_sessions();
                    match sessions.get(&session) {
                        Some(record) => match id.as_deref() {
                            Some(id) => usize::from(self.jobs.cancel_in_session(record.id, id)),
                            None => self.jobs.cancel_session(record.id),
                        },
                        None => 0,
                    }
                };
                Ok(Box::pin(futures_util::stream::iter([ServerEvent::new(
                    request_id,
                    Some(session),
                    ServerEventKind::JobsStopped(norte_code_wire::JobsStoppedEvent { stopped }),
                )])))
            }
            Kind::DetachTurn { session } => {
                // Detaching is not cancelling: the call stops waiting and the
                // process keeps running. The token is the one the executor
                // published for the session, so no turn state is touched here.
                let detached = self
                    .lock_sessions()
                    .get(&session)
                    .is_some_and(|record| self.detaches.detach(record.id));
                Ok(Box::pin(futures_util::stream::iter([ServerEvent::new(
                    request_id,
                    Some(session),
                    ServerEventKind::TurnStopped(norte_code_wire::TurnStopped {
                        reason: if detached {
                            "the running call was detached; its process keeps going".to_owned()
                        } else {
                            "there was no running call to detach".to_owned()
                        },
                    }),
                )])))
            }
            Kind::ListJobs { session } => {
                let jobs = match self.lock_sessions().get(&session) {
                    Some(record) => self.jobs.list(Some(record.id)),
                    None => Vec::new(),
                };
                Ok(single(
                    request_id,
                    Some(session),
                    ServerEventKind::JobList(norte_code_wire::JobListEvent {
                        jobs: jobs.iter().map(job_info).collect(),
                    }),
                ))
            }
            Kind::CostReport { session } => Ok(self.cost_report(request_id, session.as_ref())),
            Kind::ListTelemetry { session } => {
                self.telemetry_report(request_id, session.as_ref()).await
            }
            Kind::ListTelemetryOverview { window, recent } => {
                self.telemetry_overview(request_id, window, recent).await
            }
            Kind::ListTools { session } => Ok(self.tool_list_event(request_id, session.as_ref())),
            Kind::ListMcp => Ok(self.mcp_list_event(request_id)),
            Kind::RefreshMcp => {
                self.reload_mcp().await;
                Ok(self.mcp_list_event(request_id))
            }
            Kind::ConfigureAgent { agent_id, change } => {
                self.configure_agent(request_id, &agent_id, &change).await
            }
            Kind::ListModels => Ok(self.list_models_event(request_id)),
            Kind::ListCatalog => Ok(self.catalog_detail_event(request_id)),
            Kind::ListSkills => Ok(self.skill_list_event(request_id)),
            Kind::ListPlans { session } => self.list_plans_event(request_id, session).await,
            Kind::RefreshSkills => Ok(self.refresh_skills_event(request_id)),
            Kind::RefreshCatalog => self.reload_catalog(request_id),
            Kind::CatalogUpsertProvider {
                provider_id,
                provider,
            } => self.upsert_provider(request_id, &provider_id, provider),
            Kind::CatalogRemoveProvider { provider_id } => {
                self.remove_provider(request_id, &provider_id)
            }
            Kind::CatalogUpsertModel { model } => self.upsert_model(request_id, *model),
            Kind::CatalogRemoveModel {
                provider_id,
                model_id,
            } => self.remove_model(request_id, &provider_id, &model_id),
            Kind::SetModel {
                session,
                provider,
                model,
            } => {
                self.set_model_event(request_id, session, provider, model)
                    .await
            }
            Kind::SetBudget { session, budget } => {
                self.set_budget(request_id, session, budget).await
            }
            Kind::SetReasoning {
                session,
                scope,
                reasoning,
            } => {
                self.set_reasoning(request_id, session, scope, reasoning)
                    .await
            }
            Kind::Compact { session } => self.compact_event_stream(request_id, session).await,
            Kind::SessionCompact { session, .. } => {
                self.compact_event_stream(request_id, session).await
            }
            Kind::ContextPin {
                session,
                turn_ids,
                pinned,
            } => {
                self.context_pin_event(request_id, session, turn_ids, pinned)
                    .await
            }
            Kind::SessionRewind { session, .. } => self.rewind_event(request_id, session).await,
            Kind::HistoryGet { session, .. } => self.history_get_event(request_id, session).await,
            Kind::SessionExport {
                session,
                include,
                quiesce,
            } => {
                self.export_session(request_id, &session, include, quiesce)
                    .await
            }
            Kind::SessionImport {
                bundle,
                decryption_jwk,
            } => {
                self.import_session(request_id, bundle, decryption_jwk)
                    .await
            }
            Kind::SaveSecret { provider, key } => {
                let store = self
                    .key_store()
                    .ok_or(norte_code_protocol::keys::KeyStoreError::Unsupported)?;
                store.save(&provider, &key)?;
                Ok(single(
                    request_id,
                    None,
                    ServerEventKind::SecretSaved(norte_code_wire::SecretSaved { provider }),
                ))
            }
            Kind::DeleteSecret { provider } => {
                let store = self
                    .key_store()
                    .ok_or(norte_code_protocol::keys::KeyStoreError::Unsupported)?;
                store.delete(&provider)?;
                Ok(single(
                    request_id,
                    None,
                    ServerEventKind::SecretDeleted(norte_code_wire::SecretDeleted { provider }),
                ))
            }
            Kind::ListPlugins
            | Kind::RunCommand { .. }
            | Kind::InstallPlugin { .. }
            | Kind::UpdatePlugins { .. }
            | Kind::RemovePlugin { .. }
            | Kind::SetPluginEnabled { .. } => Ok(single(
                request_id,
                None,
                ServerEventKind::Error(norte_code_wire::ErrorEvent {
                    code: norte_code_wire::ErrorCode::InvalidRequest,
                    message: "plugin lifecycle is managed by the RAEP host".to_owned(),
                }),
            )),
        }
    }
    /// The budget decision that stopped the turn, if the layer made one.
    pub(crate) async fn telemetry_report(
        &self,
        request_id: u64,
        session: Option<&SessionKey>,
    ) -> Result<EventStream, ServiceError> {
        let records = self
            .directory
            .requests(session.map(ToString::to_string).as_deref())
            .await
            .map_err(|error| ServiceError::Telemetry(error.to_string()))?;
        Ok(single(
            request_id,
            session.cloned(),
            ServerEventKind::Telemetry(norte_code_wire::Telemetry {
                records: records.iter().map(Into::into).collect(),
            }),
        ))
    }

    /// The computed overview of a window: totals, series and per provider,
    /// model and session buckets, plus the newest requests.
    pub(crate) async fn telemetry_overview(
        &self,
        request_id: u64,
        window: norte_code_wire::TelemetryWindow,
        recent: Option<usize>,
    ) -> Result<EventStream, ServiceError> {
        let since = window
            .seconds()
            .map(|seconds| (chrono::Utc::now() - chrono::Duration::seconds(seconds)).to_rfc3339());
        let records = self
            .directory
            .requests_since(since.as_deref())
            .await
            .map_err(|error| ServiceError::Telemetry(error.to_string()))?;
        let overview = telemetry_overview::compute(
            &records,
            window,
            recent.unwrap_or(telemetry_overview::DEFAULT_RECENT),
            chrono::Utc::now().to_rfc3339(),
        );
        Ok(single(
            request_id,
            None,
            ServerEventKind::TelemetryOverview(norte_code_wire::TelemetryOverviewEvent {
                overview: Box::new(overview),
            }),
        ))
    }
    pub(crate) fn tool_list_event(
        &self,
        request_id: u64,
        session: Option<&SessionKey>,
    ) -> EventStream {
        let tools = self
            .tool_rules(session)
            .into_iter()
            .map(|tool| norte_code_wire::ToolInfo {
                name: tool.name,
                allowed: tool.allowed,
                scope: match tool.scope {
                    RuleScope::Session => "session",
                    RuleScope::Global => "global",
                    RuleScope::Default => "default",
                }
                .to_owned(),
            })
            .collect();
        single(
            request_id,
            session.cloned(),
            ServerEventKind::ToolList(norte_code_wire::ToolList { tools }),
        )
    }
    pub(crate) fn mcp_list_event(&self, request_id: u64) -> EventStream {
        let servers = self
            .mcp_status()
            .into_iter()
            .map(|server| norte_code_wire::McpInfo {
                name: server.name,
                command: server.command,
                tools: server.tools,
                filtered: server.filtered,
                active: server.active,
            })
            .collect();
        let failures = self
            .mcp_failures()
            .into_iter()
            .map(|(name, reason)| norte_code_wire::McpFailure { name, reason })
            .collect();
        single(
            request_id,
            None,
            ServerEventKind::McpList(norte_code_wire::McpList { servers, failures }),
        )
    }
    pub(crate) fn cost_report(&self, request_id: u64, session: Option<&SessionKey>) -> EventStream {
        let lock = self.lock_sessions();
        let (cost, requests, unpriced) = match session {
            Some(key) => lock.get(key).map_or((0.0, 0, 0), |record| {
                (record.cost, record.requests, record.unpriced)
            }),
            None => lock
                .values()
                .fold((0.0, 0, 0), |(cost, requests, unpriced), record| {
                    (
                        cost + record.cost,
                        requests + record.requests,
                        unpriced + record.unpriced,
                    )
                }),
        };
        drop(lock);
        let mut events = vec![ServerEvent::new(
            request_id,
            session.cloned(),
            ServerEventKind::CostUpdated(norte_code_wire::CostUpdated {
                total_usd: cost,
                requests,
            }),
        )];
        if unpriced > 0 {
            events.push(ServerEvent::new(
                request_id,
                session.cloned(),
                ServerEventKind::CostNotReported(norte_code_wire::CostNotReported {
                    requests: unpriced,
                }),
            ));
        }
        Box::pin(futures_util::stream::iter(events))
    }
    /// Delivers a steering message: it joins the turn in flight, or starts one.
    ///
    /// The durable copy stays in the session until the engine reports that it
    /// applied the message, so a crash cannot lose it. When no turn is running
    /// the message becomes a turn's input instead of a steer.
    ///
    /// # Errors
    ///
    /// Returns [`ServiceError::UnknownSession`] when the session does not
    /// exist, [`ServiceError::Unsupported`] when a busy session has no model
    /// configured, [`ServiceError::SessionBusy`] when the session's pending
    /// steers are full, the [`ServiceError::Norte`] wrapping of the media
    /// refusal when a steer carries a part the model cannot accept (or a blob
    /// the store does not hold), and the [`ServiceError::Norte`] wrapping of
    /// the submission failure when the message starts its own turn and that
    /// turn cannot start.
    pub async fn steer_input(
        self: &Arc<Self>,
        request_id: u64,
        key: &SessionKey,
        turn_id: &str,
        text: String,
        attachments: Vec<norte_code_wire::Attachment>,
    ) -> Result<SteerOutcome, ServiceError> {
        let (nid, spec, _) = self.require_record(key)?;
        let busy = self.turn_lock(key).try_lock().is_err();
        if !busy {
            let stream = self
                .submit(norte_code_wire::ClientRequest {
                    request_id,
                    kind: norte_code_wire::ClientRequestKind::SendMessage {
                        session: Some(key.clone()),
                        text,
                        attachments,
                        budget: None,
                        reasoning: None,
                        output: Vec::new(),
                        response_format: None,
                        metadata: None,
                        replay: false,
                    },
                })
                .await?;
            return Ok(SteerOutcome::Started(stream));
        }
        // A message with media can only join a request the model can carry it
        // in, and the interceptor holds no blob store: the parts are resolved
        // now, while there is still time to refuse.
        let spec = spec
            .filter(|spec| !spec.model.trim().is_empty())
            .ok_or(ServiceError::NoModelConfigured)?;
        if let Some((_, message)) = unsupported_attachment(&spec.capabilities, &attachments) {
            return Err(ServiceError::Norte(norte::Error::InvalidInput(message)));
        }
        let mut parts = Vec::with_capacity(attachments.len());
        for attachment in &attachments {
            match self.media_part(attachment).await {
                Ok(Some(media)) => parts.push(media),
                Ok(None) => {}
                Err(error) => return Err(ServiceError::Norte(norte::Error::InvalidInput(error))),
            }
        }
        // The id names the sender: a person's own message is `user:<id>`, so a
        // client can tell it from what the host injected and not announce a
        // message the person already sees.
        let id = if turn_id.is_empty() {
            format!("user:{}", uuid::Uuid::new_v4())
        } else if turn_id.starts_with("user:") {
            turn_id.to_owned()
        } else {
            format!("user:{turn_id}")
        };
        let steered =
            Steered::new(id, text, parts, attachments).from(norte_code_wire::MessageOrigin::User);
        {
            let mut sessions = self.lock_sessions();
            let record = sessions
                .get_mut(key)
                .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
            if record.pending_steers.len() >= self.max_queued_inputs.load(Ordering::Relaxed) {
                return Err(ServiceError::SessionBusy);
            }
            record.pending_steers.push(steered.clone());
        }
        self.persist(key).await?;
        self.steering.push(nid, steered.clone());
        // The turn may have ended between the busy check and the push, which
        // would strand the message with no request left to join. When the lock
        // is free again the message is reclaimed: its durable copy goes first,
        // so a turn starting later has nothing to re-queue, and one that took
        // the message already reports it as applied. The guard is dropped
        // before the submit: the new turn takes the lock itself.
        let free = self.turn_lock(key).try_lock().is_ok();
        if free {
            self.clear_applied_steers(key, std::slice::from_ref(&steered))
                .await;
            let Some(claimed) = self.steering.take_if_pending(nid, &steered.id) else {
                return Ok(SteerOutcome::Injected);
            };
            let stream = self
                .submit(norte_code_wire::ClientRequest {
                    request_id,
                    kind: norte_code_wire::ClientRequestKind::SendMessage {
                        session: Some(key.clone()),
                        text: claimed.text,
                        attachments: claimed.attachments,
                        budget: None,
                        reasoning: None,
                        output: Vec::new(),
                        response_format: None,
                        metadata: None,
                        replay: false,
                    },
                })
                .await?;
            return Ok(SteerOutcome::Started(stream));
        }
        Ok(SteerOutcome::Injected)
    }
    pub(crate) async fn queue_job_result(
        &self,
        session: norte::SessionId,
        steered: &steering::Steered,
    ) -> Result<(), ServiceError> {
        let key = self
            .lock_sessions()
            .iter()
            .find(|(_, record)| record.id == session)
            .map(|(key, _)| key.clone())
            .ok_or_else(|| ServiceError::UnknownSession(session.to_string()));
        let key = match key {
            Ok(key) => key,
            Err(error) => return Err(error),
        };
        let queued = {
            let mut sessions = self.lock_sessions();
            let record = sessions
                .get_mut(&key)
                .ok_or_else(|| ServiceError::UnknownSession(key.to_string()))?;
            if record.pending_steers.len() >= self.max_queued_inputs.load(Ordering::Relaxed) {
                false
            } else {
                record.pending_steers.push(steered.clone());
                true
            }
        };
        if !queued {
            return Err(ServiceError::SessionBusy);
        }
        self.persist(&key).await
    }
}
