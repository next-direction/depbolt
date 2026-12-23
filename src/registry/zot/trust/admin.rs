use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Write};
use std::num::NonZeroU64;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use jiff::Timestamp;
use tough::editor::signed::SignedRole;
use tough::key_source::LocalKeySource;
use tough::schema::key::Key;
use tough::schema::{KeyHolder, Role, RoleKeys, RoleType, Root, Targets};

use super::{Approval, DAY, Policy, catalog, invalid, worker};
use crate::registry::{self, trust};

mod init;

const USAGE: &str = "depbolt-trust init <root|admin|worker> <dir>
depbolt-trust keygen <stem>
depbolt-trust root <registry> <key-dir> <roots.json> [previous-root.key]
depbolt-trust sign <roots.json> <targets.key> <policy.json> <version> <approval.json>
depbolt-trust refresh|serve <registry> <input-dir> <secret-dir> <state-dir>
depbolt-trust health <state-dir>
depbolt-trust catalog|catalog-once|catalog-health <dir>";

/// Runs an operator command with explicit paths. Key generation refuses existing files.
/// Signing updates public metadata. Refresh and serve write to Zot and local state.
/// Catalog commands maintain the default registry snapshot without credentials.
/// Returns errors on invalid input, I/O, signing, transport or verification failure.
pub fn operator(args: &[String]) -> io::Result<()> {
    let args = args.iter().map(String::as_str).collect::<Vec<_>>();

    match args.as_slice() {
        ["--help"] => {
            println!("{USAGE}");
            Ok(())
        }
        ["init", "--help"] => {
            println!("{}", init::HELP);
            Ok(())
        }
        ["init", role, dir] => init::prepare(role, Path::new(dir)),
        ["keygen", stem] => generate(stem),
        ["root", url, dir, file, rest @ ..] if rest.len() <= 1 => {
            registry::registry_url(url)?;
            root(
                url,
                Path::new(dir),
                Path::new(file),
                rest.first().map(Path::new),
            )
        }
        ["sign", roots, key, policy, version, output] => {
            let roots = serde_json::from_slice(&trust::read(Path::new(roots))?)?;
            let policy = serde_json::from_slice(&trust::read(Path::new(policy))?)?;
            let approval = approve(
                roots,
                Path::new(key),
                policy,
                version.parse().map_err(invalid)?,
            )?;
            trust::save(Path::new(output), &serde_json::to_vec(&approval)?)
        }
        [mode @ ("serve" | "refresh"), url, input, secrets, state] => worker::run(
            mode,
            url,
            Path::new(input),
            Path::new(secrets),
            Path::new(state),
        ),
        [mode @ ("catalog" | "catalog-once"), dir] => {
            catalog::run(Path::new(dir), *mode == "catalog-once")
        }
        ["catalog-health", dir] => catalog::health(Path::new(dir)),
        ["health", state] => worker::health(Path::new(state)),
        _ => Err(invalid(USAGE)),
    }
}

fn generate(stem: &str) -> io::Result<()> {
    let bytes = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).map_err(invalid)?;
    let key = Ed25519KeyPair::from_pkcs8(bytes.as_ref()).map_err(invalid)?;
    let mut secret = File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(format!("{stem}.key"))?;
    secret.write_all(bytes.as_ref())?;
    let mut public = File::create_new(format!("{stem}.pub"))?;
    writeln!(public, "{}", hex::encode(key.public_key().as_ref()))
}

pub(super) fn sign<T: Role>(doc: T, root: &Root, key: &Path) -> io::Result<SignedRole<T>> {
    let source = LocalKeySource {
        path: key.to_owned(),
    };
    trust::runtime()?
        .block_on(SignedRole::new(
            doc,
            &KeyHolder::Root(root.clone()),
            &[Box::new(source)],
            &SystemRandom::new(),
        ))
        .map_err(invalid)
}

pub(super) fn expires(days: i64) -> io::Result<Timestamp> {
    Timestamp::from_second(trust::now() + days * DAY).map_err(invalid)
}

fn root(url: &str, dir: &Path, path: &Path, previous: Option<&Path>) -> io::Result<()> {
    let mut roots: Vec<String> = match trust::read(path) {
        Ok(data) => serde_json::from_slice(&data)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound && previous.is_none() => Vec::new(),
        Err(e) => return Err(e),
    };
    let mut root = Root {
        spec_version: "1.0.0".into(),
        consistent_snapshot: false,
        version: NonZeroU64::new(roots.len() as u64 + 1).expect("positive root version"),
        expires: expires(365)?,
        keys: HashMap::new(),
        roles: HashMap::new(),
        _extra: HashMap::from([("registry".into(), url.into())]),
    };

    for (role, name) in [
        (RoleType::Root, "root"),
        (RoleType::Targets, "targets"),
        (RoleType::Timestamp, "timestamp"),
        (RoleType::Snapshot, "snapshot"),
    ] {
        let public = std::fs::read_to_string(dir.join(format!("{name}.pub")))?;

        if !registry::valid_sha256_hex(public.trim()) {
            return Err(invalid("expected hex Ed25519 public key"));
        }

        let key: Key = serde_json::from_value(serde_json::json!({
            "keytype":"ed25519","scheme":"ed25519","keyval":{"public":public.trim()}
        }))?;
        let id = key.key_id().map_err(invalid)?;
        root.keys.insert(id.clone(), key);
        root.roles.insert(
            role,
            RoleKeys {
                keyids: vec![id],
                threshold: NonZeroU64::MIN,
                _extra: HashMap::new(),
            },
        );
    }

    let mut signed = sign(root.clone(), &root, &dir.join("root.key"))?;

    if let Some(key) = previous {
        let old = trust::root_chain(&roots, url)?;
        let cross = sign(root, &old, key)?;
        signed = signed
            .add_old_signatures(cross.signed().signatures.clone())
            .map_err(invalid)?;
    }

    roots.push(serde_json::to_string(signed.signed())?);
    trust::root_chain(&roots, url)?;
    trust::save(path, &serde_json::to_vec(&roots)?)
}

fn approve(
    roots: Vec<String>,
    key: &Path,
    policy: Policy,
    version: NonZeroU64,
) -> io::Result<Approval> {
    registry::registry_url(&policy.registry)?;
    let root = trust::root_chain(&roots, &policy.registry)?;
    let mut doc = Targets::new("1.0.0".into(), version, expires(90)?);
    doc.delegations = None;
    doc._extra
        .insert("policy".into(), serde_json::to_value(&policy)?);
    let signed = sign(doc, &root, key)?;
    let approval = Approval {
        roots,
        targets: serde_json::to_string(signed.signed())?,
    };
    approval.validate(&policy.registry)?;
    Ok(approval)
}
