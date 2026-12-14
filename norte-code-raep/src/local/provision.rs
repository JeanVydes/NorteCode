//! Create an isolated operator root. Never adopt or repair a previous attempt.
use super::{JOURNAL, LocalConfig, LocalServer, embed, open};
use norte_code_agent::{ModelSpec, Service};
use norte_code_config::{Agent, ApiKey};
use norte_code_core::{
    catalog::Catalog, directory::SessionDirectory, offload::offload, uploads::UploadIndex,
};
use norte_code_store_sqlite::SqliteStore;
use norte_code_wire::catalog::{AuthKind, WireSchema};
use raep_types_v2::{SessionId, SubjectId};
use std::{
    fs::{DirBuilder, OpenOptions},
    io,
    net::SocketAddr,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::Arc,
};
use uuid::Uuid;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Inputs for one new local deployment. There is no caller-selected session or token.
pub struct ProvisionConfig {
    /// Loopback listener; port zero is allowed.
    pub bind: SocketAddr,
    /// Existing, empty, absolute private data directory, not the workspace.
    pub base: PathBuf,
    /// Stable, tenant-free name for the newly created session.
    pub owner: SubjectId,
    /// Closed, text-only local profile.
    pub profile: Agent,
    /// One unauthenticated loopback provider and one model.
    pub catalog: Arc<Catalog>,
}

/// Bound but not yet serving. Publish the credential only in a private client file.
pub struct Provisioned {
    /// Call shutdown instead of serving if private publication fails.
    pub server: LocalServer,
    /// Identifier generated and committed by the service.
    pub session: SessionId,
    /// Process credential, never the persistent owner.
    pub bearer: ApiKey,
}

/// Create, claim and reopen one new root before accepting any connections.
///
/// The trusted operator must verify real/effective uid equality and ownership of
/// both directories, keep paths and cwd stable, and isolate environment settings.
/// No workspace or database path may be supplied by an untrusted peer.
///
/// # Errors
/// Refuses invalid inputs and existing deployments. A failed or interrupted
/// attempt may leave a partial directory; never reuse it as a fresh base.
pub async fn provision(input: ProvisionConfig) -> Result<Provisioned> {
    embed::validate(input.bind, &input.owner, &input.profile, &input.catalog)?;
    let spec = input.model()?;
    let base = input.base.clone();
    let database = offload(move || reserve(&base)).await??;
    let store = Arc::new(SqliteStore::open_for_host(&database).await?);
    store.initialize_session_journal(JOURNAL).await?;
    let service = super::service(
        input.profile.clone(),
        input.catalog.clone(),
        spec,
        store.clone(),
    )
    .await?;
    let result = input.claim(database, &service, &store).await;
    service.shutdown().await?;
    drop(service);
    drop(store);
    let config = result?;
    let session = config.session.clone();
    let bearer = config.bearer.clone();
    let server = open(config).await?;
    Ok(Provisioned {
        server,
        session,
        bearer,
    })
}

impl ProvisionConfig {
    // Reject credential lookup before resolving a model or touching the database.
    fn model(&self) -> Result<ModelSpec> {
        let [model] = self.catalog.all_models() else {
            return Err("expected one local model".into());
        };
        let provider = self
            .catalog
            .provider(&model.provider_id)
            .ok_or("missing provider")?;
        let [wire] = provider.wires.as_slice() else {
            return Err("expected one provider wire".into());
        };
        let endpoint: SocketAddr = wire
            .api
            .strip_prefix("http://")
            .ok_or("expected HTTP")?
            .parse()?;
        if !endpoint.ip().is_loopback()
            || endpoint.port() == 0
            || wire.api != format!("http://{endpoint}")
            || wire.auth != Some(AuthKind::Disabled)
            || wire.schema != WireSchema::OpenAI
            || !wire.headers.is_empty()
            || !provider.environment_keys.is_empty()
            || !wire.quirks.is_empty()
            || !model.quirks.is_empty()
            || !self.catalog.warnings().is_empty()
            || model.provider_id.trim().is_empty()
            || model.id.trim().is_empty()
            || self.profile.default_provider.as_ref() != Some(&model.provider_id)
            || self.profile.default_model.as_ref() != Some(&model.id)
        {
            return Err("invalid local provider".into());
        }
        Ok(ModelSpec::from_catalog(
            &self.profile,
            &self.catalog,
            &model.provider_id,
            &model.id,
            None,
        )?)
    }

    async fn claim(
        self,
        database: PathBuf,
        service: &Service,
        store: &SqliteStore,
    ) -> Result<LocalConfig> {
        let key = service
            .start_session_for(self.profile.id.clone(), Some("Local session".into()))
            .await?;
        let config = LocalConfig {
            bind: self.bind,
            database,
            session: SessionId::new(key.as_str())?,
            owner: self.owner,
            bearer: ApiKey::new(format!(
                "{}{}",
                Uuid::new_v4().simple(),
                Uuid::new_v4().simple()
            )),
            profile: self.profile,
            catalog: self.catalog,
        };
        let uploads = store.uploads();
        let rows = store.sessions().await?;
        let [row] = rows.as_slice() else {
            return Err("expected one new root".into());
        };
        if !config.root(row)
            || service.stored_agent_profile(&key).flatten().as_ref() != Some(&config.profile.id)
            || !uploads.session_owners().await?.is_empty()
        {
            return Err("invalid new root".into());
        }
        uploads
            .claim_session(key.as_str(), config.owner.as_str())
            .await?;
        if uploads.session_owner(key.as_str()).await?.as_deref() != Some(config.owner.as_str()) {
            return Err("unconfirmed owner".into());
        }
        Ok(config)
    }
}

fn private(path: &Path) -> io::Result<u32> {
    let meta = path.symlink_metadata()?;
    if !meta.is_dir()
        || meta.mode() & 0o7777 != 0o700
        || path.canonicalize()?.as_os_str() != path.as_os_str()
        || path
            .to_str()
            .is_none_or(|s| s.contains(char::REPLACEMENT_CHARACTER))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(meta.uid())
}

fn reserve(base: &Path) -> io::Result<PathBuf> {
    if !base.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let uid = private(base)?;
    let cwd = std::env::current_dir()?;
    if base == cwd || private(&cwd)? != uid || base.read_dir()?.next().is_some() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let root = base.join("norte-code");
    DirBuilder::new().mode(0o700).create(&root)?;
    if private(&root)? != uid {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let database = root.join("sessions.db");
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&database)?;
    let meta = file.metadata()?;
    if meta.uid() != uid || meta.mode() & 0o7777 != 0o600 || meta.nlink() != 1 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(database)
}
