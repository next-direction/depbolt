use std::collections::HashMap;
use std::io;
use std::num::{NonZeroU64, NonZeroUsize};
use std::path::Path;
use std::time::Duration;

use aws_lc_rs::signature::Ed25519KeyPair;
use jiff::Timestamp;
use sha2::{Digest, Sha256};
use tough::schema::{Hashes, Metafile, Snapshot, Timestamp as TufTimestamp};

use super::super::ZotClient;
use super::{
    Approval, Bundle, DAY, DOMAIN, Observations, QualifiedPackageName, Seen, admin, digest, invalid,
};
use crate::registry::{self, trust};

pub(super) fn run(
    mode: &str,
    url: &str,
    input: &Path,
    secrets: &Path,
    state: &Path,
) -> io::Result<()> {
    registry::registry_url(url)?;
    let _guard = trust::lock(state)?;

    loop {
        let result = refresh(url, input, secrets, state, mode == "refresh");

        if mode == "refresh" {
            return result;
        }

        let seconds = match result {
            Ok(()) => 900,
            Err(error) => {
                eprintln!("Refresh failed: {error}");
                60
            }
        };
        std::thread::sleep(Duration::from_secs(seconds));
    }
}

pub(super) fn health(state: &Path) -> io::Result<()> {
    let last: i64 = serde_json::from_slice(&trust::read(&state.join("success"))?)?;

    if !(0..=2100).contains(&trust::now().saturating_sub(last)) {
        return Err(invalid("trust refresh overdue"));
    }

    Ok(())
}

fn refresh(url: &str, input: &Path, secrets: &Path, state: &Path, force: bool) -> io::Result<()> {
    let approval: Approval = serde_json::from_slice(&trust::read(&input.join("approval.json"))?)?;
    approval.validate(url)?;
    let anchor = approval.roots[0].clone();
    let password = std::fs::read_to_string(secrets.join("zot_password"))?;
    let password = password.trim_end_matches(['\r', '\n']);

    if password.is_empty() || password.chars().any(char::is_control) {
        return Err(invalid("invalid Zot password"));
    }

    let mut client = ZotClient::new(url)?;
    client.credentials = Some(("trust-admin".to_owned(), password.to_owned()));
    let file = state.join("current.json");
    let remote = match client.trust_bytes() {
        Ok(data) => Some(data),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let previous: Option<Bundle> = match trust::read(&file) {
        Ok(data) => Some(serde_json::from_slice(&data)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound && remote.is_none() => None,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(invalid("existing trust publication, restore worker state"));
        }
        Err(e) => return Err(e),
    };
    let mut seen = Seen::new();
    let mut version = 1;
    let mut changed = true;

    if let Some(old) = &previous {
        let observed = old.signed_observations(url, &anchor)?;
        seen = observed.seen;
        version = old
            .version()?
            .checked_add(1)
            .ok_or_else(|| invalid("version exhausted"))?;
        if let Some(data) = &remote
            && *data != serde_json::to_vec(old)?
        {
            let other: Bundle = serde_json::from_slice(data)?;
            other.signed_observations(url, &anchor)?;

            if other.version()? >= old.version()? {
                return Err(invalid(
                    "newer or conflicting publication, check worker state",
                ));
            }
        }

        changed = old.approval.targets != approval.targets
            || old.approval.roots != approval.roots
            || trust::now().saturating_sub(observed.issued) >= DAY;
    }

    // A broken package must not prevent renewal or an urgent revocation.
    let mut discovered = false;
    let scan = observe(&client, &mut seen, &mut discovered);
    let publish = force || changed || discovered;
    let (bytes, result) = if publish {
        let bundle = issue(url, approval, seen, version, secrets, trust::now())?;
        let result = bundle.verify(url, &anchor, previous.as_ref())?;
        let bytes = serde_json::to_vec(&bundle)?;

        if bytes.len() as u64 > trust::MAX_METADATA_BYTES {
            return Err(invalid("trust metadata exceeds 4 MiB"));
        }

        // Persist before the PUT. Retrying never reuses a version for different bytes.
        trust::save(&file, &bytes)?;
        println!("Signed snapshot {} for {url}", result.version);
        (bytes, result)
    } else {
        let current = previous.expect("unchanged state exists");
        let result = current.verify(url, &anchor, None)?;
        (serde_json::to_vec(&current)?, result)
    };

    if remote.as_ref() != Some(&bytes) {
        client.put_trust(bytes)?;
        println!("Published verified snapshot {} for {url}", result.version);
    }

    if result.approval_expires - trust::now() <= 14 * DAY {
        eprintln!(
            "Warning: renew root or targets before Unix time {}",
            result.approval_expires
        );
    }

    scan?;
    trust::save(&state.join("success"), &serde_json::to_vec(&trust::now())?)
}

fn observe(client: &ZotClient, seen: &mut Seen, discovered: &mut bool) -> io::Result<()> {
    let mut result = Ok(());
    let prefix = format!("{}/", client.prefix());

    for path in client.catalog()? {
        let Some(name) = path
            .strip_prefix(&prefix)
            .and_then(|p| p.parse::<QualifiedPackageName>().ok())
        else {
            continue;
        };
        if let Err(error) = observe_package(client, seen, discovered, &name) {
            result = Err(invalid(format!("observation failed for {name}: {error}")));
        }
    }

    result
}

fn observe_package(
    client: &ZotClient,
    seen: &mut Seen,
    discovered: &mut bool,
    name: &QualifiedPackageName,
) -> io::Result<()> {
    let page = NonZeroUsize::new(100).expect("positive page size");

    for tag in client.event_tags(name, page)? {
        let hash = format!("sha256:{}", &tag[3..]);
        let entries = seen.entry(name.to_string()).or_default();

        if !entries.contains_key(&hash) {
            let manifest = client.event_manifest(name, &tag)?;
            entries.insert(manifest.digest, trust::now());
            *discovered = true;
        }
    }

    Ok(())
}

fn link(data: &str, version: NonZeroU64) -> Metafile {
    Metafile {
        length: Some(data.len() as u64),
        hashes: Some(Hashes {
            sha256: Sha256::digest(data.as_bytes()).to_vec().into(),
            _extra: HashMap::new(),
        }),
        version,
        _extra: HashMap::new(),
    }
}

fn issue(
    url: &str,
    approval: Approval,
    seen: Seen,
    version: u64,
    secrets: &Path,
    issued: i64,
) -> io::Result<Bundle> {
    let (root, policy_version, _) = approval.validate(url)?;
    let version = NonZeroU64::new(version).ok_or_else(|| invalid("zero version"))?;
    let expires = Timestamp::from_second(issued + 7 * DAY).map_err(invalid)?;
    let observations = serde_json::to_string(&Observations {
        registry: url.into(),
        issued,
        seen,
    })?;
    let key = Ed25519KeyPair::from_pkcs8(&trust::read(&secrets.join("observer.key"))?)
        .map_err(invalid)?;
    let signature = hex::encode(
        key.sign(&[DOMAIN, observations.as_bytes()].concat())
            .as_ref(),
    );
    let mut snapshot = Snapshot::new("1.0.0".into(), version, expires);
    snapshot.meta.insert(
        "targets.json".into(),
        link(&approval.targets, policy_version),
    );
    snapshot._extra.insert(
        "observations".into(),
        digest(observations.as_bytes()).into(),
    );
    let snapshot = serde_json::to_string(
        admin::sign(snapshot, &root, &secrets.join("snapshot.key"))?.signed(),
    )?;
    let mut timestamp = TufTimestamp::new("1.0.0".into(), version, expires);
    timestamp
        .meta
        .insert("snapshot.json".into(), link(&snapshot, version));
    let timestamp = serde_json::to_string(
        admin::sign(timestamp, &root, &secrets.join("timestamp.key"))?.signed(),
    )?;
    Ok(Bundle {
        approval,
        snapshot,
        timestamp,
        observations,
        signature,
    })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::fs;

    const URL: &str = "https://example.org/team";

    mod locked;

    fn setup(dir: &Path, url: &str, publishers: serde_json::Value) -> io::Result<Approval> {
        setup_policy(dir, url, publishers, None)
    }

    pub(crate) fn builder_trust(
        url: &str,
        vendor: &str,
        key: &str,
        status: &str,
    ) -> io::Result<trust::Verified> {
        let temp = tempfile::tempdir()?;
        let builders = serde_json::json!([{"vendor":vendor,"key":key,"status":status}]);
        let approval = setup_policy(temp.path(), url, serde_json::json!([]), Some(builders))?;
        let anchor = approval.roots[0].clone();
        let bundle = issue(url, approval, Seen::new(), 1, temp.path(), trust::now())?;
        bundle.verify(url, &anchor, None)
    }

    fn setup_policy(
        dir: &Path,
        url: &str,
        publishers: serde_json::Value,
        builders: Option<serde_json::Value>,
    ) -> io::Result<Approval> {
        let path = |name: &str| dir.join(name).display().to_string();

        for role in ["root", "targets", "snapshot", "timestamp", "observer"] {
            admin::operator(&["keygen".into(), path(role)])?;
        }

        admin::operator(&["root".into(), url.into(), path(""), path("roots.json")])?;
        let observer = fs::read_to_string(path("observer.pub"))?;
        let mut policy =
            serde_json::json!({"registry":url,"observer":observer.trim(),"publishers":publishers});

        if let Some(entries) = builders {
            policy["builders"] = entries;
        }

        fs::write(path("policy.json"), serde_json::to_vec(&policy)?)?;
        admin::operator(&[
            "sign".into(),
            path("roots.json"),
            path("targets.key"),
            path("policy.json"),
            "1".into(),
            path("approval.json"),
        ])?;
        Ok(serde_json::from_slice(&trust::read(
            &dir.join("approval.json"),
        )?)?)
    }

    #[test]
    fn builder_revocation_blocks_prior_authority_and_rollback() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let key = "a".repeat(64);
        let builders = serde_json::json!([{"vendor":"vendor","key":key,"status":"active"}]);
        let approval = setup_policy(dir, URL, serde_json::json!([]), Some(builders))?;
        let anchor = approval.roots[0].clone();
        let first = issue(URL, approval, Seen::new(), 1, dir, trust::now())?;
        let trust = first.verify(URL, &anchor, None)?;
        trust.check_builder(URL, "vendor", &key)?;
        assert!(!trust.allows("vendor", &key, None));

        let path = |name: &str| dir.join(name).display().to_string();
        let mut policy: serde_json::Value =
            serde_json::from_slice(&fs::read(path("policy.json"))?)?;
        policy["builders"][0]["status"] = "revoked".into();
        fs::write(path("revoked.json"), serde_json::to_vec(&policy)?)?;
        admin::operator(&[
            "sign".into(),
            path("roots.json"),
            path("targets.key"),
            path("revoked.json"),
            "2".into(),
            path("approval2.json"),
        ])?;
        let approval = serde_json::from_slice(&fs::read(path("approval2.json"))?)?;
        let second = issue(URL, approval, Seen::new(), 2, dir, trust::now())?;
        let updated = second.verify(URL, &anchor, Some(&first))?;
        assert!(updated.check_builder(URL, "vendor", &key).is_err());
        assert!(first.verify(URL, &anchor, Some(&second)).is_err());
        Ok(())
    }

    #[test]
    fn expired_metadata_can_only_supply_authenticated_history_for_renewal() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let approval = setup(dir, URL, serde_json::json!([]))?;
        let anchor = approval.roots[0].clone();
        let time = trust::now();
        let mut old = issue(URL, approval, Seen::new(), 1, dir, time - 7 * DAY - 1)?;
        let error = old
            .verify(URL, &anchor, None)
            .err()
            .expect("expired metadata must fail");
        assert!(error.to_string().contains("expired"), "{error}");
        let seen = old.signed_observations(URL, &anchor)?.seen;
        let approval = serde_json::from_slice(&trust::read(&dir.join("approval.json"))?)?;
        let fresh = issue(URL, approval, seen, 2, dir, time)?;
        assert_eq!(
            fresh.verify(URL, &anchor, Some(&old))?.expires,
            time + 7 * DAY
        );
        old.observations.push(' ');
        assert!(old.signed_observations(URL, &anchor).is_err());
        Ok(())
    }

    #[test]
    fn signed_renewal_cannot_change_or_remove_a_first_observation() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let approval = setup(dir, URL, serde_json::json!([]))?;
        let anchor = approval.roots[0].clone();
        let now = trust::now();
        let history =
            |time| Seen::from([("vendor/core".into(), [(digest(b"release"), time)].into())]);
        let first = issue(URL, approval, history(now - DAY), 1, dir, now)?;
        first.verify(URL, &anchor, None)?;

        for seen in [history(now - 8 * DAY), history(now), Seen::new()] {
            let approval = serde_json::from_slice(&trust::read(&dir.join("approval.json"))?)?;
            let next = issue(URL, approval, seen, 2, dir, now)?;
            next.verify(URL, &anchor, None)?;
            let error = next
                .verify(URL, &anchor, Some(&first))
                .err()
                .expect("a signed renewal must preserve known observation times");
            assert!(
                error
                    .to_string()
                    .contains("changed or missing first observation")
            );
        }

        Ok(())
    }

    #[test]
    fn separate_anchors_and_signing_keys_are_required() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let approval = setup(dir, URL, serde_json::json!([]))?;
        let anchor = approval.roots[0].clone();
        let future = issue(URL, approval, Seen::new(), 1, dir, trust::now() + 3600)?;
        assert!(future.verify(URL, &anchor, None).is_err());
        assert!(future.verify(URL, "foreign", None).is_err());
        let mut forged = future;
        forged.approval.targets = forged.snapshot.clone();
        assert!(forged.approval.validate(URL).is_err());
        Ok(())
    }
}
