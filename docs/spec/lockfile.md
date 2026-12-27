# Lockfile (`depbolt.lock`)

Use a regular TOML file beside [depbolt.toml](manifest.md). Reject directories, symlinks and other types. Readers accept schemas 1–8. A successful update writes the highest required schema starting at 2. The legacy schema 1 writer only replaces schema 1.

## Direct requirements

Lock the union of normal and [test dependencies](library-projects.md#test-dependencies)
for the root. Read scope from the manifest. Mark direct test edges with
`[dev]` in tree output. Fetch verifies both sets.

Require integer `schema-version` and a `dependencies` table keyed by valid package names, possibly empty. Qualified Zot names start at schema 7. Reject missing required fields, duplicate keys, unknown fields and incorrect types.

- Git entries contain original string `git`, exactly one [reference string](manifest.md#direct-git-dependencies) and full `resolved-commit` of 40 or 64 ASCII hex digits. A requested commit must equal the resolved ID ignoring case. Absolute local paths and `file://` are forbidden.
- From [schema 3](path-dependencies.md#identity-and-lockfile), local path entries retain the original string `path` and exclude all Git fields. Resolve relative paths against the root at access time.

```toml
schema-version = 1

[dependencies.demo-core]
git = "../demo-core"
tag = "v0.1.0"
resolved-commit = "0123456789abcdef0123456789abcdef01234567"
```

Emit schema first, then ascending ASCII names. Write direct Git fields in order `git`, selector, `resolved-commit`. Use lowercase IDs and LF including the final newline. Identical inputs yield identical bytes. [Schema 2](transitive-dependencies.md#lockfile-schema-2) adds the complete graph.

## Schema 4 for local registries

Git and path entries retain schema 3 rules. [Local registry](local-index.md) entries require these fields.

```toml
schema-version = 4

[dependencies.demo-core]
version = "^0.1.0"
registry = "local"

[packages.demo-core]
index = "../package-index"
version = "0.1.0"
git = "../demo-core"
resolved-commit = "163b28b0326238db19c012cbab529b591d977899e9cd8f9f33d6d8f1bf59b58c"
dependencies = {}
```

- Direct `version` and `registry` are strings. Compare parsed requirements and serialize consistently.
- Package `index` is the canonical index location normalized relative to the project root. `version` is concrete SemVer without build metadata. Every incoming requirement must admit the selected [prerelease](version-requirements.md#prereleases), if any. Rebase local Git paths from index to project. Git pins follow ordinary node rules.
- `dependencies` maps names to requirement strings in the same index. Enforce all constraints, cycle, alias, transport and unique-name rules. Different indexes supplying one effective name conflict.
- `update` uses the same release metadata as PubGrub and fetches exact commits. Existing manifests must confirm name, version and requirements. Registry aliases inside a release are local names. Children inherit the parent index. Without a manifest the index supplies edges and builds require an adapter.
- Validate direct registry mappings before writing and on locked reads. Locked reads need no index files. Resolve absent index directories lexically. Moving a tree intact preserves lock data but absolute local cache keys may require refetching.

[Schema 5](features.md#index-and-lockfile) records active feature selections and [linkage](linkage.md).

## Manifest agreement

Require identical direct dependency sets, source kinds, source values and Git selector kinds and values. Compare `git`, `tag`, `branch` and `path` exactly, commit IDs case-insensitively. Ignore comments and ordering. Reserve the root name from schema 2. Report missing, extra or changed dependencies without invoking Git or checking availability.

## Locked resolution

| State | Action |
|---|---|
| Missing lock, no dependencies | Use an empty resolution |
| Missing lock with dependencies | Require `depbolt update` |
| Valid matching lock | Use pinned Git commits, live paths or pinned registry metadata and verify edges |
| Schema 1 with children, or stale lock even after removing the last dependency | Report discrepancy and require an update |
| Invalid, unreadable or unknown schema | Report path and cause, including field path or syntax location when available |

Moving tags and branches never alter pins. Unavailable commits after permitted fetching fail access.

## Atomic updates

Validate any existing lock before resolving. A missing or valid file permits an update. Resolve each reachable package exactly once in the result. Without dependencies write empty `dependencies` and `packages` tables. Under the same directory lock as `add` and `remove`, reread manifest and lock. Abort if requests changed. Validate the graph and atomically replace from a temporary file in the project directory. Earlier failures preserve the original. Writing pinned IDs needs no Git. Manifest edits alone never rewrite the lock.

## Schema 6 for registry overrides

Local registry redirects require `overrides`, an array of complete [manifest rules](manifest.md#registry-overrides) with required `source-index` and `target-index` strings normalized as in schema 4. Package `index` remains the effective index. Apply each rule to the configured direct or inherited parent index before validating constraints. Locked access verifies rules and paths without index files. Changes require a full update.

## Schema 7 for Zot

Qualified packages or overrides require at least schema 7. Quote qualified TOML keys. Omit empty `overrides` and `requests`. Direct requirements have a `version` string and optional `registry` alias or canonical distribution HTTPS URL. Omission selects the [compiled default](registry.md#compiled-default-registry). Overrides may omit `from` for this origin. Both remote index fields contain canonical HTTPS URLs with prefixes.

| Field under `packages."vendor/package"` | Type and rule |
|---|---|
| `index` | Required effective canonical registry URL string |
| `version` | Required exact release string |
| `manifest-digest`, `archive-digest` | Required strings, `sha256:` and 64 lowercase hex digits |
| `dependencies` | Required table from active qualified names to requirement strings |
| `registries` | Optional table of explicit child URLs before overrides. Other children inherit the parent index. |
| `features`, `requests` | Schema 5 active edges only. Remote metadata provides no CMake options. |

`update` uses current tag lists. `update --locked` resolves again and compares. Offline Zot resolution is forbidden. Verify [signatures](trust.md#package-signatures-v1) and [age](trust.md#minimum-release-age) even on locked reads using current trust or valid local state offline. The manifest digest binds the signature. Changed checksums for the same locked origin, name and version fail. Selection changes require explicit updates.

`depbolt fetch [--offline]` validates configuration and edges. For Zot check [manifest and config by digest](registry.md#oci-protocol-v1), including version, active requirements, features and original URLs before fetching children. Verify compressed bytes before atomic storage. Offline misses fail. Fetch uses no package index and never writes locks, extracts or builds.

## Schema 8 for development sources

A qualified local development replacement retains the direct version requirement. Replace the registry pin with path or Git fields, resolved commit for Git and a sorted child list that may include qualified names. Check every replacement against root configuration before fetching. Validate source manifest versions against all active requirements during resolution and locked access. Changes to replacement settings require `update`. Path edits remain live. [Local workspace members](workspaces.md#local-members)
also use this schema. A qualified member path may depend on Zot pins.
Validate their origin and version against the live parent requirement
and root settings when traversing the edge.

## Verification

Run `cargo test --locked --test lockfile --test registry_config` with Rust and Git for structural validation, deterministic writes and source mappings.

## Incremental offline updates

`update --incremental --offline` reruns the resolver with one authenticated candidate per previously locked Zot package. Validate registry identity, release version, manifest and archive digests, cached archive, trust and minimum age. Retain the source of each surviving selection. No tag list, new remote candidate or fallback to the network is allowed. Write only after successful validation. This mode excludes a target and `--locked`. The usual full update and targeted update retain their existing semantics.
