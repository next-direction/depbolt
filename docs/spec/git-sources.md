# Git sources

[Manifest](manifest.md#direct-git-dependencies) requests may use trusted local repositories or public HTTPS. The [lockfile](lockfile.md) records the selected commit and [transitive graph](transitive-dependencies.md).

## Reference resolution

| Request | Required object |
|---|---|
| `tag` | Exact `refs/tags/<name>`, peeling annotated tags to a commit |
| `branch` | Exact `refs/heads/<name>` pointing to a commit |
| `commit` | Commit with the complete requested ID |

Tags and branches with identical names resolve independently. Look only in the specified repository. Return the full commit ID or report dependency and request for invalid or missing refs or incorrect object types.

## Local sources

Require relative paths without a colon in the first component. Normalize `.` and `..` lexically from the project root before invoking Git. Keep symlink spellings. The resulting absolute cache identity can be calculated even when the origin is gone.

## CLI update

Run `depbolt update [<name>] [--locked] [--offline]` from a project or subdirectory. A valid name and each option may appear once in any order. Invalid invocations return 2. Execution errors return 1 and explain the cause on stderr.

1. Find the root and validate any existing lock. A full update may replace a stale valid lock.
2. Resolve direct requirements, retain commits in cache and validate the [complete graph](transitive-dependencies.md#update).
3. Atomically write the [required schema](lockfile.md). Empty projects get schema 2 with empty `dependencies` and `packages` tables. Print `Updated lockfile <path>` and return 0. Preserve the previous lock on failure. Cached commits may remain. Never edit the manifest or run builds.

## Lockfile and network

- `--locked` requires an existing matching lock. Resolve again, then compare schema, requirements and packages under the project lock, ignoring comments and formatting. Print `Verified lockfile <path>` or return 1 on differences. Never write the lock. Network and cache changes remain possible.
- `--offline` permits local indexes, paths and local Git origins. HTTPS tags and branches come from potentially stale bare caches. Require all direct and transitive HTTPS commits locally. Misses fail without network access. The lock may change. New Zot selections require online access.
- Together they resolve locally and compare without writing. Cache changes remain possible in all modes.

An update checks today's selection. A [locked build](build.md) uses the recorded selection even when newer releases exist.

## Targeted update

Require a current lock including registry assignments and a named direct or transitive package. Otherwise return 1.

1. Prioritize a registry target when available and try its highest allowed release. For other packages in the same index prefer the locked version when available and allowed, then remaining candidates in descending order. This does not guarantee minimal changes.
2. Refresh moving references only for the named direct Git package. Keep other direct pins and exact IDs. Read path packages live.
3. Check the entire graph and require all relevant indexes. For other registry packages retaining their versions, require unchanged Git sources, commits and release requirements. Conflicts or read failures preserve the lock.

## Shared source cache

Use absolute `XDG_CACHE_HOME` plus `depbolt` or absolute `HOME` plus `.cache/depbolt`. Fail if neither works. Create on demand. No CLI path override or legacy cache migration applies.

One bare repository per cache root and source identity can serve multiple projects, names and commits. Local symlink aliases may produce different entries. Lock per source and recheck existence after acquisition. Prepare first fetches temporarily inside the entry and publish by rename after validating the commit. Retain selected commits via internal refs, requiring writable cache access even offline. Return the bare path without checking out files.

## Locked access

Validate manifest and graph before cache access. Only dependency-free projects may lack a lock. For every reachable Git package check full ID and object type in cache. On hits leave the origin untouched. If allowed, fetch missing objects and recheck the exact ID. Offline misses report dependency, source and commit without contacting even a local Git origin.

Validate each pinned manifest against edges before fetching children. Read [path packages](path-dependencies.md) directly. Return cache paths, commit IDs and direct child names. Ignore moving refs and perform no build or lock writes.

## HTTPS transport

Require an absolute public HTTPS URL with host and repository path, such as `https://git.example.org/libs/demo-core.git`. Reject credentials, queries, fragments, HTTP, SSH and SCP syntax before Git. Identity combines HTTPS and the exact manifest URL. Spellings with and without `.git` have separate entries. Keep the original URL, request and commit in the lock.

Use system Git with a dedicated environment and empty home. Require TLS certificate verification with Git's default trust store or the CA file from `GIT_SSL_CAINFO`. Do not inherit proxies or other Git variables. Disable redirects, URL rewriting, credentials and interactive prompts. Fetch objects and refs only, without checkout, submodules or builds.

Online full updates and targeted refreshes fetch exact tag or branch names even on cache hits. Deleted remote refs fail despite stale cached refs. Verify and retain the new commit under the same source lock. Earlier pins remain available. Exact IDs and locked access require fetching only on permitted misses. Report failures with dependency and cause without credentials.

## Verification

From the repository root with Rust and Git run

- `cargo test --locked --lib git_source::source` for classification and identity.
- `cargo test --locked --test git_source --test cli` for resolution, shared caches, locked access and CLI errors.
- `bash docs/examples/git-source-checks.sh` for cache misses and moved tags using Git alone.
- `bash tests/fixtures/https-git-cache.sh` with HTTPS-capable Git, Python 3, OpenSSL and loopback access. Verify certificate and redirect handling, cache population, moved and deleted refs and transitive sources. Offline operations must leave the TLS server log unchanged.
