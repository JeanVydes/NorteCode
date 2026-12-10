use super::field;
use norte_code_wire::{CanonicalEvent, ClientRequestKind, SessionKey};
use raep_types::{FrameType, StandardFrameType};

use super::shared::{accepted, decode_payload, find_event};
use super::types::{JobListResponse, PlanListResponse};
use super::{ApiError, Endpoint, RestClient};

impl RestClient {
    /// The session's plans.
    ///
    /// # Errors
    ///
    /// Returns the transport error or an answer the shape does not describe.
    pub async fn plans(
        &self,
        session: &str,
    ) -> Result<Vec<norte_code_wire::PlanSummary>, ApiError> {
        let response = self
            .command(
                Some(session),
                ClientRequestKind::ListPlans {
                    session: SessionKey::new(session),
                },
            )
            .await?;
        let payload = find_event(&response, CanonicalEvent::plan_list())?;
        Ok(decode_payload::<PlanListResponse>(&payload)?.entries)
    }

    /// One page of a session's history.
    ///
    /// # Errors
    ///
    /// Returns the transport error or an answer the shape does not describe.
    pub async fn history(
        &self,
        session: &str,
    ) -> Result<Vec<norte_code_wire::HistoryItem>, ApiError> {
        self.history_before(session, None)
            .await
            .map(|page| page.items)
    }

    /// One page of a session's history, ending before `before_turn_id`.
    ///
    /// `has_more` says whether an older page remains, and `next` supplies its exclusive
    /// turn cursor. Older servers may only supply the first numbered item's turn.
    ///
    /// # Errors
    ///
    /// Returns the transport error or an answer the shape does not describe.
    pub async fn history_before(
        &self,
        session: &str,
        before_turn_id: Option<&str>,
    ) -> Result<norte_code_wire::HistoryPage, ApiError> {
        let response = self
            .post_frame(
                session,
                FrameType::Standard(StandardFrameType::HistoryGet),
                &norte_code_wire::HistoryGetRequest {
                    before_turn_id: before_turn_id.map(str::to_owned),
                    limit: Some(100),
                    include_rewound: false,
                },
            )
            .await?;
        let page = response
            .events
            .iter()
            .find(|frame| frame.kind == FrameType::Standard(StandardFrameType::HistoryPage))
            .ok_or_else(|| {
                ApiError::InvalidResponse("History page was not returned.".to_owned())
            })?;
        serde_json::from_value::<norte_code_wire::HistoryPagePayload>(page.payload.clone())
            .map(norte_code_wire::HistoryPagePayload::into_page)
            .map_err(|error| ApiError::InvalidResponse(error.to_string()))
    }

    /// Reads one hard-bounded item page; does not silently fall back to a legacy turn page.
    ///
    /// # Errors
    /// Returns an error if the server does not implement v2 or sends an uncorrelated response.
    pub async fn history_window(
        &self,
        session: &str,
        request: &norte_code_wire::HistoryWindowRequest,
    ) -> Result<norte_code_wire::HistoryWindowReply, ApiError> {
        let frame = Self::frame(
            session,
            FrameType::Standard(StandardFrameType::HistoryGet),
            request,
        )?;
        let response = self.post_command(session, &frame).await?;
        let reply = response.events.iter().find(|event| {
            event.reference.as_ref() == Some(&frame.id) && event.session_id == session &&
            matches!(&event.kind, FrameType::Extension(name) if name == norte_code_wire::HISTORY_WINDOW_FRAME)
        }).ok_or_else(|| ApiError::InvalidResponse("No correlated v2 history reply; use history_before for legacy pages.".into()))?;
        decode_payload(&reply.payload)
    }

    /// The session's background jobs.
    ///
    /// # Errors
    ///
    /// Returns the transport error or an answer the shape does not describe.
    pub async fn list_jobs(
        &self,
        session: &str,
    ) -> Result<Vec<norte_code_wire::JobInfo>, ApiError> {
        let response = self
            .post_frame(
                session,
                FrameType::Standard(StandardFrameType::JobList),
                &norte_code_wire::JobListRequest {
                    status: None,
                    limit: Some(100),
                },
            )
            .await?;
        let result = response
            .events
            .iter()
            .find(|frame| frame.kind == FrameType::Standard(StandardFrameType::JobListResult))
            .ok_or_else(|| {
                ApiError::InvalidResponse("The job list was not returned.".to_owned())
            })?;
        Ok(decode_payload::<JobListResponse>(&result.payload)?.jobs)
    }

    /// Asks the host to package the session and returns the export id.
    ///
    /// # Errors
    ///
    /// Returns the transport error or the reason the host refused.
    pub async fn export_session(&self, session: &str) -> Result<String, ApiError> {
        let frame = Self::frame(
            session,
            FrameType::Standard(StandardFrameType::SessionExport),
            &norte_code_wire::ExportRequest::default(),
        )?;
        let response = self.post_command(session, &frame).await?;
        accepted(response.clone(), "The export was refused.")?;
        response
            .events
            .iter()
            .find_map(|event| {
                field(&event.payload, "export_id")
                    .as_str()
                    .map(str::to_owned)
            })
            .ok_or_else(|| ApiError::InvalidResponse("The export id was not returned.".to_owned()))
    }

    /// The URL an exported bundle downloads from.
    #[must_use]
    pub fn export_url(&self, export_id: &str) -> String {
        self.url(&Endpoint::Export { id: export_id })
    }
}
