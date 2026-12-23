//! Registry-specific TUF approval, observation and refresh operations.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::num::NonZeroU64;
use std::path::Path;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use tough::schema::key::Key;
use tough::schema::{RoleType, Root, Signed, Targets};

use super::{MAX_METADATA_BYTES, digest, invalid};
use crate::registry::json::Object;
use crate::registry::{self, QualifiedPackageName};

mod admin;
mod catalog;
mod client;
mod transport;
mod verify;
mod worker;

pub(super) use client::refresh;
pub(crate) use verify::Verified;

#[cfg(test)]
pub(crate) use worker::tests::builder_trust;

pub use admin::operator;
pub(crate) use client::command;

const DAY: i64 = 86400;
const DOMAIN: &[u8] = b"depbolt-observations-v1\0";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Approval {
    roots: Vec<String>,
    targets: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Bundle {
    approval: Approval,
    snapshot: String,
    timestamp: String,
    observations: String,
    signature: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    registry: String,
    observer: String,
    publishers: Vec<Publisher>,
    #[serde(
        default,
        deserialize_with = "builder_entries",
        skip_serializing_if = "Vec::is_empty"
    )]
    builders: Vec<Builder>,
}

fn builder_entries<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Vec<Builder>, D::Error> {
    let entries = Vec::<Object<Builder>>::deserialize(input)?;
    Ok(entries.into_iter().map(|entry| entry.0).collect())
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Builder {
    vendor: String,
    key: String,
    status: BuilderStatus,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum BuilderStatus {
    Active,
    Revoked,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Publisher {
    vendor: String,
    key: String,
    status: Status,
    #[serde(default)]
    history: BTreeSet<String>,
}

#[derive(Deserialize, Serialize, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
enum Status {
    Active,
    Retired,
    Revoked,
}

type Seen = BTreeMap<String, BTreeMap<String, i64>>;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Observations {
    registry: String,
    issued: i64,
    seen: Seen,
}

impl Policy {
    fn validate(&self, url: &str) -> io::Result<()> {
        if self.registry != url || !registry::valid_sha256_hex(&self.observer) {
            return Err(invalid("unexpected registry or invalid observer key"));
        }

        let mut keys = BTreeSet::new();

        for entry in &self.publishers {
            if !crate::manifest::valid_package_name(&entry.vendor)
                || !registry::valid_sha256_hex(&entry.key)
                || entry.key == self.observer
                || !keys.insert((&entry.vendor, &entry.key))
                || (entry.status == Status::Retired) == entry.history.is_empty()
            {
                return Err(invalid(
                    "invalid or duplicate vendor key, status or history",
                ));
            }

            for digest in &entry.history {
                registry::check_digest(digest)?;
            }
        }

        let publishers: BTreeSet<_> = self.publishers.iter().map(|entry| &entry.key).collect();
        let mut builders = BTreeSet::new();

        for entry in &self.builders {
            if !crate::manifest::valid_package_name(&entry.vendor)
                || !registry::valid_sha256_hex(&entry.key)
                || entry.key == self.observer
                || publishers.contains(&entry.key)
                || !builders.insert((&entry.vendor, &entry.key))
            {
                return Err(invalid("invalid, duplicate or shared builder key"));
            }
        }

        Ok(())
    }
}

fn root_chain(roots: &[String], url: &str) -> io::Result<Root> {
    let mut previous: Option<Root> = None;

    for (index, bytes) in roots.iter().enumerate() {
        let doc: Signed<Root> = serde_json::from_str(bytes)?;
        let root = &doc.signed;

        if root.version.get() != index as u64 + 1
            || root._extra.get("registry").and_then(|v| v.as_str()) != Some(url)
            || root.consistent_snapshot
            || root.roles.len() != 4
            || root.keys.len() != 4
            || root
                .keys
                .values()
                .any(|key| !matches!(key, Key::Ed25519 { .. }))
            || [
                RoleType::Root,
                RoleType::Targets,
                RoleType::Snapshot,
                RoleType::Timestamp,
            ]
            .iter()
            .any(|role| !root.roles.contains_key(role))
            || root.roles.values().any(|r| {
                r.threshold.get() != 1
                    || r.keyids.len() != 1
                    || !root.keys.contains_key(&r.keyids[0])
            })
            || root
                .roles
                .values()
                .flat_map(|r| &r.keyids)
                .collect::<BTreeSet<_>>()
                .len()
                != 4
        {
            return Err(invalid("invalid TUF root chain or registry"));
        }

        root.verify_role(&doc).map_err(invalid)?;

        if let Some(old) = previous {
            old.verify_role(&doc).map_err(invalid)?;
        }

        previous = Some(doc.signed);
    }

    previous.ok_or_else(|| invalid("empty root chain"))
}

impl Approval {
    fn validate(&self, url: &str) -> io::Result<(Root, NonZeroU64, Policy)> {
        let root = root_chain(&self.roots, url)?;
        let doc: Signed<Targets> = serde_json::from_str(&self.targets)?;
        root.verify_role(&doc).map_err(invalid)?;

        if !doc.signed.targets.is_empty() || doc.signed.delegations.is_some() {
            return Err(invalid("unexpected TUF targets or delegations"));
        }

        let policy: Policy = serde_json::from_value(
            doc.signed
                ._extra
                .get("policy")
                .ok_or_else(|| invalid("missing vendor policy"))?
                .clone(),
        )?;
        policy.validate(url)?;
        for key in root.keys.values() {
            if let Key::Ed25519 { keyval, .. } = key {
                let public = hex::encode(&*keyval.public);

                if policy.observer == public
                    || policy.publishers.iter().any(|entry| entry.key == public)
                    || policy.builders.iter().any(|entry| entry.key == public)
                {
                    return Err(invalid(
                        "TUF keys must be separate from observer, publisher and builder keys",
                    ));
                }
            }
        }

        Ok((root, doc.signed.version, policy))
    }
}

fn read(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_METADATA_BYTES + 1)
        .read_to_end(&mut bytes)?;

    if bytes.len() as u64 > MAX_METADATA_BYTES {
        return Err(invalid("trust metadata exceeds 4 MiB"));
    }

    Ok(bytes)
}

fn save(path: &Path, data: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(data)?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    File::open(parent)?.sync_all()
}

fn lock(dir: &Path) -> io::Result<File> {
    fs::create_dir_all(dir)?;
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("lock"))?;
    file.try_lock().map_err(io::Error::from)?;
    Ok(file)
}

fn now() -> i64 {
    Timestamp::now().as_second()
}

fn runtime() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}

impl Verified {
    #[cfg(test)]
    pub(crate) fn check_builder(&self, registry: &str, vendor: &str, key: &str) -> io::Result<()> {
        self.fresh()?;

        if self.registry() != registry
            || !self.policy.builders.iter().any(|entry| {
                entry.vendor == vendor && entry.key == key && entry.status == BuilderStatus::Active
            })
        {
            return Err(invalid("unauthorized binary builder"));
        }

        Ok(())
    }

    pub(super) fn registry(&self) -> &str {
        &self.policy.registry
    }

    pub(super) fn allows(&self, vendor: &str, key: &str, digest: Option<&str>) -> bool {
        self.policy.publishers.iter().any(|entry| {
            entry.vendor == vendor
                && entry.key == key
                && match entry.status {
                    Status::Active => true,
                    Status::Retired => digest.is_some_and(|d| entry.history.contains(d)),
                    Status::Revoked => false,
                }
        })
    }

    pub(super) fn first_seen(&self, name: &QualifiedPackageName, digest: &str) -> Option<i64> {
        self.observations
            .seen
            .get(&name.to_string())?
            .get(digest)
            .copied()
    }

    pub(super) fn fresh(&self) -> io::Result<()> {
        if self.expires <= now() {
            return Err(invalid("expired trust metadata"));
        }

        Ok(())
    }
}

#[cfg(test)]
pub(super) fn test_key() -> aws_lc_rs::signature::Ed25519KeyPair {
    use aws_lc_rs::signature::Ed25519KeyPair;
    use std::sync::OnceLock;
    static SEED: OnceLock<Vec<u8>> = OnceLock::new();
    let bytes = SEED.get_or_init(|| {
        Ed25519KeyPair::generate_pkcs8(&aws_lc_rs::rand::SystemRandom::new())
            .unwrap()
            .as_ref()
            .to_vec()
    });
    Ed25519KeyPair::from_pkcs8(bytes).unwrap()
}

#[cfg(test)]
pub(super) fn fixture() -> Verified {
    use aws_lc_rs::signature::KeyPair;
    let registry = String::from("https://example.org/team/cpp");
    Verified {
        policy: Policy {
            registry: registry.clone(),
            observer: String::new(),
            builders: vec![],
            publishers: vec![Publisher {
                vendor: "next-direction".into(),
                key: hex::encode(test_key().public_key().as_ref()),
                status: Status::Active,
                history: Default::default(),
            }],
        },
        observations: Observations {
            registry,
            issued: now(),
            seen: Default::default(),
        },
        version: 1,
        expires: now() + DAY,
        approval_expires: now() + DAY,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builder_roles_are_separate_and_opt_in() {
        let mut trust = fixture();
        let url = trust.registry().to_owned();
        let key = trust.policy.publishers[0].key.clone();
        let vendor = "next-direction";
        trust.policy.observer = "1".repeat(64);
        trust.policy.validate(&url).unwrap();
        assert!(trust.check_builder(&url, vendor, &key).is_err());
        let mut policy = serde_json::to_value(&trust.policy).unwrap();
        assert!(policy.get("builders").is_none());
        let entry = serde_json::json!({"vendor":vendor,"key":"2".repeat(64),"status":"active"});

        for invalid in [
            serde_json::json!([entry, entry]),
            serde_json::json!([{"vendor":"other","key":key,"status":"active"}]),
            serde_json::json!([{"vendor":vendor,"key":trust.policy.observer,"status":"active"}]),
            serde_json::json!([{"vendor":vendor,"key":"bad","status":"active"}]),
            serde_json::json!([{"vendor":vendor,"key":"2".repeat(64),"status":"retired"}]),
            serde_json::json!([[vendor, "2".repeat(64), "active"]]),
        ] {
            policy["builders"] = invalid;
            assert!(
                serde_json::from_value::<Policy>(policy.clone())
                    .map_err(super::invalid)
                    .and_then(|policy| policy.validate(&url))
                    .is_err()
            );
        }

        policy["builders"] = serde_json::json!([entry]);
        trust.policy = serde_json::from_value(policy).unwrap();
        trust.policy.validate(&url).unwrap();
        trust.expires = now();
        assert!(trust.check_builder(&url, vendor, &"2".repeat(64)).is_err());
    }

    #[test]
    fn retirement_only_allows_reviewed_vendor_digests() {
        let mut trust = fixture();
        let hash = digest(b"reviewed");
        let key = trust.policy.publishers[0].key.clone();
        assert!(trust.allows("next-direction", &key, None));
        assert!(!trust.allows("other", &key, Some(&hash)));
        let publisher = &mut trust.policy.publishers[0];
        publisher.status = Status::Retired;
        publisher.history.insert(hash.clone());
        assert!(!trust.allows("next-direction", &key, None));
        assert!(!trust.allows("next-direction", &key, Some(&digest(b"other"))));
        assert!(trust.allows("next-direction", &key, Some(&hash)));
        trust.policy.publishers[0].status = Status::Revoked;
        assert!(!trust.allows("next-direction", &key, Some(&hash)));
    }
}
