//! One bounded operator snapshot, not a merge with user or workspace files.
//! The caller supplies a stable private workspace and preprovisioned database.
use norte_code_config::{Agent, ApiKey};
use norte_code_core::catalog::Catalog;
use norte_code_raep::local::LocalConfig;
use norte_code_wire::catalog::{AuthKind, Models, Providers, WireSchema};
use raep_types_v2::{SessionId, SubjectId};
use rustix::{
    fs::{self, Mode, OFlags},
    process::{geteuid, getuid},
};
use serde::{
    Deserialize,
    de::{MapAccess, SeqAccess, Visitor},
};
use std::{
    collections::BTreeSet,
    env,
    ffi::OsStr,
    fmt,
    fs::File,
    io::{self, Read},
    net::SocketAddr,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

const LIMIT: u64 = 1024 * 1024;
const INVALID: io::ErrorKind = io::ErrorKind::InvalidInput;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    workspace: PathBuf,
    session: SessionId,
    owner: SubjectId,
    service_auth: String,
    profile: Agent,
    providers: Providers,
    models: Models,
}

// Walk from / without following links, then keep the directory handle for
// relative opens. Do not consult the caller's cwd for a relative argument.
pub(super) fn private_dir(path: &Path) -> io::Result<File> {
    if !path.is_absolute() || getuid() != geteuid() {
        return Err(INVALID.into());
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut fd = fs::open("/", flags, Mode::empty())?;
    for component in path.components().skip(1) {
        let Component::Normal(name) = component else {
            return Err(INVALID.into());
        };
        fd = fs::openat(&fd, name, flags, Mode::empty())?;
    }
    let file = File::from(fd);
    let meta = file.metadata()?;
    if meta.uid() != geteuid().as_raw() || meta.mode() & 0o7777 != 0o700 {
        return Err(INVALID.into());
    }
    Ok(file)
}

pub(super) fn parent(path: &Path) -> io::Result<(File, &OsStr)> {
    let dir = path.parent().ok_or(INVALID)?;
    let name = path.file_name().ok_or(INVALID)?;
    if dir.join(name).as_os_str() != path.as_os_str() {
        return Err(INVALID.into());
    }
    Ok((private_dir(dir)?, name))
}

fn regular(dir: &File, name: &OsStr) -> io::Result<File> {
    let file = File::from(fs::openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY,
        Mode::empty(),
    )?);
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.uid() != geteuid().as_raw()
        || meta.nlink() != 1
        || meta.mode() & 0o022 != 0
    {
        return Err(INVALID.into());
    }
    Ok(file)
}

pub(super) fn read_bytes(path: &Path) -> io::Result<Vec<u8>> {
    let (dir, name) = parent(path)?;
    let file = regular(&dir, name)?;
    let before = file.metadata()?;
    if before.len() > LIMIT || before.mode() & 0o7777 != 0o600 {
        return Err(INVALID.into());
    }
    let mut bytes = Vec::new();
    (&file).take(LIMIT + 1).read_to_end(&mut bytes)?;
    let after = file.metadata()?;
    if bytes.len() as u64 != before.len()
        || before.len() != after.len()
        || before.modified()? != after.modified()?
    {
        return Err(INVALID.into());
    }
    Ok(bytes)
}

fn decode(bytes: &[u8]) -> io::Result<Snapshot> {
    strict(bytes, |doc: &Snapshot| &doc.profile)
}

pub(super) fn strict<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
    profile: impl FnOnce(&T) -> &Agent,
) -> io::Result<T> {
    // Check map keys before serde can silently replace a duplicate provider.
    let _: Unique = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    let mut unknown = false;
    let mut parser = serde_json::Deserializer::from_slice(bytes);
    let doc: T =
        serde_ignored::deserialize(&mut parser, |_| unknown = true).map_err(|_| INVALID)?;
    // Agent is defaultable for service.json. Only a complete serialized
    // profile is authoritative here, not a patch or omitted runtime policy.
    let raw: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    if unknown
        || raw.get("profile") != Some(&serde_json::to_value(profile(&doc)).map_err(|_| INVALID)?)
    {
        return Err(INVALID.into());
    }
    Ok(doc)
}

pub(super) fn catalog(
    providers: Providers,
    models: Models,
    profile: &Agent,
) -> io::Result<Catalog> {
    let [model] = models.models.as_slice() else {
        return Err(INVALID.into());
    };
    let provider = providers.providers.get(&model.provider_id).ok_or(INVALID)?;
    let [wire] = provider.wires.as_slice() else {
        return Err(INVALID.into());
    };
    endpoint(&wire.api)?;
    if providers.providers.len() != 1
        || !provider.environment_keys.is_empty()
        || !wire.headers.is_empty()
        || wire.auth != Some(AuthKind::Disabled)
        || wire.schema != WireSchema::OpenAI
        || !wire.quirks.is_empty()
        || !model.quirks.is_empty()
        || profile.default_provider.as_ref() != Some(&model.provider_id)
        || profile.default_model.as_ref() != Some(&model.id)
        || model.id.trim().is_empty()
        || model.provider_id.trim().is_empty()
    {
        return Err(INVALID.into());
    }
    let catalog = Catalog::new(providers, models).map_err(|_| INVALID)?;
    if !catalog.warnings().is_empty() {
        return Err(INVALID.into());
    }
    Ok(catalog)
}

pub(super) fn endpoint(origin: &str) -> io::Result<SocketAddr> {
    let address: SocketAddr = origin
        .strip_prefix("http://")
        .ok_or(INVALID)?
        .parse()
        .map_err(|_| INVALID)?;
    if !address.ip().is_loopback() || address.port() == 0 || origin != format!("http://{address}") {
        return Err(INVALID.into());
    }
    Ok(address)
}

pub(super) fn workspace(path: &Path) -> io::Result<()> {
    let cwd = env::current_dir()?.canonicalize()?;
    if cwd.as_os_str() != path.as_os_str() {
        return Err(INVALID.into());
    }
    private_dir(&cwd)?;
    Ok(())
}

pub(super) fn load(path: &Path, base: &Path, bind: SocketAddr) -> io::Result<LocalConfig> {
    let input = decode(&read_bytes(path)?)?;
    workspace(&input.workspace)?;
    let catalog = catalog(input.providers, input.models, &input.profile)?;
    private_dir(base)?;
    let root = base.join("norte-code");
    let dir = private_dir(&root)?;
    for name in ["sessions.db", "sessions.db.host.lock"] {
        regular(&dir, OsStr::new(name))?;
    }
    Ok(LocalConfig {
        bind,
        database: root.join("sessions.db"),
        session: input.session,
        owner: input.owner,
        bearer: ApiKey::new(input.service_auth),
        profile: input.profile,
        catalog: Arc::new(catalog),
    })
}

// serde derives reject duplicate struct fields but not duplicate map keys.
// Keep the structural pass independent of credentials and their values.
struct Unique;
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(Self)
    }
}
impl<'de> Visitor<'de> for Unique {
    type Value = Self;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("unambiguous JSON")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self, A::Error> {
        let mut keys = BTreeSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !keys.insert(key) {
                return Err(serde::de::Error::custom("duplicate key"));
            }
            map.next_value::<Self>()?;
        }
        Ok(self)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self, A::Error> {
        while seq.next_element::<Self>()?.is_some() {}
        Ok(self)
    }
    fn visit_bool<E>(self, _: bool) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_unit<E>(self) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_str<E>(self, _: &str) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_u64<E>(self, _: u64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_i64<E>(self, _: i64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Self, E> {
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_keys_are_rejected_even_in_catalog_maps() {
        for raw in [
            r#"{"providers":{"a":{},"a":{}}}"#,
            r#"[{"x":1,"\u0078":2}]"#,
        ] {
            assert!(serde_json::from_str::<Unique>(raw).is_err());
        }
    }

    #[test]
    fn an_incomplete_agent_or_nonlocal_provider_cannot_be_admitted() {
        let mut profile = Agent::default();
        profile.default_provider = Some("test".into());
        profile.default_model = Some("initial".into());
        let mut raw = serde_json::json!({
            "workspace":"/private/work","session":"fixture","owner":"test-owner",
            "service_auth":"fixture","profile":profile,
            "providers":{"providers":{"test":{"environment_keys":[],"wires":[
                {"schema":"openai","auth":"disabled","api":"https://example.invalid"}
            ]}}},"models":{"models":[{"provider_id":"test","id":"initial"}]}
        });
        let doc = decode(&serde_json::to_vec(&raw).expect("fixture")).expect("complete profile");
        assert!(catalog(doc.providers, doc.models, &doc.profile).is_err());
        raw.get_mut("profile")
            .and_then(serde_json::Value::as_object_mut)
            .expect("agent")
            .remove("id");
        assert!(decode(&serde_json::to_vec(&raw).expect("fixture")).is_err());
    }
}
