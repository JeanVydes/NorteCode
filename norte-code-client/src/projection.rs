//! Presentation state is not a replay cursor or an authorization decision.
use crate::{DecodedEvent, RemoteSessionStats};
use norte_code_wire::{JobInfo, SessionInfo, SessionTitleSource};
#[path = "remote/session_cache.rs"]
mod session_cache;
use session_cache::SessionCache;

const MAX_JOBS_PER_SESSION: usize = 100;

/// Bounded UI snapshots for one principal. Drop or clear on principal change.
#[derive(Default)]
pub struct SessionProjection {
    info: SessionCache<SessionInfo>,
    stats: SessionCache<RemoteSessionStats>,
    jobs: SessionCache<Vec<JobInfo>>,
}

impl SessionProjection {
    /// Clear all locally held projections, not server-side session data.
    pub fn clear(&mut self) {
        self.info.clear();
        self.stats.clear();
        self.jobs.clear();
    }
    /// Record an authorized session resource.
    pub fn record(&mut self, info: SessionInfo) {
        self.info.insert(info.session.as_str().to_owned(), info);
    }
    /// Last observed metadata, never proof of current control.
    #[must_use]
    pub fn info(&self, session: &str) -> Option<&SessionInfo> {
        self.info.get(session)
    }
    /// Last reported usage totals.
    #[must_use]
    pub fn stats(&self, session: &str) -> Option<&RemoteSessionStats> {
        self.stats.get(session)
    }
    /// Last reported jobs, distinguishing an empty list from no observation.
    #[must_use]
    pub fn jobs(&self, session: &str) -> Option<&[JobInfo]> {
        self.jobs.get(session).map(Vec::as_slice)
    }
    /// Apply already-authorized domain events, without interpreting transport metadata.
    pub fn apply(&mut self, events: &[DecodedEvent]) {
        let Self {
            info: cache,
            stats,
            jobs,
        } = self;
        for event in events {
            match &event.kind {
                norte_code_wire::ServerEventKind::SessionList(list) => {
                    for session in &list.sessions {
                        cache.insert(session.session.as_str().to_owned(), session.clone());
                    }
                }
                norte_code_wire::ServerEventKind::SessionCreated(created) => {
                    if let Some(key) = &event.session {
                        cache.insert(
                            key.as_str().to_owned(),
                            norte_code_wire::SessionInfo {
                                session: key.clone(),
                                title: created.title.clone(),
                                title_source: SessionTitleSource::User,
                                provider: None,
                                model: None,
                                created_at: None,
                                updated_at: None,
                                last_activity_at: None,
                                turn_count: None,
                                phase: norte_code_wire::Phase::Idle,
                                reasoning: None,
                                parent: None,
                                archived: false,
                            },
                        );
                    }
                }
                norte_code_wire::ServerEventKind::SessionRenamed(renamed) => {
                    if let Some(key) = &event.session
                        && let Some(info) = cache.get_mut(key.as_str())
                    {
                        info.title = Some(renamed.title.clone());
                    }
                }
                norte_code_wire::ServerEventKind::ModelChanged(changed) => {
                    if let Some(key) = &event.session
                        && let Some(info) = cache.get_mut(key.as_str())
                    {
                        info.provider = Some(changed.provider.clone());
                        info.model = Some(changed.model.clone());
                    }
                }
                norte_code_wire::ServerEventKind::ModelQueued(changed) => {
                    if let Some(key) = &event.session
                        && let Some(info) = cache.get_mut(key.as_str())
                    {
                        info.provider = Some(changed.provider.clone());
                        info.model = Some(changed.model.clone());
                    }
                }
                norte_code_wire::ServerEventKind::SessionStats(stats_event) => {
                    if let Some(key) = &event.session {
                        stats.insert(
                            key.as_str().to_owned(),
                            RemoteSessionStats {
                                input_tokens: stats_event.input_tokens,
                                output_tokens: stats_event.output_tokens,
                                cache_read_tokens: stats_event.cache_read_tokens,
                                cache_write_tokens: stats_event.cache_write_tokens,
                                cost_usd: stats_event.cost_usd,
                                requests: stats_event.requests,
                                context_used: stats_event.context_used,
                                context_window: stats_event.context_window,
                            },
                        );
                    }
                }
                norte_code_wire::ServerEventKind::JobList(list) => {
                    if let Some(key) = &event.session {
                        let mut bounded = list.jobs.clone();
                        bounded.truncate(MAX_JOBS_PER_SESSION);
                        jobs.insert(key.as_str().to_owned(), bounded);
                    }
                }
                _ => {}
            }
        }
    }
}
