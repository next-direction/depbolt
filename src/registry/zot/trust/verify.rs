use std::fs;
use std::io;

use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
use tough::RepositoryLoader;
use tough::schema::{Signed, Snapshot, Targets, Timestamp};
use url::Url;

use super::{Bundle, DAY, DOMAIN, Observations, Policy, QualifiedPackageName, digest, invalid};
use crate::registry::{self, trust};

pub(crate) struct Verified {
    pub(super) policy: Policy,
    pub(super) observations: Observations,
    pub(super) version: u64,
    pub(super) expires: i64,
    pub(super) approval_expires: i64,
}

impl Bundle {
    // A worker can renew expired metadata, but must authenticate its saved observations
    // before signing them again. Clients additionally require a fresh RepositoryLoader result.
    pub(super) fn signed_observations(&self, url: &str, anchor: &str) -> io::Result<Observations> {
        let (root, policy_version, policy) = self.approval.validate(url)?;
        let timestamp: Signed<Timestamp> = serde_json::from_str(&self.timestamp)?;
        let snapshot: Signed<Snapshot> = serde_json::from_str(&self.snapshot)?;
        root.verify_role(&timestamp).map_err(invalid)?;
        root.verify_role(&snapshot).map_err(invalid)?;
        verify_link(
            &timestamp.signed.meta,
            "snapshot.json",
            &self.snapshot,
            snapshot.signed.version.get(),
        )?;
        verify_link(
            &snapshot.signed.meta,
            "targets.json",
            &self.approval.targets,
            policy_version.get(),
        )?;
        let observations: Observations = serde_json::from_str(&self.observations)?;
        let issued = observations.issued;

        if !self.approval.roots.iter().any(|r| r == anchor)
            || observations.registry != url
            || snapshot
                .signed
                ._extra
                .get("observations")
                .and_then(|v| v.as_str())
                != Some(digest(self.observations.as_bytes()).as_str())
        {
            return Err(invalid("untrusted observation history"));
        }

        let public = hex::decode(&policy.observer).map_err(invalid)?;
        let signature = hex::decode(&self.signature).map_err(invalid)?;
        UnparsedPublicKey::new(&ED25519, public)
            .verify(&[DOMAIN, self.observations.as_bytes()].concat(), &signature)
            .map_err(|_| invalid("invalid observation signature"))?;

        for (name, events) in &observations.seen {
            name.parse::<QualifiedPackageName>()?;

            for (hash, time) in events {
                registry::check_digest(hash)?;

                if *time <= 0 || *time > issued {
                    return Err(invalid("invalid observation time"));
                }
            }
        }

        Ok(observations)
    }

    pub(super) fn version(&self) -> io::Result<u64> {
        Ok(serde_json::from_str::<Signed<Timestamp>>(&self.timestamp)?
            .signed
            .version
            .get())
    }

    pub(super) fn verify(
        &self,
        url: &str,
        anchor: &str,
        previous: Option<&Self>,
    ) -> io::Result<Verified> {
        let (root, policy_version, policy) = self.approval.validate(url)?;
        let roots = &self.approval.roots;

        if !roots.iter().any(|entry| entry == anchor) {
            return Err(invalid("untrusted registry root"));
        }

        // Only fixed metadata names reach the filesystem. The entire OCI bundle is bounded.
        let dir = tempfile::tempdir()?;

        for (index, data) in roots.iter().enumerate() {
            fs::write(dir.path().join(format!("{}.root.json", index + 1)), data)?;
        }

        fs::write(dir.path().join("targets.json"), &self.approval.targets)?;
        fs::write(dir.path().join("snapshot.json"), &self.snapshot)?;
        fs::write(dir.path().join("timestamp.json"), &self.timestamp)?;
        let base =
            Url::from_directory_path(dir.path()).map_err(|_| invalid("invalid TUF directory"))?;
        let repo = trust::runtime()?
            .block_on(RepositoryLoader::new(&anchor, base.clone(), base).load())
            .map_err(invalid)?;
        let timestamp = &repo.timestamp().signed;
        let snapshot = &repo.snapshot().signed;
        let version = timestamp.version.get();
        let observations = self.signed_observations(url, anchor)?;
        let issued = observations.issued;
        let now = trust::now();
        let approval_expires = root.expires.min(repo.targets().signed.expires).as_second();
        let expires = approval_expires.min(timestamp.expires.min(snapshot.expires).as_second());

        if repo.root().signed.version != root.version
            || repo.targets().signed.version != policy_version
            || timestamp.version != snapshot.version
            || observations.registry != url
            || issued <= 0
            || issued > now
            || expires <= now
            || timestamp.expires.as_second() != issued + 7 * DAY
            || snapshot.expires != timestamp.expires
        {
            return Err(invalid(
                "inconsistent trust versions, observations or validity interval",
            ));
        }

        if let Some(old) = previous {
            let old_policy = serde_json::from_str::<Signed<Targets>>(&old.approval.targets)?.signed;
            let old_observed: Observations = serde_json::from_str(&old.observations)?;
            let old_version = old.version()?;

            if !roots.starts_with(&old.approval.roots)
                || policy_version < old_policy.version
                || (policy_version == old_policy.version
                    && self.approval.targets != old.approval.targets)
                || version < old_version
                || issued < old_observed.issued
                || (version == old_version
                    && (self.timestamp != old.timestamp || self.snapshot != old.snapshot))
            {
                return Err(invalid("trust rollback or conflicting metadata version"));
            }

            for (name, events) in old_observed.seen {
                for (hash, time) in events {
                    if observations.seen.get(&name).and_then(|m| m.get(&hash)) != Some(&time) {
                        return Err(invalid("changed or missing first observation"));
                    }
                }
            }
        }

        Ok(Verified {
            policy,
            observations,
            version,
            expires,
            approval_expires,
        })
    }
}

fn verify_link(
    meta: &std::collections::HashMap<String, tough::schema::Metafile>,
    name: &str,
    data: &str,
    version: u64,
) -> io::Result<()> {
    let entry = meta
        .get(name)
        .ok_or_else(|| invalid("missing TUF metadata link"))?;

    if meta.len() != 1
        || entry.version.get() != version
        || entry.length != Some(data.len() as u64)
        || entry
            .hashes
            .as_ref()
            .is_none_or(|h| hex::encode(&*h.sha256) != digest(data.as_bytes())[7..])
    {
        return Err(invalid("invalid TUF metadata link"));
    }

    Ok(())
}
