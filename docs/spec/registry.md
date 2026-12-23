# Remote registries

depbolt v1 supports Zot for central and self-hosted registries. OCI provides storage and transport. The [Zot client](../../src/registry/zot/mod.rs) reads catalogs, tags, manifests and config blobs anonymously. The [event parser](../../src/registry/event/mod.rs) and [index evaluator](../../src/registry/index/mod.rs) work locally. PubGrub selects versions for [manifest requirements](manifest.md#registry-dependencies). [Lockfile schema 7](lockfile.md#schema-7-for-zot) pins downloads. The [trust contract](trust.md) defines mandatory verification and optional minimum age.

## Compiled default registry

At build time, `DEPBOLT_DEFAULT_REGISTRY` selects one canonical HTTPS URL including a repository prefix. Absence selects `https://registry.depbolt.dev/depbolt`. Empty, non-UTF-8 or invalid values fail the build. Credentials, queries, fragments and trailing slashes are invalid. The running program ignores changes to this variable. `depbolt --help` prints the compiled URL.

The default applies to implicit direct requirements, omitted override origins, registry CLI commands without `--registry` and the catalog exporter. Explicit selections retain precedence. Releases still inherit their own origin for unqualified registry choices. No fallback to the public service. Locked index URLs must still match the effective source. The [embedded root](trust.md) stays bound to the exact public URL. Import a separate trusted root for every other URL.

## Access and publishing

Zot manages accounts, groups and permissions. Consumers need anonymous reads for package and trust data. The central registry allows public search, inspection and downloads while keeping its internal check package private. A private instance requiring authenticated reads cannot currently serve the consumer CLI.

Require authentication for all writes. In a personal namespace model, grant each account write access to its own prefix. Reserve organizational prefixes for assigned groups, even when an account has the same name. Operators must configure Zot accordingly. Package signing authority is a separate vendor grant.

### Credentials

| Command | Effect |
|---|---|
| `depbolt login --username <user> --password-stdin` | Save or replace a local Linux Secret Service entry via `/usr/bin/secret-tool`. This does not verify Zot permissions. |
| `depbolt logout --username <user>` | Remove the matching unlocked local entry. Server access remains valid. |
| `depbolt publish --username <user> [--signing-key <hex>] [--password-stdin]` | Validate as in package preview and publish the signed manifest version |

All three accept `--registry <url>` for an explicit full canonical HTTPS identity instead of the compiled default. Ignore project aliases and overrides. Public lookup attributes identify application `depbolt`, registry including prefix and username. Usernames start with an ASCII alphanumeric and contain only ASCII letters, digits, dot, hyphen or underscore.

Supply one nonempty UTF-8 line without control characters, up to 4096 bytes, optionally ending in LF or CRLF, via pipe or file. Avoid echoed terminal input, plaintext storage and arguments. During publishing stdin replaces the keyring for that invocation. Missing credentials or an unavailable required Secret Service fail the command. Reads outside publishing remain anonymous.

### Upload protocol

1. Only the publisher sends Basic Auth, only to the target repository. Zot checks each request. Preflight every version including yanks and conflicts. Only a 404 on the first tag page permits treating a repository as new.
2. For config and archive separately POST to `/v2/<repo>/blobs/uploads/` (202), then PUT to the upload ID under the same origin and path with `?digest=sha256:…` (201). Reject redirects.
3. PUT the manifest under its v1 tag last (201), then recheck the complete index. On ambiguous transport follow [retry rules](#concurrent-publication-and-recovery) with at most one retry. A separate invocation rejects occupied versions.

Report start and outcome on stderr with account, registry, name, version and manifest digest. These diagnostics are local. Operators must protect and retain Zot records for successful and denied writes with time, account when known, method, path and status. Record permission changes and revocations separately. Exclude authorization headers, passwords and upload response bodies.

## Vendor namespaces

[QualifiedPackageName](../../src/registry/name.rs) requires exactly `vendor/package`, for example `next-direction/demo-core`. Each segment matches `[a-z][a-z0-9]*(?:-[a-z0-9]+)*` in full. Reject uppercase, spaces and extra segments. Never infer a vendor or normalize spelling.

Registry identity comprises HTTPS host, effective port and fixed prefix. Package identity adds the complete name. A release adds the exact SemVer version. A vendor represents a person or organization independently of accounts, local aliases and CMake names. Multiple accounts may publish for one vendor and personnel changes preserve identity. Distinct vendors such as `acme/json` and `nlohmann/json` may coexist if their build interfaces are compatible. Local projects, Git and path dependencies can retain simple names.

## Source selection

| Context | Implicit source | Explicit source |
|---|---|---|
| Direct project request | Compiled default | Configured alias or authorized canonical URL in a distribution manifest |
| Published dependency | Declaring release's registry | Canonical registry URL |

[Development overrides](manifest.md#distribution-and-local-development) stay local. Publish the original manifest choices. Record external sources explicitly without aliases.

1. Before contacting an external source, require the compiled default or an explicit consumer configuration entry. Unknown, inaccessible or missing sources and packages fail without fallback.
2. Only the root can specify [redirects](manifest.md#registry-overrides). Match direct and transitive requests by original registry and full name. Aliases of the same registry are equivalent. Reject duplicates, self-references and chains.
3. Redirect before version selection while retaining constraints. Use the fork's own dependency metadata. Require one effective source and one common version per qualified name.
4. Lock original mapping, effective source, name, version, manifest digest and archive checksum. Redirect changes require explicit `update`. Errors preserve existing locks.

## Metadata cache

On every resolution refresh each needed repository's tag list once. Search also refreshes the catalog. Never use stale lists after network failure. Use `$XDG_CACHE_HOME/depbolt/registry-v1` or `$HOME/.cache/depbolt/registry-v1` with absolute paths. Standalone `ZotClient` accepts `with_cache`.

Separate manifests, configs and archives by registry, package and SHA-256. Verify before atomic storage and on each read. Abort on size or digest mismatch. PubGrub receives available versions with active Linux requirements. `IndexId::Remote` stores the canonical URL. `Release.source` distinguishes Git location and commit from Zot manifest and archive digests.

## Remote index v1

Each package has an OCI repository under the prefix, for example `depbolt/depbolt/fmt` for `depbolt/fmt` in the central registry. Its immutable events form the package index. Use Zot `_catalog` for name search and access known repositories directly.

An event tag is `v1-` followed by the 64 lowercase hex digits of SHA-256 over exact manifest bytes. Version appears in the UTF-8 JSON config. Only releases carry source archives. Both manifest and archive digests live outside the config.

| Required config field | Type | Constraints |
|---|---|---|
| `schema-version` | integer | 1 |
| `kind` | string | `release`, `yank` or `unyank` |
| `name` | string | Qualified name matching repository path |
| `version` | string | Exact SemVer per [index rules](local-index.md#file-format) |

Reject unknown, duplicate, explicit null or wrong-kind fields. Defaults apply only to absent fields. UUID strings use hexadecimal 8-4-4-4-12 form. After descriptor verification the reader checks config bytes against the expected name and validates both target branches. Return one event or `InvalidData`. Actual license text requires archive inspection.

## OCI protocol v1

Apply this profile of the [OCI Image Manifest](https://github.com/opencontainers/image-spec/blob/v1.1.1/manifest.md) and [Distribution API](https://github.com/opencontainers/distribution-spec/blob/v1.1.1/spec.md).

| Required field | Value |
|---|---|
| `schemaVersion` | Integer 2 |
| `mediaType` | `application/vnd.oci.image.manifest.v1+json` |
| `artifactType` | `application/vnd.depbolt.event.v1` |
| `config` | One `application/vnd.depbolt.event.config.v1+json` descriptor |
| `layers` | Array with exactly one descriptor appropriate to the kind |
| `annotations` | [Signed display data, key and signature](trust.md#package-signatures-v1) |

A release layer uses `application/vnd.depbolt.source.v1.tar+gzip`. Yank and unyank use `application/vnd.oci.empty.v1+json` with exactly the ASCII bytes `{}` without newline. Their operation resides in config.

Each [descriptor](https://github.com/opencontainers/image-spec/blob/v1.1.1/descriptor.md) has string `mediaType`, nonnegative integer byte `size` and SHA-256 string `digest`. Verify unmodified bytes before use. Use blobs from this repository only and ignore alternative URLs. The signature binds both descriptors. Check raw manifest SHA-256 before parsing and require the empty layer's size and digest to match `{}` when applicable.

### Reading from Zot

Issue GET requests at the registry HTTPS origin. For `https://registry.depbolt.dev/depbolt` and `next-direction/demo-core`, `<repo>` is `depbolt/next-direction/demo-core`.

| Path | Response |
|---|---|
| `/v2/_catalog` | JSON object with string array `repositories`. Collect every page before filtering to qualified names under the exact prefix. |
| `/v2/<repo>/tags/list?n=<n>` | Positive page size. Require `name` equal to the full repository on each page and string array `tags`. |
| `/v2/<repo>/manifests/<reference>` | Send manifest media type in `Accept` and require it in `Content-Type` |
| `/v2/<repo>/blobs/<digest>` | Use the verified manifest descriptor |

Empty arrays are valid. Follow `Link` with `rel="next"`, resolving relative URLs against the current request. Require the same HTTPS origin and list path. Reject cycles. On a full tag page without a link continue with `last=<last tag>`. Filter after pagination. Deduplicate valid v1 tags, reject malformed reserved `v1-` tags and ignore other tags.

1. For selection, `ZotClient::package_index` takes a qualified name and positive page size. Read each distinct v1 manifest by tag, verify its digest and fetch its config. Verify size and SHA-256 before parsing. Check name, layer type and [event status](#index-evaluation). Fetch no layers. No v1 tags yields an empty index.
2. For locked retrieval reference the manifest digest directly without catalog or tags. Require a release matching locked name and version. Check layer digest against the lock before fetching archive bytes.
3. Accept HTTP 200 only. Report access errors for 401/403 and missing resources for 404. Reject transport failures, unexpected responses, incomplete lists and invalid data. No foreign redirects, alternative sources or partial results. A supplied `Docker-Content-Digest` must agree for manifests and blobs. Always check actual bytes.

## Release metadata

For `kind = release` add the fields below. Tables are JSON objects and default to `{}` when optional. Derive yank state from separate events.

| Field | Type and rule |
|---|---|
| `repository`, `homepage` | Optional absolute HTTPS strings with host. Reject credentials, query, fragment, backslash, whitespace and control characters. No network lookup. |
| `description` | Required single-line string without control characters, nonempty after trimming |
| `license` | Required explicit SPDX expression or custom LicenseRef with license text |
| `dependencies` | Optional table from qualified name to requirement |
| `target` | Optional [Linux target](targets.md) table allowing only `dependencies` per target |
| `features` | Optional table of [feature](features.md) entries with `default` and `dependencies` using ordinary defaults. Include names even for option-only features. |

Require a [version string](version-requirements.md) in `version`. Optional `registry` must be canonical HTTPS without credentials, query or fragment. Require nonempty OCI path segments, no trailing slash and omit default port 443. Preserve ordinary `features`, `default-features`, `optional` and [linkage](linkage.md) defaults. Include all branches even when inactive for the author. Exclude local paths, Git selectors, overrides and resolved author pins.

The archive supplies build metadata and custom license text. Before building, require matching release metadata including name, version, description, license, dependencies, features and target conditions. Apply defaults and canonical origins and ignore set ordering. Downloads cannot extend the resolved graph.

## Yank and unyank

A `yank` requires a new UUID string `id`, stable across upload retries, and accepts an optional string `reason`. An `unyank` requires `yank-id` referencing one yank UUID for the same registry, package and version.

Subtract all referenced IDs from all yank IDs per version. Any remaining ID blocks new selection including exact requests. Event order and local clocks are irrelevant. An unmatched unyank cannot cancel another yank. Events without releases never create installable versions.

## Concurrent publication and recovery

1. Grant publishers `read` and `create` for their repositories. Append only. The protocol never overwrites or deletes events.
2. Upload blobs before the digest tag. The tag makes an event discoverable. After an ambiguous response check that tag. Identical bytes mean success. If absent, retry with identical bytes. Abort on differing digests.
3. Validate every page and event. A scan is not atomic. A concurrent insertion before the cursor may first appear on the next complete scan.
4. Count distinct release manifest digests per registry, package and version. Two or more permanently exclude that version from new selection even with identical archives or after unyank. Publish corrections under a new version.
5. Upload success cannot guarantee conflict-free selection. A client may have selected an earlier event. After conflicts or yanks existing locks retain their exact manifest and archive digests. Never substitute another release.

## Index evaluation

`PackageIndex::read` receives the expected name and one repository's events with manifest digest, config bytes and, for releases, archive digest. The caller verifies OCI bytes. Local evaluation checks digest format and config. Different configs or archive digests for one manifest digest fail the entire index. Transport, structural and digest failures are fatal. Handle [signature failures](trust.md#signer-selection-and-failures) per event.

| Distinct release manifests per version | Active yanks | Status |
|---|---|---|
| 0 | Any | No entry |
| 1 | None | `Available` |
| 1 | At least one | `Yanked` |
| 2 or more | Any | `Conflict` |

`available()` returns only available releases in ascending SemVer order with metadata and both digests. `status()` returns the version status or `None`. Evaluation leaves cache and lock untouched.

## Registry CLI and search

`depbolt search <query>` shows qualified names, highest available versions and descriptions. `depbolt info <vendor/package>` lists versions descending with status including `untrusted` and signature information for available versions. For the highest available version display description, license, supplied links and manifest and archive digests. Absence of releases fails inspection. Both work outside projects without archive downloads. `--registry <url>` selects an explicit canonical registry. Ignore project aliases and overrides.

`ZotClient::search` requires a positive tag page size. [Search](../../src/registry/search.rs) trims the query before the first GET. Reject empty queries or invalid prefixes. Read the full catalog, matching contiguous ASCII case-insensitive substrings of qualified names under the exact prefix. Descriptions are excluded. Read each matching index once. Skip names without available releases. Include prereleases when computing the highest version independently of project eligibility. Sort by vendor then package ascending. No matches yields an empty list. Index errors and name mismatches discard all results.

## Source archives and checksums

Create a gzip-compressed tar archive once and preserve the exact compressed bytes through registry, cache and consumer.

1. Include root `depbolt.toml` automatically. Required `distribution.include` lists relative files and recursive directories ending in `/`. Include sources, headers, build inputs and license texts. LicenseRef requires a nonempty `LICENSE`. Reject missing or duplicate entries, empty directories, control characters, hard links and reserved components including `.git`, `.depbolt`, `.ssh`, `.gnupg`, `.aws`, `.env`, `.env.*`, `.netrc`, `build`, `target`, `depbolt.lock` and `depbolt-workspace.toml`. Keep credentials and caches out.
2. Allow unique regular files only, with relative UTF-8 slash-separated paths. Reject empty components, `.`, `..`, backslashes, links and special files. Infer directories from file paths. Require ustar-compatible paths. Directly executable scripts are unsupported.
3. Sort by UTF-8 path bytes. Remove the top-level `dev-dependencies` table when present by reserializing the remaining TOML. Preserve all other files and manifests without that table byte for byte. Write contents in ustar with mode 0644, zero UID, GID and modification time and empty owner and group names. Use gzip level 6 without filename and with zero timestamp. Check byte equality on repeated packing. Compressor versions may affect bytes.

Hash the entire gzip including header for the archive checksum and unchanged OCI manifest bytes for the manifest digest. Both use `sha256:` plus 64 lowercase hex digits. Git object IDs are separate.

Hash downloads during receipt. Compare against the locked archive checksum before atomic cache storage and again before extracting cached bytes. Mismatch aborts without build or lock change. [Package signatures](trust.md#package-signatures-v1) bind the descriptor to an authorized vendor key even offline. [Build preparation](build.md#linux-isolation-for-zot) validates extraction.

### Local packaging

`depbolt package [--dry-run]` validates the manifest, creates the archive and extracts it into a fresh temporary directory for verification. Preview reports files, sizes, requirements and SHA-256. Without `--dry-run` publish locally via atomic replacement at `.depbolt/packages/vendor/package-version.tar.gz`. Project configuration and lockfile do not supply content.

Limit creation and verification to 64 MiB gzip, 256 MiB uncompressed tar, 64 MiB per file, 1 MiB manifest and 10,000 files. Only accept extracted files after checking all release metadata. Failures publish no new output. Packaging never builds.

## Public website catalog

`depbolt-trust catalog <dir>` refreshes the compiled default registry view every 300 seconds. `catalog-once <dir>` runs once. Both use dedicated persistent XDG trust state, exclusive directory locking and a verified `cache/`. Use anonymous reads and one verified trust snapshot per pass. Fetch no archives. Apply info rules to every qualified repository and retain available versions only.

Under `public/` serve only JSON. `index.json` contains `schema` (1), `checked` and `expires` in Unix seconds and `packages` mapping qualified names to the latest available `version`, `description`, `license`, `seen` and `detail`. The last field is the SHA-256 hex of `<detail>.json` holding all available versions descending by SemVer. The website fetches details on demand.

Each release has string `version`, `description`, `license`, `manifest` and `archive` (last two prefixed digests), nullable string `repository` and `homepage`, signed first observation `seen` in Unix seconds or null and a `dependencies` array. Each dependency has `name`, requirement `version`, boolean `optional`, nullable `target` and `registry` (null for global or same registry respectively). Schema 1 supports C++20 only.

Replace the index atomically last. Retain older details for in-flight reads. Retry failures after 60 seconds. Stop showing verification after 15 minutes or trust expiry, whichever comes first. `catalog-health <dir>` checks freshness. Installation always uses current CLI verification, project policy and the lock.
