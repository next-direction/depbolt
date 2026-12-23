# Preparing locked sources

[Managed builds](build.md) consume the identities, direct edges and revisions selected by [locked resolution](transitive-dependencies.md#locked-access).

## Interface

`prepare_locked_sources` takes `start` inside a project, `cache_root` for Git and Zot, an existing temporary parent `workspace` and `access` (`LockedSourceAccess::Offline` or `LockedSourceAccess::AllowFetch`). It returns `PreparedSources` keyed by reachable package name. Each entry holds the locked `source`, direct `dependencies` and absolute `directory`.

| Source | Directory lifetime |
|---|---|
| Git | Fresh temporary tree under `workspace` for the pinned commit |
| Zot | Temporary [archive contents](build.md#linux-isolation-for-zot) verified against the digest and full release |
| Path | Original validated directory owned by the project |

Keep the result alive while using temporary directories. Dropping it removes temporary copies and leaves local projects intact.

## Procedure

1. Validate manifest, lock and full graph through `locked_sources`. Offline access uses only local sources and caches. Create a fresh working directory after validating names.
2. Check each Git commit in its cache. Enumerate entries with `git ls-tree`. Require relative slash-separated paths without empty, `.`, `..` or `.git` components. Reject gitlinks because submodule contents are absent from the tree.
3. Create parents before files or links. Never overwrite entries or follow link targets during extraction. Write blobs from `git cat-file blob` byte for byte with modes `100644` or `100755`. Recreate symlinks from stored targets. No checkout filters, archive attributes or Git administration files apply.
4. Return the combined sources without running build tools. Materialization alone offers no isolation for later tools.

Failures identify the package and discard partial copies. Manifests, locks, previously cached commits and local working trees survive. Newly fetched commits may remain cached.

## Verification

Run `cargo test --locked --test build_sources` with Git. Expect exact SHA-1 and SHA-256 snapshots after moving refs, live local edits, preserved modes and links, and rejection of offline misses and submodules.
