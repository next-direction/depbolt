use std::collections::BTreeMap;
use std::io::{self, Write};
use std::process::{Command, Stdio};

use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use sha2::{Digest, Sha512};

use super::{EventManifest, QualifiedPackageName, ZotClient, digest, invalid, manifest, trust};
use crate::registry::event::{Event, Kind};

const NAMESPACE: &str = "depbolt-event-v1";
const PUBLIC_PREFIX: &[u8] = b"\0\0\0\x0bssh-ed25519\0\0\0\x20";

fn message(registry: &str, name: &QualifiedPackageName, unsigned: &Value) -> String {
    let hash = digest(unsigned.to_string().as_bytes());
    format!("{registry}\n{name}\n{hash}\n")
}

// Fixed OpenSSH PROTOCOL.sshsig profile. Only the raw signature travels in OCI.
fn signed_data(message: &[u8]) -> Vec<u8> {
    let hash = Sha512::digest(message);
    let mut bytes = b"SSHSIG".to_vec();

    for field in [NAMESPACE.as_bytes(), b"", b"sha512", hash.as_slice()] {
        bytes.extend_from_slice(&(field.len() as u32).to_be_bytes());
        bytes.extend_from_slice(field);
    }

    bytes
}

fn verify(key: &str, signature: &str, message: &str) -> io::Result<()> {
    let public = hex::decode(key).map_err(invalid)?;
    let raw = hex::decode(signature).map_err(invalid)?;
    UnparsedPublicKey::new(&ED25519, public)
        .verify(&signed_data(message.as_bytes()), &raw)
        .map_err(|_| invalid("invalid Ed25519 event signature"))
}

pub(super) fn identities() -> io::Result<BTreeMap<String, String>> {
    let output = Command::new("/usr/bin/ssh-add").arg("-L").output()?;

    if !output.status.success() {
        return Err(invalid(
            "cannot list SSH agent identities, check SSH_AUTH_SOCK and ssh-add",
        ));
    }

    let mut keys = BTreeMap::new();

    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let mut fields = line.split_ascii_whitespace();

        if fields.next() != Some("ssh-ed25519") {
            continue;
        }

        let encoded = fields
            .next()
            .ok_or_else(|| invalid("missing SSH public key"))?;
        let blob = STANDARD.decode(encoded).map_err(invalid)?;
        let key = blob
            .strip_prefix(PUBLIC_PREFIX)
            .filter(|k| k.len() == 32)
            .ok_or_else(|| invalid("invalid SSH Ed25519 public key"))?;
        keys.insert(hex::encode(key), format!("ssh-ed25519 {encoded}\n"));
    }

    Ok(keys)
}

fn agent_sign(public: &str, message: &str) -> io::Result<String> {
    let mut file = tempfile::NamedTempFile::new()?;
    file.write_all(public.as_bytes())?;
    let mut child = Command::new("/usr/bin/ssh-keygen")
        .args(["-Y", "sign", "-n", NAMESPACE, "-O", "hashalg=sha512", "-f"])
        .arg(file.path())
        .env_remove("SSH_ASKPASS")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let write = child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(message.as_bytes());
    let output = child.wait_with_output()?;

    if !output.status.success() {
        return Err(invalid("SSH agent signing failed"));
    }

    write?;
    let armor = std::str::from_utf8(&output.stdout).map_err(invalid)?;
    let encoded = armor
        .trim()
        .strip_prefix("-----BEGIN SSH SIGNATURE-----\n")
        .and_then(|s| s.strip_suffix("\n-----END SSH SIGNATURE-----"))
        .ok_or_else(|| invalid("invalid SSH signature armor"))?;
    let blob = STANDARD
        .decode(encoded.replace('\n', ""))
        .map_err(invalid)?;
    // OpenSSH puts the Ed25519 signature last. Trust only the 64 bytes
    // independently verified against our own message, key and SSHSIG profile.
    let raw = blob
        .last_chunk::<64>()
        .ok_or_else(|| invalid("short SSH signature"))?;
    Ok(hex::encode(raw))
}

pub(super) fn signed(mut doc: Value, key: &str, signature: &str) -> Value {
    doc["annotations"]["dev.depbolt.key"] = json!(key);
    doc["annotations"]["dev.depbolt.signature"] = json!(signature);
    doc
}

pub(super) fn release_annotations(event: &Event, created: &str) -> io::Result<Value> {
    let Kind::Release(release) = &event.kind else {
        return Err(invalid("display metadata requires a release"));
    };

    let mut fields = json!({
        "org.opencontainers.image.title": format!("{} {}", event.name, event.version),
        "org.opencontainers.image.vendor": event.name.vendor(),
        "org.opencontainers.image.version": event.version.to_string(),
        "org.opencontainers.image.description": release.description,
        "org.opencontainers.image.licenses": release.license,
        "org.opencontainers.image.created": created,
    });

    if let Some(source) = &release.repository {
        fields["org.opencontainers.image.source"] = json!(source);
    }

    if let Some(url) = &release.homepage {
        fields["org.opencontainers.image.url"] = json!(url);
    }

    Ok(fields)
}

impl ZotClient {
    pub(super) fn trusted(&self) -> io::Result<std::sync::Arc<trust::Verified>> {
        let snapshot = match &self.trust {
            Some(current) => current.clone(),
            None => trust::refresh(self.registry.as_str(), self.http.is_some())?.into(),
        };
        snapshot.fresh()?;
        Ok(snapshot)
    }

    // Only internal clients scoped to a single operation may retain a snapshot.
    pub(crate) fn with_trust(mut self) -> io::Result<Self> {
        self.trust = Some(self.trusted()?);
        Ok(self)
    }

    pub(super) fn sign(
        &self,
        name: &QualifiedPackageName,
        unsigned: Value,
        selected: Option<&str>,
    ) -> io::Result<Vec<u8>> {
        let trust = self.trusted()?;
        let mut candidates = identities()?.into_iter().filter(|(key, _)| {
            selected.is_none_or(|value| value == key) && trust.allows(name.vendor(), key, None)
        });
        let (key, public) = candidates.next().ok_or_else(|| {
            invalid(format!(
                "no active SSH agent signing key for {}",
                name.vendor()
            ))
        })?;

        if candidates.next().is_some() {
            return Err(invalid(
                "multiple active SSH agent keys, specify --signing-key <hex>",
            ));
        }

        let message = message(trust.registry(), name, &unsigned);
        let signature = agent_sign(&public, &message)?;
        verify(&key, &signature, &message)?;
        Ok(serde_json::to_vec(&signed(unsigned, &key, &signature))?)
    }
}

impl EventManifest {
    pub(super) fn authenticate(&self, trust: &trust::Verified, event: &Event) -> io::Result<()> {
        let name = &event.name;
        let key = self
            .annotations
            .get("dev.depbolt.key")
            .and_then(Value::as_str);
        let signature = self
            .annotations
            .get("dev.depbolt.signature")
            .and_then(Value::as_str);
        let (Some(key), Some(signature)) = (key, signature) else {
            return Err(invalid("missing publisher signature"));
        };

        if !trust.allows(name.vendor(), key, Some(&self.digest)) {
            return Err(invalid("unauthorized or revoked publisher key"));
        }

        if signature.len() != 128 || signature.bytes().any(|b| b.is_ascii_uppercase()) {
            return Err(invalid("invalid signature encoding"));
        }

        let mut unsigned = json!({
            "schemaVersion":2, "mediaType":manifest::MEDIA, "artifactType":manifest::EVENT,
            "config": self.config, "layers":[self.layer]
        });
        // Reconstruct from the digest-checked config. Only the creation time
        // originates in the manifest. Legacy v1 signed no annotations at all.
        if let Some(value) = self.annotations.get("org.opencontainers.image.created") {
            let created = value
                .as_str()
                .ok_or_else(|| invalid("invalid creation time"))?;
            let time = created.parse::<jiff::Timestamp>().map_err(invalid)?;

            if time.subsec_nanosecond() != 0 || time.to_string() != created {
                return Err(invalid("expected UTC creation time in whole seconds"));
            }

            unsigned["annotations"] = release_annotations(event, created)?;
        } else if let Kind::Release(release) = &event.kind
            && (release.repository.is_some() || release.homepage.is_some())
        {
            return Err(invalid("missing signed release annotations"));
        }

        verify(key, signature, &message(trust.registry(), name, &unsigned))?;

        if digest(signed(unsigned, key, signature).to_string().as_bytes()) != self.digest {
            return Err(invalid("noncanonical signed event"));
        }

        Ok(())
    }
}

#[cfg(test)]
pub(super) fn fixture_signature(doc: Value, registry: &str) -> Value {
    let key = super::trust::test_key();
    let name = "next-direction/demo-core".parse().unwrap();
    let data = message(registry, &name, &doc);
    let signature = key.sign(&signed_data(data.as_bytes()));
    use aws_lc_rs::signature::KeyPair;
    signed(
        doc,
        &hex::encode(key.public_key().as_ref()),
        &hex::encode(signature.as_ref()),
    )
}
