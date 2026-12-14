//! Fixed and submitted text operations have no media transport, even on replay.
use norte::{BlobStore, MediaAdapter, MediaPart};
pub(super) struct ClosedMedia;
#[async_trait::async_trait]
impl MediaAdapter for ClosedMedia {
    async fn ingest(&self, _: MediaPart, _: &dyn BlobStore) -> norte::error::Result<MediaPart> {
        Err(norte::Error::InvalidInput(
            "fixed text operation refuses media output".into(),
        ))
    }
    async fn resolve(&self, _: MediaPart, _: &dyn BlobStore) -> norte::error::Result<MediaPart> {
        Err(norte::Error::InvalidInput(
            "fixed text operation refuses media input".into(),
        ))
    }
}

use crate::{ModelSpec, Service, ServiceError};
use norte::Model;
use norte::http::{HttpClient, HttpMedia};
use norte_code_config::Config;
use norte_code_wire::SessionKey;
use std::sync::Arc;
type Ports = (bool, Arc<dyn Model>, Arc<dyn MediaAdapter>);
impl Service {
    pub(in crate::service) fn fixed_composition_closed(&self, profile: &Config) -> bool {
        if self.plugin_configuration.get().is_none() {
            return true;
        }
        let state = self.configuration.active();
        profile.plugins.is_empty()
            && profile.delegates.is_empty()
            && !profile.skills.enabled
            && profile.mcp_servers.is_empty()
            && profile.extensions.is_empty()
            && !profile.compaction.enabled
            && state
                .fixed_text_composition
                .as_ref()
                .is_some_and(|(revision, excluded)| {
                    *revision == state.revision() && !excluded.contains(&profile.id)
                })
    }
    /// Reject an unclassified host rather than omitting its policies. Call before any
    /// preflight or route consultation and again when constructing a concrete engine.
    pub(in crate::service) fn check_fixed_ports(
        &self,
        key: Option<&SessionKey>,
        profile: &Config,
        extra: bool,
    ) -> Result<bool, ServiceError> {
        let fixed = key.is_some_and(|k| self.sessions.read(k, |r| r.live.fixed_text) == Some(true));
        if fixed
            && (extra
                || profile.compaction.enabled
                || !self.interceptors.is_empty()
                || !self.fixed_composition_closed(profile))
        {
            return Err(ServiceError::Norte(norte::Error::InvalidInput(
                "fixed text operation refuses unclassified execution ports".into(),
            )));
        }
        Ok(fixed)
    }

    pub(super) fn execution_ports(
        &self,
        key: Option<&SessionKey>,
        profile: &Config,
        spec: &ModelSpec,
        model: Option<Arc<dyn Model>>,
        compaction: bool,
        submitted: Option<super::SubmittedText>,
    ) -> Result<Ports, ServiceError> {
        let fixed = self.check_fixed_ports(key, profile, model.is_some() || compaction)?;
        let original = key
            .and_then(|k| self.sessions.read(k, |r| r.live.fixed_grant.clone()))
            .flatten();
        let model: Arc<dyn Model> = match model {
            None if fixed && original.is_some() => {
                if self.factory.as_ref().type_id() != std::any::TypeId::of::<crate::VendorModels>()
                {
                    return Err(ServiceError::NoModelConfigured);
                }
                crate::provider::sealed_model(
                    spec,
                    original.ok_or(ServiceError::NoModelConfigured)?,
                )?
            }
            #[cfg(test)]
            None if fixed => self.factory.fixed_text_model(spec)?,
            // No classified production factory or producer exists yet.
            #[cfg(not(test))]
            None if fixed => return Err(ServiceError::NoModelConfigured),

            Some(model) => model,
            None => self.factory.build(spec, &spec.capabilities)?,
        };
        // The adapter is what turns a `Blob` back into bytes on the way out. A
        // message may carry media the client stored: a pasted image: and the
        // wire only takes inline bytes or a URL, so without this the part
        // reaches the provider as a blob id it has never heard of. The engine
        // resolves it here, and always the same way, so a cached prefix does not
        // move (FR-RECON-4).
        let media: Arc<dyn MediaAdapter> = if fixed || submitted.is_some() {
            Arc::new(ClosedMedia)
        } else {
            Arc::new(HttpMedia::new(Arc::new(HttpClient::new()?)))
        };
        Ok((fixed, model, media))
    }
}
pub(super) fn check_tools(fixed: bool, empty: bool) -> Result<(), ServiceError> {
    if fixed && !empty {
        return Err(ServiceError::Norte(norte::Error::InvalidInput(
            "fixed text operation refuses tool forwarding".into(),
        )));
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use norte::{MediaKind, MediaSource};
    use norte_testing::files_server::{Answer, Server};
    #[tokio::test]
    async fn fixed_text_refuses_a_returned_loopback_url_without_opening_it() {
        let server = Server::start(vec![Answer::status("200 OK")]);
        let part = MediaPart::new(
            MediaKind::Image,
            MediaSource::Url(format!("{}/local-image", server.base)),
            norte::MimeType::new("image/png").unwrap(),
        );
        let blobs = crate::runtime::InMemoryBlobStore::new();
        assert!(ClosedMedia.ingest(part.clone(), &blobs).await.is_err());
        assert!(ClosedMedia.resolve(part.clone(), &blobs).await.is_err());
        assert!(server.recorded().is_empty());
        // Ordinary, non-recipe behavior is deliberately unaffected.
        let ordinary = norte::http::HttpMedia::new(std::sync::Arc::new(
            norte::http::HttpClient::new().unwrap(),
        ));
        ordinary.ingest(part, &blobs).await.unwrap();
        let seen = server.recorded();
        assert_eq!(seen.len(), 1);
        assert_eq!((seen[0].method(), seen[0].path()), ("GET", "/local-image"));
    }
}
