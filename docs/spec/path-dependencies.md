# Local path dependencies

Manifest schema 1 supports live directories. Lockfile schema 3 adds path nodes to the [package graph](transitive-dependencies.md). Later schemas retain these rules.

## Requirement

```toml
[dependencies]
demo-core = { path = "../demo-core" }
```

`path` is a nonempty relative string without control characters. Absolute paths and URLs are invalid. [Features](features.md) and [linkage](linkage.md) may accompany it. `depbolt add demo-core --path ../demo-core` writes the same requirement.

Resolve `.` and `..` lexically from the declaring manifest's directory. Require an existing directory and reject symlinks in the normalized path. Git is optional. If present, `depbolt.toml` must be a regular valid manifest with the requested name. Without it the package is a leaf. Local packages may depend on paths or Git sources pinned by full commit. Pinned Git packages cannot depend on local paths.

## Identity and lockfile

Identify sources by kind and normalized root-relative path. Share identical requests. Reject aliases, competing sources for one name, the root as a path package and cycles.

```toml
schema-version = 3

[dependencies.demo-core]
path = "../demo-core"

[packages.demo-core]
path = "../demo-core"
dependencies = []
```

Direct entries retain the original spelling. Package nodes store normalized root-relative paths and sorted direct child names. Path nodes forbid Git fields including `resolved-commit`. No commit, source cache, file contents or path package version is pinned.

## Resolution

`update` validates mixed graphs and metadata before atomic replacement. Failure preserves an existing lock. Even offline, revalidate every local directory, identity and child selection against the graph. Use the directory directly and locked Git commits from cache. Source-only edits are visible without an update.

Run `cargo test --locked --test path_dependencies` with Git. Expect mixed graphs, relocation, live edits and offline access to work. Conflicts, cycles, invalid targets, malformed schema 3 and Git-to-path edges must fail.
