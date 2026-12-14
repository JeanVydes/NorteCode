//! Scheduled plugin messages use the host's admission and shutdown boundary.
use super::{NorteCodeRaepHost, Service};
use std::sync::Arc;

impl NorteCodeRaepHost {
    /// Connects delayed plugin messages to the service and RAEP event stream.
    pub(crate) fn bind_plugin_steering(self: &Arc<Self>) {
        let Some(plugin_host) = &self.plugin_host else {
            return;
        };
        let weak_resolver_host = Arc::downgrade(self);
        let weak_reader_host = Arc::downgrade(self);
        let weak_steerer_host = Arc::downgrade(self);
        let runtime = tokio::runtime::Handle::current();
        plugin_host.set_session_access(norte_code_plugin_host::SessionAccess::new(
            move |engine_session| {
                weak_resolver_host
                    .upgrade()?
                    .service_session_for_engine_id(engine_session)
                    .map(|(_, session)| session)
            },
            move |session| {
                let Some(host) = weak_reader_host.upgrade() else {
                    return norte_code_plugin_host::SessionView::default();
                };
                let Ok(service) = host.service_for_session(session.as_str()) else {
                    return norte_code_plugin_host::SessionView::default();
                };
                norte_code_plugin_host::SessionView {
                    title: service.session_title(session),
                    context_usage: service.session_context(session),
                }
            },
            move |session, text| {
                let Some(host) = weak_steerer_host.upgrade() else {
                    return false;
                };
                let Ok(service) = host.service_for_session(session.as_str()) else {
                    return false;
                };
                let weak_task_host = Arc::downgrade(&host);
                let session_id = session.as_str().to_owned();
                host.turn_handles.steer_on(&runtime, async move {
                    let turn_id = format!("timer:{}", uuid::Uuid::new_v4());
                    match service
                        .steer_input(0, &session, &turn_id, text, Vec::new())
                        .await
                    {
                        Ok(norte_code_agent::SteerOutcome::Injected) => {}
                        Ok(norte_code_agent::SteerOutcome::Started(events)) => {
                            if let Some(host) = weak_task_host.upgrade()
                                && let Err(error) = host
                                    .collect_service_events(&session_id, events)
                                    .await
                            {
                                tracing::warn!(%error, session = %session_id, "scheduled plugin message stream failed");
                            }
                        }
                        Err(error) => {
                            tracing::warn!(%error, session = %session_id, "scheduled plugin message could not be delivered");
                        }
                    }
                })
            },
        ));
    }

    fn service_session_for_engine_id(
        &self,
        engine_session: norte::SessionId,
    ) -> Option<(Arc<Service>, norte_code_wire::SessionKey)> {
        let service = Arc::clone(&self.runtime.service);
        service
            .session_key_for_engine_id(engine_session)
            .map(|session| (service, session))
    }
}
