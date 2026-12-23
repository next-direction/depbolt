# Zot trust policy v1

This document defines the depbolt profile of [TUF](https://theupdateframework.github.io/specification/latest/) for [registry operations](registry.md). For setup and handoffs see the [role guide](../book/dependencies/trust.md).

## Trust chain

For each canonical HTTPS registry URL including prefix, distribute `roots.json` independently as an array of signed root JSON strings. Only the exact central URL `https://registry.depbolt.dev/depbolt` can use the [embedded signed root v1](../../src/registry/zot/trust/central-root.json) when local `root.json` is absent. Explicit imports pin the newest imported root and take precedence. Corrupt or unreadable local state fails verification. Other URLs, including different prefixes, require import. Never bootstrap trust from a project or Zot.

Each root includes `registry`. Versions start at 1 and advance consecutively. Use four distinct Ed25519 keys and threshold one per role. Root transitions require signatures under both previous and new roots. Root lasts 365 days, Targets 90 days and Snapshot and Timestamp seven days each from issuance. The earliest expiry also limits offline use. Clients need a correct UTC clock and protected persistent state.

The only mutable OCI manifest is `<prefix>/0-trust:current`. Use schema 2 OCI Image Manifest, no layers and one `application/vnd.depbolt.trust.v1+json` config with required size and SHA-256, at most 4 MiB. Restrict writes to one automation account. The single writer publishes the blob before the tag.

| Required blob field | Contents |
|---|---|
| `approval` | Object with `roots` (signed JSON strings from version 1) and `targets` (signed Targets JSON string) |
| `snapshot`, `timestamp` | Signed TUF JSON strings sharing a positive renewal version. Each link binds version, length and SHA-256 of exact bytes. |
| `observations` | JSON string containing `registry`, `issued` (UTC Unix seconds) and `seen` mapping package name to manifest digest to first observation in UTC Unix seconds |
| `signature` | Hex Ed25519 signature over `depbolt-observations-v1`, a zero byte and UTF-8 bytes of `observations` |

Snapshot binds the observations SHA-256 in `observations`. Targets embeds the signed `policy` directly without other targets or delegations. Require `registry`, `observer` (Ed25519 public key, 64 lowercase hex digits) and a `publishers` array. Every publisher requires `vendor`, `key` in the same format and `status`. Vendor/key pairs must be unique.

| Status | Authority |
|---|---|
| `active` | Sign new events |
| `retired` | Only explicitly reviewed manifest digests in `history` |
| `revoked` | Reject even previously locked releases |

Otherwise omit `history` or keep the array empty. Unknown keys have no rights. For rotation activate both before restricting the older key. Revoke compromised keys immediately. Policy changes require a higher Targets version.

### Builders for local binary tests

The optional `builders` array defaults to empty and is omitted when empty during signing. Entries have exactly `vendor`, `key` and `status` (`active` or `revoked`). Pairs must be unique. Never share keys with publishers, the observer or current TUF roles. Builder approval grants no publishing authority.

Only an active pair in current approval for the exact registry permits [binary verification](binary-compatibility.md#signed-test-package-v2). Removal or revocation blocks older binaries once clients use the new list. There are no historical exceptions. The worker only renews metadata. Older readers reject this field. Upgrade all readers including worker and catalog before adding it. The public policy omits it.

## Renewal and verification

1. An administrator signs the policy separately. Give the online job public approval, only Snapshot, Timestamp and observer private keys, and a dedicated Zot account.
2. Every 15 minutes scan v1 events by package and digest. Count only manifest bytes verified against their tags. Preserve the first observation. This depends on the worker clock and observer key. It establishes neither upload time nor content safety.
3. On changes and at least daily, sign a new state, self-verify, publish and read back. Serialize writers locally and persist version progression. Report and retry failures.
4. Use `depbolt trust init <roots>` to pin an anchor, `depbolt trust update` for anonymous refresh and `depbolt trust status` for local verification. All accept `--registry <url>`. Check registry, signatures, validity, version sequence and observations before accepting. Reject rollback and changed bytes at equal version. Atomically replace per-registry state outside disposable caches.
5. Apply [minimum age](#minimum-release-age) when enabled. Exceptions never bypass signatures or revocation.

## Operator interface

`depbolt-trust` uses positional arguments and explicit paths independent of project configuration. One-shot commands return 0 on success and 1 on execution failure.

| Command | Effect |
|---|---|
| `init <role> <dir>` | Create or validate a local role inventory |
| `keygen <stem>` | Create `<stem>.key` (PKCS#8 DER, 0600) and `<stem>.pub` (hex with LF) |
| `root <registry> <key-dir> <roots.json> [previous-root.key]` | Create or extend the chain using `root.key` and four public role keys. Add the previous signature on root key change. |
| `sign <roots.json> <targets.key> <policy.json> <version> <approval.json>` | Validate and sign at a positive version. The worker compares against persistent state. |
| `refresh <registry> <input-dir> <secret-dir> <state-dir>` | Force one pass. Persist verified new state before upload. After interruption republish identical state or create a higher version. |
| `serve` with the same arguments | Start immediately. Wait 900 seconds after success or 60 after failure. Hold the state directory lock throughout. |
| `health <state-dir>` | Fail for a missing `success` marker, future timestamp or age above 2,100 seconds |

### Role directories

`root` needs the root pair, `admin` the targets pair and `worker` distinct snapshot, timestamp and observer pairs. Use the same extensions and formats as `keygen`.

Supply a trusted local parent. Only a new directory (0700) triggers generation. Existing directories, including empty ones, undergo validation only. Reject symlink directories or keys and group or other permissions on the directory or private keys. Require regular key files and exact agreement between each derived public value and its `.pub` file. Leave unrelated files untouched.

A failure can leave partial files. There is no automatic replacement or rollback. Success reports role and next handoff. Initialization makes no network requests, signs nothing and leaves existing permissions unchanged.

### Worker and client state

The input directory supplies `approval.json`. The secret directory supplies `zot_password` for `trust-admin`, `snapshot.key`, `timestamp.key` and `observer.key`. Renewal can succeed with partial observations after a malformed package, while the scan still reports failure. Missing state after publication or a competing newer state requires operator recovery and review.

Clients use `$XDG_STATE_HOME/depbolt/trust/<sha256>` or `$HOME/.local/state/depbolt/trust/<sha256>` keyed by lowercase hex SHA-256 of the full registry identity. Optional `root.json` contains the imported anchor. Read the built-in anchor directly from the CLI. `current.json` holds the last verified state. Online rollback protection starts with the first successful update after import. Clock tampering and wholesale replacement of local state are outside this model.

The worker needs the full catalog and read access to every package in the prefix. All observation history shares the 4 MiB budget. Extend distribution before reaching that limit. See [worker tests](../development.md#trust-worker).

## Package signatures v1

Online package operations refresh anonymously before evaluation. Never fall back to stale local state on failure. Offline operations verify local state as for `trust status`. The observer only checks digests.

1. The unsigned manifest contains exactly `schemaVersion`, `mediaType`, `artifactType`, `config` and `layers` per the [OCI contract](registry.md#oci-protocol-v1), plus display annotations for new releases. Each descriptor contains exactly `mediaType`, `digest` and `size`. Use compact JSON with ascending ASCII keys throughout, no whitespace, redundant escaping or leading zeros.
2. Form the UTF-8 message from the registry URL including prefix, LF, qualified name, LF, unsigned manifest SHA-256 including `sha256:`, LF. Use [OpenSSH SSHSIG v1](https://github.com/openssh/openssh-portable/blob/master/PROTOCOL.sshsig), namespace `depbolt-event-v1`, empty reserved value, SHA-512 and Ed25519.
3. Add exactly `dev.depbolt.key` (32 public bytes) and `dev.depbolt.signature` (64 raw signature bytes) to `annotations` as lowercase hex. Apply the same encoding. The digest of final bytes identifies the tag, lock, history and first observation.

### Display annotations

Use string values under [`org.opencontainers.image.`](https://github.com/opencontainers/image-spec/blob/main/annotations.md).

| Suffix | Value |
|---|---|
| `title` | `<vendor/package> <version>` |
| `vendor` | First name component |
| `version`, `description`, `licenses` | Config `version`, `description`, `license` |
| `source`, `url` | Config `repository`, `homepage` respectively, exactly when present |
| `created` | Signing time in UTC RFC 3339 whole seconds with Z. Display only. |

A new invocation can produce a new digest. Retries within one invocation reuse identical bytes. Config and archive remain reproducible.

Readers reconstruct the entire profile from config and `created`. Without display annotations and links, use the original v1 unsigned encoding without `annotations`, including for yank and unyank. Reject unknown, extra or contradictory fields through canonical comparison. Never retry a second signature interpretation. Upgrade clients before using new releases. Older clients reject new signatures and may reject unknown config fields. Worker digest observation is unchanged.

### Signer selection and failures

`depbolt trust keys` prints one SSH-agent Ed25519 public key per line in policy format. `publish` requires one matching active vendor identity. With multiple matches require `--signing-key <64-hex>`. Verify locally before upload.

Check signature and vendor authorization before indexing. On signature failure use only digest-verified config for classification. An invalid release reserves the version without becoming a candidate. Invalid yanks block new selection and invalid unyanks have no effect. Report on stderr. Unreadable metadata, incorrect mapping and damaged blobs remain fatal. Locked access reverifies the exact signed release even offline.

## Minimum release age

In the root `.depbolt/config.toml` under `[security]`, optional `minimum-release-age` is a positive whole day count up to u32 followed by `d` (86,400 seconds per day). Omission disables the rule. Optional `exceptions` is an array of tables requiring four strings, `registry` (canonical URL), `package` (qualified name), `digest` (manifest SHA-256) and `reason` (nonempty). Reject unknown fields.

After conflicts and yanks, before PubGrub and before locked retrieval, require the interval since the first signed observation to have elapsed. Missing observations also block selection. Only exact registry, package and digest matches bypass age. Apply to all Zot edges including replacements. Search and info display the registry view.
