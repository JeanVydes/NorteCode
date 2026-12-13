//! In-memory upload metadata and principal claims.
use super::{UploadError, UploadIndex, UploadRecord};
use async_trait::async_trait;
use std::collections::HashMap;
use tokio::sync::Mutex;

/// In-memory upload index, useful for embedded hosts and tests.
#[derive(Default)]
pub struct MemoryUploadIndex {
    state: Mutex<MemoryIndex>,
}

#[derive(Default)]
struct MemoryIndex {
    owners: HashMap<String, String>,
    uploads: HashMap<String, UploadRecord>,
}

#[async_trait]
impl UploadIndex for MemoryUploadIndex {
    async fn claim_session(&self, session: &str, owner: &str) -> Result<(), UploadError> {
        let mut state = self.state.lock().await;
        let owners = &mut state.owners;
        match owners.get(session) {
            Some(previous) if previous != owner => Err(UploadError::ClaimRejected),
            Some(_) => Ok(()),
            None => {
                owners.insert(session.to_owned(), owner.to_owned());
                Ok(())
            }
        }
    }

    async fn session_owner(&self, session: &str) -> Result<Option<String>, UploadError> {
        Ok(self.state.lock().await.owners.get(session).cloned())
    }

    async fn session_owners(&self) -> Result<HashMap<String, String>, UploadError> {
        Ok(self.state.lock().await.owners.clone())
    }

    async fn insert(&self, record: UploadRecord) -> Result<(), UploadError> {
        self.state
            .lock()
            .await
            .uploads
            .insert(record.id.clone(), record);
        Ok(())
    }

    async fn for_session(
        &self,
        session: &str,
        owner: Option<&str>,
    ) -> Result<Vec<UploadRecord>, UploadError> {
        Ok(self
            .state
            .lock()
            .await
            .uploads
            .values()
            .filter(|record| record.visible(session, owner))
            .cloned()
            .collect())
    }

    async fn delete_session(&self, session: &str) -> Result<Vec<String>, UploadError> {
        let mut state = self.state.lock().await;
        state.owners.remove(session);
        let uploads = &mut state.uploads;
        let removed: Vec<String> = uploads
            .values()
            .filter(|record| record.session_id == session)
            .map(|record| record.blob_id.clone())
            .collect();
        uploads.retain(|_, record| record.session_id != session);
        Ok(removed)
    }

    async fn get(&self, id: &str) -> Result<Option<UploadRecord>, UploadError> {
        Ok(self.state.lock().await.uploads.get(id).cloned())
    }

    async fn mark_referenced(
        &self,
        session_id: &str,
        owner: Option<&str>,
        ids: &[String],
    ) -> Result<(), UploadError> {
        let mut state = self.state.lock().await;
        let uploads = &mut state.uploads;
        for id in ids {
            if uploads
                .get(id)
                .is_none_or(|record| !record.visible(session_id, owner))
            {
                return Err(UploadError::NotFound(id.clone()));
            }
        }
        for id in ids {
            if let Some(record) = uploads.get_mut(id) {
                record.referenced = true;
            }
        }
        Ok(())
    }

    async fn clear(&self) -> Result<(), UploadError> {
        *self.state.lock().await = MemoryIndex::default();
        Ok(())
    }
}
