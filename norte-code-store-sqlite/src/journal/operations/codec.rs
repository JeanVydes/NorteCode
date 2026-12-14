//! Journal storage codecs. Keys are local binary v1, not upstream serde.
//! A new layout requires migrating ALL existing keys before writes resume:
//! looking up only a new prefix would re-admit already recorded effects.

use super::{Error, backend};
use raep_core::OperationKey;
use raep_types_v2::{ExtensionResourceRef, IdentifierError, Principal, ResourceRef};
use serde::{Serialize, de::DeserializeOwned};
use std::io::{self, Read, Write};
use std::str::FromStr;

const KEY_V1: u8 = 1;

// IDs are exact UTF-8, not normalized, joined by delimiters or hashed.
fn field(bytes: &mut Vec<u8>, id: &str) -> Result<(), Error> {
    let len = u16::try_from(id.len()).map_err(backend)?;
    bytes.extend_from_slice(&len.to_be_bytes());
    bytes.extend_from_slice(id.as_bytes());
    Ok(())
}

pub(super) fn key_bytes(key: &OperationKey) -> Result<Vec<u8>, Error> {
    let mut bytes = vec![KEY_V1];
    field(&mut bytes, key.principal().subject.as_str())?;
    bytes.push(u8::from(key.principal().tenant.is_some()));
    if let Some(tenant) = &key.principal().tenant {
        field(&mut bytes, tenant.as_str())?;
    }
    field(&mut bytes, key.invocation().as_str())?;
    let (tag, id) = match key.resource() {
        ResourceRef::Server => (0, None),
        ResourceRef::Agent(id) => (1, Some(id.as_str())),
        ResourceRef::Session(id) => (2, Some(id.as_str())),
        ResourceRef::Execution(id) => (3, Some(id.as_str())),
        ResourceRef::Message(id) => (4, Some(id.as_str())),
        ResourceRef::Extension(id) => {
            bytes.push(5);
            field(&mut bytes, id.kind.as_str())?;
            field(&mut bytes, id.id.as_str())?;
            return Ok(bytes);
        }
    };
    bytes.push(tag);
    if let Some(value) = id {
        field(&mut bytes, value)?;
    }
    Ok(bytes)
}

fn corrupt_key() -> Error {
    Error::Integrity("invalid journal operation key or version".into())
}

fn byte(bytes: &mut &[u8]) -> Result<u8, Error> {
    let (&tag, rest) = bytes.split_first().ok_or_else(corrupt_key)?;
    *bytes = rest;
    Ok(tag)
}

fn id<T: FromStr<Err = IdentifierError>>(bytes: &mut &[u8]) -> Result<T, Error> {
    let mut width = [0; 2];
    bytes.read_exact(&mut width).map_err(|_| corrupt_key())?;
    let (value, rest) = bytes
        .split_at_checked(usize::from(u16::from_be_bytes(width)))
        .ok_or_else(corrupt_key)?;
    *bytes = rest;
    std::str::from_utf8(value)
        .map_err(|_| corrupt_key())?
        .parse()
        .map_err(|_| corrupt_key())
}

pub(super) fn parse_key(mut bytes: &[u8]) -> Result<OperationKey, Error> {
    if byte(&mut bytes)? != KEY_V1 {
        return Err(corrupt_key());
    }
    let subject = id(&mut bytes)?;
    let tenant = match byte(&mut bytes)? {
        0 => None,
        1 => Some(id(&mut bytes)?),
        _ => return Err(corrupt_key()),
    };
    let invocation = id(&mut bytes)?;
    let resource = match byte(&mut bytes)? {
        0 => ResourceRef::Server,
        1 => ResourceRef::Agent(id(&mut bytes)?),
        2 => ResourceRef::Session(id(&mut bytes)?),
        3 => ResourceRef::Execution(id(&mut bytes)?),
        4 => ResourceRef::Message(id(&mut bytes)?),
        5 => ResourceRef::Extension(ExtensionResourceRef {
            kind: id(&mut bytes)?,
            id: id(&mut bytes)?,
        }),
        _ => return Err(corrupt_key()),
    };
    if !bytes.is_empty() {
        return Err(corrupt_key());
    }
    Ok(OperationKey::new(
        Principal { subject, tenant },
        resource,
        invocation,
    ))
}

// Local storage policy, independent of negotiated wire limits.
pub(super) use crate::journal::policy::MAX_VALUE as MAX_ROW_BYTES;

#[derive(Default)]
struct Bounded(Vec<u8>);

impl Write for Bounded {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self
            .0
            .len()
            .checked_add(bytes.len())
            .is_none_or(|n| n > MAX_ROW_BYTES)
        {
            return Err(io::Error::other("journal value exceeds storage bound"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn encode(value: &impl Serialize) -> Result<Vec<u8>, Error> {
    let mut writer = Bounded::default();
    serde_json::to_writer(&mut writer, value).map_err(backend)?;
    Ok(writer.0)
}

pub(super) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Error> {
    if bytes.len() > MAX_ROW_BYTES {
        return Err(Error::Integrity("oversized journal value".into()));
    }
    serde_json::from_slice(bytes).map_err(|_| Error::Integrity("invalid journal value".into()))
}

#[test]
fn local_v1_key_preserves_subject_tenant_and_resource_tags() {
    use raep_types_v2::{
        AgentId, ExecutionId, ExtensionName, InvocationId, MessageId, ResourceId, SessionId,
        SubjectId, TenantId,
    };
    use std::collections::BTreeSet;
    let key = |resource, tenant| {
        OperationKey::new(
            Principal {
                subject: SubjectId::new("a:b").expect("subject"),
                tenant,
            },
            resource,
            InvocationId::new("i|x").expect("invocation"),
        )
    };
    let mut seen = BTreeSet::new();
    let server = key(ResourceRef::Server, None);
    assert_eq!(
        key_bytes(&server).expect("key").as_slice(),
        b"\x01\x00\x03a:b\x00\x00\x03i|x\x00"
    );
    for resource in [
        ResourceRef::Server,
        ResourceRef::Session(SessionId::new("a").expect("id")),
        ResourceRef::Agent(AgentId::new("a").expect("id")),
        ResourceRef::Execution(ExecutionId::new("a").expect("id")),
        ResourceRef::Message(MessageId::new("a").expect("id")),
        ResourceRef::Extension(ExtensionResourceRef {
            kind: ExtensionName::new("example.id").expect("valid extension"),
            id: ResourceId::new("a").expect("id"),
        }),
    ] {
        for tenant in [None, Some(TenantId::new("null:東京").expect("tenant"))] {
            let identity = key(resource.clone(), tenant);
            let mut bytes = key_bytes(&identity).expect("encode");
            assert_eq!(parse_key(&bytes).expect("parse"), identity);
            assert!(seen.insert(bytes.clone()));
            bytes.push(0);
            assert!(parse_key(&bytes).is_err());
        }
    }
    assert!(parse_key(b"\x02").is_err());
    assert!(parse_key(b"\x01\x00\x03a").is_err());
}
