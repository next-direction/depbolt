# Transitive Git dependencies

## Dependency metadata

After pinning the commit, the [reader](../../src/git_source/package_manifest.rs) loads root `depbolt.toml` directly from that Git tree. Ignore the working tree, current branch and any packaged lockfile. A missing entry makes the package a leaf requiring an [adapter](package-adapters.md) for builds. A regular file must satisfy [schema 1](manifest.md) and match the requested name. Reject links, directories, gitlinks, unreadable content and invalid manifests. Resolution executes no package programs.

Git children require `git` and a full `commit` string of 40 or 64 ASCII hex digits. Only root requests may use moving tags or branches. A trusted local Git parent may use public HTTPS or relative local Git paths based on its original repository path. HTTPS parents may only request HTTPS. Reject invalid transport before calling Git. Git parents cannot declare [path dependencies](path-dependencies.md).

## Identity and graph

A node combines package name, [source identity](git-sources.md#shared-source-cache) and commit ID compared case-insensitively. An edge from A to B means A requires B. Reserve the root name.

| New request | Result |
|---|---|
| Same node on current path | Cycle, checked before reuse |
| Same completed node | Reuse with another incoming edge |
| Same name and source, different commit | Version conflict |
| Same name, different source | Name conflict |
| Same source, different name | Alias conflict |

## Update

1. [Validate the project](git-sources.md#cli-update). Resolve direct requests in ascending ASCII order and cache commits.
2. Traverse depth-first. Read pinned metadata, validate children and visit in ascending name order. Apply conflict and cycle checks on every visit.
3. After validating the entire graph, recheck the root manifest under the project lock and atomically replace the lockfile.

Errors identify dependency, path from root and cause. Conflicts report both paths, sources and commits. Cycles report a closed path. Preserve the prior lock on failure. Already cached commits may remain.

## Lockfile schema 2

Require integer `schema-version = 2`, a `dependencies` table of direct requirements including `resolved-commit`, and a `packages` table with every reachable package exactly once. Each package requires string `git` (root-relative for local sources), full `resolved-commit` and a sorted array `dependencies` of unique direct names. Direct pins must agree with package nodes. All references must exist. Reject unreachable nodes, cycles and conflicting sources. Both tables may be empty.

```toml
schema-version = 2

[dependencies.demo-storage]
git = "../demo-storage"
tag = "v1"
resolved-commit = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"

[packages.demo-storage]
git = "../demo-storage"
resolved-commit = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
dependencies = ["json-lib"]

[packages.json-lib]
git = "../json-lib"
resolved-commit = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
dependencies = []
```

Sort names in both tables. Emit package fields in order `git`, `resolved-commit`, `dependencies` with lowercase IDs. Identical inputs yield identical bytes. See the [lockfile contract](lockfile.md) for later schemas.

## Locked access

Validate format, graph and direct requirements before cache access. [Fetch by commit](git-sources.md#locked-access) and check each pinned manifest before requesting its children. Reject missing or additional edges and mismatched sources or commits. Schema 1 can represent direct leaves only. Transitive metadata requires an explicit update.

[Locked access](../../src/sources/locked.rs) returns the graph with bare paths and IDs for dependency-first builds. It never refreshes moving references or writes the lock.

## Verification

Run from the root with Rust and Git.

- `cargo test --locked --test git_source package_manifest` checks SHA-1 and SHA-256 metadata, unavailable origins, invalid entries and moving child requirements.
- `cargo test --locked --lib resolver::graph` and `cargo test --locked --test git_source dependency_graph` check diamonds, cycles, conflicting pins and offline misses.
- `cargo test --locked --test lockfile` checks schema validation. The Git graph tests also check deterministic migration, atomic writes and inconsistent edges.
- [HTTPS tests](git-sources.md#verification) cover HTTPS children and forbidden local sources.
