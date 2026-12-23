# Workspaces as project groups

In format 1 each member keeps its own manifest, registry settings, build and lockfile. Membership adds no dependency edges. One version per package identity applies within each graph. Members may choose incompatible versions.

## Input

A regular `depbolt-workspace.toml` in the current directory activates group commands.

```toml
members = ["apps/cli", "apps/server"]
```

- `members` is a required nonempty array of unique literal directory paths relative to this file. Use `/` separators. Empty components, `.`, `..`, control characters and symlinks are invalid.
- `profile` is an optional table of [shared profiles](profiles.md). Unknown fields fail validation.

Each directory needs a valid regular `depbolt.toml`. Project names may repeat except as specified below. A manifest at the group root conflicts with group commands. Groups never recurse.

## Execution

1. Only `build`, `test` and `update` from the group root iterate over members. Elsewhere normal project discovery applies. Profile and local source lookup use the nearest ancestor group.
2. Validate every member path and manifest before starting. Errors identify the file and, for members, zero-based position and value. Invalid lists leave all locks intact. Preflight profile selections for all builds and tests.
3. Print each path and run the command in list order with the same options. Each member must have the target of `update <name>`. Locking, offline access, profiles and build permission apply per project. Build and test accept executable and [library roots](library-projects.md). Shared [path dependencies](path-dependencies.md) resolve relative to each manifest.
4. Stop at the first failure with member path, cause and status 1. Earlier updates persist. Success returns 0 and invalid arguments return 2.

## Verification

With the [Linux toolchain](toolchain.md), run these from the repository root.

```sh
cargo test --locked --test workspaces -- --include-ignored
cargo test --locked --test registry_config workspace_members
```

The [workspace tests](../../tests/workspaces.rs) cover shared local libraries, independent locks and failures. The [registry test](../../tests/registry_config.rs) resolves incompatible ranges separately.

## Local members

Optional boolean `prefer-local` defaults to false. When enabled require
unique qualified member names. For a listed project, use sibling paths
for matching implicit default registry requests, including test requests
and dependencies between local members. Require compatible versions on
every edge without fallback. Explicit per-project source overrides take
priority. Never rewrite a signed registry release's dependencies.
Unmatched external registry requirements of local members participate
in the consuming project's version selection. The invoking project
controls registry access. Record relative mutable paths using lock
schema 8 and validate the mapping on locked access. Switching sources
requires update. Packaging retains ordinary registry requirements.
